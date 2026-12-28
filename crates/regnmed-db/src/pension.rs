//! Occupational pension (OTP), docs/lonn.md «Tjenestepensjon» (#46,
//! migration 0154): the agreements the a-melding names, and the premiums
//! paid to them, which carry arbeidsgiveravgift in the month they are paid.
//!
//! The premium itself is booked from the provider's invoice like any other.
//! What is registered here is only the employer's share and the day it was
//! paid; [`crate::nav_refund_contribution::settle`] books the avgift.

use anyhow::{Result, bail, ensure};
use chrono::NaiveDate;
use regnmed_core::pension::{Position, scheme_required};
use sqlx::{PgPool, Row};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Agreement {
    pub id: Uuid,
    pub provider_id: String,
    pub provider_name: String,
    pub valid_from: NaiveDate,
    /// The last day it applies.
    pub valid_to: Option<NaiveDate>,
}

#[derive(Debug, Clone)]
pub struct Premium {
    pub id: Uuid,
    pub paid_on: NaiveDate,
    pub amount_ore: i64,
    pub note: Option<String>,
    pub created_by: String,
    pub cancelled: bool,
}

/// Whether the company looks bound to have a scheme (OTP-loven § 1), read
/// from today's employees. An owner who is not an employee is not seen.
#[derive(Debug, Clone)]
pub struct Duty {
    pub required: bool,
    /// Employees without a stillingsprosent, who are not counted.
    pub unknown: Vec<String>,
}

pub async fn agreements(pool: &PgPool, company_id: Uuid) -> Result<Vec<Agreement>> {
    Ok(sqlx::query(
        "select id, provider_id, provider_name, valid_from, valid_to from pension_agreement
          where company_id = $1 order by valid_from desc, created_at desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| Agreement {
        id: r.get("id"),
        provider_id: r.get("provider_id"),
        provider_name: r.get("provider_name"),
        valid_from: r.get("valid_from"),
        valid_to: r.get("valid_to"),
    })
    .collect())
}

/// Every provider the company had an agreement with in `month`, both of them
/// in the month it changed. A premium paid after the last agreement ended
/// still has to name somebody (F507): the provider of that agreement.
pub async fn providers(pool: &PgPool, company_id: Uuid, month: NaiveDate) -> Result<Vec<String>> {
    let covering: Vec<String> = sqlx::query_scalar(
        "select distinct provider_id from pension_agreement
          where company_id = $1 and valid_from < $2 + interval '1 month'
            and (valid_to is null or valid_to >= $2)
          order by provider_id",
    )
    .bind(company_id)
    .bind(month)
    .fetch_all(pool)
    .await?;
    if !covering.is_empty() || paid_in(&mut *pool.acquire().await?, company_id, month).await? == 0 {
        return Ok(covering);
    }
    Ok(sqlx::query_scalar(
        "select provider_id from pension_agreement
          where company_id = $1 and valid_to < $2
          order by valid_to desc, created_at desc limit 1",
    )
    .bind(company_id)
    .bind(month)
    .fetch_all(pool)
    .await?)
}

/// `foreign`: `provider_id` is a foreign provider's own id, not a Norwegian
/// organisasjonsnummer.
pub async fn add_agreement(
    pool: &PgPool,
    company_id: Uuid,
    provider_id: &str,
    provider_name: &str,
    foreign: bool,
    valid_from: NaiveDate,
    by: &str,
) -> Result<Uuid> {
    let provider_id = if foreign {
        provider_id.trim().to_string()
    } else {
        let digits: String = provider_id.split_whitespace().collect();
        ensure!(
            regnmed_core::orgnumber::is_valid(&digits),
            "«{provider_id}» er ikke et gyldig organisasjonsnummer. Er pensjonsinnretningen \
             utenlandsk, krysser du av for det."
        );
        digits
    };
    let provider_name = provider_name.trim();
    ensure!(
        (1..=255).contains(&provider_id.chars().count()) && !provider_name.is_empty(),
        "pensjonsinnretningen må ha både navn og nummer"
    );
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into pension_agreement
             (id, company_id, provider_id, provider_name, valid_from, created_by)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(company_id)
    .bind(&provider_id)
    .bind(provider_name)
    .bind(valid_from)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(id)
}

