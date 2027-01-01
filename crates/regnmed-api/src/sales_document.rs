//! Tilbud → ordre → faktura (docs/faktura.md, #31):
//!
//! - GET/POST /companies/{id}/quotes            list / create tilbud
//! - PUT      /companies/{id}/quotes/{qid}      edit (utkast/sendt only)
//! - POST     /companies/{id}/quotes/{qid}/status    sendt|akseptert|avslatt
//! - POST     /companies/{id}/quotes/{qid}/order     akseptert tilbud → ordre
//! - GET/POST /companies/{id}/orders            list / create direct ordre
//! - POST     /companies/{id}/orders/{oid}/invoice   ordre → faktura, all or a part
//! - POST     /companies/{id}/orders/{oid}/close     the rest is never delivered
//! - GET      /companies/{id}/quotes/{qid}/pdf, /orders/{oid}/pdf
//!
//! Reading is open to every access level; everything else requires
//! bokforing or admin.

use axum::Json;
use axum::extract::{Path, State};
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response};

use crate::product::{DocLineRequest, resolve_lines};

#[derive(Deserialize)]
pub struct CreateRequest {
    party_no: String,
    doc_date: Option<chrono::NaiveDate>,
    lines: Vec<DocLineRequest>,
    /// "Deres referanse" (#221), carried to the ordre and the invoice.
    buyer_reference: Option<String>,
    /// Free text under the totals (#93).
    #[serde(rename = "tekst")]
    document_text: Option<String>,
}

async fn create_kind(
    state: &AppState,
    person: &AuthPerson,
    company_id: Uuid,
    kind: &str,
    request: CreateRequest,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(state, person.person_id, company_id, Right::QuoteWrite).await?;
    let doc_date = match request.doc_date {
        Some(d) => d,
        None => sqlx::query_scalar("select current_date")
            .fetch_one(&state.pool)
            .await
            .map_err(anyhow::Error::from)?,
    };
    let created_by = person.display();
    let lines = resolve_lines(state, company_id, request.lines).await?;
    let (id, doc_no) = regnmed_db::create_sales_document(
        &state.pool,
        company_id,
        kind,
        &request.party_no,
        doc_date,
        &lines,
        request.buyer_reference.as_deref(),
        request.document_text.as_deref(),
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "id": id, "doc_no": doc_no })))
}

pub async fn create_quote(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    create_kind(&state, &person, company_id, "tilbud", request).await
}

pub async fn create_order(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    create_kind(&state, &person, company_id, "ordre", request).await
}

