//! Attestering (docs/attestering.md, #47) — internal control as a flow:
//!
//! - GET  /companies/{id}/attestering/policy       current policy + history
//! - POST /companies/{id}/attestering/policy       new policy row (admin)
//! - GET  /companies/{id}/members                  attestant candidates (admin)
//! - POST /companies/{id}/inbox/{doc}/attester     {godkjent, note?}
//! - GET  /companies/{id}/inbox/{doc}/attestering  the decision trail
//!
//! Enforcement lives in regnmed-db (the post/approve transactions) — the
//! endpoints here record decisions and show the trail. Reading is open to
//! every access level: the attestering history is exactly what a revisor
//! asks for.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

fn policy_json(p: &regnmed_db::AttestationPolicy) -> serde_json::Value {
    json!({
        "aktiv": p.active,
        "belopsgrense_ore": p.amount_limit_ore,
        "attestant_person_id": p.attestant_person_id,
        "krev_for_maskin": p.require_for_machine,
        "created_by": p.created_by,
        "created_at": p.created_at.to_rfc3339(),
    })
}

pub async fn get_policy(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ApprovalRead).await?;
    let history = regnmed_db::policy_history(&state.pool, company_id).await?;
    Ok(Json(json!({
        "policy": history.first().map(policy_json),
        "history": history.iter().map(policy_json).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct PolicyRequest {
    #[serde(rename = "aktiv")]
    active: bool,
    #[serde(rename = "belopsgrense_ore")]
    amount_limit_ore: Option<i64>,
    attestant_person_id: Option<Uuid>,
    /// #101: everything a machine posts needs a human's attestering,
    /// whatever it costs.
    #[serde(rename = "krev_for_maskin")]
    require_for_machine: Option<bool>,
}

pub async fn set_policy(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<PolicyRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ApprovalAdmin).await?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    regnmed_db::set_policy(
        &state.pool,
        company_id,
        request.active,
        request.amount_limit_ore,
        request.attestant_person_id,
        request.require_for_machine,
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn members(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ApprovalAdmin).await?;
    let members = regnmed_db::company_members(&state.pool, company_id).await?;
    Ok(Json(json!({
        "members": members.iter().map(|m| json!({
            "person_id": m.person_id,
            "name": m.name,
            "role": m.role,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct AttesterRequest {
    godkjent: bool,
    note: Option<String>,
}

pub async fn attester(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<AttesterRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ApprovalPerform).await?;
    let display = person.name.as_deref().unwrap_or(&person.sub);
    regnmed_db::attester_inbox_document(
        &state.pool,
        company_id,
        document_id,
        request.godkjent,
        request.note.as_deref(),
        person.person_id,
        display,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "decision": if request.godkjent { "godkjent" } else { "avvist" },
    })))
}

pub async fn trail(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ApprovalRead).await?;
    let rows =
        regnmed_db::attestation_trail(&state.pool, company_id, "inbox_document", document_id)
            .await?;
    Ok(Json(json!({
        "trail": rows.iter().map(|a| json!({
            "decision": a.decision,
            "note": a.note,
            "decided_by": a.decided_by,
            "decided_at": a.created_at.to_rfc3339(),
        })).collect::<Vec<_>>(),
    })))
}

/// The other half of `krev_for_maskin` (migration 0063). Where a company has
/// said that a person attests what a machine posts, a voucher WITHOUT a
/// document has nothing to attest, so it is refused at any amount. The
/// innboks holds its own check, inside the posting transaction.
pub async fn refuse_machine_posting(
    state: &AppState,
    person: &AuthPerson,
    company_id: Uuid,
) -> Result<(), ApiError> {
    if person.integration.is_none() {
        return Ok(());
    }
    match regnmed_db::current_policy(&state.pool, company_id).await? {
        Some(p) if p.active && p.require_for_machine == Some(true) => Err(ApiError::BadRequest(
            "selskapet krever at et menneske attesterer det en maskin bokfører — \
             last dokumentet opp i innboksen, så kan det bokføres derfra"
                .into(),
        )),
        _ => Ok(()),
    }
}
