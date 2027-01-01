//! Forskudd fra kunde (#90, docs/reskontro.md): money a customer pays
//! before anything is delivered or invoiced.
//!
//! Until delivery it is a liability, never income, and carries no VAT:
//! bokføringsforskriften § 5-2-6 forbids a salgsdokument with VAT before
//! delivery for ordinary supplies. So the advance is booked on 2900 WITH
//! the customer as party, and lies on the customer's subledger next to
//! their invoices.
//!
//! The final invoice takes it back in the transaction that issues it:
//! 2900 debit against the receivable, both with the party, and both
//! sides matched. The customer then owes exactly the rest, and the KID
//! covers what is actually left. A credit note moves the same amount
//! back to 2900, since the money is again an advance for nothing
//! delivered.

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use regnmed_core::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::ledger::{PostedVoucher, post_voucher_in};

/// Forskudd fra kunder (NS 4102).
pub const ADVANCE_ACCOUNT: &str = "2900";

fn entry(account: &str, amount: i64, party_no: Option<&str>, note: Option<String>) -> EntryDraft {
    EntryDraft {
        account_number: account.to_string(),
        amount: Ore(amount),
        vat_code: None,
        description: note,
        party_no: party_no.map(str::to_string),
        department: None,
        project: None,
        currency: None,
    }
}

pub(crate) async fn lock_party(tx: &mut Transaction<'_, Postgres>, party_id: Uuid) -> Result<()> {
    // Same lock as every other match on this party (subledger::match_items).
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(party_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// 2900 as a CUSTOMER subledger account: created flagged when missing,
/// flagged when it exists unflagged at zero balance. An unflagged 2900
/// with a balance holds advances booked without a party, and flagging it
/// would make the subledger disagree with the ledger, so that is refused
/// with the number.
async fn ensure_advance_account(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<()> {
    let row = sqlx::query(
        "select a.id, a.active, a.reskontro_kind,
                (select coalesce(sum(e.amount_ore), 0) from entry e
                 where e.account_id = a.id)::bigint as balance
         from account a where a.company_id = $1 and a.number = $2",
    )
    .bind(company_id)
    .bind(ADVANCE_ACCOUNT)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        sqlx::query(
            "insert into account (id, company_id, number, name, reskontro_kind)
             values ($1, $2, $3, 'Forskudd fra kunder', 'kunde')",
        )
        .bind(Uuid::now_v7())
        .bind(company_id)
        .bind(ADVANCE_ACCOUNT)
        .execute(&mut **tx)
        .await?;
        return Ok(());
    };
    ensure!(
        row.get::<bool, _>("active"),
        "konto {ADVANCE_ACCOUNT} er deaktivert i kontoplanen"
    );
    match row.get::<Option<String>, _>("reskontro_kind").as_deref() {
        Some("kunde") => Ok(()),
        Some(other) => bail!(
            "konto {ADVANCE_ACCOUNT} er en {other}reskontro; forskudd fra kunder må ligge på en kundereskontro"
        ),
        None => {
            let balance: i64 = row.get("balance");
            ensure!(
                balance == 0,
                "konto {ADVANCE_ACCOUNT} har saldo {} kr uten kunde på posteringene. \
                 Før dem over på kundene (manuelt bilag med kunde) til saldoen uten kunde er null, \
                 så kan forskudd registreres",
                Ore(balance)
            );
            sqlx::query("update account set reskontro_kind = 'kunde' where id = $1")
                .bind(row.get::<Uuid, _>("id"))
                .execute(&mut **tx)
                .await?;
            Ok(())
        }
    }
}

/// What the customer has paid in advance and not yet had offset: the
/// open remainder of their 2900 items, as a positive number.
pub async fn open_advance<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    company_id: Uuid,
    party_id: Uuid,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "select coalesce(-sum(o.remaining_ore), 0)::bigint
         from subledger_entry_open o
         join account a on a.id = o.account_id
         where a.company_id = $1 and a.number = $2 and o.party_id = $3",
    )
    .bind(company_id)
    .bind(ADVANCE_ACCOUNT)
    .bind(party_id)
    .fetch_one(executor)
    .await?)
}