/// Sets the last day of the agreement; `None` lets it run on.
pub async fn end_agreement(
    pool: &PgPool,
    company_id: Uuid,
    id: Uuid,
    valid_to: Option<NaiveDate>,
) -> Result<()> {
    let start: Option<NaiveDate> = sqlx::query_scalar(
        "select valid_from from pension_agreement where company_id = $1 and id = $2",
    )
    .bind(company_id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(start) = start else {
        bail!("pensjonsavtalen finnes ikke");
    };
    ensure!(
        valid_to.is_none_or(|end| end >= start),
        "avtalen kan ikke slutte før den startet ({start})"
    );
    sqlx::query("update pension_agreement set valid_to = $3 where company_id = $1 and id = $2")
        .bind(company_id)
        .bind(id)
        .bind(valid_to)
        .execute(pool)
        .await?;
    Ok(())
}

/// For an agreement entered by mistake. What a melding already reported is
/// kept in the submitted melding. Refused while it is the only one a
/// registered premium can name.
pub async fn remove_agreement(pool: &PgPool, company_id: Uuid, id: Uuid) -> Result<()> {
    let premium: Option<NaiveDate> = sqlx::query_scalar(
        "select p.paid_on from pension_premium p
          where p.company_id = $1 and p.cancels_id is null
            and not exists (select 1 from pension_premium c where c.cancels_id = p.id)
            and exists (select 1 from pension_agreement a
                         where a.company_id = $1 and a.id = $2 and a.valid_from <= p.paid_on)
            and not exists (select 1 from pension_agreement a
                             where a.company_id = $1 and a.id <> $2 and a.valid_from <= p.paid_on)
          order by p.paid_on limit 1",
    )
    .bind(company_id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    if let Some(paid_on) = premium {
        bail!(
            "premien betalt {paid_on} trenger avtalen: a-meldingen må si hvem den er betalt til. \
             Registrer riktig avtale først, eller annuller premien."
        );
    }
    let removed = sqlx::query("delete from pension_agreement where company_id = $1 and id = $2")
        .bind(company_id)
        .bind(id)
        .execute(pool)
        .await?;
    ensure!(removed.rows_affected() == 1, "pensjonsavtalen finnes ikke");
    Ok(())
}

pub async fn premiums(pool: &PgPool, company_id: Uuid) -> Result<Vec<Premium>> {
    Ok(sqlx::query(
        "select p.id, p.paid_on, p.amount_ore, p.note, p.created_by,
                exists (select 1 from pension_premium c where c.cancels_id = p.id) as cancelled
           from pension_premium p
          where p.company_id = $1 and p.cancels_id is null
          order by p.paid_on desc, p.created_at desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| Premium {
        id: r.get("id"),
        paid_on: r.get("paid_on"),
        amount_ore: r.get("amount_ore"),
        note: r.get("note"),
        created_by: r.get("created_by"),
        cancelled: r.get("cancelled"),
    })
    .collect())
}

/// The premiums paid in `month`, cancelled ones taken out.
pub(crate) async fn paid_in(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    month: NaiveDate,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "select coalesce(sum(amount_ore), 0)::bigint from pension_premium
          where company_id = $1 and date_trunc('month', paid_on)::date = $2",
    )
    .bind(company_id)
    .bind(month)
    .fetch_one(conn)
    .await?)
}

