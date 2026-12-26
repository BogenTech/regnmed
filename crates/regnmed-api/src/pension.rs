//! Occupational pension (docs/lonn.md «Tjenestepensjon», #46):
//!
//! - GET    /companies/{id}/payroll/pension   agreements, paid premiums, and
//!   whether the company looks bound to have a scheme (OTP-loven § 1)
//! - POST   /companies/{id}/payroll/pension/agreements
//! - PUT    /companies/{id}/payroll/pension/agreements/{aid}   the last day
//! - DELETE /companies/{id}/payroll/pension/agreements/{aid}   a mistake
//! - POST   /companies/{id}/payroll/pension/premiums
//! - POST   /companies/{id}/payroll/pension/premiums/{pid}/cancel
//!
//! Reading takes `LONN_LES` and the agreements `LONN_SKRIV`. A premium books
//! arbeidsgiveravgift like a payroll run does, so it takes `LONN_KJOR`.

use axum::Json;
use axum::extract::{Path, State};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use regnmed_db::pension as db;

pub async fn show(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRead).await?;
    let today = chrono::Utc::now().date_naive();
    let agreements = db::agreements(&state.pool, company_id).await?;
    let premiums = db::premiums(&state.pool, company_id).await?;
    let duty = db::duty(&state.pool, company_id, today).await?;
    Ok(Json(json!({
        "avtaler": agreements.iter().map(|a| json!({
            "id": a.id,
            "leverandor_id": a.provider_id,
            "leverandor": a.provider_name,
            "fra": a.valid_from,
            "til": a.valid_to,
        })).collect::<Vec<_>>(),
        "premier": premiums.iter().map(|p| json!({
            "id": p.id,
            "betalt": p.paid_on,
            "belop_ore": p.amount_ore,
            "notat": p.note,
            "registrert_av": p.created_by,
            "annullert": p.cancelled,
        })).collect::<Vec<_>>(),
        "plikt": { "ser_ut_til": duty.required, "uten_stillingsprosent": duty.unknown },
    })))
}

#[derive(Deserialize)]
pub struct AgreementRequest {
    #[serde(rename = "leverandor_id")]
    provider_id: String,
    #[serde(rename = "leverandor")]
    provider_name: String,
    #[serde(rename = "utenlandsk", default)]
    foreign: bool,
    #[serde(rename = "fra")]
    valid_from: NaiveDate,
}

pub async fn add_agreement(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(body): Json<AgreementRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    let id = db::add_agreement(
        &state.pool,
        company_id,
        &body.provider_id,
        &body.provider_name,
        body.foreign,
        body.valid_from,
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
pub struct EndAgreementRequest {
    #[serde(rename = "til")]
    valid_to: Option<NaiveDate>,
}

pub async fn end_agreement(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, agreement_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<EndAgreementRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    db::end_agreement(&state.pool, company_id, agreement_id, body.valid_to)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "til": body.valid_to })))
}

pub async fn remove_agreement(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, agreement_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    db::remove_agreement(&state.pool, company_id, agreement_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "fjernet": true })))
}

#[derive(Deserialize)]
pub struct PremiumRequest {
    #[serde(rename = "betalt")]
    paid_on: NaiveDate,
    /// The employer's share: what the employees paid themselves is not in it.
    #[serde(rename = "belop_ore")]
    amount_ore: i64,
    #[serde(rename = "notat")]
    note: Option<String>,
}

pub async fn register_premium(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(body): Json<PremiumRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRun).await?;
    let (id, change) = db::register_premium(
        &state.pool,
        company_id,
        body.paid_on,
        body.amount_ore,
        body.note.as_deref(),
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "id": id, "arbeidsgiveravgift_ore": change })))
}

pub async fn cancel_premium(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, premium_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRun).await?;
    let change = db::cancel_premium(&state.pool, company_id, premium_id, person.display())
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "arbeidsgiveravgift_ore": change })))
}
