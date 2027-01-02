//! Bank reconciliation persistence: statement import (idempotent on the
//! bank's statement id), auto-matching via the pure engine in
//! `regnmed_core::bank`, manual match/unmatch, and the reconciliation
//! status — where "unmatched" is always computed from the absence of a
//! match row, never stored state.

use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use regnmed_core::bank::{BankTx, OpenEntry, propose_matches, suggest_entries};
use regnmed_core::camt053::{Camt053Statement, Camt053Transaction};
use regnmed_core::money::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// Matching window: bank booking date vs voucher date.
const MATCH_WINDOW_DAYS: i64 = 5;

#[derive(Debug)]
pub struct ImportSummary {
    pub statement_id: Uuid,
    /// Lines imported.
    pub transactions: usize,
    /// Lines already on the account, from another file or the bank connection.
    pub skipped: usize,
    pub auto_matched: usize,
}

/// Imports a parsed camt.053 statement for a company's bank account and
/// auto-matches its transactions against open ledger entries.
pub async fn import_statement(
    pool: &PgPool,
    company_id: Uuid,
    account_number: &str,
    statement: &Camt053Statement,
    imported_by: &str,
) -> Result<ImportSummary> {
    ensure!(
        !statement.statement_ref.is_empty(),
        "statement has no id (Stmt/Id)"
    );
    let account_id: Uuid =
        sqlx::query("select id from account where company_id = $1 and number = $2 and active")
            .bind(company_id)
            .bind(account_number)
            .fetch_optional(pool)
            .await?
            .with_context(|| format!("no active account {account_number} for this company"))?
            .get("id");

    let mut tx = pool.begin().await?;
    // A line already on the account — same day, same amount, from another file
    // or the bank connection — is skipped one for one, so an overlapping export
    // or a file covering fetched days does not count a payment twice. The bank
    // connection applies the same rule the other way (`bank_feed::record_fetch`).
    // shortcut: two imports of the same account at the same moment can both
    // miss each other's lines; lock the account if that is ever seen.
    let dates: Vec<NaiveDate> = statement
        .transactions
        .iter()
        .map(|t| t.booking_date)
        .collect();
    let mut on_account: std::collections::HashMap<(NaiveDate, i64), i64> = sqlx::query(
        "select t.booking_date, t.amount_ore, count(*) n
         from bank_transaction t join bank_statement s on s.id = t.statement_id
         where s.account_id = $1 and t.booking_date = any($2)
         group by t.booking_date, t.amount_ore",
    )
    .bind(account_id)
    .bind(&dates)
    .fetch_all(&mut *tx)
    .await?
    .iter()
    .map(|r| ((r.get("booking_date"), r.get("amount_ore")), r.get("n")))
    .collect();
    let new: Vec<Camt053Transaction> = statement
        .transactions
        .iter()
        .filter(
            |t| match on_account.get_mut(&(t.booking_date, t.amount_ore)) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    false
                }
                _ => true,
            },
        )
        .map(|t| Camt053Transaction {
            booking_date: t.booking_date,
            amount_ore: t.amount_ore,
            description: t.description.clone(),
            reference: t.reference.clone(),
        })
        .collect();
    let skipped = statement.transactions.len() - new.len();
    let filtered = Camt053Statement {
        statement_ref: statement.statement_ref.clone(),
        iban: statement.iban.clone(),
        from_date: statement.from_date,
        to_date: statement.to_date,
        opening_ore: statement.opening_ore,
        closing_ore: statement.closing_ore,
        transactions: new,
    };
    let statement_id =
        insert_statement_in(&mut tx, company_id, account_id, &filtered, imported_by).await?;
    tx.commit().await?;

    let auto_matched = auto_match(pool, company_id, account_id, imported_by).await?;
    Ok(ImportSummary {
        statement_id,
        transactions: filtered.transactions.len(),
        skipped,
        auto_matched,
    })
}

/// The statement and its lines, in the caller's transaction. Used by the file
/// import above and by the bank feed, which writes its dedupe rows in the
/// same transaction (`bank_feed`).
pub(crate) async fn insert_statement_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    account_id: Uuid,
    statement: &Camt053Statement,
    imported_by: &str,
) -> Result<Uuid> {
    let statement_id = Uuid::now_v7();
    let inserted = sqlx::query(
        "insert into bank_statement (id, company_id, account_id, statement_ref, iban,
                                     from_date, to_date, opening_ore, closing_ore, imported_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         on conflict (company_id, statement_ref) do nothing",
    )
    .bind(statement_id)
    .bind(company_id)
    .bind(account_id)
    .bind(&statement.statement_ref)
    .bind(&statement.iban)
    .bind(statement.from_date)
    .bind(statement.to_date)
    .bind(statement.opening_ore)
    .bind(statement.closing_ore)
    .bind(imported_by)
    .execute(&mut **tx)
    .await?;
    ensure!(
        inserted.rows_affected() == 1,
        "statement {} is already imported",
        statement.statement_ref
    );

    for transaction in &statement.transactions {
        sqlx::query(
            "insert into bank_transaction (id, statement_id, booking_date, amount_ore,
                                           description, reference)
             values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(statement_id)
        .bind(transaction.booking_date)
        .bind(transaction.amount_ore)
        .bind(&transaction.description)
        .bind(&transaction.reference)
        .execute(&mut **tx)
        .await?;
    }
    Ok(statement_id)
}