/// Registers a paid premium and books the month's avgift with it, in one
/// transaction. Returns the premium and what it did to the owed avgift.
pub async fn register_premium(
    pool: &PgPool,
    company_id: Uuid,
    paid_on: NaiveDate,
    amount_ore: i64,
    note: Option<&str>,
    by: &str,
) -> Result<(Uuid, i64)> {
    ensure!(amount_ore > 0, "beløpet må være større enn null");
    // The avgift follows the actual payment, so there is none before it.
    ensure!(
        paid_on <= chrono::Utc::now().date_naive(),
        "premien kan ikke være betalt fram i tid ({paid_on})"
    );
    let has_agreement: bool = sqlx::query_scalar(
        "select exists (select 1 from pension_agreement
                         where company_id = $1 and valid_from <= $2)",
    )
    .bind(company_id)
    .bind(paid_on)
    .fetch_one(pool)
    .await?;
    ensure!(
        has_agreement,
        "registrer pensjonsavtalen først — a-meldingen må si hvem premien er betalt til"
    );
    // The avgift's zone comes from a payroll run in the month or before it.
    let zone_known: bool = sqlx::query_scalar(
        "select exists (select 1 from active_payroll_run where company_id = $1
            and utbetalt_dato < date_trunc('month', $2::date) + interval '1 month')",
    )
    .bind(company_id)
    .bind(paid_on)
    .fetch_one(pool)
    .await?;
    ensure!(
        zone_known,
        "regnmed har ingen lønnskjøring utbetalt i eller før {}, så sonen for \
         arbeidsgiveravgiften er ikke kjent. Kjør lønnen for måneden først. Ble den kjørt i et \
         annet lønnssystem, meldes premien derfra.",
        paid_on.format("%m/%Y")
    );
    let id = Uuid::now_v7();
    let mut tx = pool.begin().await?;
    sqlx::query(
        "insert into pension_premium (id, company_id, paid_on, amount_ore, note, created_by)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(company_id)
    .bind(paid_on)
    .bind(amount_ore)
    .bind(note.map(str::trim).filter(|n| !n.is_empty()))
    .bind(by)
    .execute(&mut *tx)
    .await?;
    let change =
        crate::nav_refund_contribution::settle(&mut tx, pool, company_id, paid_on, by).await?;
    tx.commit().await?;
    Ok((id, change))
}

/// Cancels a premium registered by mistake, and its avgift with it.
pub async fn cancel_premium(pool: &PgPool, company_id: Uuid, id: Uuid, by: &str) -> Result<i64> {
    let mut tx = pool.begin().await?;
    // `cancels_id` is unique: a second cancellation finds it taken.
    let paid_on: Option<NaiveDate> = sqlx::query_scalar(
        "insert into pension_premium (id, company_id, paid_on, amount_ore, cancels_id, created_by)
         select $3, company_id, paid_on, -amount_ore, id, $4 from pension_premium
          where company_id = $1 and id = $2 and cancels_id is null
         on conflict (cancels_id) do nothing
         returning paid_on",
    )
    .bind(company_id)
    .bind(id)
    .bind(Uuid::now_v7())
    .bind(by)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(paid_on) = paid_on else {
        bail!("premien finnes ikke, eller er alt annullert");
    };
    let change =
        crate::nav_refund_contribution::settle(&mut tx, pool, company_id, paid_on, by).await?;
    tx.commit().await?;
    Ok(change)
}

/// Read from the employees on `date`. One who is in the aksjeeierbok with
/// shares counts as an owner.
pub async fn duty(pool: &PgPool, company_id: Uuid, date: NaiveDate) -> Result<Duty> {
    let owners: Vec<Uuid> = crate::share_register::aksjeeierbok(pool, company_id, date)
        .await?
        .into_iter()
        .filter(|s| s.share_count > 0)
        .map(|s| s.id)
        .collect();
    let rows = sqlx::query(
        "select e.navn, e.position_percent_bp,
                exists (select 1 from shareholder s
                         where s.id = any($3) and s.fodselsnummer = e.fodselsnummer) as owner
           from employee e
          where e.company_id = $1 and e.ansatt_fra <= $2
            and (e.ansatt_til is null or e.ansatt_til >= $2)
          order by e.navn",
    )
    .bind(company_id)
    .bind(date)
    .bind(owners)
    .fetch_all(pool)
    .await?;
    let mut positions = Vec::new();
    let mut unknown = Vec::new();
    for r in &rows {
        match r.get::<Option<i32>, _>("position_percent_bp") {
            Some(percent) => positions.push(Position {
                percent_bp: percent.into(),
                owner: r.get("owner"),
            }),
            None => unknown.push(r.get("navn")),
        }
    }
    Ok(Duty {
        required: scheme_required(&positions),
        unknown,
    })
}
