//! Bulk invoicing (#95, docs/faktura.md «Massefakturering»): the same
//! invoice to many customers in one run.
//!
//! Recurring invoices (#30) repeat over time for one customer; this is
//! the other axis. A run is a stored plan — dates, text, lines and the
//! customers it bills — written once and shown before anything is
//! issued. Issuing gives each customer an ORDINARY invoice through
//! `create_invoice_in`, with its own gap-free number and KID, one
//! transaction per customer so one bad address does not hold up the
//! other 199. Issuing again after a partial failure bills only those
//! still without an invoice: the run log's partial unique index makes a
//! second invoice to the same customer from the same run impossible,
//! even for two issue calls at once. Sending stays a separate, human
//! action (#32): the run makes the invoices, a person sends them.

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::invoice::{InvoiceDraft, InvoiceLineDraft, create_invoice_in};

/// The most customers one run bills. Each is issued inside the request.
/// shortcut: synchronous issuing; move it to the job worker if runs
/// grow past a few hundred customers.
pub const MAX_RECIPIENTS: usize = 500;

#[derive(Debug)]
pub struct BulkDraft {
    pub invoice_date: NaiveDate,
    pub due_date: NaiveDate,
    pub delivery_date: NaiveDate,
    pub document_text: Option<String>,
    pub party_nos: Vec<String>,
    pub lines: Vec<InvoiceLineDraft>,
}

/// What every invoice in the run comes to (they share their lines).
#[derive(Debug)]
pub struct BulkTotals {
    pub net_ore: i64,
    pub vat_ore: i64,
    pub gross_ore: i64,
}

