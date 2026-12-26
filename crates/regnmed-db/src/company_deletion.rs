//! Deleting a terminated company (docs/personvern.md §6, #510, migration
//! 0150): terms §14.6 give the customer 90 days to take everything out, a
//! notice at least 30 days before, and then the data goes.
//!
//! The database decides when: `company_deletion` takes no row before the
//! company is due, and no protected row can be deleted without one. This
//! module decides what. Like the export it is a register over every table,
//! and a test fails until a new table is placed.

use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{AssertSqlSafe, PgPool, Row};
use uuid::Uuid;

use crate::blob::{DOCUMENT_COLUMNS, blobs};
use crate::company_export::{
    Rows::{self, Company, Of, Where},
    TABLES,
};

/// Integrations no other company has let in: they go with this one.
const OWN_INTEGRATION: &str = "(select g.integration_id from integration_grant g
     where g.company_id = $1 and not exists (
         select 1 from integration_grant o
          where o.integration_id = g.integration_id and o.company_id <> $1))";

/// What is deleted beside what the export takes out.
const MORE: &[(&str, Rows)] = &[
    ("account_month_total", Company),
    ("bank_feed_seen", Of("account_id", "account")),
    ("voucher_counter", Of("journal_id", "journal")),
    ("anchor_read", Company),
    ("salgsdokument_counter", Company),
    ("agent_task_claim", Of("oppgave_id", "agent_oppgave")),
    ("job", Company),
    ("altinn_event_subscription", Company),
    (
        "dispatch_provider_document",
        Of("dispatch_id", "utsendelse"),
    ),
    ("peppol_sender", Company),
    ("agent_llm", Company),
    ("vat_filing_grant", Of("filing_id", "vat_filing")),
    ("vat_filing_document", Of("filing_id", "vat_filing")),
    (
        "annual_accounts_filing_grant",
        Of("filing_id", "annual_accounts_filing"),
    ),
    (
        "annual_accounts_filing_file",
        Of("filing_id", "annual_accounts_filing"),
    ),
    (
        "tax_return_filing_grant",
        Of("filing_id", "tax_return_filing"),
    ),
    (
        "tax_return_filing_file",
        Of("filing_id", "tax_return_filing"),
    ),
    ("abonnement_faktura_run", Company),
    ("abonnement_oppfolging", Company),
    ("abonnement_stripe", Company),
    ("betalingskort", Company),
    ("kortbetaling", Company),
    ("company_addon", Company),
    ("subscription_payer", Company),
    ("subscription_upgrade_run", Company),
    ("firm_subscription_line", Company),
    ("client_invitation", Company),
    ("chat_conversation", Company),
    (
        "chat_group_change",
        Of("conversation_id", "chat_conversation"),
    ),
    (
        "chat_participant",
        Of("conversation_id", "chat_conversation"),
    ),
    ("chat_restart", Of("conversation_id", "chat_conversation")),
    ("chat_message", Where(CHAT_MESSAGES)),
    (
        "chat_message_document",
        Where(
            "(t.document_id in (select id from inbox_document where company_id = $1)
              or t.message_id in (select m.id from chat_message m where
                 m.conversation_id in (select id from chat_conversation where company_id = $1)
                 or m.task_id in (select id from agent_oppgave where company_id = $1)))",
        ),
    ),
];

const CHAT_MESSAGES: &str =
    "(t.conversation_id in (select id from chat_conversation where company_id = $1)
      or t.task_id in (select id from agent_oppgave where company_id = $1))";

/// Tables a deletion leaves alone. `person` is a user's own sign-in, which
/// may belong to other companies too.
const UNTOUCHED: &[&str] = &[
    "_sqlx_migrations",
    "person",
    "idporten_identity",
    "chat_email_digest",
    "chat_email_setting",
    "platform_member",
    "platform_setting",
    "job_health",
    "peppol_unroutable",
    // The proof the other companies need, and what outlives this one.
    "anchor_leaf",
    "anchor_snapshot",
    "anchor_witness",
    "company_deletion",
    "deleted_company_record",
    "removal_queue",
    // Shared registers.
    "sats",
    "valutakurs",
    "vat_code",
    "vat_rate",
    "travel_rate_abroad",
    "subscription_plan",
    "abonnement_pris",
    "abonnement_stripe_price",
    // The firm's own.
    "firm",
    "firm_invitation",
    "firm_member",
    "firm_member_change",
    "firm_subscription_run",
    "altinn_agent_client",
    "altinn_agent_system_user",
];

