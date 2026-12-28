//! Payment list and remittering (docs/betaling.md, #33):
//!
//! - GET  /companies/{id}/payments/payable       åpne leverandørposter,
//!   godkjente utleggskrav og nettolønn som ikke er betalt
//! - GET  /companies/{id}/payments/runs          kjøringer m/ status
//! - POST /companies/{id}/payments/runs          lag liste (utkast)
//! - POST /companies/{id}/payments/runs/{rid}/approve   → pain.001
//! - GET  /companies/{id}/payments/runs/{rid}/file      hash-checked
//! - POST /companies/{id}/payments/runs/{rid}/settle    bilag + matcher
//! - POST /companies/{id}/payments/runs/{rid}/cancel    utkast only
//!
//! Creating and approving are separate audited actions (four-eyes
//! friendly; enforcement arrives with attestering, #47). Reading is
//! open to every access level; everything else requires bokforing.
//!
//! Net pay says who earns what: the rows, the file and approving a list
//! with salaries take the payroll read right as well.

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

pub async fn payable(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::PaymentRead).await?;
    let mut items = regnmed_db::payable_items(&state.pool, company_id).await?;
    if !access.has(Right::PayrollRead) {
        items.retain(|i| i.payroll_line_id.is_none());
    }
    Ok(Json(json!({
        "items": items.iter().map(|i| json!({
            "entry_id": i.entry_id,
            "expense_id": i.expense_id,
            "payroll_line_id": i.payroll_line_id,
            "voucher": i.voucher_label,
            "date": i.date.to_string(),
            "description": i.description,
            "party_no": i.party_no,
            "party_name": i.party_name,
            "bank_account": i.bank_account,
            "belop_ore": i.amount_ore,
            "i_kjoring": i.in_run,
            "due_date": i.due_date.map(|d| d.to_string()),
            "kid": i.kid,
        })).collect::<Vec<_>>(),
    })))
}

/// The payroll right on top of the payment right, for a list with salaries.
async fn require_payroll_if_salaries(
    state: &AppState,
    has_payroll: bool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<(), ApiError> {
    if !has_payroll && regnmed_db::run_has_salaries(&state.pool, company_id, run_id).await? {
        return Err(ApiError::Forbidden(NO_PAYROLL_ACCESS));
    }
    Ok(())
}

const NO_PAYROLL_ACCESS: &str =
    "betalingslisten har nettolønn, og det krever også tilgang til lønn (LONN_LES)";

/// `entry_id` (a supplier post), `expense_id` (a receipt claim) or
/// `payroll_line_id` (one employee's net pay from a run).
#[derive(Deserialize)]
pub struct RunItemRequest {
    entry_id: Option<Uuid>,
    expense_id: Option<Uuid>,
    payroll_line_id: Option<Uuid>,
    #[serde(rename = "belop_ore")]
    amount_ore: Option<i64>,
    kid: Option<String>,
    #[serde(rename = "melding")]
    message: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateRunRequest {
    items: Vec<RunItemRequest>,
    /// 11-digit kontonummer; defaults to the company's bank_account.
    #[serde(rename = "debitor_konto")]
    debtor_account: Option<String>,
    /// Defaults to today.
    execution_date: Option<chrono::NaiveDate>,
}

pub async fn create_run(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateRunRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::PaymentCreate).await?;
    if request.items.iter().any(|i| i.payroll_line_id.is_some()) && !access.has(Right::PayrollRead)
    {
        return Err(ApiError::Forbidden(NO_PAYROLL_ACCESS));
    }
    let execution_date = match request.execution_date {
        Some(d) => d,
        None => sqlx::query_scalar("select current_date")
            .fetch_one(&state.pool)
            .await
            .map_err(anyhow::Error::from)?,
    };
    let items: Vec<regnmed_db::PaymentItemDraft> = request
        .items
        .into_iter()
        .map(|i| regnmed_db::PaymentItemDraft {
            entry_id: i.entry_id,
            expense_id: i.expense_id,
            payroll_line_id: i.payroll_line_id,
            amount_ore: i.amount_ore,
            kid: i.kid.filter(|k| !k.trim().is_empty()),
            message: i.message.filter(|m| !m.trim().is_empty()),
        })
        .collect();
    let created_by = person.display();
    let run_id = regnmed_db::create_run(
        &state.pool,
        company_id,
        &items,
        request.debtor_account.as_deref(),
        execution_date,
        created_by,
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "run_id": run_id })))
}

pub async fn list_runs(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PaymentRead).await?;
    let runs = regnmed_db::list_payment_runs(&state.pool, company_id).await?;
    Ok(Json(json!({
        "runs": runs.iter().map(|r| json!({
            "run_id": r.id,
            "status": r.status,
            "execution_date": r.execution_date.to_string(),
            "sum_ore": r.sum_ore,
            "antall": r.count,
            "has_salaries": r.has_salaries,
            "created_by": r.created_by,
            "approved_by": r.approved_by,
            "settled_voucher": r.settled_voucher,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn approve(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::PaymentApprove).await?;
    require_payroll_if_salaries(&state, access.has(Right::PayrollRead), company_id, run_id).await?;
    let approved_by = person.display();
    let digest = regnmed_db::approve_run(
        &state.pool,
        company_id,
        run_id,
        approved_by,
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "status": "godkjent",
        "file_sha256": hex::encode(digest),
    })))
}

pub async fn file(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Response, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::PaymentRead).await?;
    require_payroll_if_salaries(&state, access.has(Right::PayrollRead), company_id, run_id).await?;
    let (filename, content) = regnmed_db::run_file(&state.pool, company_id, run_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(file_response(
        Vis::Attachment,
        &filename,
        "application/xml",
        content,
    ))
}

#[derive(Deserialize, Default)]
pub struct SettleRequest {
    #[serde(rename = "dato")]
    date: Option<chrono::NaiveDate>,
    /// Ledger bank account, default 1920.
    #[serde(rename = "bank_konto")]
    bank_account: Option<String>,
}

pub async fn settle(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    body: Option<Json<SettleRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PaymentSettle).await?;
    let request = body.map(|Json(r)| r).unwrap_or_default();
    let date = match request.date {
        Some(d) => d,
        None => sqlx::query_scalar("select current_date")
            .fetch_one(&state.pool)
            .await
            .map_err(anyhow::Error::from)?,
    };
    let settled_by = person.display();
    let settled = regnmed_db::settle_run(
        &state.pool,
        company_id,
        run_id,
        date,
        request.bank_account.as_deref().unwrap_or("1920"),
        settled_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "voucher": format!("{}-{}", settled.fiscal_year, settled.voucher_number),
    })))
}

pub async fn cancel(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PaymentCreate).await?;
    let cancelled_by = person.display();
    regnmed_db::cancel_run(&state.pool, company_id, run_id, cancelled_by)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "status": "annullert" })))
}