/// Runs the matching engine over everything currently unmatched on the
/// account and records the proposals as 'auto' matches.
/// Matches ONE ledger entry against the account's unmatched bank lines,
/// with the import's rule (equal amount, nearest date in the window, ties
/// left to a human). For a posting made after its statement arrived — a
/// card receipt — without touching anything else on the account.
pub(crate) async fn match_entry(
    pool: &PgPool,
    company_id: Uuid,
    account_id: Uuid,
    entry_id: Uuid,
    matched_by: &str,
) -> Result<bool> {
    let bank_txs: Vec<BankTx> = unmatched_bank_rows(pool, company_id, Some(account_id))
        .await?
        .into_iter()
        .map(|r| BankTx {
            id: r.id,
            booking_date: r.booking_date,
            amount_ore: r.amount_ore,
        })
        .collect();
    let entry = sqlx::query(
        "select v.voucher_date, e.amount_ore from entry e join voucher v on v.id = e.voucher_id
         where e.id = $1 and v.company_id = $2 and e.account_id = $3
           and not exists (select 1 from bank_match m where m.entry_id = e.id)",
    )
    .bind(entry_id)
    .bind(company_id)
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    let Some(entry) = entry else {
        return Ok(false);
    };
    let entries = [OpenEntry {
        entry_id,
        date: entry.get("voucher_date"),
        amount_ore: entry.get("amount_ore"),
    }];
    let Some(proposal) = propose_matches(&bank_txs, &entries, MATCH_WINDOW_DAYS)
        .into_iter()
        .next()
    else {
        return Ok(false);
    };
    sqlx::query(
        "insert into bank_match (bank_transaction_id, entry_id, method, matched_by)
         values ($1, $2, 'auto', $3)",
    )
    .bind(proposal.bank_tx_id)
    .bind(proposal.entry_id)
    .bind(matched_by)
    .execute(pool)
    .await?;
    Ok(true)
}

pub(crate) async fn auto_match(
    pool: &PgPool,
    company_id: Uuid,
    account_id: Uuid,
    matched_by: &str,
) -> Result<usize> {
    let bank_txs: Vec<BankTx> = unmatched_bank_rows(pool, company_id, Some(account_id))
        .await?
        .into_iter()
        .map(|r| BankTx {
            id: r.id,
            booking_date: r.booking_date,
            amount_ore: r.amount_ore,
        })
        .collect();

    let entries: Vec<OpenEntry> = sqlx::query(
        "select e.id, v.voucher_date, e.amount_ore
         from entry e
         join voucher v on v.id = e.voucher_id
         where v.company_id = $1 and e.account_id = $2
           and not exists (select 1 from bank_match m where m.entry_id = e.id)",
    )
    .bind(company_id)
    .bind(account_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| OpenEntry {
        entry_id: r.get("id"),
        date: r.get("voucher_date"),
        amount_ore: r.get("amount_ore"),
    })
    .collect();

    let proposals = propose_matches(&bank_txs, &entries, MATCH_WINDOW_DAYS);
    for proposal in &proposals {
        sqlx::query(
            "insert into bank_match (bank_transaction_id, entry_id, method, matched_by)
             values ($1, $2, 'auto', $3)",
        )
        .bind(proposal.bank_tx_id)
        .bind(proposal.entry_id)
        .bind(matched_by)
        .execute(pool)
        .await?;
    }
    Ok(proposals.len())
}

/// Manual match, guarded: both sides must belong to the company (and the
/// entry to the same account as the bank transaction's statement), and
/// the amounts must be EQUAL — a 45 kr fee is never reconciled against a
/// 4 367 kr payment, however the dropdown was left. The unique
/// constraints reject double-matching.
pub async fn manual_match(
    pool: &PgPool,
    company_id: Uuid,
    bank_transaction_id: Uuid,
    entry_id: Uuid,
    matched_by: &str,
) -> Result<()> {
    let valid: bool = sqlx::query_scalar(
        "select exists (
             select 1
             from bank_transaction t
             join bank_statement s on s.id = t.statement_id
             join entry e on e.id = $3 and e.account_id = s.account_id
             join voucher v on v.id = e.voucher_id and v.company_id = s.company_id
             where t.id = $2 and s.company_id = $1
         )",
    )
    .bind(company_id)
    .bind(bank_transaction_id)
    .bind(entry_id)
    .fetch_one(pool)
    .await?;
    ensure!(
        valid,
        "bank transaction and entry must belong to the same company and bank account"
    );
    let (bank_ore, entry_ore): (i64, i64) = sqlx::query_as(
        "select t.amount_ore, e.amount_ore from bank_transaction t, entry e
         where t.id = $1 and e.id = $2",
    )
    .bind(bank_transaction_id)
    .bind(entry_id)
    .fetch_one(pool)
    .await?;
    ensure!(
        bank_ore == entry_ore,
        "beløpene er ulike (bank {}, hovedbok {}) — bare like beløp kan kobles",
        Ore(bank_ore),
        Ore(entry_ore)
    );

    sqlx::query(
        "insert into bank_match (bank_transaction_id, entry_id, method, matched_by)
         values ($1, $2, 'manual', $3)",
    )
    .bind(bank_transaction_id)
    .bind(entry_id)
    .bind(matched_by)
    .execute(pool)
    .await
    .context("en av postene er allerede koblet — fjern den koblingen først")?;
    Ok(())
}

pub async fn unmatch(pool: &PgPool, company_id: Uuid, bank_transaction_id: Uuid) -> Result<()> {
    let removed = sqlx::query(
        "delete from bank_match m
         using bank_transaction t, bank_statement s
         where m.bank_transaction_id = $2
           and t.id = m.bank_transaction_id
           and s.id = t.statement_id and s.company_id = $1",
    )
    .bind(company_id)
    .bind(bank_transaction_id)
    .execute(pool)
    .await?;
    ensure!(removed.rows_affected() == 1, "no such match");
    Ok(())
}

