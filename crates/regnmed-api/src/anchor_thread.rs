//! Threads anchored on a document (#96, docs/meldinger.md §10).
//!
//! - GET  /companies/{id}/threads/{kind}                  count per anchor, for a list
//! - GET  /companies/{id}/threads/{kind}/{anchor}         the thread
//! - POST /companies/{id}/threads/{kind}/{anchor}         write `{tekst}`
//! - POST /companies/{id}/threads/{kind}/{anchor}/read    move my read mark `{until}`
//!
//! `kind` is `inbox`, `voucher`, `invoice` or `expense`. No new rettighet
//! and no new guard: whoever may READ the anchor may read and write its
//! thread, through the same `access::require` as the anchor itself.
//! Asking about a bilag changes nothing in the books, so a read right is
//! the right size.

use axum::Json;
use axum::extract::{Path, State};
use chrono::{DateTime, Utc};
use regnmed_db::anchor_thread as db;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

/// Checks the caller may read threads of this kind in the company, and
/// -- with an anchor -- that one. Returns the person expense threads are
/// limited to when the caller may only read their own claims.
async fn guard(
    state: &AppState,
    person: Uuid,
    company: Uuid,
    kind: &str,
    anchor: Option<Uuid>,
) -> Result<Option<Uuid>, ApiError> {
    let right = match kind {
        "inbox" | "voucher" => Right::VoucherRead,
        "invoice" => Right::InvoiceRead,
        "expense" => Right::ExpenseReadOwn,
        _ => return Err(ApiError::NotFound),
    };
    let access = require(state, person, company, right).await?;
    let own_only = kind == "expense" && !access.has(Right::ExpenseReadAll);
    let Some(anchor) = anchor else {
        return Ok(own_only.then_some(person));
    };
    if kind == "expense" {
        // The claim's own rule (expenses::readable_receipt): the claimant's
        // and whoever entered it; a draft is nobody else's.
        let (claimant, entered_by, status) =
            regnmed_db::expense_people(&state.pool, company, anchor)
                .await
                .map_err(|_| ApiError::NotFound)?;
        let mine = claimant == person || entered_by == Some(person);
        if !mine && (status == "utkast" || own_only) {
            return Err(ApiError::NotFound);
        }
    } else if !db::anchor_exists(&state.pool, company, kind, anchor).await? {
        return Err(ApiError::NotFound);
    }
    Ok(None)
}

pub async fn summaries(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, kind)): Path<(Uuid, String)>,
) -> Result<Json<Value>, ApiError> {
    let own = guard(&state, person.person_id, company_id, &kind, None).await?;
    let rows = db::summaries(&state.pool, company_id, &kind, person.person_id, own).await?;
    Ok(Json(json!({
        "traader": rows.iter().map(|t| json!({
            "anchor_id": t.anchor_id,
            "meldinger": t.messages,
            "uleste": t.unread,
            "siste": t.last_at,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn get(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, kind, anchor)): Path<(Uuid, String, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    guard(&state, person.person_id, company_id, &kind, Some(anchor)).await?;
    let messages = db::thread(&state.pool, company_id, &kind, anchor).await?;
    Ok(Json(json!({
        "meldinger": messages.iter().map(|m| json!({
            "id": m.id,
            "fra": m.author_name,
            "egen": m.author_person_id == person.person_id,
            "tekst": m.body,
            "tidspunkt": m.created_at,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct PostRequest {
    #[serde(rename = "tekst")]
    text: String,
}

pub async fn post(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, kind, anchor)): Path<(Uuid, String, Uuid)>,
    Json(request): Json<PostRequest>,
) -> Result<Json<Value>, ApiError> {
    guard(&state, person.person_id, company_id, &kind, Some(anchor)).await?;
    let id = db::post(
        &state.pool,
        company_id,
        &kind,
        anchor,
        person.person_id,
        person.display(),
        &request.text,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "message_id": id })))
}

#[derive(Deserialize)]
pub struct ReadRequest {
    until: DateTime<Utc>,
}

pub async fn read(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, kind, anchor)): Path<(Uuid, String, Uuid)>,
    Json(request): Json<ReadRequest>,
) -> Result<Json<Value>, ApiError> {
    guard(&state, person.person_id, company_id, &kind, Some(anchor)).await?;
    // A mark in the future would hide what is said next.
    let until = request.until.min(Utc::now());
    db::mark_read(
        &state.pool,
        person.person_id,
        company_id,
        &kind,
        anchor,
        until,
    )
    .await?;
    Ok(Json(json!({ "ok": true })))
}

/// The bell's thread items: threads the person takes part in, with
/// something unread, in companies where they may still read the anchor.
pub async fn waiting(state: &AppState, person: Uuid) -> Result<Vec<Value>, ApiError> {
    let mut out = Vec::new();
    for t in db::waiting(&state.pool, person).await? {
        if guard(
            state,
            person,
            t.company_id,
            &t.anchor_kind,
            Some(t.anchor_id),
        )
        .await
        .is_err()
        {
            continue;
        }
        out.push(json!({
            "type": "trad",
            "company_id": t.company_id,
            "selskap": t.company_name,
            "anker": t.anchor_kind,
            "anchor_id": t.anchor_id,
            "fra": t.last_author,
            "tekst": t.last_body,
            "tidspunkt": t.last_at.to_rfc3339(),
            "uleste": t.unread,
        }));
    }
    Ok(out)
}
