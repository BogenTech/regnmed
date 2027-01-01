//! Tap på krav (#83, docs/reskontro.md): writing off what is still open
//! on an invoice, with the VAT correction mval. § 4-7 allows, and taking
//! a later payment on a written-off claim back into income.
//!
//! Both are ordinary vouchers posted in one transaction with the row in
//! `receivable_loss` that documents them. The write-off also closes the
//! open item with a reskontro match, exactly like a payment. An angring
//! is the generic reversal (`reverse_voucher`): the mirror reopens the
//! claim on the customer, and the specification follows the reversal
//! through `reverses_voucher_id`.

use anyhow::{Context, Result, bail, ensure};
use chrono::{Months, NaiveDate};
use regnmed_core::Ore;
use regnmed_core::receivable_loss::{Ground, LossPart, split};
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::ledger::{PostedVoucher, post_voucher_in};

/// Tap på fordringer (NS 4102).
pub const LOSS_ACCOUNT: &str = "7830";
pub const INPUT_VAT_ACCOUNT: &str = "2710";

struct Invoice {
    invoice_no: i64,
    invoice_date: NaiveDate,
    due_date: NaiveDate,
    receivable_entry: Uuid,
    receivable_account: String,
    party_id: Uuid,
}

async fn load_invoice(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    invoice_id: Uuid,
) -> Result<Invoice> {
    let row = sqlx::query(
        "select i.invoice_no, i.invoice_date, i.due_date, i.receivable_entry_id, i.valuta,
                i.credits_invoice_id, p.id as party_id, a.number as receivable_account
         from invoice i
         join party p on p.id = i.party_id
         join entry e on e.id = i.receivable_entry_id
         join account a on a.id = e.account_id
         where i.id = $1 and i.company_id = $2",
    )
    .bind(invoice_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?
    .context("fakturaen finnes ikke")?;
    let invoice_no: i64 = row.get("invoice_no");
    ensure!(
        row.get::<Option<Uuid>, _>("credits_invoice_id").is_none(),
        "en kreditnota er ikke et krav som kan tapsføres"
    );
    // shortcut: NOK only; a currency invoice needs the loss at its booked
    // kurs per entry, which the remainder alone does not carry.
    if let Some(currency) = row.get::<Option<String>, _>("valuta") {
        bail!("Faktura {invoice_no} er i {currency}; tap på valutakrav føres som manuelt bilag");
    }
    Ok(Invoice {
        invoice_no,
        invoice_date: row.get("invoice_date"),
        due_date: row.get("due_date"),
        receivable_entry: row.get("receivable_entry_id"),
        receivable_account: row.get("receivable_account"),
        party_id: row.get("party_id"),
    })
}

/// The invoice's gross per VAT code, and the loss parts `amount_ore`
/// splits into on `date`. Refuses when the rate on `date` is not the
/// rate the sale was taxed at: the specification computes the deduction
/// from the basis at the voucher's date, and § 4-7 corrects the VAT that
/// was actually charged.
async fn loss_parts(
    tx: &mut Transaction<'_, Postgres>,
    invoice_id: Uuid,
    invoice: &Invoice,
    date: NaiveDate,
    amount_ore: i64,
) -> Result<Vec<LossPart>> {
    let groups: Vec<(Option<String>, i64)> = sqlx::query_as(
        "select vat_code, sum(net_ore + vat_ore)::bigint from invoice_line
         where invoice_id = $1 group by vat_code order by vat_code nulls last",
    )
    .bind(invoice_id)
    .fetch_all(&mut **tx)
    .await?;
    let rows: Vec<(String, Option<i32>, Option<i32>)> = sqlx::query_as(
        "select vc.code,
                (select rate_bp from vat_rate r where r.rate_class = vc.rate_class
                   and r.valid_from <= $1 order by valid_from desc limit 1),
                (select rate_bp from vat_rate r where r.rate_class = vc.rate_class
                   and r.valid_from <= $2 order by valid_from desc limit 1)
         from vat_code vc where vc.code in ('1', '11', '12', '13')",
    )
    .bind(invoice.invoice_date)
    .bind(date)
    .fetch_all(&mut **tx)
    .await?;
    let rate = |code: &str| rows.iter().find(|r| r.0 == code).map(|r| (r.1, r.2));
    let parts = split(amount_ore, &groups, |code| {
        rate(code).and_then(|r| r.1).map_or(0, i64::from)
    });
    for part in &parts {
        let Some(code) = part.deduction_code else {
            continue;
        };
        let (then, now) = rate(code).unwrap_or((None, None));
        ensure!(
            now.is_some() && then == now,
            "mva-satsen for kode {code} er ikke den samme {date} som på fakturadatoen {}; \
             før korreksjonen som manuelt bilag med fakturaens sats",
            invoice.invoice_date
        );
    }
    Ok(parts)
}

fn part_entries(parts: &[LossPart], sign: i64) -> Vec<EntryDraft> {
    let entry = |account: &str, amount: i64, vat_code: Option<&str>| EntryDraft {
        account_number: account.to_string(),
        amount: Ore(amount),
        vat_code: vat_code.map(str::to_string),
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    };
    parts
        .iter()
        .flat_map(|p| {
            let mut lines = vec![entry(LOSS_ACCOUNT, sign * p.basis_ore, p.deduction_code)];
            if p.vat_ore != 0 {
                lines.push(entry(INPUT_VAT_ACCOUNT, sign * p.vat_ore, None));
            }
            lines
        })
        .collect()
}

async fn today(pool: &PgPool) -> Result<NaiveDate> {
    Ok(sqlx::query_scalar("select current_date")
        .fetch_one(pool)
        .await?)
}

/// Writes off everything still open on the invoice as lost on `date`.
///
/// One voucher: the receivable out WITH the customer as party, the loss
/// on 7830 under the deduction code mirroring each output code (net),
/// and that VAT back on 2710. The open item is matched to zero and the
/// ground stored, all under the party's lock in one transaction.
#[allow(clippy::too_many_arguments)]
pub async fn write_off_invoice(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    date: NaiveDate,
    ground: Ground,
    note: &str,
    created_by: &str,
) -> Result<PostedVoucher> {
    ensure!(
        date <= today(pool).await?,
        "tapsdatoen kan ikke være fram i tid"
    );
    let note = note.trim();
    ensure!(
        !note.is_empty(),
        "beskriv hva som gjør tapet endelig — det er dokumentasjonen ved et bokettersyn"
    );
    crate::ensure_account(pool, company_id, LOSS_ACCOUNT, "Tap på fordringer").await?;
    crate::ensure_account(
        pool,
        company_id,
        INPUT_VAT_ACCOUNT,
        "Inngående merverdiavgift",
    )
    .await?;

    let mut tx = pool.begin().await?;
    let invoice = load_invoice(&mut tx, company_id, invoice_id).await?;
    let n = invoice.invoice_no;
    ensure!(
        date >= invoice.invoice_date,
        "tapsdatoen kan ikke være før fakturadatoen"
    );
    // Same lock as every other match on this party (subledger::match_items).
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(invoice.party_id)
        .execute(&mut *tx)
        .await?;
    // A credit note has taken the VAT back, also while it is not matched yet.
    let credited: bool =
        sqlx::query_scalar("select exists (select 1 from invoice where credits_invoice_id = $1)")
            .bind(invoice_id)
            .fetch_one(&mut *tx)
            .await?;
    ensure!(!credited, "Faktura {n} er kreditert og kan ikke tapsføres");
    let open = crate::party_items(&mut *tx, company_id, invoice.party_id, false)
        .await?
        .into_iter()
        .find(|i| i.entry_id == invoice.receivable_entry)
        .map_or(0, |i| i.remaining_ore);
    ensure!(open > 0, "Faktura {n} har ikke noe utestående å tapsføre");

    // The one ground the books themselves can prove.
    if ground == Ground::UnpaidAfterReminders {
        let six_months = invoice.due_date + Months::new(6);
        ensure!(
            date >= six_months,
            "Faktura {n} forfalt {}; bokstav b krever seks måneder etter forfall ({six_months})",
            invoice.due_date
        );
        let reminders: i64 = sqlx::query_scalar(
            "select count(*) from invoice_reminder where invoice_id = $1 and steg <> 'rentekrav'",
        )
        .bind(invoice_id)
        .fetch_one(&mut *tx)
        .await?;
        ensure!(
            reminders >= 3,
            "Faktura {n} har {reminders} registrerte purringer; bokstav b krever minst tre"
        );
    }

    let parts = loss_parts(&mut tx, invoice_id, &invoice, date, open).await?;
    let party_no: String = sqlx::query_scalar("select party_no from party where id = $1")
        .bind(invoice.party_id)
        .fetch_one(&mut *tx)
        .await?;
    let mut entries = vec![EntryDraft {
        account_number: invoice.receivable_account.clone(),
        amount: Ore(-open),
        vat_code: None,
        description: None,
        party_no: Some(party_no),
        department: None,
        project: None,
        currency: None,
    }];
    entries.extend(part_entries(&parts, 1));
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: date,
        description: format!("Tap på krav faktura {n}"),
        reverses: None,
        entries,
    };
    crate::chart_of_accounts::refuse_if_attestation_required(&mut tx, company_id, &draft).await?;
    let posted = post_voucher_in(&mut tx, company_id, &draft, created_by).await?;
    let loss_entry: Uuid =
        sqlx::query_scalar("select id from entry where voucher_id = $1 and party_id is not null")
            .bind(posted.id)
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query(
        "insert into reskontro_match (id, entry_a, entry_b, amount_ore, matched_by)
         values ($1,$2,$3,$4,$5)",
    )
    .bind(Uuid::now_v7())
    .bind(invoice.receivable_entry)
    .bind(loss_entry)
    .bind(open)
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    insert_row(
        &mut tx,
        company_id,
        invoice_id,
        posted.id,
        "write_off",
        Some(ground),
        note,
        open,
        created_by,
    )
    .await?;
    tx.commit().await?;
    Ok(posted)
}

