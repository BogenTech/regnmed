//! A firm invites its own clients (#419 F1, docs/marketplace.md):
//!
//! - GET  /firms/{fid}/client-invitations              (firm member)
//! - POST /firms/{fid}/client-invitations              {orgnr, epost, role?, melding?} (firm admin)
//! - POST /firms/{fid}/client-invitations/{iid}/revoke (firm admin)
//! - POST /firms/{fid}/client-invitations/{iid}/resend (firm admin)
//! - POST /client-invitations/{iid}/accept             (the recipient)
//! - POST /client-invitations/{iid}/decline            (the recipient)
//!
//! The recipient's open invitations ride on `/me` as `klientinvitasjoner`.
//! An invitation addressed to someone else answers exactly like an
//! unknown id: 404.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::Right;
use crate::auth::{ApiError, AuthPerson};
use crate::firm_members::require_firm_admin;
use crate::mailq::{OutboundMail, publish};
use regnmed_db::client_invitation as db;

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !regnmed_db::is_firm_member(&state.pool, person.person_id, firm_id).await? {
        return Err(ApiError::NotFound);
    }
    let rows = db::list_for_firm(&state.pool, firm_id).await?;
    Ok(Json(json!({
        "invitasjoner": rows.iter().map(|r| json!({
            "id": r.id,
            "orgnr": r.orgnumber,
            "navn": r.company_name,
            "epost": r.email,
            "role": r.role,
            "melding": r.message,
            "invitert_av": r.invited_by,
            "created_at": r.created_at,
            "status": r.status,
            "sist_sendt": r.last_sent,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct InviteRequest {
    #[serde(rename = "orgnr")]
    orgnumber: String,
    #[serde(rename = "epost")]
    email: String,
    /// What the oppdrag will cover (#419): a built-in scope — the firm
    /// cannot see the client's own roles. Absent: the kind's default.
    role: Option<String>,
    #[serde(rename = "melding")]
    message: Option<String>,
}

pub async fn invite(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
    Json(request): Json<InviteRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    // The same registry gate the client would meet on acceptance, so a
    // firm learns now that a deleted or bankrupt enhet cannot be invited.
    let (name, _) = crate::marketplace::onboardable(&state, &request.orgnumber).await?;
    let kind = regnmed_db::firm_kind(&state.pool, firm_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let role =
        crate::engagement::engagement_role(&state, None, &kind, request.role.as_deref()).await?;
    let id = db::invite(
        &state.pool,
        firm_id,
        &request.orgnumber,
        &name,
        &request.email,
        &role,
        request.message.as_deref(),
        person.person_id,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let error = try_send(&state, &person, firm_id, id).await.err();
    Ok(Json(json!({
        "invitasjon_id": id,
        "navn": name,
        "epost_sendt": error.is_none(),
        "epost_grunn": error,
    })))
}

pub async fn revoke(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, invitation_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    db::revoke(&state.pool, firm_id, invitation_id, person.person_id)
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn resend(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, invitation_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    try_send(&state, &person, firm_id, invitation_id)
        .await
        .map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "ok": true })))
}

/// Queues the invitation mail and logs it; returns why it did not go if
/// it did not (same contract as `dispatch::try_send_invitation`).
async fn try_send(
    state: &AppState,
    person: &AuthPerson,
    firm_id: Uuid,
    invitation_id: Uuid,
) -> Result<(), String> {
    let Some(js) = &state.mailq else {
        return Err("e-postutsendelse er ikke konfigurert (NATS_URL)".into());
    };
    let payload = db::email_payload(
        &state.pool,
        firm_id,
        invitation_id,
        state.portal_base.as_deref(),
    )
    .await
    .map_err(|e| format!("{e:#}"))?;
    let id = Uuid::now_v7();
    publish(js, &OutboundMail::from_payload(id, &payload))
        .await
        .map_err(|e| format!("kunne ikke legge i utsendelseskøen: {e:#}"))?;
    let sent_by = person.name.as_deref().unwrap_or(&person.sub);
    db::log_dispatch(
        &state.pool,
        id,
        invitation_id,
        &payload.to,
        &payload.subject,
        sent_by,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

/// The recipient accepts: the company is onboarded with them as its
/// admin (or, if it is already here, they must be the one who manages
/// its oppdrag), and the firm's oppdrag opens.
pub async fn accept(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(invitation_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // A machine cannot consent on a company's behalf.
    if person.integration.is_some() {
        return Err(ApiError::NotFound);
    }
    let invitation = db::open_for(&state.pool, invitation_id, person.person_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let existing =
        regnmed_db::find_company_by_orgnumber(&state.pool, &invitation.orgnumber).await?;
    let (company_id, onboarded) = match existing {
        Some(company_id) => {
            let may = crate::access::lookup(&state, person.person_id, company_id)
                .await?
                .is_some_and(|a| a.has(Right::EngagementAdmin));
            if !may {
                return Err(ApiError::BadRequest(
                    "Selskapet er allerede i regnmed, og du er ikke administrator der. \
                     Be en administrator i selskapet godta, eller be byrået sende \
                     invitasjonen til en av dem."
                        .into(),
                ));
            }
            (company_id, false)
        }
        None => {
            let (name, facts) =
                crate::marketplace::onboardable(&state, &invitation.orgnumber).await?;
            let onboarded = regnmed_db::onboard_company(
                &state.pool,
                &invitation.orgnumber,
                &name,
                person.person_id,
                &facts,
            )
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            (onboarded.company_id, true)
        }
    };
    if let Err(e) = db::accept(&state.pool, invitation_id, person.person_id, company_id).await {
        // The firm revoked it, or another tab answered, after onboarding
        // began. The company stays (the person chose to create it and is
        // its admin), but they must not be told that nothing happened.
        return Err(ApiError::BadRequest(if onboarded {
            "Selskapet er opprettet med deg som administrator, men invitasjonen ble \
             trukket tilbake eller besvart i mellomtiden — byrået har ikke fått \
             oppdrag. Du finner selskapet under Mine selskaper."
                .into()
        } else {
            e.to_string()
        }));
    }
    Ok(Json(json!({
        "company_id": company_id,
        "firm_id": invitation.firm_id,
        "nytt_selskap": onboarded,
    })))
}

pub async fn decline(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(invitation_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if db::open_for(&state.pool, invitation_id, person.person_id)
        .await?
        .is_none()
    {
        return Err(ApiError::NotFound);
    }
    db::decline(&state.pool, invitation_id, person.person_id)
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}
