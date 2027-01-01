//! Tilbud → ordre → faktura (docs/faktura.md, #31): the commercial
//! chain before the invoice, outside the ledger. Tilbud are freely
//! editable until akseptert/avslått; an ordre is a frozen confirmation;
//! converting an ordre runs the normal atomic invoice path and links
//! the whole chain for traceability. An ordre can be invoiced in parts as
//! it is delivered; what is left is computed from `order_line_invoiced`.

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use regnmed_core::fakturapdf::{DocumentType, InvoicePdfInput, PdfLinje, render_invoice_pdf};
use regnmed_core::invoice::compute;
use regnmed_core::vat::rate_on;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::invoice::{InvoiceDraft, InvoiceLineDraft, IssuedInvoice, create_invoice_in};
use crate::vat::load_vat_rates;

pub use crate::invoice_template::TemplateLineDraft as SalesLineDraft;

fn quote_editable(status: &str) -> bool {
    matches!(status, "utkast" | "sendt")
}

async fn next_doc_no(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    kind: &str,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "insert into salgsdokument_counter (company_id, kind, last_number) values ($1, $2, 1)
         on conflict (company_id, kind)
         do update set last_number = salgsdokument_counter.last_number + 1
         returning last_number",
    )
    .bind(company_id)
    .bind(kind)
    .fetch_one(&mut **tx)
    .await?)
}

