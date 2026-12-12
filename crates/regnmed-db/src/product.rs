//! Product register and simple inventory (docs/produkter.md, #39).
//!
//! The register is editable master data; document lines COPY the values
//! at issue time (resolve_product_line), so issued documents never
//! change when the register does. Beholdning and verdi are pure
//! computations over the insert-only movement log
//! (regnmed-core::lager, gjennomsnittsmetoden) — never stored.
//!
//! Salg movements are inserted by the invoice path itself
//! (record_sales_in, called inside create_invoice_in) so stock and
//! ledger commit or roll back together. Varetelling inserts the
//! justeringer AND posts the value adjustment against the booked lager
//! saldo in one transaction.

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use regnmed_core::Ore;
use regnmed_core::inventory::{Movement, Stock, value_stock};
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::invoice::InvoiceLineDraft;
use crate::ledger::post_voucher_in;

#[derive(Debug, Clone)]
pub struct ProductDraft {
    pub number: String,
    pub name: String,
    pub sales_price_ore: i64,
    pub vat_code: Option<String>,
    pub account: String,
    pub stocked: bool,
}

/// The register's own rules, checked before the database sees the row so
/// the person gets a sentence instead of a constraint name.
fn check_fields(
    name: Option<&str>,
    sales_price_ore: Option<i64>,
    account: Option<&str>,
) -> Result<()> {
    if let Some(name) = name {
        ensure!(!name.trim().is_empty(), "Navnet må fylles ut");
    }
    if let Some(price) = sales_price_ore {
        ensure!(price >= 0, "Salgsprisen kan ikke være negativ");
    }
    if let Some(account) = account {
        // A product line is a sale, so its account is a revenue account.
        ensure!(
            account.len() == 4
                && account.starts_with('3')
                && account.bytes().all(|b| b.is_ascii_digit()),
            "Inntektskontoen må være et firesifret nummer i klasse 3 (3000–3999), ikke «{account}»"
        );
    }
    Ok(())
}

/// A foreign-key miss on `vat_code` is the only one a caller can cause.
fn unknown_vat_code(e: &sqlx::Error, code: Option<&str>) -> Option<anyhow::Error> {
    (e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23503"))
        .then(|| anyhow::anyhow!("Ukjent mva-kode {}", code.unwrap_or("")))
}

pub async fn create_product(pool: &PgPool, company_id: Uuid, draft: &ProductDraft) -> Result<Uuid> {
    ensure!(!draft.number.trim().is_empty(), "Nummeret må fylles ut");
    check_fields(
        Some(&draft.name),
        Some(draft.sales_price_ore),
        Some(&draft.account),
    )?;
    let id = Uuid::now_v7();
    let inserted = sqlx::query(
        "insert into product (id, company_id, nummer, navn, salgspris_ore, vat_code,
                              konto, lagerfort)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(company_id)
    .bind(&draft.number)
    .bind(&draft.name)
    .bind(draft.sales_price_ore)
    .bind(&draft.vat_code)
    .bind(&draft.account)
    .bind(draft.stocked)
    .execute(pool)
    .await;
    if let Err(e) = &inserted {
        if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505") {
            anyhow::bail!("Nummeret {} er allerede i bruk", draft.number);
        }
        if let Some(e) = unknown_vat_code(e, draft.vat_code.as_deref()) {
            return Err(e);
        }
    }
    inserted?;
    Ok(id)
}

/// Everything except the nummer is editable — issued documents carry
/// their own copies, so register edits are always safe.
#[allow(clippy::too_many_arguments)]
pub async fn update_product(
    pool: &PgPool,
    company_id: Uuid,
    number: &str,
    name: Option<&str>,
    sales_price_ore: Option<i64>,
    vat_code: Option<Option<&str>>,
    account: Option<&str>,
    active: Option<bool>,
    stocked: Option<bool>,
) -> Result<()> {
    check_fields(name, sales_price_ore, account)?;
    let updated = sqlx::query(
        "update product set
             navn = coalesce($3, navn),
             salgspris_ore = coalesce($4, salgspris_ore),
             vat_code = case when $5 then $6 else vat_code end,
             konto = coalesce($7, konto),
             aktiv = coalesce($8, aktiv),
             lagerfort = coalesce($9, lagerfort),
             updated_at = now()
         where company_id = $1 and nummer = $2",
    )
    .bind(company_id)
    .bind(number)
    .bind(name)
    .bind(sales_price_ore)
    .bind(vat_code.is_some())
    .bind(vat_code.flatten())
    .bind(account)
    .bind(active)
    .bind(stocked)
    .execute(pool)
    .await
    .map_err(|e| unknown_vat_code(&e, vat_code.flatten()).unwrap_or_else(|| e.into()))?;
    ensure!(updated.rows_affected() == 1, "Fant ikke produktet {number}");
    Ok(())
}

