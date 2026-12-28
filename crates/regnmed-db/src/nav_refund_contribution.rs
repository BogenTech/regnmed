//! What changes a month's arbeidsgiveravgift outside its payroll run: lønn
//! and feriepenger Nav has refunded (docs/lonn.md «Refusjon fra Nav», #524,
//! migration 0151), and the pension premiums paid in it («Tjenestepensjon»,
//! #46, migration 0154, [`crate::pension`]).
//!
//! The avgift was paid when the pay was; folketrygdloven § 23-2 fifth ledd
//! takes it back to the extent Nav refunds the pay. regnmed takes the
//! deduction in the month Nav PAYS, by the amount in Nav's settlement
//! report: no estimate, and so nothing to correct later.
//!
//! A month's change is a TARGET, like the aga-avsetning in payroll:
//! [`settle`] works out what the month's avgift should be with every report
//! and premium paid in it, and books the difference. It runs after every fetch of
//! reports ([`settle_open`]) and when a payroll run is posted, so the order
//! they come in does not matter, and the avgift is always one basis × rate
//! rounded once (F185).
//!
//! A month before the company's first run here belongs to the system that
//! ran payroll then: regnmed knows no zone for it, and the deduction is
//! reported from there. That is read from the run's payment date, so it
//! stays so when the first run comes later.

use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate};
use regnmed_core::money::Ore;
use regnmed_core::payroll::{Zone, employer_contribution};
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{AssertSqlSafe, PgPool, Row};
use uuid::Uuid;

use crate::payroll::{ACCOUNT_EMPLOYER_CONTRIBUTION_COST, ACCOUNT_EMPLOYER_CONTRIBUTION_PAYABLE};

/// The change booked for one month, as its a-melding reports it.
#[derive(Debug, Clone)]
pub struct Booked {
    /// The run whose melding carries it; `None` for a month without one.
    pub run_id: Option<Uuid>,
    /// What comes off the avgiftsgrunnlag. Negative if Nav took back more
    /// than it paid that month.
    pub deduction_ore: i64,
    /// The pension premiums, which join the avgiftsgrunnlag.
    pub pension_ore: i64,
    pub zone: Zone,
    pub rate_bp: i64,
    /// The change in owed avgift the ledger holds.
    pub contribution_ore: i64,
}