#[derive(Debug)]
pub struct UnmatchedBankRow {
    pub id: Uuid,
    pub booking_date: NaiveDate,
    pub amount_ore: i64,
    pub description: String,
    pub reference: Option<String>,
}

pub(crate) async fn unmatched_bank_rows(
    pool: &PgPool,
    company_id: Uuid,
    account_id: Option<Uuid>,
) -> Result<Vec<UnmatchedBankRow>> {
    let rows = sqlx::query(
        "select t.id, t.booking_date, t.amount_ore, t.description, t.reference
         from bank_transaction t
         join bank_statement s on s.id = t.statement_id
         where s.company_id = $1
           and ($2::uuid is null or s.account_id = $2)
           and not exists (select 1 from bank_match m where m.bank_transaction_id = t.id)
         order by t.booking_date, t.amount_ore",
    )
    .bind(company_id)
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| UnmatchedBankRow {
            id: r.get("id"),
            booking_date: r.get("booking_date"),
            amount_ore: r.get("amount_ore"),
            description: r.get("description"),
            reference: r.get("reference"),
        })
        .collect())
}

#[derive(Debug, Clone)]
pub struct UnmatchedEntryRow {
    pub entry_id: Uuid,
    pub voucher_date: NaiveDate,
    pub voucher_label: String,
    pub amount_ore: i64,
    pub description: Option<String>,
}

#[derive(Debug)]
pub struct StatementRow {
    pub id: Uuid,
    pub statement_ref: String,
    pub from_date: Option<NaiveDate>,
    pub to_date: Option<NaiveDate>,
    pub closing_ore: Option<i64>,
    pub transactions: i64,
    pub imported_by: String,
    pub imported_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug)]
pub struct MatchedRow {
    pub bank_transaction_id: Uuid,
    pub booking_date: NaiveDate,
    pub amount_ore: i64,
    pub description: String,
    pub voucher_label: String,
    pub method: String,
}

/// An open invoice a bank line's KID points at.
#[derive(Debug, Clone)]
pub struct KidInvoice {
    pub invoice_id: Uuid,
    pub invoice_no: i64,
    pub party_name: String,
    pub remaining_ore: i64,
}

/// The KID as an invoice carries it. Banks and CSV exports sometimes
/// space it out, but a reference with anything else in it ("Faktura 12")
/// is free text, not a KID, and is never read as one. A MOD11 KID may end
/// in `-` (remainder 1), and the dash is part of the stored KID.
pub(crate) fn kid_digits(reference: &str) -> Option<String> {
    let trimmed = reference.trim_end();
    let (body, dash) = match trimmed.strip_suffix('-') {
        Some(body) => (body, "-"),
        None => (trimmed, ""),
    };
    if !body
        .chars()
        .all(|c| c.is_ascii_digit() || c.is_whitespace())
    {
        return None;
    }
    let digits: String = body.chars().filter(char::is_ascii_digit).collect();
    let kid = format!("{digits}{dash}");
    (digits.len() >= 2 - dash.len() && kid.len() <= 25).then_some(kid)
}

#[cfg(test)]
mod kid_tests {
    #[test]
    fn only_a_pure_number_reads_as_a_kid() {
        assert_eq!(
            super::kid_digits("1234 5678 9").as_deref(),
            Some("123456789")
        );
        assert_eq!(super::kid_digits("Faktura 12"), None);
        assert_eq!(super::kid_digits("7"), None);
        assert_eq!(super::kid_digits("00042 6-").as_deref(), Some("000426-"));
        assert_eq!(super::kid_digits("-"), None);
        assert_eq!(super::kid_digits("12-3"), None);
    }
}

/// Open NOK invoices by KID, for payments in: the KID is the customer's
/// own statement of what they paid, so it is the one signal good enough
/// to offer a one-step settlement. Credit notes and currency invoices
/// are left out (a currency payment needs its kursdifferanse).
async fn invoices_by_kid(
    pool: &PgPool,
    company_id: Uuid,
    unmatched: &[UnmatchedBankRow],
) -> Result<Vec<Option<KidInvoice>>> {
    let kids: Vec<String> = unmatched
        .iter()
        .filter(|t| t.amount_ore > 0)
        .filter_map(|t| t.reference.as_deref().and_then(kid_digits))
        .collect();
    if kids.is_empty() {
        return Ok(vec![None; unmatched.len()]);
    }
    let rows = sqlx::query(
        "select i.id, i.invoice_no, i.kid, p.name as party_name,
                (e.amount_ore
                 - coalesce((select sum(m.amount_ore) from reskontro_match m
                             where m.entry_a = e.id), 0)
                 + coalesce((select sum(m.amount_ore) from reskontro_match m
                             where m.entry_b = e.id), 0))::bigint as remaining_ore
         from invoice i
         join party p on p.id = i.party_id
         join entry e on e.id = i.receivable_entry_id
         where i.company_id = $1 and i.kid = any($2)
           and i.credits_invoice_id is null and i.valuta is null",
    )
    .bind(company_id)
    .bind(&kids)
    .fetch_all(pool)
    .await?;
    Ok(unmatched
        .iter()
        .map(|t| {
            let kid = t.reference.as_deref().and_then(kid_digits)?;
            let mut hits = rows
                .iter()
                .filter(|r| r.get::<Option<String>, _>("kid").as_deref() == Some(kid.as_str()));
            let hit = hits.next()?;
            // Two invoices with one KID is not a signal at all.
            if hits.next().is_some() {
                return None;
            }
            let remaining: i64 = hit.get("remaining_ore");
            (t.amount_ore > 0 && t.amount_ore <= remaining).then(|| KidInvoice {
                invoice_id: hit.get("id"),
                invoice_no: hit.get("invoice_no"),
                party_name: hit.get("party_name"),
                remaining_ore: remaining,
            })
        })
        .collect())
}