#[derive(Debug)]
pub struct ProductRow {
    pub number: String,
    pub name: String,
    pub sales_price_ore: i64,
    pub vat_code: Option<String>,
    pub account: String,
    pub active: bool,
    pub stocked: bool,
}

pub async fn list_products(pool: &PgPool, company_id: Uuid) -> Result<Vec<ProductRow>> {
    let rows = sqlx::query(
        "select nummer, navn, salgspris_ore, vat_code, konto, aktiv, lagerfort
         from product where company_id = $1 order by nummer",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| ProductRow {
            number: r.get("nummer"),
            name: r.get("navn"),
            sales_price_ore: r.get("salgspris_ore"),
            vat_code: r.get("vat_code"),
            account: r.get("konto"),
            active: r.get("aktiv"),
            stocked: r.get("lagerfort"),
        })
        .collect())
}

/// One document line as the caller specified it: either free text
/// (description + price required) or a product reference whose register
/// values fill everything the caller did not override. The result is a
/// full COPY — the draft carries the product id only for lager and
/// traceability.
#[derive(Debug, Default)]
pub struct ProductLineSpec {
    pub product: Option<String>,
    pub description: Option<String>,
    pub account: Option<String>,
    pub quantity_milli: i64,
    pub unit_price_ore: Option<i64>,
    /// Basis points (#94). Never taken from the product or the customer
    /// here: the customer's standing discount is a suggestion the editor
    /// puts on the line, so what arrives is what was agreed.
    pub discount_bp: i64,
    pub vat_code: Option<String>,
    pub department: Option<String>,
    pub project: Option<String>,
}

pub async fn resolve_product_line(
    pool: &PgPool,
    company_id: Uuid,
    spec: ProductLineSpec,
) -> Result<InvoiceLineDraft> {
    ensure!(
        (0..=10_000).contains(&spec.discount_bp),
        "Rabatten må være mellom 0 og 100 %"
    );
    match &spec.product {
        Some(number) => {
            let product = sqlx::query(
                "select id, navn, salgspris_ore, vat_code, konto, aktiv
                 from product where company_id = $1 and nummer = $2",
            )
            .bind(company_id)
            .bind(number)
            .fetch_optional(pool)
            .await?
            .with_context(|| format!("Fant ikke produktet {number}"))?;
            ensure!(
                product.get::<bool, _>("aktiv"),
                "Produktet {number} er deaktivert"
            );
            Ok(InvoiceLineDraft {
                description: spec
                    .description
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| product.get("navn")),
                account_number: spec.account.unwrap_or_else(|| product.get("konto")),
                quantity_milli: spec.quantity_milli,
                unit_price_ore: spec
                    .unit_price_ore
                    .unwrap_or_else(|| product.get("salgspris_ore")),
                discount_bp: spec.discount_bp,
                vat_code: spec.vat_code.or_else(|| product.get("vat_code")),
                department: spec.department,
                project: spec.project,
                product_id: Some(product.get("id")),
            })
        }
        None => {
            let description = spec
                .description
                .filter(|d| !d.is_empty())
                .context("a line without a product needs a description")?;
            let unit_price_ore = spec
                .unit_price_ore
                .context("a line without a product needs a unit price")?;
            Ok(InvoiceLineDraft {
                description,
                account_number: spec.account.unwrap_or_else(|| "3000".into()),
                quantity_milli: spec.quantity_milli,
                unit_price_ore,
                discount_bp: spec.discount_bp,
                vat_code: spec.vat_code,
                department: spec.department,
                project: spec.project,
                product_id: None,
            })
        }
    }
}