/// Every table that loses rows, with the condition on `t`.
fn deleted() -> Vec<(&'static str, String)> {
    TABLES
        .iter()
        .map(|(_, table, rows)| (*table, rows))
        .chain(MORE.iter().map(|(table, rows)| (*table, rows)))
        .filter(|(table, _)| !UNTOUCHED.contains(table))
        .map(|(table, rows)| {
            let condition = match table {
                "integration" => format!("t.id in {OWN_INTEGRATION}"),
                "integration_call" => {
                    format!("(t.company_id = $1 or t.integration_id in {OWN_INTEGRATION})")
                }
                _ => rows.condition(),
            };
            (table, condition)
        })
        .collect()
}

/// Every table this module has an answer for; one table twice is a mistake.
pub fn accounted_tables() -> Vec<&'static str> {
    deleted()
        .into_iter()
        .map(|(table, _)| table)
        .chain(UNTOUCHED.iter().copied())
        .collect()
}

/// What is copied before it is deleted: the table, the column and parent
/// that lead to the company if it has no `company_id`, and the year it
/// concerns. `r` is the row with the `company_id`. Kept until five years
/// after the end of that year.
const KEPT: &[(&str, Option<(&str, &str)>, &str)] = &[
    // Filings and calls to the authorities (terms §7.1), as sent and as answered.
    ("amelding_submission", None, "left(r.period, 4)::int"),
    (
        "amelding_submission_event",
        Some(("submission_id", "amelding_submission")),
        "left(r.period, 4)::int",
    ),
    ("shareholder_return_submission", None, "r.income_year"),
    (
        "shareholder_return_submission_form",
        Some(("submission_id", "shareholder_return_submission")),
        "r.income_year",
    ),
    (
        "shareholder_return_submission_event",
        Some(("submission_id", "shareholder_return_submission")),
        "r.income_year",
    ),
    ("contractor_report_submission", None, "r.income_year"),
    (
        "contractor_report_submission_event",
        Some(("submission_id", "contractor_report_submission")),
        "r.income_year",
    ),
    ("tax_card_request", None, "r.income_year"),
    (
        "tax_card_request_failure",
        Some(("request_id", "tax_card_request")),
        "r.income_year",
    ),
    (
        "tax_card_order",
        Some(("id", "tax_card_request")),
        "r.income_year",
    ),
    // The answer to an order. What Nav and Skatteetaten sent on the other
    // fetches is the customer's own data; their outcome is what is kept.
    ("tax_card", None, "r.income_year"),
    ("vat_filing", None, "r.year"),
    (
        "vat_filing_event",
        Some(("filing_id", "vat_filing")),
        "r.year",
    ),
    (
        "vat_filing_document",
        Some(("filing_id", "vat_filing")),
        "r.year",
    ),
    ("annual_accounts_filing", None, "r.year"),
    (
        "annual_accounts_filing_event",
        Some(("filing_id", "annual_accounts_filing")),
        "r.year",
    ),
    (
        "annual_accounts_filing_file",
        Some(("filing_id", "annual_accounts_filing")),
        "r.year",
    ),
    ("tax_return_filing", None, "r.year"),
    (
        "tax_return_filing_event",
        Some(("filing_id", "tax_return_filing")),
        "r.year",
    ),
    (
        "tax_return_filing_file",
        Some(("filing_id", "tax_return_filing")),
        "r.year",
    ),
    ("control_submission", None, "r.fiscal_year"),
    (
        "control_submission_event",
        Some(("submission_id", "control_submission")),
        "r.fiscal_year",
    ),
    ("sick_pay_submission", None, CREATED),
    (
        "sick_pay_submission_event",
        Some(("submission_id", "sick_pay_submission")),
        CREATED,
    ),
    ("sick_pay_fetch", None, CREATED),
    (
        "sick_pay_fetch_outcome",
        Some(("fetch_id", "sick_pay_fetch")),
        CREATED,
    ),
    ("sick_pay_lookup", None, CREATED),
    (
        "sick_pay_lookup_outcome",
        Some(("lookup_id", "sick_pay_lookup")),
        CREATED,
    ),
    ("nav_settlement_fetch", None, CREATED),
    (
        "nav_settlement_fetch_outcome",
        Some(("fetch_id", "nav_settlement_fetch")),
        CREATED,
    ),
    ("garnishment_fetch", None, CREATED),
    (
        "garnishment_fetch_outcome",
        Some(("fetch_id", "garnishment_fetch")),
        CREATED,
    ),
    ("deadline_fetch", None, CREATED),
    (
        "deadline_fetch_outcome",
        Some(("fetch_id", "deadline_fetch")),
        CREATED,
    ),
    ("altinn_event_subscription", None, CREATED),
    ("altinn_call_route", None, CREATED),
    // What we charged, which is our own bookkeeping.
    ("abonnement", None, ENDED),
    ("abonnement_faktura_run", None, CREATED),
    ("abonnement_oppfolging", None, CREATED),
    ("abonnement_stripe", None, ENDED),
    ("kortbetaling", None, CREATED),
    ("company_addon", None, ENDED),
    ("subscription_payer", None, ENDED),
    ("subscription_upgrade_run", None, CREATED),
    ("firm_subscription_line", None, "r.year"),
    // The agreement, its end, and our own access to the company.
    ("terms_acceptance", None, ENDED),
    ("terms_notice", None, ENDED),
    ("company_closure", None, CREATED),
    ("company_deletion_notice", None, SENT),
    ("company_export", None, CREATED),
    ("platform_access_log", None, CREATED),
    ("support_access", None, CREATED),
    (
        "support_access_event",
        Some(("support_access_id", "support_access")),
        CREATED,
    ),
    (
        "support_access_log",
        Some(("support_access_id", "support_access")),
        CREATED,
    ),
    ("access_notice", None, CREATED),
];
const CREATED: &str = "extract(year from r.created_at)::int";
const SENT: &str = "extract(year from r.sent_at)::int";
/// The agreement and what was subscribed to applied until the end, however
/// old the row is.
const ENDED: &str =
    "(select extract(year from terminated_on)::int from company_deletion where id = $2)";

