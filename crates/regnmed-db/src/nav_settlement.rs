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
//! like any other payment. What was refunded also comes off that month's
//! arbeidsgiveravgift ([`crate::nav_refund_contribution`]).
//!
//! The voucher carries a NAMELESS summary (`regnmed_core::nav_settlement::
//! summary`); Nav's file, with names and fødselsnumre, stays in
//! `nav_settlement_report` behind LONN_SYKEPENGER_LES, every read logged.
//!
//! A report is kept but not booked when it was paid before the company
//! used the rail (its old system booked it), or when it cannot be read
//! or does not add up: then a person books it by hand, and the reports
//! after it are booked as usual.

use anyhow::{Context, Result};
use chrono::NaiveDate;
use regnmed_core::money::Ore;
use regnmed_core::nav_settlement::{
    Line, SICK_PAY, contribution_basis, kroner_to_ore, parse, split, summary,
};
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use regnmed_gov::nav_settlement::{REFUND_REPORT, Report};
use serde::Serialize;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::sick_pay_refund::{
    ACCOUNT_RECEIVABLE, ACCOUNT_RECEIVABLE_NAME, ACCOUNT_REFUND, ACCOUNT_REFUND_NAME,
};

pub const ACCOUNT_BANK: &str = "1920";

/// Reports fetched in one run: booked, and kept without booking.
#[derive(Debug, Default, Serialize)]
pub struct SettlementRun {
    pub booked: usize,
    pub not_booked: usize,
    /// The months whose arbeidsgiveravgift could not be lowered, and why.
    pub failed: Vec<String>,
}

/// Nav's settlement API with its own scope. Configured on its own: the
/// scope and the system user's resource are operator steps, and until
/// they are done every fetch would report a failure (docs/inntektsmelding.md §8.4).
pub struct Settlement {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: regnmed_gov::nav_settlement::SettlementClient,
}

/// Fetches every refund report newer than the last one kept and keeps
/// each in its own transaction, oldest first. A call or database error
/// stops the run before the watermark moves; a report that is refused is
/// kept and shown, and the run goes on.
pub async fn fetch_and_book(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Settlement,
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
        let tokens = rail.tokens.via(&route);
        let mut reports = rail
            .client
            .refund_reports(&tokens, &orgnumber, after)
            .await?;
        reports.sort_by_key(|r| r.id);
        let mut run = SettlementRun::default();
        for report in reports {
            // A report for another employer is never downloaded.
            let csv = if report.orgnr == orgnumber && report.kind == REFUND_REPORT {
                rail.client.csv(&tokens, &orgnumber, report.id).await?
            } else {
                Vec::new()
            };
            let booked = keep(pool, company_id, &orgnumber, &report, &csv, fetch_id, by)
                .await
                .with_context(|| format!("oppgjørsrapport {} fra Nav", report.id))?;
            if booked {
                run.booked += 1;
            } else {
                run.not_booked += 1;
            }
        }
        Ok(run)
    }
    .await;
    sqlx::query("insert into nav_settlement_fetch_outcome (fetch_id, ok) values ($1, $2)")
        .bind(fetch_id)
        .bind(result.is_ok())
        .execute(pool)
        .await?;
    // The pay Nav refunded carries no arbeidsgiveravgift (#524). Also when
    // the fetch failed: the reports before that are kept.
    let failed = crate::nav_refund_contribution::settle_open(pool, company_id, by).await?;
    result.map(|run| SettlementRun { failed, ..run })
}

/// Why a report could not be booked, in words for the person who books
/// it by hand. Never quotes a line: it carries a fødselsnummer.
fn refusal(report: &Report, orgnumber: &str, lines: &Result<Vec<Line>, String>) -> Option<String> {
    if report.orgnr != orgnumber || report.kind != REFUND_REPORT {
        return Some(format!(
            "Nav oppga rapporten for {} av typen {}, ikke {orgnumber} og {REFUND_REPORT}",
            report.orgnr, report.kind
        ));
    }
    let lines = match lines {
        Ok(lines) => lines,
        Err(e) => return Some(e.clone()),
    };
    if let Some(l) = lines.iter().find(|l| l.orgnumber != orgnumber) {
        return Some(format!(
            "en linje gjelder {}, ikke {orgnumber}",
            l.orgnumber
        ));
    }
    let total: i64 = lines.iter().map(|l| l.amount_ore).sum();
    match report.amount.as_deref().map(kroner_to_ore) {
        None => None,
        Some(None) => Some("Navs beløp for rapporten er ikke et tall".into()),
        Some(Some(stated)) if stated != total => Some(format!(
            "linjene summerer til {total} øre, men Nav oppgir {stated} øre utbetalt"
        )),
        Some(Some(_)) => None,
    }
}

