//! Nav's settlement reports for refunds (`ref-arbg`, former K27): fetched,
//! kept, and booked as the payment they document
//! (docs/inntektsmelding.md §8.4, #490, migration 0149).
//!
//! One voucher per report, dated the day Nav paid: debit 1920 for the
//! sum, credit 1576 for the sykepenger lines when the company books the
//! claim (`company.sick_pay_refund_basis = 'claim'`), and credit 5800 for
//! everything else (feriepenger, foreldrepenger, the arbeidsgiverperiode
//! refunds, Nav's own trekk). What Nav paid and what regnmed estimated
//! will differ; the difference stays on 1576 for a person to judge, and
//! regnmed never writes it off. The bank import then matches the voucher
//! like any other payment.

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use regnmed_core::money::Ore;
use regnmed_core::nav_settlement::{Line, kroner_to_ore, parse, split};
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use regnmed_gov::nav_settlement::{REFUND_REPORT, Report};
use serde::Serialize;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::sick_pay_refund::{
    ACCOUNT_RECEIVABLE, ACCOUNT_RECEIVABLE_NAME, ACCOUNT_REFUND, ACCOUNT_REFUND_NAME,
};

pub const ACCOUNT_BANK: &str = "1920";

/// Reports fetched and booked in one run.
#[derive(Debug, Default, Serialize)]
pub struct SettlementRun {
    pub booked: usize,
}

