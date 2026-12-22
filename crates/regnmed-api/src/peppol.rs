//! The Peppol webhook and the sender setup (docs/efaktura.md §3.6, §3.7).
//!
//! The API only checks the signature and queues the raw event, or queues
//! a job. Workers process both, and no provider call is ever made here.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use regnmed_db::job::{self, Kind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

const MAX_BODY: usize = 64 * 1024;

pub async fn recommand_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    // Recommand treats a 4xx as final, so a missing dependency is a 503.
    let (Some(secret), Some(js)) = (&state.peppol_webhook_secret, &state.mailq) else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    if body.len() > MAX_BODY {
        return StatusCode::PAYLOAD_TOO_LARGE;
    }
    let signature = headers
        .get("x-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !regnmed_gov::recommand::verify_webhook(&body, signature, secret) {
        return StatusCode::UNAUTHORIZED;
    }
    let message_id = headers
        .get("x-idempotency-key")
        .and_then(|v| v.to_str().ok())
        .filter(|key| !key.is_empty())
        .map_or_else(|| hex::encode(Sha256::digest(&body)), str::to_string);
    match regnmed_mail::peppol_events::publish(js, &message_id, body.to_vec()).await {
        Ok(()) => StatusCode::OK,
        Err(e) => {
            eprintln!("could not queue a Peppol event: {e:#}");
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

/// Local state only, so the portal can show it without asking the provider.
pub async fn sender_status(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let sender = regnmed_db::peppol::load_sender(&state.pool, company_id).await?;
    Ok(Json(json!({
        "tilgjengelig": state.peppol_webhook_secret.is_some(),
        "aktivert": sender.is_some(),
        "er_verifisert": sender.is_some_and(|s| s.is_verified),
    })))
}

/// Registers the company as a send-only participant, or fetches a new
/// verification link. The link is in the job's result.
pub async fn setup_sender(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    if state.peppol_webhook_secret.is_none() {
        return Err(ApiError::BadRequest(
            "EHF-utsendelse er ikke slått på ennå.".into(),
        ));
    }
    let job_id = job::create_deduped(
        &state.pool,
        company_id,
        Kind::PeppolSenderSetup,
        &company_id.to_string(),
        &json!({}),
        person.name.as_deref().unwrap_or(&person.sub),
        Some(person.person_id),
    )
    .await?;
    crate::jobs::enqueue(&state, job_id).await;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "job_id": job_id, "status": "queued" })),
    ))
}

/// Whether the company receives EHF (docs/efaktura.md §3.8): the newest
/// decision, what the access point confirmed, and who decided what.
pub async fn receiver_status(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let receiver = regnmed_db::peppol_receive::receiver_state(&state.pool, company_id).await?;
    Ok(Json(json!({
        "tilgjengelig": state.peppol_webhook_secret.is_some(),
        "onsket": receiver.wanted,
        "registrert": receiver.registered,
        "endringer": regnmed_db::peppol_receive::decisions(&state.pool, company_id).await?,
    })))
}

#[derive(serde::Deserialize)]
pub struct ReceiverRequest {
    mottar: bool,
}

/// Turns receiving on or off. The decision is logged here; a worker
/// applies the newest one at the access point.
pub async fn set_receiver(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<ReceiverRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    if request.mottar {
        crate::access::refuse_if_closed(&state, company_id).await?;
    }
    if state.peppol_webhook_secret.is_none() {
        return Err(ApiError::BadRequest(
            "EHF-mottak er ikke slått på ennå.".into(),
        ));
    }
    let Some(sender) = regnmed_db::peppol::load_sender(&state.pool, company_id).await? else {
        return Err(ApiError::BadRequest(
            "Selskapet må aktiveres for EHF først.".into(),
        ));
    };
    if request.mottar && !sender.is_verified {
        return Err(ApiError::BadRequest(
            "Selskapet må være verifisert for EHF før det kan ta imot EHF.".into(),
        ));
    }
    let by = person.name.as_deref().unwrap_or(&person.sub);
    let job_id = change_receiver(&state, company_id, request.mottar, by, person.person_id).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "job_id": job_id, "status": "queued" })),
    ))
}

/// Logs the decision and queues the worker that applies it.
pub(crate) async fn change_receiver(
    state: &AppState,
    company_id: Uuid,
    receive: bool,
    by: &str,
    person_id: Uuid,
) -> Result<Uuid, ApiError> {
    regnmed_db::peppol_receive::record_decision(
        &state.pool,
        company_id,
        receive,
        by,
        Some(person_id),
    )
    .await?;
    // One job per decision, not deduped: a decision made while a job runs
    // would otherwise join that job after it last looked. Every job applies
    // the NEWEST decision and looks again before it ends, so they converge.
    let job_id = job::create(
        &state.pool,
        company_id,
        Kind::PeppolReceiverSetup,
        None,
        by,
        Some(person_id),
    )
    .await?;
    crate::jobs::enqueue(state, job_id).await;
    Ok(job_id)
}
