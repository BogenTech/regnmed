//! What waits in each client, for the firm's work queue (#419 F17).
//!
//! Counts only, computed from the same facts the client's own pages
//! read, in ONE query over all the firm's clients — the queue is opened
//! by an accountant with 10–60 clients, and a query per client per
//! figure would make it the slowest page in the portal.

use std::collections::HashMap;

use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientWork {
    /// Documents in the inbox not yet posted or rejected.
    pub inbox_waiting: i64,
    /// Bank lines without a match.
    pub bank_unmatched: i64,
    /// When the first of the client's bank consents runs out (or ran out).
    /// None without a connection, or without the add-on that uses it.
    pub bank_consent_until: Option<DateTime<Utc>>,
    /// Invoices with money left after their due date (credit notes and
    /// credited invoices are not owed).
    pub overdue_count: i64,
    pub overdue_ore: i64,
}

pub async fn client_work(pool: &PgPool, company_ids: &[Uuid]) -> Result<HashMap<Uuid, ClientWork>> {
    if company_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query(
        "with ids as (select unnest($1::uuid[]) as company_id),
         inbox as (
             select company_id, count(*) as n from inbox_document
             where company_id = any($1) and status = 'ny'
             group by company_id
         ),
         bank as (
             select s.company_id, count(*) as n
             from bank_transaction t
             join bank_statement s on s.id = t.statement_id
             where s.company_id = any($1)
               and not exists (select 1 from bank_match m where m.bank_transaction_id = t.id)
             group by s.company_id
         ),
         consent as (
             select b.company_id, min(b.valid_until) as until
             from bank_connection b
             where b.company_id = any($1) and b.ended_at is null and b.session_id is not null
               and exists (select 1 from company_addon a
                           where a.company_id = b.company_id and a.addon = 'bank'
                             and a.valid_from <= current_date
                             and (a.valid_to is null or a.valid_to > current_date))
             group by b.company_id
         ),
         open_invoice as (
             select i.company_id,
                    (e.amount_ore
                     - coalesce((select sum(m.amount_ore) from reskontro_match m
                                 where m.entry_a = e.id), 0)
                     + coalesce((select sum(m.amount_ore) from reskontro_match m
                                 where m.entry_b = e.id), 0))::bigint as remaining_ore
             from invoice i
             join entry e on e.id = i.receivable_entry_id
             -- Same derivation as the invoice list's 'overdue' status.
             left join invoice c on c.credits_invoice_id = i.id
             where i.company_id = any($1)
               and i.credits_invoice_id is null
               and c.id is null
               and i.due_date < current_date
         ),
         overdue as (
             select company_id, count(*) as n, sum(remaining_ore)::bigint as ore
             from open_invoice where remaining_ore > 0
             group by company_id
         )
         select ids.company_id,
                coalesce(inbox.n, 0) as inbox_waiting,
                coalesce(bank.n, 0) as bank_unmatched,
                consent.until as bank_consent_until,
                coalesce(overdue.n, 0) as overdue_count,
                coalesce(overdue.ore, 0) as overdue_ore
         from ids
         left join inbox on inbox.company_id = ids.company_id
         left join bank on bank.company_id = ids.company_id
         left join consent on consent.company_id = ids.company_id
         left join overdue on overdue.company_id = ids.company_id",
    )
    .bind(company_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get("company_id"),
                ClientWork {
                    inbox_waiting: r.get("inbox_waiting"),
                    bank_unmatched: r.get("bank_unmatched"),
                    bank_consent_until: r.get("bank_consent_until"),
                    overdue_count: r.get("overdue_count"),
                    overdue_ore: r.get("overdue_ore"),
                },
            )
        })
        .collect())
}