/// Fetches every refund report newer than the last one kept and books
/// each in its own transaction, oldest first. Stops at the first report
/// that cannot be booked: Nav's ids are the watermark, so booking a later
/// one would skip it for good.
pub async fn fetch_and_book(
    pool: &PgPool,
    company_id: Uuid,
    rail: &crate::sick_pay::Rail,
    by: &str,
    acting: crate::altinn_agent::Acting,
) -> Result<SettlementRun> {
    let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    let after: i64 = sqlx::query_scalar(
        "select coalesce(max(nav_id), 0) from nav_settlement_report where company_id = $1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    // Written before the call, so the register cannot miss it.
    let fetch_id = Uuid::now_v7();
    sqlx::query(
        "insert into nav_settlement_fetch (id, company_id, requested_by) values ($1, $2, $3)",
    )
    .bind(fetch_id)
    .bind(company_id)
    .bind(by)
    .execute(pool)
    .await?;
    let result = async {
        let route =
            crate::altinn_agent::route(pool, company_id, acting, "nav_settlement_fetch", fetch_id)
                .await?;
        let tokens = rail.settlement_tokens.via(&route);
        let mut reports = rail
            .settlement
            .refund_reports(&tokens, &orgnumber, after)
            .await?;
        reports.sort_by_key(|r| r.id);
        let mut run = SettlementRun::default();
        for report in reports {
            let csv = rail.settlement.csv(&tokens, &orgnumber, report.id).await?;
            book(pool, company_id, &orgnumber, &report, &csv, fetch_id, by)
                .await
                .with_context(|| format!("oppgjørsrapport {} fra Nav", report.id))?;
            run.booked += 1;
        }
        Ok(run)
    }
    .await;
    sqlx::query("insert into nav_settlement_fetch_outcome (fetch_id, ok) values ($1, $2)")
        .bind(fetch_id)
        .bind(result.is_ok())
        .execute(pool)
        .await?;
    result
}

/// Keeps one report and books it, in one transaction.
pub async fn book(
    pool: &PgPool,
    company_id: Uuid,
    orgnumber: &str,
    report: &Report,
    csv: &[u8],
    fetch_id: Uuid,
    by: &str,
) -> Result<()> {
    // Never let another employer's report into this ledger.
    ensure!(
        report.orgnr == orgnumber && report.kind == REFUND_REPORT,
        "Nav svarte med en rapport for {} av typen {} da {orgnumber} ble spurt",
        report.orgnr,
        report.kind
    );
    // ISO-8859-1: every byte is the code point of the same value.
    let text: String = csv.iter().map(|&b| b as char).collect();
    let lines = parse(&text).map_err(anyhow::Error::msg)?;
    if let Some(l) = lines.iter().find(|l| l.orgnumber != orgnumber) {
        bail!("en linje gjelder {}, ikke {orgnumber}", l.orgnumber);
    }
    let total: i64 = lines.iter().map(|l: &Line| l.amount_ore).sum();
    if let Some(amount) = &report.amount {
        let stated = kroner_to_ore(amount).context("Nav's beløp is not a decimal number")?;
        ensure!(
            stated == total,
            "linjene summerer til {total} øre, men Nav oppgir {stated} øre utbetalt"
        );
    }
    let claim_basis = crate::sick_pay_refund::basis(pool, company_id).await? == "claim";
    let (sick_pay, other) = split(&lines);

    let mut tx = pool.begin().await?;
    // On the payment basis nothing is claimed -- except what was booked
    // before the company switched, which the payment settles first, or the
    // refund would be income twice.
    let claim = if claim_basis {
        sick_pay
    } else {
        let open: i64 = sqlx::query_scalar(
            "select ((select coalesce(sum(amount_ore), 0) from sick_pay_refund_claim
                      where company_id = $1)
                  - (select coalesce(sum(claim_ore), 0) from nav_settlement_report
                      where company_id = $1))::bigint",
        )
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await?;
        sick_pay.min(open).max(0)
    };
    let rest = sick_pay + other - claim;
    let voucher_id = if total == 0 && claim == 0 {
        None
    } else {
        for (number, name) in [
            (ACCOUNT_BANK, "Bankinnskudd"),
            (ACCOUNT_RECEIVABLE, ACCOUNT_RECEIVABLE_NAME),
            (ACCOUNT_REFUND, ACCOUNT_REFUND_NAME),
        ] {
            crate::ledger::ensure_account(pool, company_id, number, name).await?;
        }
        crate::ledger::ensure_journal(pool, company_id, "GL", "Hovedbok").await?;
        let lock: Option<NaiveDate> = sqlx::query_scalar("select current_period_lock($1)")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await?;
        let date = if lock.is_none_or(|l| report.paid_on > l) {
            report.paid_on
        } else {
            sqlx::query_scalar("select current_date")
                .fetch_one(&mut *tx)
                .await?
        };
        // Never a name: the report itself carries them, as an attachment.
        let description = format!("Refusjon fra Nav, oppgjørsrapport {}", report.id);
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
        let entries = [
            (ACCOUNT_BANK, total),
            (ACCOUNT_RECEIVABLE, -claim),
            (ACCOUNT_REFUND, -rest),
        ]
        .into_iter()
        .filter(|&(_, a)| a != 0)
        .map(|(account, a)| entry(account, a))
        .collect();
        let draft = VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: date,
            description: description.clone(),
            reverses: None,
            entries,
        };
        let voucher = crate::ledger::post_voucher_in(&mut tx, company_id, &draft, by).await?;
        crate::attachment::add_attachment_in(
            &mut tx,
            company_id,
            voucher.id,
            &format!("oppgjorsrapport-{}.csv", report.id),
            "text/csv; charset=iso-8859-1",
            csv,
            by,
        )
        .await?;
        Some(voucher.id)
    };
    sqlx::query(
        "insert into nav_settlement_report
             (id, company_id, nav_id, paid_on, bank_account, amount_ore, claim_ore,
              csv, csv_sha256, voucher_id, fetch_id)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(report.id)
    .bind(report.paid_on)
    .bind(&report.bank_account)
    .bind(total)
    .bind(claim)
    .bind(csv)
    .bind(hex::encode(regnmed_core::hash::sha256(csv)))
    .bind(voucher_id)
    .bind(fetch_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The reports kept for a company, newest first, for the portal.
#[derive(Debug, Serialize)]
pub struct ReportView {
    pub nav_id: i64,
    pub paid_on: NaiveDate,
    pub amount_ore: i64,
    pub claim_ore: i64,
    pub voucher_id: Option<Uuid>,
}

pub async fn reports(pool: &PgPool, company_id: Uuid) -> Result<Vec<ReportView>> {
    Ok(sqlx::query(
        "select nav_id, paid_on, amount_ore, claim_ore, voucher_id from nav_settlement_report
          where company_id = $1 order by nav_id desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| ReportView {
        nav_id: r.get("nav_id"),
        paid_on: r.get("paid_on"),
        amount_ore: r.get("amount_ore"),
        claim_ore: r.get("claim_ore"),
        voucher_id: r.get("voucher_id"),
    })
    .collect())
}
