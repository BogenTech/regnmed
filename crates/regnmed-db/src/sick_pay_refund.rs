//! The refund claim on Nav for sick pay the company advanced
//! (docs/inntektsmelding.md §8, #490).
//!
//! With the company's basis 'claim' (the default), each COMPLETED month of
//! a sick leave whose inntektsmelding with refusjon Nav has GODKJENT is
//! booked as a receivable: debit 1576 «Krav på refusjon fra Nav», credit
//! 5800 «Refusjon av sykepenger». The amount is an estimate
//! ([`regnmed_core::sick_pay::refund_claims`]); Nav's oppgjørsrapport
//! settles it later and the difference stays visible on 1576, never
//! written off by regnmed.
//!
//! The claim is a TARGET, like the aga-avsetning in payroll: each run
//! computes what the claim for a month should be now and books the
//! difference from what is already booked. A correction (Endring) that
//! changes or stops the refund, or a longer sick leave, therefore books a
//! new voucher for the difference; nothing is edited.

use anyhow::{Context, Result, bail};
use chrono::{Datelike, NaiveDate};
use regnmed_core::money::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use regnmed_gov::sick_pay::{EmployerPeriod, Refund};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub const ACCOUNT_RECEIVABLE: &str = "1576";
pub const ACCOUNT_RECEIVABLE_NAME: &str = "Krav på refusjon fra Nav";
pub const ACCOUNT_REFUND: &str = "5800";
pub const ACCOUNT_REFUND_NAME: &str = "Refusjon av sykepenger";

/// The two bases a company may choose (migration 0148).
pub const BASES: [&str; 2] = ["claim", "payment"];

pub async fn basis(pool: &PgPool, company_id: Uuid) -> Result<String> {
    Ok(
        sqlx::query_scalar("select sick_pay_refund_basis from company where id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await?,
    )
}

pub async fn set_basis(pool: &PgPool, company_id: Uuid, basis: &str) -> Result<()> {
    if !BASES.contains(&basis) {
        bail!(
            "Ukjent grunnlag «{basis}». Velg «claim» (ved krav) eller «payment» (ved utbetaling)."
        );
    }
    sqlx::query("update company set sick_pay_refund_basis = $2 where id = $1")
        .bind(company_id)
        .bind(basis)
        .execute(pool)
        .await?;
    Ok(())
}

/// One booking: the change to one month's claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Booked {
    pub nav_reference_id: Uuid,
    pub month: NaiveDate,
    pub amount_ore: i64,
    pub voucher_id: Uuid,
}

/// What a stored request says about the refund. The wire JSON, read back.
#[derive(Deserialize)]
struct Claimed {
    #[serde(rename = "agp")]
    employer_period: Option<EmployerPeriod>,
    #[serde(rename = "refusjon")]
    refund: Option<Refund>,
}

/// What one run booked, and the forespørsler it could not book (with why):
/// one that fails never stops the others.
#[derive(Debug, Default)]
pub struct ClaimRun {
    pub booked: Vec<Booked>,
    pub failed: Vec<String>,
}