/// Keeps one report, and books it unless it is refused or predates the
/// company's use of the rail, in one transaction. True when booked.
pub async fn keep(
    pool: &PgPool,
    company_id: Uuid,
    orgnumber: &str,
    report: &Report,
    csv: &[u8],
    fetch_id: Uuid,
    by: &str,
) -> Result<bool> {
    // ISO-8859-1: every byte is the code point of the same value.
    let text: String = csv.iter().map(|&b| b as char).collect();
    let parsed = parse(&text);
    let refused = refusal(report, orgnumber, &parsed);
    let lines = parsed.unwrap_or_default();
    let total: i64 = lines.iter().map(|l| l.amount_ore).sum();
    let sha = hex::encode(regnmed_core::hash::sha256(csv));

    let mut tx = pool.begin().await?;
    // Paid before the company used the rail: its old system booked it.
    let start: Option<NaiveDate> = sqlx::query_scalar(
        "select least(
             (select min(created_at)::date from sick_pay_fetch where company_id = $1),
             (select min(v.voucher_date) from sick_pay_refund_claim c
                join voucher v on v.id = c.voucher_id where c.company_id = $1))",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await?;
    let not_booked = if refused.is_some() {
        Some("refused")
    } else if start.is_some_and(|s| report.paid_on < s) {
        Some("before_start")
    } else {
        None
    };

    let mut claim = 0;
    let mut voucher_id = None;
    if not_booked.is_none() {
        let claim_basis = crate::sick_pay_refund::basis(pool, company_id).await? == "claim";
        let (sick_pay, other) = split(&lines);
        // On the payment basis nothing is claimed -- except what was booked
        // before the company switched, which the payment settles first, or
        // the refund would be income twice.
        claim = if claim_basis {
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
        if total != 0 || claim != 0 {
            for (number, name) in [
                (ACCOUNT_BANK, "Bankinnskudd"),
                (ACCOUNT_RECEIVABLE, ACCOUNT_RECEIVABLE_NAME),
                (ACCOUNT_REFUND, ACCOUNT_REFUND_NAME),
            ] {
                crate::ledger::ensure_account(pool, company_id, number, name).await?;
            }
            crate::ledger::ensure_journal(pool, company_id, "GL", "Hovedbok").await?;
            let date = crate::period::open_date(&mut tx, company_id, report.paid_on).await?;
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
            // The documentation names no one; Nav's file stays behind the
            // sick-pay right.
            crate::attachment::add_attachment_in(
                &mut tx,
                company_id,
                voucher.id,
                &format!("oppgjorsrapport-{}.txt", report.id),
                "text/plain; charset=utf-8",
                summary(report.id, report.paid_on, &lines, claim, &sha).as_bytes(),
                by,
            )
            .await?;
            voucher_id = Some(voucher.id);
        }
    }
    sqlx::query(
        "insert into nav_settlement_report
             (id, company_id, nav_id, paid_on, bank_account, amount_ore, claim_ore,
              csv, csv_sha256, voucher_id, not_booked, refused_reason, fetch_id,
              contribution_basis_ore)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(report.id)
    .bind(report.paid_on)
    .bind(&report.bank_account)
    .bind(total)
    .bind(claim)
    .bind(csv)
    .bind(&sha)
    .bind(voucher_id)
    .bind(not_booked)
    .bind(&refused)
    .bind(fetch_id)
    .bind(if not_booked.is_none() {
        contribution_basis(&lines)
    } else {
        0
    })
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(not_booked.is_none())
}

/// Nav's file for one report, as Nav sent it, for a reader with the
/// sick-pay right. None when the company has no such report.
pub async fn report_csv(pool: &PgPool, company_id: Uuid, nav_id: i64) -> Result<Option<Vec<u8>>> {
    Ok(sqlx::query_scalar(
        "select csv from nav_settlement_report where company_id = $1 and nav_id = $2",
    )
    .bind(company_id)
    .bind(nav_id)
    .fetch_optional(pool)
    .await?)
}

/// The reports kept for a company, newest first, for the portal.
#[derive(Debug, Serialize)]
pub struct ReportView {
    pub nav_id: i64,
    pub paid_on: NaiveDate,
    pub amount_ore: i64,
    pub claim_ore: i64,
    /// What the report takes off the month's avgiftsgrunnlag.
    pub contribution_basis_ore: i64,
    pub voucher_id: Option<Uuid>,
    /// 'before_start' or 'refused'; None when booked.
    pub not_booked: Option<String>,
    pub refused_reason: Option<String>,
}

pub async fn reports(pool: &PgPool, company_id: Uuid) -> Result<Vec<ReportView>> {
    Ok(sqlx::query(
        "select nav_id, paid_on, amount_ore, claim_ore, contribution_basis_ore, voucher_id,
                not_booked, refused_reason
           from nav_settlement_report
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
        contribution_basis_ore: r.get("contribution_basis_ore"),
        voucher_id: r.get("voucher_id"),
        not_booked: r.get("not_booked"),
        refused_reason: r.get("refused_reason"),
    })
    .collect())
}

/// What was claimed for one employee and what Nav has paid against it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EmployeeComparison {
    /// The fødselsnummer both sides are matched on, or None for a payment
    /// that only lowered 1576 as a whole (the company had switched to the
    /// payment basis with claims still open). Never leaves the server.
    #[serde(skip)]
    pub nin: Option<String>,
    /// None when no employee in regnmed has the fødselsnummer.
    pub name: Option<String>,
    pub claimed_ore: i64,
    pub paid_ore: i64,
}