/// A closed company and when it goes.
#[derive(Debug, Clone)]
pub struct Termination {
    pub company_id: Uuid,
    pub closure_id: Uuid,
    pub orgnumber: String,
    pub name: String,
    pub closed_at: DateTime<Utc>,
    /// None while the paid period still runs: the clock has not started.
    pub terminated_on: Option<NaiveDate>,
    pub notify_on: Option<NaiveDate>,
    pub deletes_on: Option<NaiveDate>,
    pub notice_sent_at: Option<DateTime<Utc>>,
    /// The company's own address (terms §15.1), else an active admin's.
    pub recipient: Option<String>,
    /// The newest complete export.
    pub exported_at: Option<DateTime<Utc>>,
    pub notice_due: bool,
    pub deletion_due: bool,
}

/// Every closed company, or the given one if it is closed, soonest first.
pub async fn terminations(pool: &PgPool, only: Option<Uuid>) -> Result<Vec<Termination>> {
    Ok(sqlx::query(
        "select t.*, c.orgnr, c.name,
                coalesce(t.notice_recipient, nullif(c.email, ''),
                         (select p.email from company_member m join person p on p.id = m.person_id
                           where m.company_id = c.id and m.role = 'admin' and m.active
                             and nullif(p.email, '') is not null
                           order by m.created_at limit 1)) as recipient,
                (select max(finished_at) from company_export where company_id = c.id) as exported_at,
                coalesce(t.notice_sent_at is null and t.notify_on <= current_date, false)
                    as notice_due,
                coalesce(t.notice_sent_at is not null and t.deletes_on <= current_date, false)
                    as deletion_due
         from company_termination t join company c on c.id = t.company_id
         where $1::uuid is null or c.id = $1
         order by t.deletes_on nulls last, c.name",
    )
    .bind(only)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| Termination {
        company_id: r.get("company_id"),
        closure_id: r.get("closure_id"),
        orgnumber: r.get("orgnr"),
        name: r.get("name"),
        closed_at: r.get("closed_at"),
        terminated_on: r.get("terminated_on"),
        notify_on: r.get("notify_on"),
        deletes_on: r.get("deletes_on"),
        notice_sent_at: r.get("notice_sent_at"),
        recipient: r.get("recipient"),
        exported_at: r.get("exported_at"),
        notice_due: r.get("notice_due"),
        deletion_due: r.get("deletion_due"),
    })
    .collect())
}

