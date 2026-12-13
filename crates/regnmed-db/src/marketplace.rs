//! Marketplace onboarding: companies from Enhetsregisteret, firms with
//! verified autorisasjon. Registry lookups happen in the API layer
//! (regnmed-gov); this module persists the results.

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use sqlx::PgPool;
use uuid::Uuid;

use crate::ledger::{create_company, ensure_account, ensure_journal, find_company_by_orgnumber};
use crate::subledger::set_account_subledger;
use crate::tenancy::ensure_company_member;

/// Starter kontoplan (NS 4102 core) every onboarded company gets:
/// enough to invoice, pay, reconcile and run payroll from day one
/// (the payroll accounts are `payroll::ACCOUNT_*`; 5405/2780 are
/// created by the run itself when first needed).
const STARTER_ACCOUNTS: &[(&str, &str)] = &[
    ("1500", "Kundefordringer"),
    ("1920", "Bankinnskudd"),
    ("2400", "Leverandørgjeld"),
    ("2600", "Forskuddstrekk"),
    ("2700", "Utgående merverdiavgift"),
    ("2710", "Inngående merverdiavgift"),
    ("2770", "Skyldig arbeidsgiveravgift"),
    ("2930", "Skyldig lønn"),
    ("2940", "Skyldige feriepenger"),
    ("3000", "Salgsinntekt, avgiftspliktig"),
    ("4300", "Innkjøp av varer for videresalg"),
    ("5000", "Lønn til ansatte"),
    ("5090", "Feriepenger"),
    ("5400", "Arbeidsgiveravgift"),
    ("6300", "Leie lokale"),
    ("6800", "Kontorkostnad"),
    ("7770", "Bank- og kortgebyr"),
];

#[derive(Debug)]
pub struct OnboardedCompany {
    pub company_id: Uuid,
    pub name: String,
    pub seeded_accounts: usize,
}

/// What Enhetsregisteret says about the enhet at onboarding time. It is
/// recorded rather than re-derived later: the registrations govern
/// påtegninger on every salgsdokument (§5-1-2), and the address is
/// required on one (#81).
#[derive(Debug, Default)]
pub struct RegistryFacts {
    pub org_form: Option<String>,
    pub address: Option<String>,
    pub email: Option<String>,
    pub naeringskode: Option<String>,
    /// Registered share capital in øre, and the share count — control
    /// figures for the aksjeeierbok (#43), never posted.
    pub share_capital_ore: Option<i64>,
    pub share_count: Option<i64>,
    /// The registration history `(fra og med, mva, foretaksregister)`,
    /// oldest first — the two registers have independent dates, so this
    /// is a timeline rather than a pair of flags
    /// (`BrregEnhet::registreringstidslinje`).
    pub registreringer: Vec<(NaiveDate, bool, bool)>,
}

/// Creates a company from verified registry facts, makes the onboarding
/// person its admin, and seeds journal + starter kontoplan (1500/2400
/// flagged as reskontro). Idempotency: an orgnr can only be onboarded
/// once.
pub async fn onboard_company(
    pool: &PgPool,
    orgnumber: &str,
    registry_name: &str,
    person_id: Uuid,
    facts: &RegistryFacts,
) -> Result<OnboardedCompany> {
    ensure!(
        find_company_by_orgnumber(pool, orgnumber).await?.is_none(),
        "company {orgnumber} is already onboarded"
    );
    let company_id = create_company(pool, orgnumber, registry_name)
        .await
        .context("creating company")?;
    // Master data straight from the register: the salgsdokument needs
    // the address (issuing refuses without it), and asking the user to
    // type what Enhetsregisteret already knows is needless friction.
    crate::settings::update_company_settings(
        pool,
        company_id,
        facts.address.as_deref(),
        None,
        facts.org_form.as_deref(),
        facts.email.as_deref(),
        None,
    )
    .await?;
    sqlx::query(
        "update company set naeringskode = $2, aksjekapital_ore = $3, antall_aksjer = $4
         where id = $1",
    )
    .bind(company_id)
    .bind(&facts.naeringskode)
    .bind(facts.share_capital_ore)
    .bind(facts.share_count)
    .execute(pool)
    .await?;
    // One row per registration change, with the register's OWN dates —
    // a company that entered Merverdiavgiftsregisteret in 2019 must not
    // carry the "MVA" note on a document dated 2018 (#81).
    for (from, vat, foretak) in &facts.registreringer {
        crate::settings::record_registrering(
            pool,
            company_id,
            *from,
            crate::settings::Registrering {
                vat_registered: *vat,
                business_registered: *foretak,
            },
            "brreg",
            Some("Hentet fra Enhetsregisteret ved onboarding"),
            "onboarding",
        )
        .await?;
    }
    ensure_company_member(pool, company_id, person_id, "admin").await?;
    ensure_journal(pool, company_id, "GL", "Hovedbok").await?;
    for (number, name) in STARTER_ACCOUNTS {
        ensure_account(pool, company_id, number, name).await?;
    }
    set_account_subledger(pool, company_id, "1500", Some("kunde")).await?;
    set_account_subledger(pool, company_id, "2400", Some("leverandor")).await?;
    // Counted, not assumed: a sole proprietor got its equity accounts
    // with the company form above.
    let seeded: i64 = sqlx::query_scalar("select count(*) from account where company_id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    Ok(OnboardedCompany {
        company_id,
        name: registry_name.to_string(),
        seeded_accounts: seeded as usize,
    })
}

