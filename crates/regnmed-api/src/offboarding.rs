//! Leaving regnmed (docs/personvern.md, #72):
//!
//! - GET  /companies/{id}/closure   closed or not, the history, and what must
//!   be stopped before the company can be closed, and when it is deleted
//! - POST /companies/{id}/closure   close it, or open it again (admin)
//! - GET  /companies/{id}/export    everything the company has, as one ZIP
//! - GET  /companies/{id}/exports   who took it out, and when
//!
//! All but the status take SELSKAP_ADMIN, which cannot be delegated to a
//! machine: the archive holds every fødselsnummer the company has. It is a
//! right that does not mutate, so the way out is open when the subscription
//! is blocked and after the company is closed.

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use regnmed_db::{company_closure, company_deletion, company_export};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

pub async fn closure(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyRead).await?;
    let history = company_closure::history(&state.pool, company_id).await?;
    let blockers = company_closure::blockers(&state.pool, company_id).await?;
    let deletion = company_deletion::terminations(&state.pool, Some(company_id)).await?;
    Ok(Json(json!({
        // Null when the company is open. The dates are null while a paid
        // period still runs.
        "deletion": deletion.first().map(|d| json!({
            "terminated_on": d.terminated_on,
            "deletes_on": d.deletes_on,
            "notice_sent_at": d.notice_sent_at.map(|t| t.to_rfc3339()),
        })),
        "closed": history.first().is_some_and(|r| r.closed),
        "history": history.iter().map(|r| json!({
            "closed": r.closed,
            "note": r.note,
            "created_by": r.created_by,
            "created_at": r.created_at.to_rfc3339(),
        })).collect::<Vec<_>>(),
        "blockers": blockers.iter().map(|b| json!({
            "slug": b.slug(),
            "description": b.description(),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct ClosureRequest {
    pub(crate) closed: bool,
    /// Why. Kept in the history for good.
    note: String,
}

pub async fn set_closure(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<ClosureRequest>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let by = person.display();
    change(&state, company_id, request, person.person_id, by).await
}

pub(crate) async fn change(
    state: &AppState,
    company_id: Uuid,
    request: ClosureRequest,
    person_id: Uuid,
    by: &str,
) -> Result<Json<Value>, ApiError> {
    if request.closed {
        let today = chrono::Utc::now().date_naive();
        let note = &request.note;
        let sessions = company_closure::close(&state.pool, company_id, note, person_id, by, today)
            .await
            .map_err(ApiError::domain)?;
        // On its own, so a closed browser tab does not leave a bank untold.
        let state = state.clone();
        tokio::spawn(async move {
            for (provider, session_id) in sessions {
                crate::bank_feed::end_session(&state, &provider, &session_id).await;
            }
        });
    } else {
        company_closure::reopen(&state.pool, company_id, &request.note, person_id, by)
            .await
            .map_err(ApiError::domain)?;
    }
    Ok(Json(json!({ "closed": request.closed })))
}

pub async fn export(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let by = person.display().to_string();
    let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(company_id)
        .fetch_one(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    let export_id = company_export::begin(&state.pool, company_id, person.person_id, &by).await?;
    let (send, receive) = tokio::sync::mpsc::channel(1);
    tokio::spawn(company_export::run(
        state.pool.clone(),
        company_id,
        export_id,
        by,
        send,
    ));
    let body = futures_util::stream::unfold(receive, |mut receive| async {
        let part = receive.recv().await?;
        Some((part.map(Bytes::from), receive))
    });
    let filename = format!(
        "regnmed_{orgnumber}_{}.zip",
        chrono::Utc::now().format("%Y%m%d")
    );
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Body::from_stream(body),
    )
        .into_response())
}

pub async fn exports(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let rows = company_export::log(&state.pool, company_id).await?;
    Ok(Json(json!({
        "exports": rows.iter().map(|r| json!({
            "id": r.id,
            "created_by": r.created_by,
            "created_at": r.created_at.to_rfc3339(),
            "finished_at": r.finished_at.map(|t| t.to_rfc3339()),
            "files": r.files,
            "missing": r.missing,
        })).collect::<Vec<_>>(),
    })))
}