/// Called inside create_invoice_in: every line referencing a LAGERFØRT
/// product gets a salg movement mirroring the line quantity (negated —
/// a kreditnota line has negative quantity, so its movement returns the
/// stock). Same transaction as the posting: stock never drifts from
/// the ledger's view of what was sold.
pub(crate) async fn record_sales_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    invoice_id: Uuid,
    invoice_date: NaiveDate,
    lines: &[InvoiceLineDraft],
    created_by: &str,
) -> Result<()> {
    for line in lines {
        let Some(product_id) = line.product_id else {
            continue;
        };
        if line.quantity_milli == 0 {
            continue;
        }
        let stocked: bool =
            sqlx::query_scalar("select lagerfort from product where id = $1 and company_id = $2")
                .bind(product_id)
                .bind(company_id)
                .fetch_optional(&mut **tx)
                .await?
                .context("line references a product from another company")?;
        if !stocked {
            continue;
        }
        sqlx::query(
            "insert into inventory_movement
                 (id, company_id, product_id, dato, kind, antall_milli, invoice_id, created_by)
             values ($1, $2, $3, $4, 'salg', $5, $6, $7)",
        )
        .bind(Uuid::now_v7())
        .bind(company_id)
        .bind(product_id)
        .bind(invoice_date)
        .bind(-line.quantity_milli)
        .bind(invoice_id)
        .bind(created_by)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Manual movements: varekjøp (positive, anskaffelseskost per unit) and
/// justering (either sign, note required — the DB checks both rules
/// too). Salg only ever comes from invoicing.
#[allow(clippy::too_many_arguments)]
pub async fn register_movement(
    pool: &PgPool,
    company_id: Uuid,
    number: &str,
    date: NaiveDate,
    kind: &str,
    quantity_milli: i64,
    cost_price_ore: Option<i64>,
    note: Option<&str>,
    created_by: &str,
) -> Result<()> {
    ensure!(
        matches!(kind, "kjop" | "justering"),
        "Typen må være varekjøp eller justering (salg kommer fra fakturaene)"
    );
    // The same rules as migration 0024's checks, in words.
    ensure!(quantity_milli != 0, "Antallet kan ikke være null");
    ensure!(
        kind != "kjop" || quantity_milli > 0,
        "Et varekjøp må ha positivt antall — en nedjustering registreres som justering"
    );
    ensure!(
        kind != "justering" || note.is_some_and(|n| !n.trim().is_empty()),
        "En justering må ha et notat som sier hvorfor"
    );
    ensure!(
        cost_price_ore.is_none_or(|c| c >= 0),
        "Kostprisen kan ikke være negativ"
    );
    let product =
        sqlx::query("select id, lagerfort from product where company_id = $1 and nummer = $2")
            .bind(company_id)
            .bind(number)
            .fetch_optional(pool)
            .await?
            .with_context(|| format!("Fant ikke produktet {number}"))?;
    ensure!(
        product.get::<bool, _>("lagerfort"),
        "Produktet {number} er ikke lagerført"
    );
    sqlx::query(
        "insert into inventory_movement
             (id, company_id, product_id, dato, kind, antall_milli, kostpris_ore, note, created_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(product.get::<Uuid, _>("id"))
    .bind(date)
    .bind(kind)
    .bind(quantity_milli)
    .bind(cost_price_ore)
    .bind(note)
    .bind(created_by)
    .execute(pool)
    .await?;
    Ok(())
}

/// Movements in valuation order for one product. Runs on the pool or
/// inside a transaction (varetelling must see its own justeringer).
async fn product_status<'e, E>(executor: E, product_id: Uuid) -> Result<Stock>
where
    E: sqlx::PgExecutor<'e>,
{
    let rows = sqlx::query(
        "select antall_milli, kostpris_ore from inventory_movement
         where product_id = $1 order by dato, created_at, id",
    )
    .bind(product_id)
    .fetch_all(executor)
    .await?;
    let movements: Vec<Movement> = rows
        .iter()
        .map(|r| Movement {
            quantity_milli: r.get("antall_milli"),
            cost_ore: r.get("kostpris_ore"),
        })
        .collect();
    Ok(value_stock(&movements))
}

#[derive(Debug)]
pub struct InventoryRow {
    pub number: String,
    pub name: String,
    pub quantity_milli: i64,
    pub value_ore: i64,
    pub gjennomsnitt_ore: Option<i64>,
}

/// Lagerstatus per lagerført product — this is also the telleliste
/// (bokføringsforskriften §6-1: varetelling at year-end, valued at
/// anskaffelseskost, here the gjennomsnitt over the movement log).
pub async fn inventory_status(pool: &PgPool, company_id: Uuid) -> Result<Vec<InventoryRow>> {
    let products = sqlx::query(
        "select id, nummer, navn from product
         where company_id = $1 and lagerfort order by nummer",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut rows = Vec::with_capacity(products.len());
    for p in &products {
        let status = product_status(pool, p.get("id")).await?;
        rows.push(InventoryRow {
            number: p.get("nummer"),
            name: p.get("navn"),
            quantity_milli: status.quantity_milli,
            value_ore: status.value_ore,
            gjennomsnitt_ore: status.average_ore(),
        });
    }
    Ok(rows)
}

#[derive(Debug)]
pub struct MovementRow {
    pub date: NaiveDate,
    pub kind: String,
    pub quantity_milli: i64,
    pub cost_price_ore: Option<i64>,
    pub note: Option<String>,
    pub invoice_no: Option<i64>,
    pub created_by: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub async fn list_movements(
    pool: &PgPool,
    company_id: Uuid,
    number: &str,
) -> Result<Vec<MovementRow>> {
    let rows = sqlx::query(
        "select m.dato, m.kind, m.antall_milli, m.kostpris_ore, m.note, i.invoice_no,
                m.created_by, m.created_at
         from inventory_movement m
         join product p on p.id = m.product_id
         left join invoice i on i.id = m.invoice_id
         where m.company_id = $1 and p.nummer = $2
         order by m.dato desc, m.created_at desc",
    )
    .bind(company_id)
    .bind(number)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| MovementRow {
            date: r.get("dato"),
            kind: r.get("kind"),
            quantity_milli: r.get("antall_milli"),
            cost_price_ore: r.get("kostpris_ore"),
            note: r.get("note"),
            invoice_no: r.get("invoice_no"),
            created_by: r.get("created_by"),
            created_at: r.get("created_at"),
        })
        .collect())
}

#[derive(Debug, Clone)]
pub struct TellingLinje {
    pub number: String,
    pub counted_milli: i64,
}

#[derive(Debug, Clone)]
pub struct TellingKonti {
    /// Defaults at the API layer: GL, 1460, 4390 (beholdningsendring).
    pub journal_code: String,
    pub inventory_account: String,
    pub change_account: String,
    /// The change a preview showed. When given, the count is refused if
    /// the stock moved since, so what was confirmed is what is posted.
    pub expected_change_ore: Option<i64>,
}

#[derive(Debug)]
pub struct StocktakeAdjustment {
    pub number: String,
    pub bokfort_milli: i64,
    pub counted_milli: i64,
}

#[derive(Debug)]
pub struct TellingResult {
    pub justeringer: Vec<StocktakeAdjustment>,
    /// Inventory value after the count (gjennomsnittsmetoden).
    pub value_ore: i64,
    /// Booked balance on the lager account before adjustment (only
    /// computed when posting was requested).
    pub posted_ore: Option<i64>,
    /// What the voucher moves (value − booked), when posting.
    pub change_ore: Option<i64>,
    pub voucher: Option<(i32, i64)>,
}

/// Varetelling: counted quantities become justering movements (note
/// carries the date), and — when `post` is given — the difference
/// between the counted inventory VALUE and the booked lager saldo is
/// posted as an ordinary voucher (debit lager when the value grew,
/// credit beholdningsendring). Movements and voucher commit or roll
/// back together. `preview` runs the same computation and rolls it all
/// back, so what the person confirms is exactly what will be posted.
pub async fn varetelling(
    pool: &PgPool,
    company_id: Uuid,
    date: NaiveDate,
    linjer: &[TellingLinje],
    post: Option<&TellingKonti>,
    preview: bool,
    created_by: &str,
) -> Result<TellingResult> {
    ensure!(
        !linjer.is_empty(),
        "Fyll inn talt antall for minst ett produkt"
    );
    let mut tx = pool.begin().await?;
    let mut justeringer = Vec::new();
    for linje in linjer {
        let product = sqlx::query(
            "select id, lagerfort from product
             where company_id = $1 and nummer = $2 for update",
        )
        .bind(company_id)
        .bind(&linje.number)
        .fetch_optional(&mut *tx)
        .await?
        .with_context(|| format!("Fant ikke produktet {}", linje.number))?;
        ensure!(
            product.get::<bool, _>("lagerfort"),
            "Produktet {} er ikke lagerført",
            linje.number
        );
        ensure!(
            linje.counted_milli >= 0,
            "Talt antall for {} kan ikke være negativt",
            linje.number
        );
        let product_id: Uuid = product.get("id");
        let status = product_status(&mut *tx, product_id).await?;
        let diff = linje.counted_milli - status.quantity_milli;
        if diff != 0 {
            sqlx::query(
                "insert into inventory_movement
                     (id, company_id, product_id, dato, kind, antall_milli, note, created_by)
                 values ($1, $2, $3, $4, 'justering', $5, $6, $7)",
            )
            .bind(Uuid::now_v7())
            .bind(company_id)
            .bind(product_id)
            .bind(date)
            .bind(diff)
            .bind(format!("Varetelling {date}"))
            .bind(created_by)
            .execute(&mut *tx)
            .await?;
        }
        justeringer.push(StocktakeAdjustment {
            number: linje.number.clone(),
            bokfort_milli: status.quantity_milli,
            counted_milli: linje.counted_milli,
        });
    }

    // Total value AFTER the adjustments, over every lagerført product.
    let product_ids: Vec<Uuid> =
        sqlx::query_scalar("select id from product where company_id = $1 and lagerfort")
            .bind(company_id)
            .fetch_all(&mut *tx)
            .await?;
    let mut value_ore = 0i64;
    for id in product_ids {
        value_ore += product_status(&mut *tx, id).await?.value_ore;
    }

    let mut posted_ore = None;
    let mut change_ore = None;
    let mut voucher = None;
    if let Some(accounts) = post {
        let posted: i64 = sqlx::query_scalar(
            "select coalesce(sum(e.amount_ore), 0)::bigint
             from entry e join account a on a.id = e.account_id
             where a.company_id = $1 and a.number = $2",
        )
        .bind(company_id)
        .bind(&accounts.inventory_account)
        .fetch_one(&mut *tx)
        .await?;
        posted_ore = Some(posted);
        let change = value_ore - posted;
        change_ore = Some(change);
        if let Some(expected) = accounts.expected_change_ore {
            ensure!(
                expected == change,
                "Varelageret har endret seg siden du så over tellingen. Se over den på nytt."
            );
        }
        // A preview posts too, inside the transaction it rolls back: a
        // locked period or a closed account fails NOW, not after the
        // person has confirmed. The rollback returns the voucher number.
        if change != 0 {
            let draft = VoucherDraft {
                journal_code: accounts.journal_code.clone(),
                voucher_date: date,
                description: format!("Varetelling {date}"),
                reverses: None,
                entries: vec![
                    EntryDraft {
                        account_number: accounts.inventory_account.clone(),
                        amount: Ore(change),
                        vat_code: None,
                        description: Some("Varelager etter telling".into()),
                        party_no: None,
                        department: None,
                        project: None,
                        currency: None,
                    },
                    EntryDraft {
                        account_number: accounts.change_account.clone(),
                        amount: Ore(-change),
                        vat_code: None,
                        description: Some("Beholdningsendring".into()),
                        party_no: None,
                        department: None,
                        project: None,
                        currency: None,
                    },
                ],
            };
            draft.validate().map_err(|e| anyhow::anyhow!("{e}"))?;
            let posted = post_voucher_in(&mut tx, company_id, &draft, created_by).await?;
            if !preview {
                voucher = Some((posted.fiscal_year, posted.voucher_number));
            }
        }
    }
    if preview {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }
    Ok(TellingResult {
        justeringer,
        value_ore,
        posted_ore,
        change_ore,
        voucher,
    })
}