#[derive(Debug)]
pub struct ReconciliationStatus {
    pub account_number: String,
    pub ledger_balance_ore: i64,
    /// The ledger on the latest statement's end date — the number the
    /// bank's closing balance is compared with. Today's balance would
    /// include everything posted after the statement.
    pub ledger_at_statement_ore: Option<i64>,
    pub statement_closing_ore: Option<i64>,
    pub statement_to_date: Option<NaiveDate>,
    pub matched_count: i64,
    pub unmatched_bank: Vec<UnmatchedBankRow>,
    /// Per unmatched bank transaction, in the same order: open entries
    /// with exactly its amount, nearest date first (at most three).
    pub suggestions: Vec<Vec<UnmatchedEntryRow>>,
    /// Per unmatched bank transaction, in the same order: the open
    /// invoice whose KID the payment carries, when it can take the whole
    /// amount — settled in one step by [`settle_invoice_from_bank_line`].
    pub invoice_suggestions: Vec<Option<KidInvoice>>,
    /// Open entries WITHIN the statements' period (a month either side):
    /// postings the bank has not shown yet. History before the first
    /// statement is not reconciliation work and is left out.
    pub unmatched_entries: Vec<UnmatchedEntryRow>,
    pub statements: Vec<StatementRow>,
    /// The latest matches, newest bank date first — where a wrong
    /// pairing is undone.
    pub recent_matches: Vec<MatchedRow>,
}

/// The company's bank accounts: active 19xx accounts in its chart, with
/// what the reconciliation page needs to pick one.
#[derive(Debug)]
pub struct BankAccountRow {
    pub number: String,
    pub name: String,
    pub balance_ore: i64,
    pub last_statement_to: Option<NaiveDate>,
    pub unmatched_bank: i64,
}

pub async fn bank_accounts(pool: &PgPool, company_id: Uuid) -> Result<Vec<BankAccountRow>> {
    let rows = sqlx::query(
        "select a.number, a.name,
                coalesce((select sum(e.amount_ore) from entry e where e.account_id = a.id), 0)::bigint as balance,
                (select max(s.to_date) from bank_statement s where s.account_id = a.id) as last_to,
                (select count(*) from bank_transaction t
                   join bank_statement s on s.id = t.statement_id
                  where s.account_id = a.id
                    and not exists (select 1 from bank_match m where m.bank_transaction_id = t.id)) as unmatched
         from account a
         where a.company_id = $1 and a.active
           and (a.number like '19%'
                -- A company card's account, also a credit card's in class 2:
                -- its statement is reconciled like any bank's.
                or exists (select 1 from company_card c where c.account_id = a.id and c.active))
         order by a.number",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| BankAccountRow {
            number: r.get("number"),
            name: r.get("name"),
            balance_ore: r.get("balance"),
            last_statement_to: r.get("last_to"),
            unmatched_bank: r.get("unmatched"),
        })
        .collect())
}

fn entry_row(r: &sqlx::postgres::PgRow) -> UnmatchedEntryRow {
    UnmatchedEntryRow {
        entry_id: r.get("id"),
        voucher_date: r.get("voucher_date"),
        voucher_label: format!(
            "{}-{}",
            r.get::<i32, _>("fiscal_year"),
            r.get::<i64, _>("voucher_number")
        ),
        amount_ore: r.get("amount_ore"),
        description: r.get("description"),
    }
}

async fn account_id_of(pool: &PgPool, company_id: Uuid, account_number: &str) -> Result<Uuid> {
    Ok(
        sqlx::query("select id from account where company_id = $1 and number = $2")
            .bind(company_id)
            .bind(account_number)
            .fetch_optional(pool)
            .await?
            .with_context(|| format!("kontoen {account_number} finnes ikke i kontoplanen"))?
            .get("id"),
    )
}

