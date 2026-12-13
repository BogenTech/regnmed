//! Automatic payment follow-up (docs/purring.md «Automatisk purring», #68):
//!
//! - GET  /companies/{id}/reminders/automatic   the policy, and every step due
//!   today with what holds it back (empty = the next run sends it)
//! - PUT  /companies/{id}/reminders/automatic   new policy row (admin);
//!   `?preview=true` answers what it would do today and stores nothing
//! - POST /companies/{id}/invoices/{iid}/reminders/pause  one invoice out or in
//!
//! The policy takes SELSKAP_ADMIN, which cannot be delegated to a machine:
//! an agent may never switch on mail to the customers by itself.

use axum::Json;
use axum::extract::{Path, Query, State};
use regnmed_core::reminders::Cadence;
use regnmed_db::auto_reminders::{self, ReminderPolicy};
use regnmed_db::job::Kind;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

async fn due_json(
    state: &AppState,
    company_id: Uuid,
    policy: &ReminderPolicy,
) -> Result<Value, ApiError> {
    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    let due = auto_reminders::due(&state.pool, company_id, policy, today).await?;
    Ok(json!(
        due.iter()
            .map(|d| json!({
                "invoice_id": d.invoice_id,
                "invoice_no": d.invoice_no,
                "party_no": d.party_no,
                "party_name": d.party_name,
                "due_date": d.due_date.to_string(),
                "remaining_ore": d.remaining_ore,
                "steg": d.step.as_str(),
                "holds": d.holds.iter().map(|h| json!({
                    "reason": h.slug(),
                    "description": h.description(),
                })).collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>()
    ))
}

pub async fn get(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReminderRead).await?;
    let policy = auto_reminders::current_policy(&state.pool, company_id).await?;
    let due = match &policy {
        Some(p) if p.active => due_json(&state, company_id, p).await?,
        _ => json!([]),
    };
    let schedule = regnmed_db::schedule::for_company(&state.pool, company_id)
        .await?
        .into_iter()
        .find(|s| s.kind == Kind::ReminderRun.as_str());
    Ok(Json(json!({
        "policy": policy.as_ref().map(|p| json!({
            "active": p.active,
            "reminder_days": p.cadence.reminder,
            "demand_days": p.cadence.demand,
            "collection_notice_days": p.cadence.collection_notice,
            "max_amount_ore": p.max_amount_ore,
            "created_by": p.created_by,
            "created_at": p.created_at.to_rfc3339(),
        })),
        "due": due,
        "next_run": schedule.as_ref().filter(|s| s.active).map(|s| s.next_run_at.to_rfc3339()),
        "last_run": schedule.and_then(|s| s.last).map(|(status, finished, result, error)| json!({
            "status": status,
            "finished_at": finished.map(|t| t.to_rfc3339()),
            "result": result,
            "error": error,
        })),
    })))
}

#[derive(Deserialize)]
pub struct AutoReminderPolicyRequest {
    active: bool,
    /// Days after the due date; null = the step is not used.
    reminder_days: Option<i32>,
    demand_days: Option<i32>,
    collection_notice_days: Option<i32>,
    max_amount_ore: i64,
}

#[derive(Deserialize)]
pub struct SetQuery {
    #[serde(default)]
    preview: bool,
}

pub async fn set(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<SetQuery>,
    Json(request): Json<AutoReminderPolicyRequest>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let cadence = Cadence {
        reminder: request.reminder_days,
        demand: request.demand_days,
        collection_notice: request.collection_notice_days,
    };
    let bad = |e: anyhow::Error| ApiError::BadRequest(e.to_string());
    if query.preview {
        auto_reminders::validate_policy(&cadence, request.max_amount_ore).map_err(bad)?;
        let policy = ReminderPolicy {
            id: None,
            active: request.active,
            cadence,
            max_amount_ore: request.max_amount_ore,
            created_by: person.display().into(),
            created_at: chrono::Utc::now(),
        };
        let due = due_json(&state, company_id, &policy).await?;
        return Ok(Json(json!({ "due": due })));
    }
    auto_reminders::set_policy(
        &state.pool,
        company_id,
        request.active,
        &cadence,
        request.max_amount_ore,
        person.display(),
    )
    .await
    .map_err(bad)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct PauseRequest {
    paused: bool,
    /// Required when the invoice is taken out.
    note: Option<String>,
}

pub async fn pause(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, invoice_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<PauseRequest>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReminderWrite).await?;
    auto_reminders::set_paused(
        &state.pool,
        company_id,
        invoice_id,
        request.paused,
        request.note.as_deref(),
        person.display(),
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}
