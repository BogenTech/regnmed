//! Support access over HTTP (docs/auth.md §8): the platform side opens,
//! extends and ends it, the customer's admins read what was done and end it.
//! What it opens is decided in `access::support_rights`.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use regnmed_db::support_access as db;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::platform::PlatformContext;

/// Sends the notices just written, without holding the answer back. What
/// fails is retried by `regnmed work`.
pub(crate) fn send_notices(state: &AppState) {
    let (pool, js) = (state.pool.clone(), state.mailq.clone());
    tokio::spawn(async move {
        if let Err(e) = regnmed_mail::access_notice::send_pending(&pool, js.as_ref()).await {
            eprintln!("access notices failed: {e:#}");
        }
    });
}

fn entry_json(e: &db::Entry) -> serde_json::Value {
    json!({
        "id": e.id,
        "person": e.person_name,
        "reason": e.reason,
        "created_at": e.created_at.to_rfc3339(),
        "expires_at": e.expires_at.to_rfc3339(),
        "active": e.active,
        "events": e.events,
        "requests": e.requests,
        "request_count": e.request_count,
    })
}

pub async fn platform_list(
    State(state): State<AppState>,
    Extension(ctx): Extension<PlatformContext>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let entries = db::list(&state.pool, company_id).await?;
    let mine = entries
        .iter()
        .find(|e| e.active && e.person_id == ctx.person_id);
    Ok(Json(json!({
        // False until the customer's terms allow it.
        "allowed": regnmed_db::terms::support_access_allowed(&state.pool, company_id).await?,
        "mine": mine.map(|e| e.id),
        "entries": entries.iter().map(entry_json).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct OpenRequest {
    reason: String,
}

pub async fn open(
    State(state): State<AppState>,
    Extension(ctx): Extension<PlatformContext>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<OpenRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let id = db::open(&state.pool, company_id, ctx.person_id, &body.reason)
        .await
        .map_err(ApiError::domain)?;
    send_notices(&state);
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
pub struct ExtendRequest {
    /// `changes` or `payroll`.
    kind: String,
    /// Who at the customer asked, and when. A phone call is enough.
    customer_contact: String,
    customer_asked_at: DateTime<Utc>,
}

pub async fn extend(
    State(state): State<AppState>,
    Extension(ctx): Extension<PlatformContext>,
    Path((company_id, access_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<ExtendRequest>,
) -> Result<StatusCode, ApiError> {
    db::extend(
        &state.pool,
        company_id,
        access_id,
        ctx.person_id,
        &body.kind,
        &body.customer_contact,
        body.customer_asked_at,
    )
    .await
    .map_err(ApiError::domain)?;
    send_notices(&state);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn platform_end(
    State(state): State<AppState>,
    Extension(ctx): Extension<PlatformContext>,
    Path((company_id, access_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    db::end(&state.pool, company_id, access_id, ctx.person_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Notices that have not reached the customer, and why.
pub async fn unsent_notices(
    State(state): State<AppState>,
    Extension(_ctx): Extension<PlatformContext>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let unsent = regnmed_db::access_notice::unsent(&state.pool).await?;
    Ok(Json(json!({
        "unsent": unsent.iter().map(|n| json!({
            "company_id": n.company_id,
            "firm_id": n.firm_id,
            "name": n.name,
            "subject": n.subject,
            "created_at": n.created_at.to_rfc3339(),
            "error": n.last_error,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn company_list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::MemberAdmin).await?;
    let entries = db::list(&state.pool, company_id).await?;
    Ok(Json(json!({
        "allowed": regnmed_db::terms::support_access_allowed(&state.pool, company_id).await?,
        "entries": entries.iter().map(entry_json).collect::<Vec<_>>(),
    })))
}

pub async fn company_end(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, access_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    require(&state, person.person_id, company_id, Right::MemberAdmin).await?;
    db::end(&state.pool, company_id, access_id, person.person_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(StatusCode::NO_CONTENT)
}
