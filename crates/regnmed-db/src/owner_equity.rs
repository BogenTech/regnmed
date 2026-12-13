//! Private withdrawals and deposits for a sole proprietor (ENK), and the
//! equity statement over them (#97, docs/enk.md). Ordinary vouchers
//! through the one posting path; nothing is stored beside the ledger.

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use regnmed_core::owner_equity::{
    DEPOSIT_ACCOUNT, EquityStatement, Kind, ORG_FORM, OUTPUT_VAT_ACCOUNT, WITHDRAWAL_ACCOUNT,
    in_kind_entries, income_account, money_entries, statement,
};
use regnmed_core::voucher::VoucherDraft;
use sqlx::PgPool;
use uuid::Uuid;

use crate::ledger::{PostedVoucher, post_voucher_in};
use crate::statements::{AccountPost, account_specification, balance_lines};

pub async fn is_sole_proprietor<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    company_id: Uuid,
) -> Result<bool> {
    let form: Option<String> = sqlx::query_scalar("select orgform from company where id = $1")
        .bind(company_id)
        .fetch_one(executor)
        .await?;
    Ok(form.as_deref() == Some(ORG_FORM))
}

pub struct OwnerTransaction<'a> {
    pub kind: Kind,
    pub date: NaiveDate,
    /// Money: the amount moved. Goods and services: the market value
    /// without VAT (mval. § 4-9).
    pub amount_ore: i64,
    /// The bank or cash account; money only.
    pub money_account: Option<&'a str>,
    /// Goods and services only, and required from a VAT-registered
    /// company: whether the withdrawal is taxable is the owner's answer.
    pub vat_code: Option<&'a str>,
    pub description: &'a str,
}

/// Posts one withdrawal or deposit. `preview` posts and rolls back, so
/// every rule has been tried and the numbering keeps no gap.
pub async fn post_owner_transaction(
    pool: &PgPool,
    company_id: Uuid,
    t: &OwnerTransaction<'_>,
    created_by: &str,
    preview: bool,
) -> Result<(PostedVoucher, VoucherDraft)> {
    let mut tx = pool.begin().await?;
    ensure!(
        is_sole_proprietor(&mut *tx, company_id).await?,
        "Privatuttak og privat innskudd gjelder bare enkeltpersonforetak (ENK). \
         Et aksjeselskap betaler eieren som lønn, utbytte eller utlegg."
    );
    ensure!(t.amount_ore > 0, "Beløpet må være større enn null.");
    let today: NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&mut *tx)
        .await?;
    ensure!(t.date <= today, "Datoen kan ikke være fram i tid.");

    let text = t.description.trim();
    let title = t.kind.title();
    let mut accounts = vec![WITHDRAWAL_ACCOUNT, DEPOSIT_ACCOUNT];
    let (description, entries) = if t.kind.is_in_kind() {
        ensure!(
            !text.is_empty(),
            "Skriv hva som er tatt ut. Bilaget skal vise vare eller tjeneste og omfang \
             (bokføringsforskriften § 5-8)."
        );
        ensure!(
            t.money_account.is_none(),
            "Et uttak av varer eller tjenester går ikke over en bankkonto."
        );
        let registered = crate::settings::registrering_on(&mut *tx, company_id, t.date)
            .await?
            .vat_registered;
        ensure!(
            !registered || t.vat_code.is_some(),
            "Velg om uttaket skal ha mva. For varer avhenger det av om du hadde fradrag for mva \
             da du kjøpte dem (mval. § 3-21)."
        );
        let Some(income) = income_account(t.vat_code) else {
            bail!(
                "Mva-kode {} kan ikke brukes på et uttak. Gyldige er 3, 31, 32, 33, 5 og 6.",
                t.vat_code.unwrap_or_default()
            );
        };
        // Rate 0 has no row to look up: codes 5 and 6 charge nothing.
        let rate_bp: i64 = match t.vat_code {
            None | Some("5" | "6") => 0,
            Some(code) => sqlx::query_scalar::<_, i32>(
                "select r.rate_bp from vat_code c
                 join vat_rate r on r.rate_class = c.rate_class
                 where c.code = $1 and r.valid_from <= $2
                 order by r.valid_from desc limit 1",
            )
            .bind(code)
            .bind(t.date)
            .fetch_optional(&mut *tx)
            .await?
            .map(i64::from)
            .with_context(|| format!("Ingen mva-sats for kode {code} per {}.", t.date))?,
        };
        accounts.extend([income, OUTPUT_VAT_ACCOUNT]);
        let what = format!("{title}: {text}");
        let entries = in_kind_entries(&what, t.amount_ore, income.0, t.vat_code, rate_bp);
        (what, entries)
    } else {
        ensure!(
            t.vat_code.is_none(),
            "Mva gjelder bare uttak av varer og tjenester, ikke penger."
        );
        let account = t.money_account.unwrap_or_default();
        ensure!(
            account.len() == 4 && account.starts_with("19"),
            "Velg bank- eller kontantkontoen pengene gikk over (19xx)."
        );
        let what = if text.is_empty() {
            title.to_string()
        } else {
            format!("{title}: {text}")
        };
        (
            what,
            money_entries(t.kind == Kind::Deposit, t.amount_ore, account),
        )
    };

    for (number, name) in accounts {
        sqlx::query(
            "insert into account (id, company_id, number, name) values ($1, $2, $3, $4)
             on conflict (company_id, number) do nothing",
        )
        .bind(Uuid::now_v7())
        .bind(company_id)
        .bind(number)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    }
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: t.date,
        description,
        reverses: None,
        entries,
    };
    crate::chart_of_accounts::refuse_if_attestation_required(&mut tx, company_id, &draft).await?;
    let posted = post_voucher_in(&mut tx, company_id, &draft, created_by).await?;
    if preview {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }
    Ok((posted, draft))
}

pub struct EquityReport {
    pub statement: EquityStatement,
    /// Bokføringsforskriften § 3-1 nr. 5: every withdrawal in order, with
    /// date and voucher reference. An ENK has one owner, so the list is
    /// per owner by construction.
    pub withdrawals: Vec<AccountPost>,
    pub deposits: Vec<AccountPost>,
}

pub async fn equity_report(
    pool: &PgPool,
    company_id: Uuid,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<EquityReport> {
    ensure!(
        is_sole_proprietor(pool, company_id).await?,
        "Egenkapitaloppstillingen er bygget for enkeltpersonforetak (ENK)."
    );
    let before = from.pred_opt().context("ugyldig periode")?;
    let opening = balance_lines(pool, company_id, None, before, None, None).await?;
    let period = balance_lines(pool, company_id, Some(from), to, None, None).await?;
    let closing = balance_lines(pool, company_id, None, to, None, None).await?;
    Ok(EquityReport {
        statement: statement(&opening, &period, &closing),
        withdrawals: account_specification(pool, company_id, Some(WITHDRAWAL_ACCOUNT.0), from, to)
            .await?,
        deposits: account_specification(pool, company_id, Some(DEPOSIT_ACCOUNT.0), from, to)
            .await?,
    })
}