async fn insert_lines(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    document_id: Uuid,
    lines: &[SalesLineDraft],
) -> Result<()> {
    ensure!(!lines.is_empty(), "dokumentet trenger minst én linje");
    for (i, line) in lines.iter().enumerate() {
        sqlx::query(
            "insert into salgsdokument_line
                 (id, dokument_id, line_no, description, account_number,
                  quantity_milli, unit_price_ore, vat_code, avdeling, prosjekt, product_id,
                  discount_bp)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(Uuid::now_v7())
        .bind(document_id)
        .bind((i + 1) as i32)
        .bind(&line.description)
        .bind(&line.account_number)
        .bind(line.quantity_milli)
        .bind(line.unit_price_ore)
        .bind(&line.vat_code)
        .bind(&line.department)
        .bind(&line.project)
        .bind(line.product_id)
        .bind(line.discount_bp)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Creates a tilbud (status utkast) or a direct ordre (status
/// bekreftet) with its own gap-free number.
#[allow(clippy::too_many_arguments)]
pub async fn create_sales_document(
    pool: &PgPool,
    company_id: Uuid,
    kind: &str,
    party_no: &str,
    doc_date: NaiveDate,
    lines: &[SalesLineDraft],
    // "Deres referanse" (#221): carried to the ordre and the invoice.
    buyer_reference: Option<&str>,
    // Free text under the totals (#93).
    document_text: Option<&str>,
    created_by: &str,
) -> Result<(Uuid, i64)> {
    let buyer_reference = crate::settings::normalize_buyer_reference(buyer_reference)?;
    let document_text = crate::settings::document_text(document_text)?;
    ensure!(
        matches!(kind, "tilbud" | "ordre"),
        "kind must be tilbud or ordre"
    );
    if lines.iter().any(|l| {
        l.vat_code
            .as_deref()
            .is_some_and(crate::settings::requires_vat_registration)
    }) {
        crate::settings::require_vat_registered(pool, company_id, doc_date).await?;
    }
    let party_id: Uuid = sqlx::query_scalar(
        "select id from party where company_id = $1 and party_no = $2 and kind = 'kunde'",
    )
    .bind(company_id)
    .bind(party_no)
    .fetch_optional(pool)
    .await?
    .with_context(|| format!("no kunde {party_no}"))?;

    let mut tx = pool.begin().await?;
    let doc_no = next_doc_no(&mut tx, company_id, kind).await?;
    let id = Uuid::now_v7();
    let status = if kind == "tilbud" {
        "utkast"
    } else {
        "bekreftet"
    };
    sqlx::query(
        "insert into salgsdokument (id, company_id, kind, doc_no, party_id, doc_date,
                                    status, created_by, buyer_reference, document_text)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(company_id)
    .bind(kind)
    .bind(doc_no)
    .bind(party_id)
    .bind(doc_date)
    .bind(status)
    .bind(created_by)
    .bind(&buyer_reference)
    .bind(&document_text)
    .execute(&mut *tx)
    .await?;
    insert_lines(&mut tx, id, lines).await?;
    tx.commit().await?;
    Ok((id, doc_no))
}

/// Edits a tilbud while it is editable (utkast/sendt). Lines replace
/// the whole set. Ordrer are frozen confirmations — never edited.
pub async fn update_quote(
    pool: &PgPool,
    company_id: Uuid,
    quote_id: Uuid,
    doc_date: Option<NaiveDate>,
    lines: Option<&[SalesLineDraft]>,
    // Some("") clears it.
    buyer_reference: Option<&str>,
    // Some("") clears it.
    document_text: Option<&str>,
) -> Result<()> {
    let reference = crate::settings::normalize_buyer_reference(buyer_reference)?;
    let text = document_text
        .map(|t| crate::settings::document_text(Some(t)))
        .transpose()?;
    let mut tx = pool.begin().await?;
    let row = sqlx::query(
        "select status, doc_date from salgsdokument
         where id = $1 and company_id = $2 and kind = 'tilbud' for update",
    )
    .bind(quote_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("no such tilbud")?;
    let status: String = row.get("status");
    ensure!(
        quote_editable(&status),
        "tilbudet er {status} og kan ikke lenger endres"
    );
    // The rewritten lines are checked against the date the tilbud will
    // CARRY, which may be the one being set in this same call (#99).
    if lines.is_some_and(|l| {
        l.iter().any(|line| {
            line.vat_code
                .as_deref()
                .is_some_and(crate::settings::requires_vat_registration)
        })
    }) {
        let date = doc_date.unwrap_or(row.get::<NaiveDate, _>("doc_date"));
        crate::settings::require_vat_registered(pool, company_id, date).await?;
    }
    sqlx::query(
        "update salgsdokument set doc_date = coalesce($3, doc_date),
             buyer_reference = case when $4 then $5 else buyer_reference end,
             document_text = case when $6 then $7 else document_text end,
             updated_at = now()
         where id = $1 and company_id = $2",
    )
    .bind(quote_id)
    .bind(company_id)
    .bind(doc_date)
    .bind(buyer_reference.is_some())
    .bind(reference)
    .bind(text.is_some())
    .bind(text.flatten())
    .execute(&mut *tx)
    .await?;
    if let Some(lines) = lines {
        sqlx::query("delete from salgsdokument_line where dokument_id = $1")
            .bind(quote_id)
            .execute(&mut *tx)
            .await?;
        insert_lines(&mut tx, quote_id, lines).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// One-way tilbud transitions: utkast → sendt → akseptert | avslått
/// (accepting or rejecting straight from utkast is allowed — the
/// customer said yes across the table).
pub async fn set_quote_status(
    pool: &PgPool,
    company_id: Uuid,
    quote_id: Uuid,
    new_status: &str,
) -> Result<()> {
    ensure!(
        matches!(new_status, "sendt" | "akseptert" | "avslatt"),
        "status must be sendt, akseptert or avslatt"
    );
    let mut tx = pool.begin().await?;
    let status: String = sqlx::query_scalar(
        "select status from salgsdokument
         where id = $1 and company_id = $2 and kind = 'tilbud' for update",
    )
    .bind(quote_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("no such tilbud")?;
    let allowed = match new_status {
        "sendt" => status == "utkast",
        "akseptert" | "avslatt" => quote_editable(&status),
        _ => false,
    };
    ensure!(allowed, "kan ikke gå fra {status} til {new_status}");
    sqlx::query(
        "update salgsdokument set status = $3, updated_at = now()
         where id = $1 and company_id = $2",
    )
    .bind(quote_id)
    .bind(company_id)
    .bind(new_status)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// An accepted tilbud becomes an ordre: lines copied losslessly, chain
/// linked, at most one ordre per tilbud (unique index).
pub async fn quote_to_order(
    pool: &PgPool,
    company_id: Uuid,
    quote_id: Uuid,
    doc_date: NaiveDate,
    created_by: &str,
) -> Result<(Uuid, i64)> {
    let mut tx = pool.begin().await?;
    let quote = sqlx::query(
        "select status, party_id, buyer_reference, document_text from salgsdokument
         where id = $1 and company_id = $2 and kind = 'tilbud' for update",
    )
    .bind(quote_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("no such tilbud")?;
    ensure!(
        quote.get::<String, _>("status") == "akseptert",
        "bare aksepterte tilbud blir ordre"
    );

    let doc_no = next_doc_no(&mut tx, company_id, "ordre").await?;
    let order_id = Uuid::now_v7();
    sqlx::query(
        "insert into salgsdokument (id, company_id, kind, doc_no, party_id, doc_date,
                                    status, tilbud_id, created_by, buyer_reference,
                                    document_text)
         values ($1, $2, 'ordre', $3, $4, $5, 'bekreftet', $6, $7, $8, $9)",
    )
    .bind(order_id)
    .bind(company_id)
    .bind(doc_no)
    .bind(quote.get::<Uuid, _>("party_id"))
    .bind(doc_date)
    .bind(quote_id)
    .bind(created_by)
    .bind(quote.get::<Option<String>, _>("buyer_reference"))
    // The terms the customer accepted travel with the order.
    .bind(quote.get::<Option<String>, _>("document_text"))
    .execute(&mut *tx)
    .await
    .context("dette tilbudet har allerede en ordre?")?;
    sqlx::query(
        "insert into salgsdokument_line
             (id, dokument_id, line_no, description, account_number, quantity_milli,
              unit_price_ore, vat_code, avdeling, prosjekt, product_id, discount_bp)
         select gen_random_uuid(), $2, line_no, description, account_number, quantity_milli,
                unit_price_ore, vat_code, avdeling, prosjekt, product_id, discount_bp
         from salgsdokument_line where dokument_id = $1",
    )
    .bind(quote_id)
    .bind(order_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((order_id, doc_no))
}

/// A confirmed ordre becomes an invoice through the NORMAL atomic path
/// (gap-free number, KID, posting, PDF) — ordre status and invoice link
/// commit in the same transaction. `parts` is what was delivered, as (line
/// number, quantity); None invoices everything that is left. The ordre is
/// fakturert when nothing is.
#[allow(clippy::too_many_arguments)]
pub async fn order_to_invoice(
    pool: &PgPool,
    company_id: Uuid,
    order_id: Uuid,
    invoice_date: NaiveDate,
    due_date: NaiveDate,
    delivery_date: NaiveDate,
    delivery_place: Option<&str>,
    parts: Option<&[(i32, i64)]>,
    created_by: &str,
) -> Result<IssuedInvoice> {
    let mut tx = pool.begin().await?;
    let order = sqlx::query(
        "select s.status, s.buyer_reference, p.party_no from salgsdokument s
         join party p on p.id = s.party_id
         where s.id = $1 and s.company_id = $2 and s.kind = 'ordre' for update of s",
    )
    .bind(order_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("no such ordre")?;
    match order.get::<String, _>("status").as_str() {
        "bekreftet" => {}
        "lukket" => bail!("ordren er lukket"),
        _ => bail!("ordren er allerede fakturert"),
    }

    // The ordre row is locked, so no other invoice takes the same quantity.
    let left: Vec<(Uuid, i32, i64)> = sqlx::query_as(
        "select l.id, l.line_no,
                (l.quantity_milli - coalesce((select sum(i.quantity_milli)
                     from order_line_invoiced i where i.order_line_id = l.id
                       and not exists (select 1 from invoice c
                                       where c.credits_invoice_id = i.invoice_id)), 0))::bigint
         from salgsdokument_line l where l.dokument_id = $1 order by l.line_no",
    )
    .bind(order_id)
    .fetch_all(&mut *tx)
    .await?;
    let now = quantities_now(&left, parts)?;
    let lines = load_lines(pool, order_id).await?;
    let draft = InvoiceDraft {
        language: None,
        buyer_reference: order.get("buyer_reference"),
        cash_payment_method: None,
        prepaid_ore: 0,
        party_no: order.get("party_no"),
        invoice_date,
        due_date,
        delivery_date,
        delivery_place: delivery_place.map(str::to_owned),
        journal_code: "GL".into(),
        receivable_account: "1500".into(),
        vat_account: "2700".into(),
        currency: None,
        exchange_rate_micro: None,
        document_text: None,
        lines: lines
            .iter()
            .zip(&now)
            .filter(|(_, quantity)| **quantity != 0)
            .map(|(l, quantity)| InvoiceLineDraft {
                description: l.description.clone(),
                account_number: l.account_number.clone(),
                quantity_milli: *quantity,
                unit_price_ore: l.unit_price_ore,
                discount_bp: l.discount_bp,
                vat_code: l.vat_code.clone(),
                department: l.department.clone(),
                project: l.project.clone(),
                product_id: l.product_id,
            })
            .collect(),
    };
    let issued = create_invoice_in(pool, &mut tx, company_id, &draft, created_by, None).await?;
    for ((line_id, _, _), quantity) in left.iter().zip(&now).filter(|(_, q)| **q != 0) {
        sqlx::query(
            "insert into order_line_invoiced (order_line_id, invoice_id, quantity_milli)
             values ($1, $2, $3)",
        )
        .bind(line_id)
        .bind(issued.invoice_id)
        .bind(quantity)
        .execute(&mut *tx)
        .await?;
    }
    if left.iter().zip(&now).all(|((_, _, left), now)| left == now) {
        sqlx::query(
            "update salgsdokument set status = 'fakturert', invoice_id = $3, updated_at = now()
             where id = $1 and company_id = $2",
        )
        .bind(order_id)
        .bind(company_id)
        .bind(issued.invoice_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(issued)
}

/// A credited invoice no longer counts against the ordre it came from, so a
/// fakturert ordre has something left again. A lukket one stays closed.
/// Every such ordre is written, whatever its status: the row lock makes this
/// wait for an invoice that is just finishing the ordre and see what it left.
/// Called before any counter is locked, the order order_to_invoice locks in.
pub(crate) async fn reopen_credited_order(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    invoice_id: Uuid,
) -> Result<()> {
    sqlx::query(
        "update salgsdokument
         set invoice_id = null, updated_at = now(),
             status = case status when 'fakturert' then 'bekreftet' else status end
         where id in (select l.dokument_id from order_line_invoiced o
                      join salgsdokument_line l on l.id = o.order_line_id
                      where o.invoice_id = $1)",
    )
    .bind(invoice_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Closes an ordre whose rest will never be delivered. What is invoiced
/// stays as it is, and nothing more can be. An invoice being issued holds
/// the row, so this waits for it and then sees the status it left.
pub async fn close_order(pool: &PgPool, company_id: Uuid, order_id: Uuid) -> Result<()> {
    let closed = sqlx::query(
        "update salgsdokument set status = 'lukket', updated_at = now()
         where id = $1 and company_id = $2 and kind = 'ordre' and status = 'bekreftet'",
    )
    .bind(order_id)
    .bind(company_id)
    .execute(pool)
    .await?;
    ensure!(
        closed.rows_affected() == 1,
        "fant ingen åpen ordre å lukke: den er allerede fakturert eller lukket"
    );
    Ok(())
}

/// How much of each ordre line this invoice takes, in line order. `left` is
/// (id, line number, what is left); a line not among the parts is 0.
fn quantities_now(left: &[(Uuid, i32, i64)], parts: Option<&[(i32, i64)]>) -> Result<Vec<i64>> {
    let Some(parts) = parts else {
        return Ok(left.iter().map(|(_, _, left)| *left).collect());
    };
    let mut now = vec![0; left.len()];
    for &(line_no, quantity) in parts {
        let at = left
            .iter()
            .position(|(_, no, _)| *no == line_no)
            .with_context(|| format!("ordren har ingen linje {line_no}"))?;
        ensure!(now[at] == 0, "linje {line_no} er oppgitt to ganger");
        let open = left[at].2;
        // A line can be negative (a deduction), and is then used up downwards.
        ensure!(
            quantity != 0
                && quantity.signum() == open.signum()
                && quantity.unsigned_abs() <= open.unsigned_abs(),
            "linje {line_no}: antallet er mer enn det som gjenstår på ordren"
        );
        now[at] = quantity;
    }
    ensure!(!parts.is_empty(), "velg minst én linje å fakturere");
    Ok(now)
}

async fn load_lines(pool: &PgPool, document_id: Uuid) -> Result<Vec<SalesLineDraft>> {
    let rows = sqlx::query(
        "select description, account_number, quantity_milli, unit_price_ore,
                vat_code, avdeling, prosjekt, product_id, discount_bp
         from salgsdokument_line where dokument_id = $1 order by line_no",
    )
    .bind(document_id)
    .fetch_all(pool)
    .await?;
    ensure!(!rows.is_empty(), "dokumentet har ingen linjer");
    Ok(rows
        .iter()
        .map(|r| SalesLineDraft {
            description: r.get("description"),
            account_number: r.get("account_number"),
            quantity_milli: r.get("quantity_milli"),
            unit_price_ore: r.get("unit_price_ore"),
            discount_bp: r.get("discount_bp"),
            vat_code: r.get("vat_code"),
            department: r.get("avdeling"),
            project: r.get("prosjekt"),
            product_id: r.get("product_id"),
        })
        .collect())
}

/// One line of a tilbud or ordre as the editor needs it back: the product
/// by its NUMBER (what the portal and the request speak), not its id.
#[derive(Debug)]
pub struct DocumentLine {
    pub line_no: i32,
    /// How much of an ordre line is on an invoice that is not credited.
    pub invoiced_milli: i64,
    pub product: Option<String>,
    pub description: String,
    pub account_number: String,
    pub quantity_milli: i64,
    pub unit_price_ore: i64,
    pub discount_bp: i64,
    pub vat_code: Option<String>,
    pub department: Option<String>,
    pub project: Option<String>,
}

/// The lines of a company's tilbud or ordre, in order. None when the
/// document is not this company's.
pub async fn document_lines(
    pool: &PgPool,
    company_id: Uuid,
    document_id: Uuid,
) -> Result<Option<Vec<DocumentLine>>> {
    let exists: bool = sqlx::query_scalar(
        "select exists (select 1 from salgsdokument where id = $1 and company_id = $2)",
    )
    .bind(document_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    if !exists {
        return Ok(None);
    }
    let rows = sqlx::query(
        "select p.nummer, l.description, l.account_number, l.quantity_milli, l.unit_price_ore,
                l.vat_code, l.avdeling, l.prosjekt, l.discount_bp, l.line_no,
                coalesce((select sum(i.quantity_milli) from order_line_invoiced i
                          where i.order_line_id = l.id
                            and not exists (select 1 from invoice c
                                            where c.credits_invoice_id = i.invoice_id)), 0)::bigint
                    as invoiced_milli
         from salgsdokument_line l
         left join product p on p.id = l.product_id
         where l.dokument_id = $1 order by l.line_no",
    )
    .bind(document_id)
    .fetch_all(pool)
    .await?;
    Ok(Some(
        rows.iter()
            .map(|r| DocumentLine {
                line_no: r.get("line_no"),
                invoiced_milli: r.get("invoiced_milli"),
                product: r.get("nummer"),
                description: r.get("description"),
                account_number: r.get("account_number"),
                quantity_milli: r.get("quantity_milli"),
                unit_price_ore: r.get("unit_price_ore"),
                discount_bp: r.get("discount_bp"),
                vat_code: r.get("vat_code"),
                department: r.get("avdeling"),
                project: r.get("prosjekt"),
            })
            .collect(),
    ))
}

#[derive(Debug)]
pub struct OrderInvoice {
    pub id: Uuid,
    pub invoice_no: i64,
    pub credited: bool,
}

#[derive(Debug)]
pub struct SalesDocumentRow {
    pub id: Uuid,
    pub kind: String,
    pub doc_no: i64,
    pub party_no: String,
    pub party_name: String,
    pub doc_date: NaiveDate,
    pub status: String,
    pub net_ore: i64,
    pub quote_no: Option<i64>,
    /// The invoices an ordre has become so far, oldest first.
    pub invoices: Vec<OrderInvoice>,
    pub buyer_reference: Option<String>,
    pub document_text: Option<String>,
}

pub async fn list_sales_documents(
    pool: &PgPool,
    company_id: Uuid,
    kind: Option<&str>,
) -> Result<Vec<SalesDocumentRow>> {
    let rows = sqlx::query(
        "select s.id, s.kind, s.doc_no, p.party_no, p.name as party_name, s.doc_date,
                s.status, t.doc_no as tilbud_no, inv.ids, inv.numbers, inv.credited, s.buyer_reference, s.document_text,
                coalesce((select sum(round(l.quantity_milli * l.unit_price_ore / 1000.0)
                                     - round(round(l.quantity_milli * l.unit_price_ore / 1000.0)
                                             * l.discount_bp / 10000.0))
                          from salgsdokument_line l where l.dokument_id = s.id), 0)::bigint
                    as netto_ore
         from salgsdokument s
         join party p on p.id = s.party_id
         left join salgsdokument t on t.id = s.tilbud_id
         cross join lateral (
             select coalesce(array_agg(i.id order by i.invoice_no), '{}') as ids,
                    coalesce(array_agg(i.invoice_no order by i.invoice_no), '{}') as numbers,
                    coalesce(array_agg(exists (select 1 from invoice c
                                               where c.credits_invoice_id = i.id)
                                       order by i.invoice_no), '{}') as credited
             from invoice i
             where i.id in (select o.invoice_id from salgsdokument_line l
                            join order_line_invoiced o on o.order_line_id = l.id
                            where l.dokument_id = s.id)) inv
         where s.company_id = $1 and ($2::text is null or s.kind = $2)
         order by s.kind, s.doc_no",
    )
    .bind(company_id)
    .bind(kind)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| SalesDocumentRow {
            id: r.get("id"),
            kind: r.get("kind"),
            doc_no: r.get("doc_no"),
            party_no: r.get("party_no"),
            party_name: r.get("party_name"),
            doc_date: r.get("doc_date"),
            status: r.get("status"),
            net_ore: r.get("netto_ore"),
            quote_no: r.get("tilbud_no"),
            invoices: r
                .get::<Vec<Uuid>, _>("ids")
                .into_iter()
                .zip(r.get::<Vec<i64>, _>("numbers"))
                .zip(r.get::<Vec<bool>, _>("credited"))
                .map(|((id, invoice_no), credited)| OrderInvoice {
                    id,
                    invoice_no,
                    credited,
                })
                .collect(),
            buyer_reference: r.get("buyer_reference"),
            document_text: r.get("document_text"),
        })
        .collect())
}

/// On-demand PDF of a tilbud/ordrebekreftelse — rendered from the
/// current (editable) state, never stored: the invoice, once issued, is
/// the stored document.
pub async fn salgsdokument_pdf(
    pool: &PgPool,
    company_id: Uuid,
    document_id: Uuid,
) -> Result<(String, Vec<u8>)> {
    let doc = sqlx::query(
        "select s.kind, s.doc_no, s.doc_date, p.party_no, p.name as party_name,
                p.language as party_language,
                p.orgnr as party_orgnr, p.address as party_address, s.buyer_reference,
                s.document_text, c.name as company_name, c.orgnr, c.address, c.orgform
         from salgsdokument s
         join party p on p.id = s.party_id
         join company c on c.id = s.company_id
         where s.id = $1 and s.company_id = $2",
    )
    .bind(document_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("no such dokument")?;
    let kind: String = doc.get("kind");
    let doc_date: NaiveDate = doc.get("doc_date");

    let rates = load_vat_rates(pool).await?;
    let lines = load_lines(pool, document_id).await?;
    let mut pdf_linjer = Vec::with_capacity(lines.len());
    let mut inputs = Vec::with_capacity(lines.len());
    for line in &lines {
        let rate_bp = match &line.vat_code {
            Some(code) => {
                let rate_class: String =
                    sqlx::query_scalar("select rate_class from vat_code where code = $1")
                        .bind(code)
                        .fetch_optional(pool)
                        .await?
                        .with_context(|| format!("unknown vat code {code}"))?;
                rate_on(&rates, &rate_class, doc_date)
                    .with_context(|| format!("no rate for {doc_date}"))?
            }
            None => 0,
        };
        inputs.push(regnmed_core::invoice::InvoiceLineInput {
            description: line.description.clone(),
            account_number: line.account_number.clone(),
            quantity_milli: line.quantity_milli,
            unit_price_ore: line.unit_price_ore,
            discount_bp: line.discount_bp,
            vat_code: line.vat_code.clone(),
            rate_bp,
            department: None,
            project: None,
        });
    }
    let computed = compute(&inputs);
    for (line, amounts) in inputs.iter().zip(&computed.lines) {
        pdf_linjer.push(PdfLinje {
            description: line.description.clone(),
            quantity_milli: line.quantity_milli,
            unit_price_ore: line.unit_price_ore,
            discount_bp: line.discount_bp,
            vat_rate_bp: line.vat_code.as_ref().map(|_| line.rate_bp),
            net_ore: amounts.net_ore,
            vat_ore: amounts.vat_ore,
        });
    }

    // Dette dokumentet rendres PÅ FORESPØRSEL, også år etter at det ble
    // skrevet — derfor slås registreringsstatusen opp på DOKUMENTETS
    // dato. Uten dateringen ville et gammelt tilbud fått dagens status
    // neste gang noen lastet det ned (#81).
    let reg = crate::settings::registrering_on(pool, company_id, doc_date).await?;
    let document_type = if kind == "tilbud" {
        DocumentType::Quote
    } else {
        DocumentType::Ordrebekreftelse
    };
    // Rendered on demand like the rest of this document, so with the
    // logo the company has now.
    let logo = crate::settings::logo_image(&mut *pool.acquire().await?, company_id).await?;
    let pdf = render_invoice_pdf(&InvoicePdfInput {
        logo,
        text: doc.get("document_text"),
        // Rendered on demand, so in the customer's language as it is now
        // (#92); only the issued invoice fixes its language.
        language: regnmed_core::language::Language::parse(doc.get("party_language"))
            .context("party has an unknown language")?,
        payment_method: None,
        document_type,
        credits_number: None,
        seller_name: doc.get("company_name"),
        seller_orgnumber: doc.get("orgnr"),
        seller_address: doc.get("address"),
        seller_vat_registered: reg.vat_registered,
        seller_business_registered: reg.business_registered,
        seller_account_number: None,
        buyer_name: doc.get("party_name"),
        buyer_number: doc.get("party_no"),
        buyer_reference: doc.get("buyer_reference"),
        buyer_orgnumber: doc.get("party_orgnr"),
        buyer_address: doc.get("party_address"),
        invoice_number: doc.get("doc_no"),
        invoice_date: doc_date,
        due_date: doc_date,
        // A tilbud/ordrebekreftelse is not a salgsdokument — nothing is
        // delivered yet, so §5-1-1's leveringstidspunkt does not apply
        // and stating one would be a promise we did not make.
        delivery_date: None,
        delivery_place: None,
        kid: None,
        currency: None,
        motverdi_nok_ore: None,
        prepaid_ore: 0,
        linjer: pdf_linjer,
    });
    let filename = format!("{kind}-{}.pdf", doc.get::<i64, _>("doc_no"));
    Ok((filename, pdf))
}

/// Guard used by tests: an avslått, fakturert or lukket dokument never moves
/// again.
pub async fn salgsdokument_status(
    pool: &PgPool,
    company_id: Uuid,
    document_id: Uuid,
) -> Result<String> {
    let status: Option<String> =
        sqlx::query_scalar("select status from salgsdokument where id = $1 and company_id = $2")
            .bind(document_id)
            .bind(company_id)
            .fetch_optional(pool)
            .await?;
    match status {
        Some(status) => Ok(status),
        None => bail!("no such dokument"),
    }
}