/// Claims against payments per employee, so a difference left on 1576 can
/// be traced to someone. Over all rows, claimed − paid is exactly what the
/// claims and the booked reports have left on 1576.
///
/// shortcut: parses every booked report on each call; store the lines when
/// a company has reports by the thousand.
pub async fn by_employee(pool: &PgPool, company_id: Uuid) -> Result<Vec<EmployeeComparison>> {
    let mut sums: std::collections::BTreeMap<Option<String>, (i64, i64)> = Default::default();
    let claims = sqlx::query(
        "select q.nin, sum(c.amount_ore)::bigint as claimed
           from sick_pay_refund_claim c
           join lateral (select nin from sick_pay_request
                          where company_id = c.company_id
                            and nav_reference_id = c.nav_reference_id
                          order by created_at desc, id desc limit 1) q on true
          where c.company_id = $1 group by q.nin",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    for r in claims {
        sums.entry(Some(r.get("nin"))).or_default().0 += r.get::<i64, _>("claimed");
    }
    let booked = sqlx::query(
        "select csv, claim_ore from nav_settlement_report
          where company_id = $1 and not_booked is null",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    for r in booked {
        let csv: Vec<u8> = r.get("csv");
        let claim: i64 = r.get("claim_ore");
        let text: String = csv.iter().map(|&b| b as char).collect();
        let lines = parse(&text).map_err(anyhow::Error::msg)?;
        if split(&lines).0 == claim {
            for l in lines.into_iter().filter(|l| l.code == SICK_PAY) {
                sums.entry(Some(l.nin)).or_default().1 += l.amount_ore;
            }
        } else {
            sums.entry(None).or_default().1 += claim;
        }
    }
    let nins: Vec<String> = sums.keys().flatten().cloned().collect();
    let names: std::collections::HashMap<String, String> = sqlx::query(
        "select fodselsnummer, navn from employee
          where company_id = $1 and fodselsnummer = any($2)",
    )
    .bind(company_id)
    .bind(&nins)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.get("fodselsnummer"), r.get("navn")))
    .collect();
    let mut rows: Vec<_> = sums
        .into_iter()
        .filter(|(_, sums)| *sums != (0, 0))
        .map(|(nin, (claimed_ore, paid_ore))| EmployeeComparison {
            name: nin.as_ref().and_then(|n| names.get(n).cloned()),
            nin,
            claimed_ore,
            paid_ore,
        })
        .collect();
    rows.sort_by(|a, b| (a.nin.is_none(), &a.name).cmp(&(b.nin.is_none(), &b.name)));
    Ok(rows)
}

/// What stands on 1576 now, corrections booked by hand included.
pub async fn receivable_balance(pool: &PgPool, company_id: Uuid) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "select coalesce(sum(e.amount_ore), 0)::bigint from entry e
           join account a on a.id = e.account_id
          where a.company_id = $1 and a.number = $2",
    )
    .bind(company_id)
    .bind(ACCOUNT_RECEIVABLE)
    .fetch_one(pool)
    .await?)
}