pub async fn reconciliation_status(
    pool: &PgPool,
    company_id: Uuid,
    account_number: &str,
) -> Result<ReconciliationStatus> {
    let account_id = account_id_of(pool, company_id, account_number).await?;

    // Round one: everything that only needs the account, side by side.
    let balance = async {
        let v: i64 = sqlx::query_scalar(
            "select coalesce(sum(amount_ore), 0)::bigint from entry where account_id = $1",
        )
        .bind(account_id)
        .fetch_one(pool)
        .await?;
        anyhow::Ok(v)
    };
    let latest = async {
        let v = sqlx::query(
            "select closing_ore, to_date from bank_statement
             where company_id = $1 and account_id = $2
             order by to_date desc nulls last limit 1",
        )
        .bind(company_id)
        .bind(account_id)
        .fetch_optional(pool)
        .await?;
        anyhow::Ok(v)
    };
    let matched = async {
        let v: i64 = sqlx::query_scalar(
            "select count(*) from bank_match m
             join bank_transaction t on t.id = m.bank_transaction_id
             join bank_statement s on s.id = t.statement_id
             where s.company_id = $1 and s.account_id = $2",
        )
        .bind(company_id)
        .bind(account_id)
        .fetch_one(pool)
        .await?;
        anyhow::Ok(v)
    };
    // The period the statements cover, from their declared dates or, for
    // a CSV without them, from the transactions themselves.
    let period = async {
        let v: (Option<NaiveDate>, Option<NaiveDate>) = sqlx::query_as(
            "select least(min(s.from_date), min(t.booking_date)), greatest(max(s.to_date), max(t.booking_date))
             from bank_statement s left join bank_transaction t on t.statement_id = s.id
             where s.company_id = $1 and s.account_id = $2",
        )
        .bind(company_id)
        .bind(account_id)
        .fetch_one(pool)
        .await?;
        anyhow::Ok(v)
    };
    let statements = async {
        let rows = sqlx::query(
            "select s.id, s.statement_ref, s.from_date, s.to_date, s.closing_ore, s.imported_by,
                    s.created_at, (select count(*) from bank_transaction t where t.statement_id = s.id) as n
             from bank_statement s
             where s.company_id = $1 and s.account_id = $2
             order by s.to_date desc nulls last, s.created_at desc",
        )
        .bind(company_id)
        .bind(account_id)
        .fetch_all(pool)
        .await?;
        anyhow::Ok(
            rows.iter()
                .map(|r| StatementRow {
                    id: r.get("id"),
                    statement_ref: r.get("statement_ref"),
                    from_date: r.get("from_date"),
                    to_date: r.get("to_date"),
                    closing_ore: r.get("closing_ore"),
                    transactions: r.get("n"),
                    imported_by: r.get("imported_by"),
                    imported_at: r.get("created_at"),
                })
                .collect::<Vec<_>>(),
        )
    };
    let recent = async {
        let rows = sqlx::query(
            "select t.id, t.booking_date, t.amount_ore, t.description, m.method,
                    v.fiscal_year, v.voucher_number
             from bank_match m
             join bank_transaction t on t.id = m.bank_transaction_id
             join bank_statement s on s.id = t.statement_id
             join entry e on e.id = m.entry_id
             join voucher v on v.id = e.voucher_id
             where s.company_id = $1 and s.account_id = $2
             order by t.booking_date desc, t.id
             limit 50",
        )
        .bind(company_id)
        .bind(account_id)
        .fetch_all(pool)
        .await?;
        anyhow::Ok(
            rows.iter()
                .map(|r| MatchedRow {
                    bank_transaction_id: r.get("id"),
                    booking_date: r.get("booking_date"),
                    amount_ore: r.get("amount_ore"),
                    description: r.get("description"),
                    voucher_label: format!(
                        "{}-{}",
                        r.get::<i32, _>("fiscal_year"),
                        r.get::<i64, _>("voucher_number")
                    ),
                    method: r.get("method"),
                })
                .collect::<Vec<_>>(),
        )
    };
    let (
        ledger_balance_ore,
        latest,
        matched_count,
        unmatched_bank,
        (period_from, period_to),
        statements,
        recent_matches,
    ) = tokio::try_join!(
        balance,
        latest,
        matched,
        unmatched_bank_rows(pool, company_id, Some(account_id)),
        period,
        statements,
        recent
    )?;
    let statement_to_date: Option<NaiveDate> = latest.as_ref().and_then(|r| r.get("to_date"));

    // Round two: what depends on round one, again side by side.
    let ledger_at = async {
        match statement_to_date {
            Some(to) => {
                let v: i64 = sqlx::query_scalar(
                    "select coalesce(sum(e.amount_ore), 0)::bigint
                     from entry e join voucher v on v.id = e.voucher_id
                     where e.account_id = $1 and v.voucher_date <= $2",
                )
                .bind(account_id)
                .bind(to)
                .fetch_one(pool)
                .await?;
                anyhow::Ok(Some(v))
            }
            None => anyhow::Ok(None),
        }
    };
    let in_period = async {
        match (period_from, period_to) {
            (Some(from), Some(to)) => {
                let rows = sqlx::query(
                    "select e.id, v.voucher_date, v.fiscal_year, v.voucher_number,
                            e.amount_ore, coalesce(e.description, v.description) as description
                     from entry e
                     join voucher v on v.id = e.voucher_id
                     where v.company_id = $1 and e.account_id = $2
                       and v.voucher_date between $3::date - 31 and $4::date + 31
                       and not exists (select 1 from bank_match m where m.entry_id = e.id)
                     order by v.voucher_date, v.voucher_number",
                )
                .bind(company_id)
                .bind(account_id)
                .bind(from)
                .bind(to)
                .fetch_all(pool)
                .await?;
                anyhow::Ok(rows.iter().map(entry_row).collect::<Vec<_>>())
            }
            _ => anyhow::Ok(Vec::new()),
        }
    };
    // Suggestions look at EVERY open entry with the right amount — a
    // posting dated far from the bank date is still the right one if it
    // is the only one — but only those amounts are fetched.
    let amounts: Vec<i64> = unmatched_bank.iter().map(|t| t.amount_ore).collect();
    let with_amounts = async {
        let rows = sqlx::query(
            "select e.id, v.voucher_date, v.fiscal_year, v.voucher_number,
                    e.amount_ore, coalesce(e.description, v.description) as description
             from entry e
             join voucher v on v.id = e.voucher_id
             where v.company_id = $1 and e.account_id = $2 and e.amount_ore = any($3)
               and not exists (select 1 from bank_match m where m.entry_id = e.id)",
        )
        .bind(company_id)
        .bind(account_id)
        .bind(&amounts)
        .fetch_all(pool)
        .await?;
        anyhow::Ok(rows.iter().map(entry_row).collect::<Vec<_>>())
    };
    let (ledger_at_statement_ore, unmatched_entries, candidates, invoice_suggestions) = tokio::try_join!(
        ledger_at,
        in_period,
        with_amounts,
        invoices_by_kid(pool, company_id, &unmatched_bank)
    )?;

    let open: Vec<OpenEntry> = candidates
        .iter()
        .map(|c| OpenEntry {
            entry_id: c.entry_id,
            date: c.voucher_date,
            amount_ore: c.amount_ore,
        })
        .collect();
    let txs: Vec<BankTx> = unmatched_bank
        .iter()
        .map(|t| BankTx {
            id: t.id,
            booking_date: t.booking_date,
            amount_ore: t.amount_ore,
        })
        .collect();
    let suggestions = suggest_entries(&txs, &open, 3)
        .into_iter()
        .map(|picked| {
            picked
                .into_iter()
                .filter_map(|o| {
                    candidates
                        .iter()
                        .find(|c| c.entry_id == o.entry_id)
                        .cloned()
                })
                .collect()
        })
        .collect();

    Ok(ReconciliationStatus {
        account_number: account_number.to_string(),
        ledger_balance_ore,
        ledger_at_statement_ore,
        // CSV statements carry no balances — absent, never zero.
        statement_closing_ore: latest.as_ref().and_then(|r| r.get("closing_ore")),
        statement_to_date,
        matched_count,
        unmatched_bank,
        suggestions,
        invoice_suggestions,
        unmatched_entries,
        statements,
        recent_matches,
    })
}