pub async fn booked(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    month: NaiveDate,
) -> Result<Option<Booked>> {
    let row = sqlx::query(
        "select run_id, deduction_ore, pension_basis_ore, zone, rate_bp,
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
            pension_ore: r.get("pension_basis_ore"),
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

/// Brings the month's booked change to what the reports and premiums paid in
/// it and its payroll run call for, and returns what that did to the owed
/// avgift. `date` is the day of the payment, or the run's payment date.
/// Nothing for a month before the company's first run.
pub(crate) async fn settle(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    pool: &PgPool,
    company_id: Uuid,
    date: NaiveDate,
    by: &str,
) -> Result<i64> {
    let month = date.with_day(1).context("day 1 exists")?;
    // The lock every posting takes: a report and a run booked at once are
    // settled one after the other, and the second sees the first.
    sqlx::query("select 1 from chain_head where company_id = $1 for update")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    let deduction = deduction(tx, company_id, month).await?;
    let pension = crate::pension::paid_in(tx, company_id, month).await?;
    let before = booked(tx, company_id, month).await?;
    if deduction == 0 && pension == 0 && before.is_none() {
        return Ok(0);
    }
    // A month can hold two runs (two payroll months paid in it), each with
    // its own melding. The first one posted carries the deduction, and once
    // chosen it stays, so it is never reported twice.
    let run = sqlx::query(
        "select r.id, r.sone, r.utbetalt_dato, r.aga_ore,
                (select coalesce(sum(l.brutto_ore + l.feriepenger_ore + l.taxable_allowance_ore), 0)
                   from payroll_line l where l.run_id = r.id)::bigint as basis_ore
           from active_payroll_run r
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
                "select sone from active_payroll_run where company_id = $1 and utbetalt_dato < $2
                  order by utbetalt_dato desc, created_at desc limit 1",
            )
            .bind(company_id)
            .bind(month)
            .fetch_optional(&mut **tx)
            .await?;
            // The company's only run was reversed: what is booked is still in
            // its zone.
            let booked_zone = before.as_ref().map(|b| b.zone.slug().to_string());
            let Some(zone) = zone.or(booked_zone) else {
                return Ok(0);
            };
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
    let target = employer_contribution(basis + pension - deduction, zone, rate_bp)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let change = target - run_contribution - before.as_ref().map_or(0, |b| b.contribution_ore);
    if change == 0
        && before.as_ref().is_some_and(|b| {
            b.run_id == run_id && b.deduction_ore == deduction && b.pension_ore == pension
        })
    {
        return Ok(0);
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
            let id = crate::ledger::ensure_account(pool, company_id, number, name).await?;
            let active: bool = sqlx::query_scalar("select active from account where id = $1")
                .bind(id)
                .fetch_one(&mut **tx)
                .await?;
            ensure!(
                active,
                "konto {number} er ikke aktiv — slå den på under Hovedbok → Kontoplan"
            );
        }
        crate::ledger::ensure_journal(pool, company_id, "GL", "Hovedbok").await?;
        // The calculation is the voucher's documentation, with Nav's report
        // and the premium's invoice on vouchers of their own behind it.
        let had = |f: fn(&Booked) -> i64| before.as_ref().map_or(0, f);
        let refunded = deduction != 0 || had(|b| b.deduction_ore) != 0;
        let mut parts = Vec::new();
        if refunded {
            parts.push(format!("Fradrag i avgiftsgrunnlaget {} kr", Ore(deduction)));
        }
        if pension != 0 || had(|b| b.pension_ore) != 0 {
            parts.push(format!("Pensjonspremie {} kr", Ore(pension)));
        }
        let calculation = format!(
            "{}, sats {},{:02} %",
            parts.join(", "),
            rate_bp / 100,
            rate_bp % 100
        );
        // What this voucher changes, not everything the month holds.
        let cause = match (
            had(|b| b.deduction_ore) != deduction,
            had(|b| b.pension_ore) != pension,
        ) {
            (true, false) => "refusjon fra Nav",
            (false, true) => "pensjonspremie",
            _ if refunded && pension == 0 => "refusjon fra Nav",
            _ if !refunded => "pensjonspremie",
            _ => "refusjon fra Nav og pensjonspremie",
        };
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
            description: format!("Arbeidsgiveravgift av {cause} {}", month.format("%m/%Y")),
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
              voucher_id, created_by, pension_basis_ore)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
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
    .bind(pension)
    .execute(&mut **tx)
    .await?;
    Ok(change)
}

/// Settles every month whose booked deduction is not what the reports call
/// for, each in its own transaction, and returns what failed in words for
/// the person who fetched. Not part of booking a report: the money is in
/// the bank whether or not the avgift can be posted, and what fails here is
/// tried again after the next fetch.
pub async fn settle_open(pool: &PgPool, company_id: Uuid, by: &str) -> Result<Vec<String>> {
    // The day Nav last paid in the month dates the voucher.
    let open: Vec<NaiveDate> = sqlx::query_scalar(
        "select r.paid_on
           from (select max(paid_on) as paid_on, sum(contribution_basis_ore) as due,
                        date_trunc('month', paid_on)::date as month
                   from nav_settlement_report
                  where company_id = $1 and contribution_basis_ore <> 0
                  group by date_trunc('month', paid_on)) r
          where r.due <> coalesce((
                select c.deduction_ore from nav_refund_contribution c
                 where c.company_id = $1 and c.month = r.month
                 order by c.created_at desc limit 1), 0)
            and exists (select 1 from active_payroll_run p
                         where p.company_id = $1 and p.utbetalt_dato < r.month + interval '1 month')
          order by r.month",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut failed = Vec::new();
    for paid_on in open {
        let settled = async {
            let mut tx = pool.begin().await?;
            settle(&mut tx, pool, company_id, paid_on, by).await?;
            anyhow::Ok(tx.commit().await?)
        }
        .await;
        if let Err(e) = settled {
            failed.push(format!(
                "fradrag i arbeidsgiveravgiften for {}: {e:#}",
                paid_on.format("%m/%Y")
            ));
        }
    }
    Ok(failed)
}

/// A month whose a-melding does not carry the refund or the pension premium
/// as they now stand.
#[derive(Debug, Clone, PartialEq)]
pub struct Unreported {
    /// `YYYY-MM`.
    pub period: String,
    /// The run whose melding carries it; `None` for the month's own.
    pub run_id: Option<Uuid>,
    /// Delivered without it, so a replacement has to go in. False for a
    /// month nobody was employed in: no melding is due for it otherwise, so
    /// nothing else would ask for one.
    pub delivered: bool,
}

/// The months to report again, or at all, for what Nav has refunded or a
/// pension premium paid in them. Read
/// from the body Skatteetaten holds, not from timestamps: the newest one
/// with a receipt that was not answered `avvist` -- a rejected replacement
/// leaves the one before it standing.
pub async fn unreported(pool: &PgPool, company_id: Uuid) -> Result<Vec<Unreported>> {
    Ok(sqlx::query(AssertSqlSafe(format!(
        "select to_char(l.month, 'YYYY-MM') as period, l.run_id, d.body is not null as delivered
           from (select distinct on (month) month, run_id, deduction_ore, pension_basis_ore
                   from nav_refund_contribution where company_id = $1
                  order by month, created_at desc) l
           left join lateral (
                select s.body::jsonb as body from amelding_submission s
                 where s.company_id = $1 and s.run_id is not distinct from l.run_id
                   and s.period = to_char(l.month, 'YYYY-MM')
                   and exists (select 1 from amelding_submission_event e
                                where e.submission_id = s.id and e.kind = 'receipt')
                   and {}
                 order by s.created_at desc limit 1) d on true
          where (l.deduction_ore <> coalesce((
                select -100 * sum((v #>> '{{}}')::numeric)
                  from jsonb_path_query(d.body, 'strict $.**.avgiftsfradragBeloep') v), 0)
                 or l.pension_basis_ore <> coalesce((
                select 100 * sum((v #>> '{{}}')::numeric)
                  from jsonb_path_query(d.body,
                       'strict $.**.tilskuddOgPremieTilPensjon[*].avgiftsgrunnlagBeloep') v), 0))
            and (d.body is not null
                 or (l.run_id is null and not exists (
                        select 1 from employee e
                         where e.company_id = $1 and e.ansatt_fra < l.month + interval '1 month'
                           and (e.ansatt_til is null or e.ansatt_til >= l.month))))
          order by l.month",
        crate::amelding_submission::not_rejected("s")
    )))
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| Unreported {
        period: r.get("period"),
        run_id: r.get("run_id"),
        delivered: r.get("delivered"),
    })
    .collect())
}
