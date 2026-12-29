//! Byrå membership administration (#78, docs/marketplace.md):
//!
//! - GET    /firms/{fid}/access                 members of the firm
//! - PUT    /firms/{fid}/access/{person_id}     change role
//! - DELETE /firms/{fid}/access/{person_id}     deactivate
//! - PUT    /firms/{fid}/access/{person_id}/clients  which clients they work with
//! - POST   /firms/{fid}/access/{person_id}/restore
//! - GET    /firms/{fid}/access/history         who let whom in
//! - GET    /firms/{fid}/invitations            open invitations
//! - POST   /firms/{fid}/invitations            invite an e-mail address
//! - DELETE /firms/{fid}/invitations/{iid}      revoke
//! - POST   /firms/{fid}/invitations/{iid}/resend
//!
//! Everything requires an ACTIVE ADMIN of the firm — a firm member
//! reaches the firm's clients, so membership is portfolio access.
//! Non-admins (and strangers) get 404, never 403: the firm's existence
//! is not theirs to probe.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{ApiError, AuthPerson};
use crate::mailq::{OutboundMail, publish};

pub(crate) async fn require_firm_admin(
    state: &AppState,
    person_id: Uuid,
    firm_id: Uuid,
) -> Result<(), ApiError> {
    if !regnmed_db::firm_members::is_firm_admin(&state.pool, person_id, firm_id).await? {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub async fn list_access(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    let members = regnmed_db::firm_members::list_members(&state.pool, firm_id).await?;
    Ok(Json(json!({
        "medlemmer": members.iter().map(|m| json!({
            "person_id": m.person_id,
            "navn": m.name,
            "epost": m.email,
            "rolle": m.role,
            "aktiv": m.active,
            // null = every client, also the ones that come later.
            "klienter": m.clients,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct RoleRequest {
    #[serde(rename = "rolle")]
    role: String,
}

pub async fn set_role(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, person_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<RoleRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    regnmed_db::firm_members::set_role(
        &state.pool,
        firm_id,
        person_id,
        &request.role,
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

/// Which clients a member or an invitee works with. `alle_klienter` is
/// said outright: a forgotten list must never mean «all of them».
fn chosen_clients(all: bool, clients: &[Uuid]) -> Result<Option<&[Uuid]>, ApiError> {
    match (all, clients) {
        (true, []) => Ok(None),
        (true, _) => Err(ApiError::BadRequest(
            "velg enten alle klienter eller en liste, ikke begge".into(),
        )),
        (false, ids) => Ok(Some(ids)),
    }
}

#[derive(Deserialize)]
pub struct ClientsRequest {
    #[serde(rename = "alle_klienter")]
    all_clients: bool,
    #[serde(rename = "klienter", default)]
    clients: Vec<Uuid>,
}

pub async fn set_clients(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, person_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<ClientsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    regnmed_db::firm_members::set_clients(
        &state.pool,
        firm_id,
        person_id,
        chosen_clients(request.all_clients, &request.clients)?,
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn revoke_access(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, person_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    regnmed_db::firm_members::set_active(&state.pool, firm_id, person_id, false, person.person_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn restore_access(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, person_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    regnmed_db::firm_members::set_active(&state.pool, firm_id, person_id, true, person.person_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn access_history(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    let rader = regnmed_db::firm_members::tilgangshistorikk(&state.pool, firm_id).await?;
    Ok(Json(json!({
        "endringer": rader.iter().map(|e| json!({
            "navn": e.name,
            "endring": e.change,
            "fra_rolle": e.from_role,
            "til_rolle": e.to_role,
            // Names, only on klienter_endret; null there = all clients.
            "fra_klienter": e.from_clients,
            "til_klienter": e.to_clients,
            "utfort_av": e.performed_by,
            "kilde": e.source,
            "tidspunkt": e.created_at.to_rfc3339(),
        })).collect::<Vec<_>>(),
    })))
}

pub async fn list_invitations(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    let rader = regnmed_db::firm_members::list_invitations(&state.pool, firm_id).await?;
    Ok(Json(json!({
        "invitasjoner": rader.iter().map(|i| json!({
            "id": i.id,
            "epost": i.email,
            "rolle": i.role,
            "klienter": i.clients,
            "invitert_av": i.invited_by,
            "tidspunkt": i.created_at.to_rfc3339(),
            "sist_sendt": i.sist_sendt.map(|t| t.to_rfc3339()),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct InviteRequest {
    #[serde(rename = "epost")]
    email: String,
    #[serde(rename = "rolle")]
    role: String,
    /// Absent = all clients, unless `klienter` is given.
    #[serde(rename = "alle_klienter")]
    all_clients: Option<bool>,
    #[serde(rename = "klienter")]
    clients: Option<Vec<Uuid>>,
}

/// Invites an e-mail address into the firm. As on the company side, the
/// response never says whether the address already has a user with us,
/// and a mail-queue outage never fails the invitation — the invitation
/// IS the grant, the mail only announces it.
pub async fn invite(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
    Json(request): Json<InviteRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    let id = regnmed_db::firm_members::inviter(
        &state.pool,
        firm_id,
        &request.email,
        &request.role,
        chosen_clients(
            request.all_clients.unwrap_or(request.clients.is_none()),
            request.clients.as_deref().unwrap_or_default(),
        )?,
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;

    let error = try_send_firm_invitation(&state, &person, firm_id, id)
        .await
        .err();
    Ok(Json(json!({
        "invitasjon_id": id,
        "epost_sendt": error.is_none(),
        "epost_grunn": error,
    })))
}

pub async fn revoke_invitation(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, invitation_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    regnmed_db::firm_members::revoke_invitation(
        &state.pool,
        firm_id,
        invitation_id,
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

/// Queues the firm-invitation mail and logs it in the shared utsendelse
/// log; returns why it did not go if it did not (see
/// `utsendelse::try_send_invitation` — same contract).
async fn try_send_firm_invitation(
    state: &AppState,
    person: &AuthPerson,
    firm_id: Uuid,
    invitation_id: Uuid,
) -> Result<(), String> {
    let Some(js) = &state.mailq else {
        return Err("e-postutsendelse er ikke konfigurert (NATS_URL)".into());
    };
    let payload = regnmed_db::firm_members::firm_invitation_email_payload(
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
    let sent_by = person.display();
    regnmed_db::firm_members::log_firm_dispatch(
        &state.pool,
        id,
        invitation_id,
        &payload.to,
        &payload.subject,
        sent_by,
    )
    .await
    .map_err(|e| format!("{e:#}"))?;
    Ok(())
}

pub async fn resend_invitation(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, invitation_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_admin(&state, person.person_id, firm_id).await?;
    try_send_firm_invitation(&state, &person, firm_id, invitation_id)
        .await
        .map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "epost_sendt": true })))
}
