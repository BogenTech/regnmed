//! Arbeidsgiveravgift on lønn and feriepenger Nav has refunded
//! (docs/lonn.md «Refusjon fra Nav», #524, migration 0151).
//!
//! The avgift was paid when the pay was; folketrygdloven § 23-2 fifth ledd
//! takes it back to the extent Nav refunds the pay. regnmed takes the
//! deduction in the month Nav PAYS, by the amount in Nav's settlement
//! report: no estimate, and so nothing to correct later.
//!
//! A month's deduction is a TARGET, like the aga-avsetning in payroll:
//! [`settle`] works out what the month's avgift should be with every report
//! paid in it, and books the difference. It runs when a report is booked
//! and when a payroll run is posted, so the order they come in does not
//! matter, and the avgift is always one basis × rate rounded once (F185).

use anyhow::{Context, Result};
use chrono::{Datelike, NaiveDate};
use regnmed_core::money::Ore;
use regnmed_core::payroll::{Zone, employer_contribution};
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::payroll::{ACCOUNT_EMPLOYER_CONTRIBUTION_COST, ACCOUNT_EMPLOYER_CONTRIBUTION_PAYABLE};

/// The deduction booked for one month, as its a-melding reports it.
#[derive(Debug, Clone)]
pub struct Booked {
    /// The run whose melding carries it; `None` for a month without one.
    pub run_id: Option<Uuid>,
    /// What comes off the avgiftsgrunnlag. Negative if Nav took back more
    /// than it paid that month.
    pub deduction_ore: i64,
    pub zone: Zone,
    pub rate_bp: i64,
    /// The change in owed avgift the ledger holds (normally negative).
    pub contribution_ore: i64,
}

pub async fn booked(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    month: NaiveDate,
) -> Result<Option<Booked>> {
    let row = sqlx::query(
        "select run_id, deduction_ore, zone, rate_bp,
                (sum(amount_ore) over ())::bigint as contribution_ore
           from nav_refund_contribution
          where company_id = $1 and month = $2
          order by created_at desc limit 1",
    )
    .bind(company_id)
    .bind(month)
    .fetch_optional(conn)
    .await?;
    row.map(|r| {
        let zone: String = r.get("zone");
        Ok(Booked {
            run_id: r.get("run_id"),
            deduction_ore: r.get("deduction_ore"),
            zone: Zone::from_slug(&zone).with_context(|| format!("unknown zone {zone}"))?,
            rate_bp: r.get("rate_bp"),
            contribution_ore: r.get("contribution_ore"),
        })
    })
    .transpose()
}

/// What Nav's booked reports paid in `month` take off the avgiftsgrunnlag.
pub async fn deduction(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    month: NaiveDate,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "select coalesce(sum(contribution_basis_ore), 0)::bigint from nav_settlement_report
          where company_id = $1 and date_trunc('month', paid_on)::date = $2",
    )
    .bind(company_id)
    .bind(month)
    .fetch_one(conn)
    .await?)
}