/// Records that the notice went out; `id` is the mail's Nats-Msg-Id.
pub async fn record_notice(
    pool: &PgPool,
    id: Uuid,
    company_id: Uuid,
    closure_id: Uuid,
    recipient: &str,
) -> Result<()> {
    sqlx::query(
        "insert into company_deletion_notice (id, company_id, closure_id, recipient)
         values ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(company_id)
    .bind(closure_id)
    .bind(recipient)
    .execute(pool)
    .await?;
    Ok(())
}

/// Companies already deleted, newest first.
#[derive(Debug, Clone)]
pub struct Deletion {
    pub orgnumber: String,
    pub terminated_on: NaiveDate,
    pub notified_at: DateTime<Utc>,
    pub exported_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

pub async fn deletions(pool: &PgPool) -> Result<Vec<Deletion>> {
    Ok(sqlx::query(
        "select orgnr, terminated_on, notified_at, exported_at, created_at
         from company_deletion order by created_at desc limit 100",
    )
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| Deletion {
        orgnumber: r.get("orgnr"),
        terminated_on: r.get("terminated_on"),
        notified_at: r.get("notified_at"),
        exported_at: r.get("exported_at"),
        created_at: r.get("created_at"),
    })
    .collect())
}

/// Deletes the company, in one transaction. The database refuses unless it
/// is due. What must outlive it is copied first, and what lies outside the
/// database is queued.
pub async fn delete(pool: &PgPool, company_id: Uuid) -> Result<()> {
    let mut tx = pool.begin().await?;
    // One view of the data throughout: a row that arrives after the copying
    // below is not deleted unseen, but breaks its foreign key, so all of this
    // is undone and done again the next night.
    sqlx::query("set transaction isolation level repeatable read")
        .execute(&mut *tx)
        .await?;
    // A reopening waits here and then finds no company, or came first and
    // stops the deletion the same way.
    crate::company_closure::lock(&mut tx, company_id).await?;
    let id = Uuid::now_v7();
    sqlx::query("insert into company_deletion (id, company_id) values ($1, $2)")
        .bind(id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    for (table, parent, year) in KEPT {
        let from = match parent {
            None => format!("{table} r"),
            Some((column, parent)) => format!("{table} t join {parent} r on r.id = t.{column}"),
        };
        let row = if parent.is_some() { "t" } else { "r" };
        sqlx::query(AssertSqlSafe(format!(
            "insert into deleted_company_record (deletion_id, source, record, keep_until)
             select $2, '{table}', to_jsonb({row}), make_date({year} + 5, 12, 31)
             from {from} where r.company_id = $1"
        )))
        .bind(company_id)
        .bind(id)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("keeping {table}"))?;
    }
    let tables = deleted();
    for (table, _, hash) in DOCUMENT_COLUMNS {
        let (_, condition) = tables
            .iter()
            .find(|(t, _)| *t == table)
            .with_context(|| format!("{table} is not deleted"))?;
        sqlx::query(AssertSqlSafe(format!(
            "insert into removal_queue (kind, ref)
             select distinct 'document', encode(t.{hash}, 'hex')
             from {table} t where {condition} and t.{hash} is not null
             on conflict do nothing"
        )))
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "insert into removal_queue (kind, ref)
         select 'peppol_company', provider_company_id
         from peppol_sender where company_id = $1",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
    // One statement: foreign keys are checked when it ends, so neither the
    // order nor a circle among the tables matters, and every condition still
    // sees the rows the others delete.
    let deletes: Vec<String> = tables
        .iter()
        .enumerate()
        .map(|(n, (table, condition))| {
            format!("d{n} as (delete from \"{table}\" t where {condition})")
        })
        .collect();
    sqlx::query(AssertSqlSafe(format!(
        "with {} select 1",
        deletes.join(",\n")
    )))
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Removes what deleted companies left outside the database, and kept
/// records whose time is up. Returns how many of each, and what failed;
/// that stays queued for the next run.
pub async fn clean_up(
    pool: &PgPool,
    peppol: Option<&regnmed_gov::recommand::Recommand>,
) -> Result<(usize, u64, Vec<anyhow::Error>)> {
    let mut failed = Vec::new();
    let mut removed = 0;
    // The same bytes may be another company's document too.
    let elsewhere: Vec<String> = DOCUMENT_COLUMNS
        .iter()
        .map(|(table, _, hash)| {
            format!("exists (select 1 from {table} d where d.{hash} = decode(q.ref, 'hex'))")
        })
        .collect();
    // shortcut: a document uploaded to another company between this query and
    // its removal below, with the same bytes as a deleted one, is lost (the
    // bucket keeps the old version for 30 days). Lock on the hash in `Blobs::store` if uploads ever make that likely.
    let due: Vec<(String, String, bool)> = sqlx::query_as(AssertSqlSafe(format!(
        "select q.kind, q.ref,
                case q.kind when 'document' then {}
                     -- A customer who came back is found under the same id.
                     else exists (select 1 from peppol_sender where provider_company_id = q.ref)
                end
         from removal_queue q order by q.kind desc, q.ref",
        elsewhere.join(" or ")
    )))
    .fetch_all(pool)
    .await?;
    for (kind, reference, in_use) in due {
        let outcome = match kind.as_str() {
            _ if in_use => Ok(()),
            "document" => blobs().remove(&hex::decode(&reference)?).await,
            _ => match peppol {
                Some(provider) => provider.delete_company(&reference).await,
                None => Err(anyhow::anyhow!("no Peppol provider is configured")),
            },
        };
        match outcome.with_context(|| format!("removing {kind} {reference}")) {
            Ok(()) => {
                sqlx::query("delete from removal_queue where kind = $1 and ref = $2")
                    .bind(&kind)
                    .bind(&reference)
                    .execute(pool)
                    .await?;
                removed += usize::from(!in_use);
            }
            Err(e) => failed.push(e),
        }
    }
    let expired = sqlx::query("delete from deleted_company_record where keep_until < current_date")
        .execute(pool)
        .await?
        .rows_affected();
    Ok((removed, expired, failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The register of calls to the authorities (terms §7.1) is read from
    /// these tables, so each of them is kept.
    #[test]
    fn what_the_call_register_reads_is_kept() {
        let source = include_str!("terms.rs");
        let (_, register) = source.split_once("pub async fn authority_calls").unwrap();
        let words: Vec<&str> = register.split_whitespace().collect();
        let read: std::collections::BTreeSet<&str> = words
            .windows(2)
            .filter(|w| w[0] == "from" && accounted_tables().contains(&w[1]))
            .map(|w| w[1])
            .collect();
        assert!(
            read.contains("tax_card") && read.contains("vat_filing"),
            "{read:?}"
        );
        for table in read {
            assert!(
                KEPT.iter().any(|(t, ..)| *t == table),
                "{table} is not kept"
            );
        }
    }
}