/// Stores the run's plan. Nothing is issued and no number is used; the
/// lines are checked here (VAT codes, rates on the invoice date, a
/// positive total) so a plan that cannot issue is refused before it is
/// shown as a preview.
pub async fn create_bulk_run(
    pool: &PgPool,
    company_id: Uuid,
    draft: &BulkDraft,
    created_by: &str,
) -> Result<Uuid> {
    ensure!(!draft.lines.is_empty(), "Legg til minst én linje.");
    ensure!(
        draft.due_date >= draft.invoice_date,
        "Forfall kan ikke være før fakturadato."
    );
    let document_text = crate::settings::document_text(draft.document_text.as_deref())?;
    let mut party_nos: Vec<&str> = draft.party_nos.iter().map(|p| p.trim()).collect();
    party_nos.sort_unstable();
    party_nos.dedup();
    party_nos.retain(|p| !p.is_empty());
    ensure!(!party_nos.is_empty(), "Velg minst én kunde.");
    ensure!(
        party_nos.len() <= MAX_RECIPIENTS,
        "En kjøring kan fakturere høyst {MAX_RECIPIENTS} kunder; del utvalget."
    );
    totals(pool, company_id, draft.invoice_date, &draft.lines).await?;

    let parties: Vec<(String, Uuid)> = sqlx::query(
        "select party_no, id from party
         where company_id = $1 and kind = 'kunde' and party_no = any($2)",
    )
    .bind(company_id)
    .bind(&party_nos)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| (r.get("party_no"), r.get("id")))
    .collect();
    let missing: Vec<&str> = party_nos
        .iter()
        .filter(|p| !parties.iter().any(|(no, _)| no == *p))
        .copied()
        .collect();
    ensure!(
        missing.is_empty(),
        "Fant ingen kunde med nummer {}.",
        missing.join(", ")
    );

    let run_id = Uuid::now_v7();
    let mut tx = pool.begin().await?;
    sqlx::query(
        "insert into bulk_invoice_run
             (id, company_id, invoice_date, due_date, delivery_date, document_text, created_by)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(run_id)
    .bind(company_id)
    .bind(draft.invoice_date)
    .bind(draft.due_date)
    .bind(draft.delivery_date)
    .bind(&document_text)
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    for (i, line) in draft.lines.iter().enumerate() {
        sqlx::query(
            "insert into bulk_invoice_run_line
                 (run_id, line_no, description, account_number, quantity_milli, unit_price_ore,
                  discount_bp, vat_code, department, project, product_id)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(run_id)
        .bind(i as i32 + 1)
        .bind(&line.description)
        .bind(&line.account_number)
        .bind(line.quantity_milli)
        .bind(line.unit_price_ore)
        .bind(line.discount_bp)
        .bind(&line.vat_code)
        .bind(&line.department)
        .bind(&line.project)
        .bind(line.product_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "insert into bulk_invoice_run_party (run_id, party_id) select $1, unnest($2::uuid[])",
    )
    .bind(run_id)
    .bind(parties.iter().map(|(_, id)| *id).collect::<Vec<_>>())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(run_id)
}

async fn totals(
    pool: &PgPool,
    company_id: Uuid,
    invoice_date: NaiveDate,
    lines: &[InvoiceLineDraft],
) -> Result<BulkTotals> {
    let resolved = crate::invoice::resolve_lines(pool, company_id, invoice_date, lines).await?;
    let computed = regnmed_core::invoice::compute(&resolved);
    ensure!(computed.gross_ore > 0, "Fakturaen må ha en positiv sum.");
    Ok(BulkTotals {
        net_ore: computed.net_ore,
        vat_ore: computed.vat_ore,
        gross_ore: computed.gross_ore,
    })
}

#[derive(Debug)]
pub struct BulkRecipient {
    pub party_no: String,
    pub name: String,
    pub email: Option<String>,
    /// §5-1-2: the invoice cannot be issued without it.
    pub has_address: bool,
    /// Set once the run has invoiced this customer.
    pub invoice_id: Option<Uuid>,
    pub invoice_no: Option<i64>,
    /// The latest failed attempt, while there is no invoice.
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct BulkRun {
    pub id: Uuid,
    pub invoice_date: NaiveDate,
    pub due_date: NaiveDate,
    pub delivery_date: NaiveDate,
    pub document_text: Option<String>,
    pub created_by: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub lines: Vec<InvoiceLineDraft>,
    pub totals: BulkTotals,
    pub recipients: Vec<BulkRecipient>,
}

pub async fn bulk_run(pool: &PgPool, company_id: Uuid, run_id: Uuid) -> Result<Option<BulkRun>> {
    let Some(run) = sqlx::query(
        "select invoice_date, due_date, delivery_date, document_text, created_by, created_at
         from bulk_invoice_run where id = $1 and company_id = $2",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let lines = run_lines(pool, run_id).await?;
    let invoice_date: NaiveDate = run.get("invoice_date");
    let recipients = sqlx::query(
        "select p.party_no, p.name, p.email,
                coalesce(trim(p.address), '') <> '' as has_address,
                done.invoice_id, i.invoice_no, failed.detail
         from bulk_invoice_run_party rp
         join party p on p.id = rp.party_id
         left join bulk_invoice_run_item done
           on done.run_id = rp.run_id and done.party_id = rp.party_id
          and done.invoice_id is not null
         left join invoice i on i.id = done.invoice_id
         left join lateral (
             select detail from bulk_invoice_run_item f
             where f.run_id = rp.run_id and f.party_id = rp.party_id and f.invoice_id is null
             order by f.created_at desc limit 1
         ) failed on done.invoice_id is null
         where rp.run_id = $1
         order by p.party_no",
    )
    .bind(run_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| BulkRecipient {
        party_no: r.get("party_no"),
        name: r.get("name"),
        email: r.get("email"),
        has_address: r.get("has_address"),
        invoice_id: r.get("invoice_id"),
        invoice_no: r.get("invoice_no"),
        error: r.get("detail"),
    })
    .collect();
    Ok(Some(BulkRun {
        id: run_id,
        invoice_date,
        due_date: run.get("due_date"),
        delivery_date: run.get("delivery_date"),
        document_text: run.get("document_text"),
        created_by: run.get("created_by"),
        created_at: run.get("created_at"),
        totals: totals(pool, company_id, invoice_date, &lines).await?,
        lines,
        recipients,
    }))
}

async fn run_lines(pool: &PgPool, run_id: Uuid) -> Result<Vec<InvoiceLineDraft>> {
    Ok(sqlx::query(
        "select description, account_number, quantity_milli, unit_price_ore, discount_bp,
                vat_code, department, project, product_id
         from bulk_invoice_run_line where run_id = $1 order by line_no",
    )
    .bind(run_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| InvoiceLineDraft {
        description: r.get("description"),
        account_number: r.get("account_number"),
        quantity_milli: r.get("quantity_milli"),
        unit_price_ore: r.get("unit_price_ore"),
        discount_bp: r.get("discount_bp"),
        vat_code: r.get("vat_code"),
        department: r.get("department"),
        project: r.get("project"),
        product_id: r.get("product_id"),
    })
    .collect())
}

#[derive(Debug)]
pub struct BulkRunSummary {
    pub id: Uuid,
    pub invoice_date: NaiveDate,
    pub created_by: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub recipients: i64,
    pub invoiced: i64,
}

pub async fn list_bulk_runs(pool: &PgPool, company_id: Uuid) -> Result<Vec<BulkRunSummary>> {
    Ok(sqlx::query(
        "select r.id, r.invoice_date, r.created_by, r.created_at,
                (select count(*) from bulk_invoice_run_party p where p.run_id = r.id) as recipients,
                (select count(*) from bulk_invoice_run_item i
                 where i.run_id = r.id and i.invoice_id is not null) as invoiced
         from bulk_invoice_run r
         where r.company_id = $1
         order by r.created_at desc
         limit 50",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| BulkRunSummary {
        id: r.get("id"),
        invoice_date: r.get("invoice_date"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
        recipients: r.get("recipients"),
        invoiced: r.get("invoiced"),
    })
    .collect())
}

#[derive(Debug, Default)]
pub struct IssueOutcome {
    pub issued: usize,
    pub failed: usize,
}

/// Issues an invoice to every customer in the run that has none yet.
/// Each customer is its own transaction; a failure is logged with its
/// reason and the rest carry on. `None` = no such run.
pub async fn issue_bulk_run(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    issued_by: &str,
) -> Result<Option<IssueOutcome>> {
    let Some(run) = sqlx::query(
        "select invoice_date, due_date, delivery_date, document_text
         from bulk_invoice_run where id = $1 and company_id = $2",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let lines = run_lines(pool, run_id).await?;
    let pending: Vec<(Uuid, String)> = sqlx::query(
        "select p.id, p.party_no from bulk_invoice_run_party rp
         join party p on p.id = rp.party_id
         where rp.run_id = $1
           and not exists (select 1 from bulk_invoice_run_item i
                           where i.run_id = rp.run_id and i.party_id = rp.party_id
                             and i.invoice_id is not null)
         order by p.party_no",
    )
    .bind(run_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| (r.get("id"), r.get("party_no")))
    .collect();

    let mut outcome = IssueOutcome::default();
    for (party_id, party_no) in pending {
        let draft = InvoiceDraft {
            language: None,
            // None = each customer's standing reference.
            buyer_reference: None,
            cash_payment_method: None,
            prepaid_ore: 0,
            party_no,
            invoice_date: run.get("invoice_date"),
            due_date: run.get("due_date"),
            delivery_date: run.get("delivery_date"),
            delivery_place: None,
            journal_code: "GL".into(),
            receivable_account: "1500".into(),
            vat_account: "2700".into(),
            currency: None,
            exchange_rate_micro: None,
            document_text: run.get("document_text"),
            lines: lines.clone(),
        };
        let mut tx = pool.begin().await?;
        let result = async {
            // Serializes concurrent issue calls on one run; the unique
            // index is what makes a double invoice impossible. An advisory
            // lock, because the run is insert-only: FOR UPDATE would need
            // an UPDATE grant the app role does not have.
            sqlx::query(
                "select pg_advisory_xact_lock(hashtextextended('bulk_invoice_run:' || $1, 0))",
            )
            .bind(run_id.to_string())
            .execute(&mut *tx)
            .await?;
            let done: bool = sqlx::query_scalar(
                "select exists (select 1 from bulk_invoice_run_item
                                where run_id = $1 and party_id = $2 and invoice_id is not null)",
            )
            .bind(run_id)
            .bind(party_id)
            .fetch_one(&mut *tx)
            .await?;
            if done {
                return anyhow::Ok(false);
            }
            let issued =
                create_invoice_in(pool, &mut tx, company_id, &draft, issued_by, None).await?;
            sqlx::query(
                "insert into bulk_invoice_run_item (id, run_id, party_id, invoice_id)
                 values ($1, $2, $3, $4)",
            )
            .bind(Uuid::now_v7())
            .bind(run_id)
            .bind(party_id)
            .bind(issued.invoice_id)
            .execute(&mut *tx)
            .await
            .context("the run has already invoiced this customer")?;
            anyhow::Ok(true)
        }
        .await;
        match result {
            Ok(true) => {
                tx.commit().await?;
                outcome.issued += 1;
            }
            Ok(false) => {} // another call got there first
            Err(err) => {
                drop(tx); // nothing of the attempt is kept but its reason
                sqlx::query(
                    "insert into bulk_invoice_run_item (id, run_id, party_id, detail)
                     values ($1, $2, $3, $4)",
                )
                .bind(Uuid::now_v7())
                .bind(run_id)
                .bind(party_id)
                .bind(format!("{err:#}"))
                .execute(pool)
                .await?;
                outcome.failed += 1;
            }
        }
    }
    Ok(Some(outcome))
}