/// Open entries on the bank account matching a free search — voucher
/// number ("2026-14"), text, or amount in kroner — for the bank line the
/// suggestions did not cover. At most 20, newest first.
pub async fn search_open_entries(
    pool: &PgPool,
    company_id: Uuid,
    account_number: &str,
    query: &str,
) -> Result<Vec<UnmatchedEntryRow>> {
    let account_id = account_id_of(pool, company_id, account_number).await?;
    let q = query.trim();
    let as_ore = regnmed_core::money::parse_kroner(q);
    let rows = sqlx::query(
        "select e.id, v.voucher_date, v.fiscal_year, v.voucher_number,
                e.amount_ore, coalesce(e.description, v.description) as description
         from entry e
         join voucher v on v.id = e.voucher_id
         where v.company_id = $1 and e.account_id = $2
           and not exists (select 1 from bank_match m where m.entry_id = e.id)
           and ($3 = ''
                or (v.fiscal_year || '-' || v.voucher_number) = $3
                or coalesce(e.description, v.description) ilike '%' || $5 || '%' escape '\\'
                or ($4::bigint is not null and abs(e.amount_ore) = abs($4)))
         order by v.voucher_date desc, v.voucher_number desc
         limit 20",
    )
    .bind(company_id)
    .bind(account_id)
    .bind(q)
    .bind(as_ore)
    // Typed text is text: % and _ must not act as wildcards.
    .bind(
        q.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_"),
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(entry_row).collect())
}

/// What one part of a bank line is posted against.
pub enum BankLineTarget {
    Account(String),
    /// An issued invoice the money pays, in full or in part.
    Invoice(Uuid),
}

/// One counter side of a bank line. The amount has the bank line's sign:
/// positive is money in. `None` is the whole line.
pub struct BankLinePart {
    pub target: BankLineTarget,
    pub amount_ore: Option<i64>,
    pub vat_code: Option<String>,
    /// The day this part belongs to, when it is earlier than the bank's: a
    /// sale from before New Year that is paid out after it.
    pub date: Option<NaiveDate>,
}

/// Where money the bank has not paid out yet stands: "Andre kortsiktige
/// krav/fordringer", the account the card rail already uses.
const IN_TRANSIT: &str = "1570";