async fn list_kind(
    state: &AppState,
    person: &AuthPerson,
    company_id: Uuid,
    kind: &str,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(state, person.person_id, company_id, Right::QuoteRead).await?;
    let rows = regnmed_db::list_sales_documents(&state.pool, company_id, Some(kind)).await?;
    Ok(Json(json!({
        "documents": rows.iter().map(|d| json!({
            "id": d.id,
            "doc_no": d.doc_no,
            "party_no": d.party_no,
            "party_name": d.party_name,
            "doc_date": d.doc_date.to_string(),
            "status": d.status,
            "netto_ore": d.net_ore,
            "tilbud_no": d.quote_no,
            "invoices": d.invoices.iter().map(|i| json!({
                "id": i.id, "invoice_no": i.invoice_no, "credited": i.credited,
            })).collect::<Vec<_>>(),
            "buyer_reference": d.buyer_reference,
            "tekst": d.document_text,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn list_quotes(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    list_kind(&state, &person, company_id, "tilbud").await
}

pub async fn list_orders(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    list_kind(&state, &person, company_id, "ordre").await
}

/// A tilbud's or ordre's lines, for editing a tilbud and for showing
/// either before it is turned into the next document.
pub async fn document_lines(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::QuoteRead).await?;
    let lines = regnmed_db::document_lines(&state.pool, company_id, document_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(json!({
        "lines": lines.iter().map(|l| json!({
            "line_no": l.line_no,
            "invoiced_milli": l.invoiced_milli,
            "produkt": l.product,
            "description": l.description,
            "account": l.account_number,
            "quantity_milli": l.quantity_milli,
            "unit_price_ore": l.unit_price_ore,
            "rabatt_bp": l.discount_bp,
            "vat_code": l.vat_code,
            "avdeling": l.department,
            "prosjekt": l.project,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct UpdateQuoteRequest {
    doc_date: Option<chrono::NaiveDate>,
    lines: Option<Vec<DocLineRequest>>,
    /// "" clears it.
    buyer_reference: Option<String>,
    /// "" clears it.
    #[serde(rename = "tekst")]
    document_text: Option<String>,
}

pub async fn update_quote(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, quote_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<UpdateQuoteRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::QuoteWrite).await?;
    let lines = match request.lines {
        Some(lines) => Some(resolve_lines(&state, company_id, lines).await?),
        None => None,
    };
    regnmed_db::update_quote(
        &state.pool,
        company_id,
        quote_id,
        request.doc_date,
        lines.as_deref(),
        request.buyer_reference.as_deref(),
        request.document_text.as_deref(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "updated": true })))
}

#[derive(Deserialize)]
pub struct StatusRequest {
    status: String,
}

pub async fn quote_status(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, quote_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<StatusRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::QuoteWrite).await?;
    regnmed_db::set_quote_status(&state.pool, company_id, quote_id, &request.status)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "status": request.status })))
}

#[derive(Deserialize, Default)]
pub struct ToOrderRequest {
    doc_date: Option<chrono::NaiveDate>,
}

pub async fn quote_to_order(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, quote_id)): Path<(Uuid, Uuid)>,
    body: Option<Json<ToOrderRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::QuoteWrite).await?;
    let request = body.map(|Json(r)| r).unwrap_or_default();
    let doc_date = match request.doc_date {
        Some(d) => d,
        None => sqlx::query_scalar("select current_date")
            .fetch_one(&state.pool)
            .await
            .map_err(anyhow::Error::from)?,
    };
    let created_by = person.display();
    let (order_id, doc_no) =
        regnmed_db::quote_to_order(&state.pool, company_id, quote_id, doc_date, created_by)
            .await
            .map_err(ApiError::domain)?;
    Ok(Json(json!({ "order_id": order_id, "doc_no": doc_no })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderPart {
    line_no: i32,
    /// Thousandths, at most what is left on the line.
    quantity_milli: i64,
}

// A misspelt `lines` must not invoice the whole ordre.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ToInvoiceRequest {
    invoice_date: Option<chrono::NaiveDate>,
    due_date: Option<chrono::NaiveDate>,
    /// Leveringstidspunkt (§5-1-1 nr. 4); omitted = the invoice date.
    #[serde(rename = "leveringsdato")]
    delivery_date: Option<chrono::NaiveDate>,
    #[serde(rename = "leveringssted")]
    delivery_place: Option<String>,
    /// What was delivered, for a part delivery; omitted = all that is left.
    lines: Option<Vec<OrderPart>>,
}

pub async fn order_to_invoice(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, order_id)): Path<(Uuid, Uuid)>,
    body: Option<Json<ToInvoiceRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::QuoteWrite).await?;
    let request = body.map(|Json(r)| r).unwrap_or_default();
    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    let invoice_date = request.invoice_date.unwrap_or(today);
    let due_date = request
        .due_date
        .unwrap_or(invoice_date + chrono::Days::new(14));
    let created_by = person.display();
    let parts: Option<Vec<(i32, i64)>> = request.lines.map(|lines| {
        lines
            .iter()
            .map(|l| (l.line_no, l.quantity_milli))
            .collect()
    });
    let issued = regnmed_db::order_to_invoice(
        &state.pool,
        company_id,
        order_id,
        invoice_date,
        due_date,
        request.delivery_date.unwrap_or(invoice_date),
        request.delivery_place.as_deref(),
        parts.as_deref(),
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "invoice_id": issued.invoice_id,
        "invoice_no": issued.invoice_no,
        "kid": issued.kid,
        "gross_ore": issued.gross_ore,
        "voucher": format!("{}-{}", issued.fiscal_year, issued.voucher_number),
    })))
}

/// Closes an ordre whose rest will never be delivered. One way.
pub async fn close_order(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, order_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::QuoteWrite).await?;
    regnmed_db::close_order(&state.pool, company_id, order_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "status": "lukket" })))
}

/// Tilbud/ordrebekreftelse as PDF — rendered on demand from current
/// state (the stored, hash-verified document arrives with the invoice).
pub async fn pdf(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::QuoteRead).await?;
    let (filename, pdf) = regnmed_db::salgsdokument_pdf(&state.pool, company_id, document_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(file_response(
        Vis::Inline,
        &filename,
        "application/pdf",
        pdf,
    ))
}