/// Books every month whose claim differs from what is booked, for months
/// that ended before `today`. Nothing with basis 'payment'.
pub async fn book_claims(
    pool: &PgPool,
    company_id: Uuid,
    today: NaiveDate,
    by: &str,
) -> Result<ClaimRun> {
    if basis(pool, company_id).await? != "claim" {
        return Ok(ClaimRun::default());
    }
    let through = today
        .with_day(1)
        .context("day 1 exists")?
        .pred_opt()
        .context("a day before")?;
    // The newest submission per forespørsel whose own latest answer from
    // Nav is GODKJENT. A later Endring that FEILET does not replace it.
    let governing = sqlx::query(
        "select distinct on (s.nav_reference_id) s.id, s.nav_reference_id, s.request
           from sick_pay_submission s
           join lateral (select status from sick_pay_submission_event
                          where submission_id = s.id
                          order by created_at desc, id desc limit 1) e on true
          where s.company_id = $1 and e.status = 'GODKJENT'
          order by s.nav_reference_id, s.created_at desc, s.id desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    if governing.is_empty() {
        return Ok(ClaimRun::default());
    }
    let rates = crate::rates::load_rates(pool).await?;
    let mut run = ClaimRun::default();
    for row in governing {
        let submission_id: Uuid = row.get("id");
        let nav_reference_id: Uuid = row.get("nav_reference_id");
        let one = async {
            let claimed: Claimed = serde_json::from_value(row.get("request"))
                .context("a stored inntektsmelding no longer parses")?;
            let Some(forespoersel) =
                crate::sick_pay::request(pool, company_id, nav_reference_id).await?
            else {
                return Ok(vec![]);
            };
            // An Endring sends `agp: null` when Nav no longer asks for it; the
            // arbeidsgiverperiode is then the one an earlier GODKJENT
            // inntektsmelding for the same forespørsel gave.
            let employer_period = match claimed.employer_period {
                Some(p) => Some(p),
                None => earlier_employer_period(pool, company_id, nav_reference_id).await?,
            };
            let target = match &claimed.refund {
                None => Default::default(),
                Some(refund) => regnmed_core::sick_pay::refund_claims(
                    &forespoersel
                        .sick_leave_periods
                        .iter()
                        .map(|p| (p.from, p.to))
                        .collect::<Vec<_>>(),
                    &employer_period
                        .map(|p| p.periods.iter().map(|p| (p.from, p.to)).collect::<Vec<_>>())
                        .unwrap_or_default(),
                    refund.monthly_ore,
                    &refund
                        .changes
                        .iter()
                        .map(|c| (c.from, c.amount_ore))
                        .collect::<Vec<_>>(),
                    |day| {
                        regnmed_core::rates::value_on(
                            &rates,
                            regnmed_core::payroll::BASIC_AMOUNT_DOMAIN,
                            day,
                        )
                    },
                    through,
                )
                .map_err(anyhow::Error::msg)?,
            };
            book_difference(
                pool,
                company_id,
                nav_reference_id,
                submission_id,
                &target,
                today,
                by,
            )
            .await
        };
        match one.await {
            Ok(booked) => run.booked.extend(booked),
            Err(e) => run.failed.push(format!("{nav_reference_id}: {e:#}")),
        }
    }
    Ok(run)
}

async fn earlier_employer_period(
    pool: &PgPool,
    company_id: Uuid,
    nav_reference_id: Uuid,
) -> Result<Option<EmployerPeriod>> {
    let agp: Option<serde_json::Value> = sqlx::query_scalar(
        "select s.request->'agp' from sick_pay_submission s
           join lateral (select status from sick_pay_submission_event
                          where submission_id = s.id
                          order by created_at desc, id desc limit 1) e on true
          where s.company_id = $1 and s.nav_reference_id = $2 and e.status = 'GODKJENT'
            and jsonb_typeof(s.request->'agp') = 'object'
          order by s.created_at desc, s.id desc limit 1",
    )
    .bind(company_id)
    .bind(nav_reference_id)
    .fetch_optional(pool)
    .await?;
    agp.map(|v| serde_json::from_value(v).context("a stored arbeidsgiverperiode no longer parses"))
        .transpose()
}

/// Books target − booked for every month, under a lock so two runs cannot
/// both book the same difference.
async fn book_difference(
    pool: &PgPool,
    company_id: Uuid,
    nav_reference_id: Uuid,
    submission_id: Uuid,
    target: &std::collections::BTreeMap<NaiveDate, i64>,
    today: NaiveDate,
    by: &str,
) -> Result<Vec<Booked>> {
    let mut tx = pool.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 490))")
        .bind(format!("sick_pay_refund:{company_id}:{nav_reference_id}"))
        .execute(&mut *tx)
        .await?;
    let already: std::collections::BTreeMap<NaiveDate, i64> = sqlx::query(
        "select month, sum(amount_ore)::bigint as amount from sick_pay_refund_claim
          where company_id = $1 and nav_reference_id = $2 group by month",
    )
    .bind(company_id)
    .bind(nav_reference_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|r| (r.get("month"), r.get("amount")))
    .collect();
    let lock: Option<NaiveDate> = sqlx::query_scalar("select current_period_lock($1)")
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await?;
    let months: std::collections::BTreeSet<NaiveDate> =
        target.keys().chain(already.keys()).copied().collect();
    let mut out = Vec::new();
    for month in months {
        let delta =
            target.get(&month).copied().unwrap_or(0) - already.get(&month).copied().unwrap_or(0);
        if delta == 0 {
            continue;
        }
        if out.is_empty() {
            crate::ledger::ensure_journal(pool, company_id, "GL", "Hovedbok").await?;
            for (number, name) in [
                (ACCOUNT_RECEIVABLE, ACCOUNT_RECEIVABLE_NAME),
                (ACCOUNT_REFUND, ACCOUNT_REFUND_NAME),
            ] {
                crate::ledger::ensure_account(pool, company_id, number, name).await?;
            }
        }
        let month_end = month
            .checked_add_months(chrono::Months::new(1))
            .and_then(|m| m.pred_opt())
            .context("a month end")?;
        // The first booking belongs to the month it is for; a change, or a
        // month already locked, is booked today in an open period.
        let date = if !already.contains_key(&month) && lock.is_none_or(|l| month_end > l) {
            month_end
        } else {
            today
        };
        let label = format!("{:02}/{}", month.month(), month.year());
        let description = if already.contains_key(&month) {
            format!("Endret refusjonskrav sykepenger {label}")
        } else {
            format!("Refusjonskrav sykepenger {label}")
        };
        // Never the employee's name: anyone reading the ledger sees it.
        let entry = |account: &str, amount: i64| EntryDraft {
            account_number: account.into(),
            amount: Ore(amount),
            vat_code: None,
            description: Some(description.clone()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        };
        let draft = VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: date,
            description: description.clone(),
            reverses: None,
            entries: vec![
                entry(ACCOUNT_RECEIVABLE, delta),
                entry(ACCOUNT_REFUND, -delta),
            ],
        };
        let voucher = crate::ledger::post_voucher_in(&mut tx, company_id, &draft, by).await?;
        sqlx::query(
            "insert into sick_pay_refund_claim
                 (id, company_id, nav_reference_id, submission_id, month, amount_ore, voucher_id)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(Uuid::now_v7())
        .bind(company_id)
        .bind(nav_reference_id)
        .bind(submission_id)
        .bind(month)
        .bind(delta)
        .bind(voucher.id)
        .execute(&mut *tx)
        .await?;
        out.push(Booked {
            nav_reference_id,
            month,
            amount_ore: delta,
            voucher_id: voucher.id,
        });
    }
    tx.commit().await?;
    Ok(out)
}

/// The claim per forespørsel and month: what is booked, for the portal.
#[derive(Debug, Clone, Serialize)]
pub struct ClaimView {
    pub nav_reference_id: Uuid,
    pub month: NaiveDate,
    pub claimed_ore: i64,
}

pub async fn claims(pool: &PgPool, company_id: Uuid) -> Result<Vec<ClaimView>> {
    Ok(sqlx::query(
        "select nav_reference_id, month, sum(amount_ore)::bigint as claimed
           from sick_pay_refund_claim where company_id = $1
          group by nav_reference_id, month
          order by month desc, nav_reference_id",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| ClaimView {
        nav_reference_id: r.get("nav_reference_id"),
        month: r.get("month"),
        claimed_ore: r.get("claimed"),
    })
    .collect())
}