/// One line of an imported statement: its amount, booking date and the bank's text.
pub async fn bank_line(
    pool: &PgPool,
    company_id: Uuid,
    bank_transaction_id: Uuid,
) -> Result<Option<(i64, NaiveDate, String)>> {
    Ok(sqlx::query_as(
        "select t.amount_ore, t.booking_date, concat_ws(' ', t.description, t.reference)
         from bank_transaction t
         join bank_statement s on s.id = t.statement_id
         where t.id = $1 and s.company_id = $2",
    )
    .bind(bank_transaction_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?)
}

/// A bank line with no posting behind it — a fee, interest, a card
/// charge — posted straight from the statement and matched in the SAME
/// transaction: bank account against each part's account, dated the bank
/// booking date, the statement line as its documentation. The parts must
/// add up to the line: a payout of 970 is sales of 1000 and a fee of −30.
///
/// A part can also be an issued invoice: one payment for several invoices,
/// or a payout of invoiced sales. It is posted to the receivable with the
/// customer as party and matched there, under the same rules as
/// [`crate::register_invoice_payment`].
///
/// A part with an earlier date is posted on that day, in a voucher of its
/// own against [`IN_TRANSIT`], which the bank line then closes: sales belong
/// to the VAT period and year they were made in. Returns the bank line's
/// voucher and the earlier ones, all from the same transaction.
pub async fn post_from_bank_line(
    pool: &PgPool,
    company_id: Uuid,
    bank_transaction_id: Uuid,
    parts: &[BankLinePart],
    description: &str,
    created_by: &str,
) -> Result<(
    crate::ledger::PostedVoucher,
    Vec<crate::ledger::PostedVoucher>,
)> {
    let mut tx = pool.begin().await?;
    let line = sqlx::query(
        "select t.booking_date, t.amount_ore, t.description, s.statement_ref, a.number as bank_account
         from bank_transaction t
         join bank_statement s on s.id = t.statement_id
         join account a on a.id = s.account_id
         where t.id = $1 and s.company_id = $2
         for update of t",
    )
    .bind(bank_transaction_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("no such bank transaction")?;
    let already: bool = sqlx::query_scalar(
        "select exists (select 1 from bank_match where bank_transaction_id = $1)",
    )
    .bind(bank_transaction_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(!already, "banklinjen er allerede koblet");
    let amount: i64 = line.get("amount_ore");
    let bank_account: String = line.get("bank_account");
    ensure!(!parts.is_empty(), "velg en konto å føre banklinjen mot");
    ensure!(
        parts
            .iter()
            .all(|p| !matches!(&p.target, BankLineTarget::Account(a) if *a == bank_account)),
        "motkontoen kan ikke være bankkontoen selv"
    );
    ensure!(
        parts.iter().all(|p| p.amount_ore != Some(0)),
        "hver linje må ha et beløp"
    );
    let sum: i128 = parts
        .iter()
        .map(|p| i128::from(p.amount_ore.unwrap_or(amount)))
        .sum();
    ensure!(
        sum == i128::from(amount),
        "linjene summerer til {} kr, men banklinjen er {} kr",
        i64::try_from(sum).map_or_else(|_| "for mye".into(), |s| Ore(s).to_string()),
        Ore(amount)
    );
    let invoices: Vec<Uuid> = parts
        .iter()
        .filter_map(|p| match p.target {
            BankLineTarget::Invoice(id) => Some(id),
            BankLineTarget::Account(_) => None,
        })
        .collect();
    // The open amount is checked per part, so twice would pass twice.
    ensure!(
        invoices.iter().collect::<HashSet<_>>().len() == invoices.len(),
        "samme faktura står på flere linjer"
    );
    // Every customer's lock up front, in one order, so two payments naming
    // the same customers in opposite order cannot deadlock.
    sqlx::query(
        "select pg_advisory_xact_lock(hashtextextended(party_id::text, 0))
         from (select distinct party_id from invoice
               where company_id = $1 and id = any($2) order by party_id) p",
    )
    .bind(company_id)
    .bind(&invoices)
    .execute(&mut *tx)
    .await?;
    let bank_text: String = line.get("description");
    let text = if description.trim().is_empty() {
        bank_text.clone()
    } else {
        description.trim().to_string()
    };
    let entry = |account: &str, ore: i64, note: Option<String>| EntryDraft {
        account_number: account.to_string(),
        amount: Ore(ore),
        vat_code: None,
        description: note,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    };
    let mut draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: line.get("booking_date"),
        description: if text.is_empty() {
            "Fra kontoutskrift".into()
        } else {
            text
        },
        reverses: None,
        entries: vec![entry(
            &bank_account,
            amount,
            // The statement row is the documentation (bank_statement
            // and bank_transaction are insert-only and kept), so the
            // voucher names it: statement, booking date, amount, text.
            Some(format!(
                "Kontoutskrift {}, bokført {} {}: {bank_text}",
                line.get::<String, _>("statement_ref"),
                line.get::<NaiveDate, _>("booking_date").format("%d.%m.%Y"),
                Ore(amount)
            )),
        )],
    };
    // The counter side, VAT split out at the rate on the part's date
    // when a code is given (#98): money out deducts input VAT, money in
    // charges output VAT. Registration is checked by the posting itself.
    let booking_date: NaiveDate = line.get("booking_date");
    let rates = crate::vat::load_vat_rates(pool).await?;
    let mut paid = Vec::new();
    let mut earlier: BTreeMap<NaiveDate, (Vec<EntryDraft>, i64)> = BTreeMap::new();
    for part in parts {
        let gross = part.amount_ore.unwrap_or(amount);
        let date = part.date.unwrap_or(booking_date);
        ensure!(
            date <= booking_date,
            "datoen {} er etter at pengene kom i banken {}",
            crate::period::display_date(date),
            crate::period::display_date(booking_date)
        );
        let account = match &part.target {
            BankLineTarget::Account(account) => account,
            BankLineTarget::Invoice(id) => {
                ensure!(
                    part.vat_code.is_none(),
                    "en innbetaling på faktura har ingen mva-kode, mvaen er ført med fakturaen"
                );
                ensure!(
                    date == booking_date,
                    "en innbetaling på faktura føres den dagen pengene kom i banken"
                );
                let invoice = crate::invoice::check_invoice_payment(
                    &mut tx, company_id, *id, gross, None, false,
                )
                .await?;
                let mut counter = entry(
                    &invoice.receivable_account,
                    -gross,
                    Some(format!("Innbetaling faktura {}", invoice.invoice_no)),
                );
                counter.party_no = Some(invoice.party_no);
                // Lines are numbered from 1 in draft order.
                paid.push((
                    draft.entries.len() as i32 + 1,
                    invoice.receivable_entry,
                    gross,
                ));
                draft.entries.push(counter);
                continue;
            }
        };
        crate::subledger::ensure_standard_account(&mut tx, company_id, account).await?;
        let (net, vat, vat_account) = match part.vat_code.as_deref() {
            Some(code) => {
                let direction = regnmed_core::vat::direction(code);
                let vat_account = match direction {
                    regnmed_core::vat::Direction::Input => "2710",
                    regnmed_core::vat::Direction::Output => "2700",
                    regnmed_core::vat::Direction::None => "",
                    _ => anyhow::bail!("mva-kode {code} kan ikke brukes på en banklinje"),
                };
                ensure!(
                    (direction != regnmed_core::vat::Direction::Input || gross < 0)
                        // More refunds than sales is a negative sale.
                        && (direction != regnmed_core::vat::Direction::Output
                            || gross > 0
                            || account.starts_with('3')),
                    "mva-kode {code} passer ikke med retningen på beløpet"
                );
                let rate_class: String =
                    sqlx::query_scalar("select rate_class from vat_code where code = $1")
                        .bind(code)
                        .fetch_optional(&mut *tx)
                        .await?
                        .with_context(|| format!("ukjent mva-kode {code}"))?;
                let rate_bp = regnmed_core::vat::rate_on(&rates, &rate_class, date)
                    .with_context(|| format!("ingen mva-sats for kode {code} {date}"))?;
                let (net, vat) = regnmed_core::vat::split_gross(-gross, rate_bp);
                (net, vat, vat_account)
            }
            None => (-gross, 0, ""),
        };
        let mut counter = entry(account, net, None);
        counter.vat_code = part.vat_code.clone();
        let entries = if date == booking_date {
            &mut draft.entries
        } else {
            let (entries, sum) = earlier.entry(date).or_default();
            *sum += gross;
            entries
        };
        entries.push(counter);
        if vat != 0 {
            entries.push(entry(vat_account, vat, None));
        }
    }
    let mut earlier_vouchers = Vec::new();
    for (date, (mut entries, sum)) in earlier {
        crate::subledger::ensure_standard_account(&mut tx, company_id, IN_TRANSIT).await?;
        if sum != 0 {
            let note = format!(
                "I banken {}: {bank_text}",
                crate::period::display_date(booking_date)
            );
            entries.push(entry(IN_TRANSIT, sum, Some(note)));
        }
        let of_the_day = VoucherDraft {
            voucher_date: date,
            entries,
            ..draft.clone()
        };
        crate::chart_of_accounts::refuse_if_attestation_required(&mut tx, company_id, &of_the_day)
            .await?;
        let posted = crate::ledger::post_voucher_in(&mut tx, company_id, &of_the_day, created_by)
            .await
            .context("bokføringen feilet")?;
        if sum != 0 {
            let note = format!(
                "Ført {} på bilag {}-{}",
                crate::period::display_date(date),
                posted.fiscal_year,
                posted.voucher_number
            );
            draft.entries.push(entry(IN_TRANSIT, -sum, Some(note)));
        }
        earlier_vouchers.push(posted);
    }
    crate::chart_of_accounts::refuse_if_attestation_required(&mut tx, company_id, &draft).await?;
    let posted = crate::ledger::post_voucher_in(&mut tx, company_id, &draft, created_by)
        .await
        .context("bokføringen feilet")?;
    for (line_no, receivable, ore) in paid {
        let payment: Uuid =
            sqlx::query_scalar("select id from entry where voucher_id = $1 and line_no = $2")
                .bind(posted.id)
                .bind(line_no)
                .fetch_one(&mut *tx)
                .await?;
        crate::invoice::match_invoice_payment(&mut tx, receivable, payment, ore, created_by)
            .await?;
    }
    let bank_entry: Uuid = sqlx::query_scalar(
        "select e.id from entry e join account a on a.id = e.account_id
         where e.voucher_id = $1 and a.number = $2",
    )
    .bind(posted.id)
    .bind(&bank_account)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "insert into bank_match (bank_transaction_id, entry_id, method, matched_by)
         values ($1, $2, 'manual', $3)",
    )
    .bind(bank_transaction_id)
    .bind(bank_entry)
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((posted, earlier_vouchers))
}

/// A payment in, settled against the invoice it pays and reconciled, in
/// ONE transaction (#419 F13): the voucher (bank against the receivable
/// with the customer as party, dated the bank booking date), the
/// reskontro match and the bank match. Before this it took three steps
/// on two pages — register the payment on the invoice, go back to Bank,
/// match the line to the voucher just made.
///
/// Every rule of [`crate::register_invoice_payment`] holds: no
/// overpayment, no credit note, no currency invoice, the attestation
/// policy. The bank line is locked first, so it cannot be posted twice.
pub async fn settle_invoice_from_bank_line(
    pool: &PgPool,
    company_id: Uuid,
    bank_transaction_id: Uuid,
    invoice_id: Uuid,
    created_by: &str,
) -> Result<crate::ledger::PostedVoucher> {
    let mut tx = pool.begin().await?;
    let line = sqlx::query(
        "select t.booking_date, t.amount_ore, t.description, s.statement_ref, a.number as bank_account
         from bank_transaction t
         join bank_statement s on s.id = t.statement_id
         join account a on a.id = s.account_id
         where t.id = $1 and s.company_id = $2
         for update of t",
    )
    .bind(bank_transaction_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("no such bank transaction")?;
    let already: bool = sqlx::query_scalar(
        "select exists (select 1 from bank_match where bank_transaction_id = $1)",
    )
    .bind(bank_transaction_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(!already, "banklinjen er allerede koblet");
    let amount: i64 = line.get("amount_ore");
    ensure!(
        amount > 0,
        "bare innbetalinger kan føres mot en faktura — dette er en utbetaling"
    );
    let booking_date: NaiveDate = line.get("booking_date");
    let bank_text: String = line.get("description");
    let note = format!(
        "Kontoutskrift {}, bokført {} {}: {bank_text}",
        line.get::<String, _>("statement_ref"),
        booking_date.format("%d.%m.%Y"),
        Ore(amount)
    );
    let payment = crate::invoice::register_invoice_payment_in(
        &mut tx,
        company_id,
        invoice_id,
        booking_date,
        amount,
        None,
        &line.get::<String, _>("bank_account"),
        Some(note),
        false,
        created_by,
    )
    .await?;
    sqlx::query(
        "insert into bank_match (bank_transaction_id, entry_id, method, matched_by)
         values ($1, $2, 'manual', $3)",
    )
    .bind(bank_transaction_id)
    .bind(payment.money_entry)
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(payment.voucher)
}