/// Registers money a customer paid before delivery: the money account
/// against 2900 with the customer as party. Like a hand-recorded invoice
/// payment it is a manual voucher, so the attestation policy governs it.
#[allow(clippy::too_many_arguments)]
pub async fn register_advance(
    pool: &PgPool,
    company_id: Uuid,
    party_id: Uuid,
    date: NaiveDate,
    amount_ore: i64,
    account: &str,
    note: Option<&str>,
    created_by: &str,
) -> Result<PostedVoucher> {
    ensure!(amount_ore > 0, "beløpet må være større enn null");
    let today: NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(pool)
        .await?;
    ensure!(date <= today, "innbetalingsdatoen kan ikke være fram i tid");
    ensure!(
        account.len() == 4
            && account.starts_with("19")
            && account.bytes().all(|b| b.is_ascii_digit()),
        "forskuddet må føres på en bank- eller kassekonto (19xx), ikke {account}"
    );
    if account == "1920" {
        crate::ensure_account(pool, company_id, "1920", "Bankinnskudd").await?;
    }
    let mut tx = pool.begin().await?;
    let party =
        sqlx::query("select party_no, kind, name from party where company_id = $1 and id = $2")
            .bind(company_id)
            .bind(party_id)
            .fetch_optional(&mut *tx)
            .await?
            .context("kunden finnes ikke")?;
    let party_no: String = party.get("party_no");
    ensure!(
        party.get::<String, _>("kind") == "kunde",
        "{party_no} er ikke en kunde; forskudd mottas bare fra kunder"
    );
    let account_exists: bool = sqlx::query_scalar(
        "select exists (select 1 from account where company_id = $1 and number = $2 and active)",
    )
    .bind(company_id)
    .bind(account)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        account_exists,
        "konto {account} finnes ikke eller er deaktivert i kontoplanen"
    );
    ensure_advance_account(&mut tx, company_id).await?;
    lock_party(&mut tx, party_id).await?;

    let note = note
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string);
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: date,
        description: format!("Forskudd fra {}", party.get::<String, _>("name")),
        reverses: None,
        entries: vec![
            entry(account, amount_ore, None, note),
            entry(ADVANCE_ACCOUNT, -amount_ore, Some(&party_no), None),
        ],
    };
    crate::chart_of_accounts::refuse_if_attestation_required(&mut tx, company_id, &draft).await?;
    let posted = post_voucher_in(&mut tx, company_id, &draft, created_by).await?;
    tx.commit().await?;
    Ok(posted)
}

async fn insert_match(
    tx: &mut Transaction<'_, Postgres>,
    debit: Uuid,
    credit: Uuid,
    amount_ore: i64,
    by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into reskontro_match (id, entry_a, entry_b, amount_ore, matched_by)
         values ($1,$2,$3,$4,$5)",
    )
    .bind(Uuid::now_v7())
    .bind(debit)
    .bind(credit)
    .bind(amount_ore)
    .bind(by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One transfer voucher between 2900 and the receivable, both lines
/// with the party. `to_invoice > 0` offsets an advance against an
/// invoice (2900 debit); `< 0` returns it to 2900 (receivable debit).
/// Returns (voucher, receivable entry, advance entry).
#[allow(clippy::too_many_arguments)]
async fn transfer(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    party_no: &str,
    receivable_account: &str,
    date: NaiveDate,
    description: String,
    to_invoice: i64,
    created_by: &str,
) -> Result<(Uuid, Uuid, Uuid)> {
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: date,
        description,
        reverses: None,
        entries: vec![
            entry(ADVANCE_ACCOUNT, to_invoice, Some(party_no), None),
            entry(receivable_account, -to_invoice, Some(party_no), None),
        ],
    };
    let posted = post_voucher_in(tx, company_id, &draft, created_by).await?;
    let ids: Vec<(Uuid, String)> = sqlx::query_as(
        "select e.id, a.number from entry e join account a on a.id = e.account_id
         where e.voucher_id = $1",
    )
    .bind(posted.id)
    .fetch_all(&mut **tx)
    .await?;
    let id = |number: &str| ids.iter().find(|(_, n)| n == number).map(|(id, _)| *id);
    Ok((
        posted.id,
        id(receivable_account).context("transfer lost its receivable line")?,
        id(ADVANCE_ACCOUNT).context("transfer lost its advance line")?,
    ))
}

