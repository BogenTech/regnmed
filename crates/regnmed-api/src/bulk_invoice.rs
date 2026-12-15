//! Bulk invoicing (#95, docs/faktura.md «Massefakturering»):
//!
//! - GET/POST /companies/{id}/bulk-invoices              list / plan a run
//! - GET      /companies/{id}/bulk-invoices/{run}        the plan: who gets what
//! - POST     /companies/{id}/bulk-invoices/{run}/issue  issue to everyone not yet invoiced
//!
//! Planning issues nothing, so the portal can show the preview before a
//! single number is used. Sending stays per invoice, as everywhere else.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::product::{DocLineRequest, resolve_lines};

#[derive(Deserialize)]
pub struct CreateRequest {
    /// The customers to bill, by customer number.
    party_nos: Vec<String>,
    invoice_date: chrono::NaiveDate,
    due_date: chrono::NaiveDate,
    /// Defaults to the invoice date.
    #[serde(rename = "leveringsdato")]
    delivery_date: Option<chrono::NaiveDate>,
    #[serde(rename = "tekst")]
    document_text: Option<String>,
    lines: Vec<DocLineRequest>,
}

pub async fn create(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::InvoiceWrite).await?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let draft = regnmed_db::BulkDraft {
        invoice_date: request.invoice_date,
        due_date: request.due_date,
        delivery_date: request.delivery_date.unwrap_or(request.invoice_date),
        document_text: request.document_text,
        party_nos: request.party_nos,
        lines: resolve_lines(&state, company_id, request.lines).await?,
    };
    let run_id = regnmed_db::create_bulk_run(&state.pool, company_id, &draft, created_by)
        .await
        .map_err(ApiError::domain)?;
    view(&state, company_id, run_id).await
}

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::InvoiceRead).await?;
    let runs = regnmed_db::list_bulk_runs(&state.pool, company_id).await?;
    Ok(Json(json!({
        "runs": runs.iter().map(|r| json!({
            "run_id": r.id,
            "invoice_date": r.invoice_date,
            "created_by": r.created_by,
            "created_at": r.created_at,
            "recipients": r.recipients,
            "invoiced": r.invoiced,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn get(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::InvoiceRead).await?;
    view(&state, company_id, run_id).await
}

pub async fn issue(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::InvoiceWrite).await?;
    let issued_by = person.name.as_deref().unwrap_or(&person.sub);
    let outcome = regnmed_db::issue_bulk_run(&state.pool, company_id, run_id, issued_by)
        .await?
        .ok_or(ApiError::NotFound)?;
    let Json(mut body) = view(&state, company_id, run_id).await?;
    body["issued"] = json!(outcome.issued);
    body["failed"] = json!(outcome.failed);
    Ok(Json(body))
}

async fn view(
    state: &AppState,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Json<serde_json::Value>, ApiError> {
    let run = regnmed_db::bulk_run(&state.pool, company_id, run_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(json!({
        "run_id": run.id,
        "invoice_date": run.invoice_date,
        "due_date": run.due_date,
        "leveringsdato": run.delivery_date,
        "tekst": run.document_text,
        "created_by": run.created_by,
        "created_at": run.created_at,
        "net_ore": run.totals.net_ore,
        "vat_ore": run.totals.vat_ore,
        "gross_ore": run.totals.gross_ore,
        "lines": run.lines.iter().map(|l| json!({
            "description": l.description,
            "account": l.account_number,
            "quantity_milli": l.quantity_milli,
            "unit_price_ore": l.unit_price_ore,
            "rabatt_bp": l.discount_bp,
            "vat_code": l.vat_code,
        })).collect::<Vec<_>>(),
        "recipients": run.recipients.iter().map(|r| json!({
            "party_no": r.party_no,
            "name": r.name,
            "email": r.email,
            "has_address": r.has_address,
            "invoice_id": r.invoice_id,
            "invoice_no": r.invoice_no,
            "error": r.error,
        })).collect::<Vec<_>>(),
    })))
}