/// Brings the month's booked deduction to what the reports paid in it and
/// its payroll run call for. `date` is the day Nav paid, or the run's
/// payment date. Nothing for a company that has never run payroll here: its
/// avgift is reported from another system.
pub(crate) async fn settle(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    pool: &PgPool,
    company_id: Uuid,
    date: NaiveDate,
    by: &str,
) -> Result<()> {
    let month = date.with_day(1).context("day 1 exists")?;
    // The lock every posting takes: a report and a run booked at once are
    // settled one after the other, and the second sees the first.
    sqlx::query("select 1 from chain_head where company_id = $1 for update")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    let deduction = deduction(tx, company_id, month).await?;
    let before = booked(tx, company_id, month).await?;
    if deduction == 0 && before.is_none() {
        return Ok(());
    }
    // A month can hold two runs (two payroll months paid in it), each with
    // its own melding. The first one posted carries the deduction, and once
    // chosen it stays, so it is never reported twice.
    let run = sqlx::query(
        "select r.id, r.sone, r.utbetalt_dato, r.aga_ore,
                (select coalesce(sum(l.brutto_ore + l.feriepenger_ore + l.taxable_allowance_ore), 0)
                   from payroll_line l where l.run_id = r.id)::bigint as basis_ore
           from payroll_run r
          where r.company_id = $1 and date_trunc('month', r.utbetalt_dato)::date = $2
          order by (r.id is not distinct from $3) desc, r.created_at, r.id limit 1",
    )
    .bind(company_id)
    .bind(month)
    .bind(before.as_ref().and_then(|b| b.run_id))
    .fetch_optional(&mut **tx)
    .await?;
    let (run_id, zone_slug, rate_date, run_contribution, basis) = match &run {
        Some(r) => (
            Some(r.get::<Uuid, _>("id")),
            r.get::<String, _>("sone"),
            r.get("utbetalt_dato"),
            r.get::<i64, _>("aga_ore"),
            r.get::<i64, _>("basis_ore"),
        ),
        None => {
            let zone: Option<String> = sqlx::query_scalar(
                "select sone from payroll_run where company_id = $1
                  order by utbetalt_dato desc, created_at desc limit 1",
            )
            .bind(company_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some(zone) = zone else { return Ok(()) };
            (None, zone, month, 0, 0)
        }
    };
    let zone = Zone::from_slug(&zone_slug)
        .with_context(|| format!("ukjent arbeidsgiveravgiftssone «{zone_slug}»"))?;
    let rates = crate::rates::load_rates(pool).await?;
    let rate_bp = regnmed_core::rates::value_on(&rates, &zone.rate_domain(), rate_date)
        .with_context(|| {
            format!(
                "arbeidsgiveravgiftssatsen for sone {zone_slug} på {rate_date} finnes ikke i \
                 satsregisteret"
            )
        })?;
    let target = employer_contribution(basis - deduction, zone, rate_bp)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let change = target - run_contribution - before.as_ref().map_or(0, |b| b.contribution_ore);
    if change == 0
        && before
            .as_ref()
            .is_some_and(|b| b.run_id == run_id && b.deduction_ore == deduction)
    {
        return Ok(());
    }

    let mut voucher_id = None;
    if change != 0 {
        for (number, name) in [
            (ACCOUNT_EMPLOYER_CONTRIBUTION_COST, "Arbeidsgiveravgift"),
            (
                ACCOUNT_EMPLOYER_CONTRIBUTION_PAYABLE,
                "Skyldig arbeidsgiveravgift",
            ),
        ] {
            crate::ledger::ensure_account(pool, company_id, number, name).await?;
        }
        crate::ledger::ensure_journal(pool, company_id, "GL", "Hovedbok").await?;
        // The calculation is the voucher's documentation, with Nav's report
        // on its own voucher behind it.
        let calculation = format!(
            "Fradrag i avgiftsgrunnlaget {} kr, sats {},{:02} %",
            Ore(deduction),
            rate_bp / 100,
            rate_bp % 100
        );
        let entry = |account: &str, amount: i64| EntryDraft {
            account_number: account.into(),
            amount: Ore(amount),
            vat_code: None,
            description: Some(calculation.clone()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        };
        let draft = VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: crate::period::open_date(tx, company_id, date).await?,
            description: format!(
                "Arbeidsgiveravgift av refusjon fra Nav {}",
                month.format("%m/%Y")
            ),
            reverses: None,
            entries: vec![
                entry(ACCOUNT_EMPLOYER_CONTRIBUTION_PAYABLE, -change),
                entry(ACCOUNT_EMPLOYER_CONTRIBUTION_COST, change),
            ],
        };
        voucher_id = Some(
            crate::ledger::post_voucher_in(tx, company_id, &draft, by)
                .await?
                .id,
        );
    }
    sqlx::query(
        "insert into nav_refund_contribution
             (id, company_id, month, run_id, deduction_ore, zone, rate_bp, amount_ore,
              voucher_id, created_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(month)
    .bind(run_id)
    .bind(deduction)
    .bind(&zone_slug)
    .bind(rate_bp)
    .bind(change)
    .bind(voucher_id)
    .bind(by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The months (`YYYY-MM`, with the run whose melding carries the deduction)
/// whose DELIVERED a-melding does not carry it as it now stands: Nav paid
/// after it was sent, and a replacement has to go in. Read from the body
/// that was sent, not from timestamps.
pub async fn unreported(pool: &PgPool, company_id: Uuid) -> Result<Vec<(String, Option<Uuid>)>> {
    Ok(sqlx::query_as(
        "select to_char(l.month, 'YYYY-MM'), l.run_id
           from (select distinct on (month) month, run_id, deduction_ore
                   from nav_refund_contribution where company_id = $1
                  order by month, created_at desc) l
           join lateral (
                select s.body::jsonb as body from amelding_submission s
                 where s.company_id = $1 and s.run_id is not distinct from l.run_id
                   and s.period = to_char(l.month, 'YYYY-MM')
                   and exists (select 1 from amelding_submission_event e
                                where e.submission_id = s.id and e.kind = 'receipt')
                 order by s.created_at desc limit 1) d on true
          where l.deduction_ore <> coalesce((
                select -100 * sum((v #>> '{}')::numeric)
                  from jsonb_path_query(d.body, 'strict $.**.avgiftsfradragBeloep') v), 0)
          order by l.month",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?)
}