/// Creates a firm whose autorisasjon has been confirmed against
/// Finanstilsynets register, records the verification, and makes the
/// creator the firm's admin — all in one transaction.
///
/// An orgnr that is already a firm is refused (#78): registration used
/// to be idempotent, which silently made the SECOND person to register
/// the same byrå a co-admin of the existing one. Joining an existing
/// byrå is an invitation decision its admins make, not a side effect.
pub async fn create_verified_firm(
    pool: &PgPool,
    orgnumber: &str,
    registry_name: &str,
    kind: &str,
    autorisasjon_ref: &str,
    person_id: Uuid,
) -> Result<Uuid> {
    ensure!(
        kind == "regnskap" || kind == "revisjon",
        "kind must be 'regnskap' or 'revisjon'"
    );
    const ALLEREDE: &str =
        "byrået er allerede registrert i regnmed — be en administrator der om å invitere deg";
    let mut tx = pool.begin().await?;
    let existing: Option<Uuid> = sqlx::query_scalar("select id from firm where orgnr = $1")
        .bind(orgnumber)
        .fetch_optional(&mut *tx)
        .await?;
    ensure!(existing.is_none(), "{ALLEREDE}");

    let firm_id = Uuid::now_v7();
    let res = sqlx::query(
        "insert into firm (id, orgnr, name, kind, autorisasjon_verified_at, autorisasjon_ref)
         values ($1, $2, $3, $4, now(), $5)",
    )
    .bind(firm_id)
    .bind(orgnumber)
    .bind(registry_name)
    .bind(kind)
    .bind(autorisasjon_ref)
    .execute(&mut *tx)
    .await;
    if let Err(e) = res {
        // Two simultaneous registrations: the loser of the unique race
        // gets the same answer as if it had seen the row.
        if let Some(db) = e.as_database_error() {
            if db.code().as_deref() == Some("23505") {
                bail!("{ALLEREDE}");
            }
        }
        return Err(e.into());
    }
    sqlx::query("insert into firm_member (firm_id, person_id, role) values ($1, $2, 'admin')")
        .bind(firm_id)
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
    crate::firm_members::log(
        &mut tx,
        firm_id,
        person_id,
        "lagt_til",
        None,
        Some("admin"),
        Some(person_id),
        "registrering",
    )
    .await?;
    tx.commit().await?;
    Ok(firm_id)
}

#[cfg(test)]
mod tests {
    use super::STARTER_ACCOUNTS;
    use crate::payroll::*;

    /// A freshly onboarded company can run payroll: every account a run
    /// posts to is seeded (5405/2780 excepted — the run creates them).
    #[test]
    fn the_starter_chart_carries_every_payroll_account() {
        for account in [
            ACCOUNT_SALARY,
            ACCOUNT_HOLIDAY_PAY_COST,
            ACCOUNT_EMPLOYER_CONTRIBUTION_COST,
            ACCOUNT_WITHHOLDING,
            ACCOUNT_HOLIDAY_PAY_OWED,
            ACCOUNT_EMPLOYER_CONTRIBUTION_PAYABLE,
            ACCOUNT_SALARY_PAYABLE,
        ] {
            assert!(
                STARTER_ACCOUNTS.iter().any(|(n, _)| *n == account),
                "{account} missing from STARTER_ACCOUNTS"
            );
        }
    }
}