/// A payment that arrives on a claim already written off (mval. § 4-7:
/// the correction no longer holds for what was paid). The money in, the
/// loss and the deduction taken back in the same mix as the write-off,
/// in the period the money came. Never more than is still written off.
pub async fn recover_written_off(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    date: NaiveDate,
    amount_ore: i64,
    account: &str,
    created_by: &str,
) -> Result<PostedVoucher> {
    ensure!(amount_ore > 0, "beløpet må være større enn null");
    ensure!(
        date <= today(pool).await?,
        "innbetalingsdatoen kan ikke være fram i tid"
    );
    ensure!(
        account.len() == 4
            && account.starts_with("19")
            && account.bytes().all(|b| b.is_ascii_digit()),
        "innbetalingen må føres på en bank- eller kassekonto (19xx), ikke {account}"
    );
    if account == "1920" {
        crate::ensure_account(pool, company_id, "1920", "Bankinnskudd").await?;
    }
    let mut tx = pool.begin().await?;
    let invoice = load_invoice(&mut tx, company_id, invoice_id).await?;
    let n = invoice.invoice_no;
    // Serializes recoveries on one claim.
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(invoice.party_id)
        .execute(&mut *tx)
        .await?;
    let (written_off, recovered): (i64, i64) = sqlx::query_as(
        "select coalesce(sum(amount_ore) filter (where kind = 'write_off'), 0)::bigint,
                coalesce(sum(amount_ore) filter (where kind = 'recovery'), 0)::bigint
         from receivable_loss l
         where l.invoice_id = $1
           and not exists (select 1 from voucher r where r.reverses_voucher_id = l.voucher_id)",
    )
    .bind(invoice_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(written_off > 0, "Faktura {n} er ikke tapsført");
    let left = written_off - recovered;
    ensure!(
        amount_ore <= left,
        "Faktura {n} har bare {} kr tapsført som ikke er innbetalt, så {} kr kan ikke føres her",
        Ore(left),
        Ore(amount_ore)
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

    let parts = loss_parts(&mut tx, invoice_id, &invoice, date, amount_ore).await?;
    let mut entries = vec![EntryDraft {
        account_number: account.to_string(),
        amount: Ore(amount_ore),
        vat_code: None,
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    }];
    entries.extend(part_entries(&parts, -1));
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: date,
        description: format!("Innbetaling på tapsført krav faktura {n}"),
        reverses: None,
        entries,
    };
    crate::chart_of_accounts::refuse_if_attestation_required(&mut tx, company_id, &draft).await?;
    let posted = post_voucher_in(&mut tx, company_id, &draft, created_by).await?;
    insert_row(
        &mut tx, company_id, invoice_id, posted.id, "recovery", None, "", amount_ore, created_by,
    )
    .await?;
    tx.commit().await?;
    Ok(posted)
}

#[allow(clippy::too_many_arguments)]
async fn insert_row(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    invoice_id: Uuid,
    voucher_id: Uuid,
    kind: &str,
    ground: Option<Ground>,
    note: &str,
    amount_ore: i64,
    created_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into receivable_loss
           (id, company_id, invoice_id, voucher_id, kind, ground, note, amount_ore, created_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(invoice_id)
    .bind(voucher_id)
    .bind(kind)
    .bind(ground.map(Ground::as_str))
    .bind(note)
    .bind(amount_ore)
    .bind(created_by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One write-off or recovery on an invoice, for its detail page.
#[derive(Debug)]
pub struct LossRow {
    pub kind: String,
    pub ground: Option<Ground>,
    pub note: String,
    pub amount_ore: i64,
    pub date: NaiveDate,
    pub voucher_id: Uuid,
    pub voucher_label: String,
    pub reversed: bool,
    pub created_by: String,
}

pub async fn invoice_losses(pool: &PgPool, invoice_id: Uuid) -> Result<Vec<LossRow>> {
    let rows = sqlx::query(
        "select l.kind, l.ground, l.note, l.amount_ore, l.created_by, v.id as voucher_id,
                v.voucher_date, v.fiscal_year, v.voucher_number,
                exists (select 1 from voucher r where r.reverses_voucher_id = v.id) as reversed
         from receivable_loss l join voucher v on v.id = l.voucher_id
         where l.invoice_id = $1 order by v.voucher_date, l.created_at",
    )
    .bind(invoice_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| LossRow {
            kind: r.get("kind"),
            ground: r
                .get::<Option<String>, _>("ground")
                .as_deref()
                .and_then(Ground::parse),
            note: r.get("note"),
            amount_ore: r.get("amount_ore"),
            date: r.get("voucher_date"),
            voucher_id: r.get("voucher_id"),
            voucher_label: format!(
                "{}-{}",
                r.get::<i32, _>("fiscal_year"),
                r.get::<i64, _>("voucher_number")
            ),
            reversed: r.get("reversed"),
            created_by: r.get("created_by"),
        })
        .collect())
}