/// Offsets `amount_ore` of the customer's open advance against a new
/// invoice, inside the transaction that issues it. The invoice's own
/// receivable entry is matched for the amount, and the 2900 debit closes
/// the oldest open advances first. Returns the transfer voucher.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn apply_advance_in(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    party_id: Uuid,
    party_no: &str,
    invoice_no: i64,
    invoice_receivable_entry: Uuid,
    receivable_account: &str,
    date: NaiveDate,
    amount_ore: i64,
    created_by: &str,
) -> Result<Uuid> {
    lock_party(tx, party_id).await?;
    let open = open_advance(&mut **tx, company_id, party_id).await?;
    ensure!(
        amount_ore <= open,
        "kunden har {} kr i forskudd, så {} kr kan ikke trekkes fra fakturaen",
        Ore(open.max(0)),
        Ore(amount_ore)
    );
    let (voucher, receivable_credit, advance_debit) = transfer(
        tx,
        company_id,
        party_no,
        receivable_account,
        date,
        format!("Forskudd motregnet faktura {invoice_no}"),
        amount_ore,
        created_by,
    )
    .await?;
    insert_match(
        tx,
        invoice_receivable_entry,
        receivable_credit,
        amount_ore,
        created_by,
    )
    .await?;

    let advances: Vec<(Uuid, i64)> = sqlx::query_as(
        "select o.entry_id, (-o.remaining_ore)::bigint
         from subledger_entry_open o
         join account a on a.id = o.account_id
         join voucher v on v.id = o.voucher_id
         join entry e on e.id = o.entry_id
         where a.company_id = $1 and a.number = $2 and o.party_id = $3 and o.remaining_ore < 0
         order by v.voucher_date, v.voucher_number, e.line_no",
    )
    .bind(company_id)
    .bind(ADVANCE_ACCOUNT)
    .bind(party_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut left = amount_ore;
    for (advance, open) in advances {
        if left == 0 {
            break;
        }
        let take = open.min(left);
        insert_match(tx, advance_debit, advance, take, created_by).await?;
        left -= take;
    }
    // Open debits on 2900 (a refund not yet matched) lower the net
    // advance without being credits to close; what they cover stays
    // open on the 2900 debit for a human to match.
    Ok(voucher)
}

/// A credit note on an invoice an advance paid: the advance goes back to
/// 2900 as open again, and the receivable debit this creates is matched
/// against the credit note, which then carries only what else was paid.
/// Returns the transfer voucher.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn release_advance_in(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    party_id: Uuid,
    party_no: &str,
    credit_note_no: i64,
    credit_receivable_entry: Uuid,
    receivable_account: &str,
    date: NaiveDate,
    amount_ore: i64,
    created_by: &str,
) -> Result<Uuid> {
    lock_party(tx, party_id).await?;
    let (voucher, receivable_debit, _) = transfer(
        tx,
        company_id,
        party_no,
        receivable_account,
        date,
        format!("Forskudd tilbakeført ved kreditnota {credit_note_no}"),
        -amount_ore,
        created_by,
    )
    .await?;
    insert_match(
        tx,
        receivable_debit,
        credit_receivable_entry,
        amount_ore,
        created_by,
    )
    .await?;
    Ok(voucher)
}
