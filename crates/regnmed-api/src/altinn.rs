//! A company's approval of regnmed in Altinn (docs/gov.md).
//!
//! - GET  /companies/{id}/altinn/system-user   where the approval stands
//! - POST /companies/{id}/altinn/system-user   request it
//! - POST /companies/{id}/altinn/system-user/check   ask Altinn, request nothing
//!
//! Approving happens in Altinn, by someone with authority at the company.

use axum::Json;
use axum::extract::{Path, State};
use regnmed_db::altinn_system_user::{self, SystemUserRow};
use regnmed_gov::altinn_system_user::CreateOutcome;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::{AppState, SystemUserRail};

const ACCEPTED: &str = "Accepted";
const PENDING: &str = "New";
const TIMED_OUT: &str = "Timedout";
/// Ours, not Altinn's: an approval whose request Altinn no longer has.
const REVOKED: &str = "Revoked";
/// Ours, not Altinn's: an open request for fewer rights than regnmed asks for
/// now, filed before a right was added. A new request replaces it.
const OUTDATED: &str = "Outdated";

fn view(state: &AppState, row: Option<&SystemUserRow>) -> Value {
    let status = row.map(|r| r.status.as_str());
    json!({
        "tilgjengelig": state.system_user.is_some(),
        "status": status,
        "godkjent": status == Some(ACCEPTED),
        "godkjenningslenke": row
            .filter(|r| r.status == PENDING)
            .and_then(|r| r.confirm_url.as_deref()),
        // An approval Altinn reported without a request has nothing to look up.
        "kontrollerbar": row.is_some_and(|r| r.altinn_request_id.is_some()),
    })
}

fn refused(company_id: Uuid, e: anyhow::Error) -> ApiError {
    eprintln!("altinn system user for {company_id}: {e:#}");
    ApiError::BadRequest("Altinn svarte ikke som forventet. Prøv igjen senere.".into())
}

/// Mirrors what Altinn says about an open request or an approval.
async fn refresh(
    state: &AppState,
    rail: &SystemUserRail,
    company_id: Uuid,
    row: SystemUserRow,
) -> Result<SystemUserRow, ApiError> {
    // Revoked is rechecked too: a stray 404 from Altinn must not stick, and
    // Outdated because the old request can still be approved in Altinn.
    let open = [PENDING, ACCEPTED, REVOKED, OUTDATED].contains(&row.status.as_str());
    let Some(id) = row.altinn_request_id.clone().filter(|_| open) else {
        return Ok(row);
    };
    let current = rail
        .client
        .status(&rail.tokens, &id)
        .await
        .map_err(|e| refused(company_id, e))?;
    let (status, confirm_url) = match current {
        Some(current) if current.status == PENDING && !current.asks_for_current_rights() => {
            (OUTDATED.to_string(), None)
        }
        Some(current) => (
            current.status,
            current.confirm_url.or_else(|| row.confirm_url.clone()),
        ),
        None if row.status == PENDING => (TIMED_OUT.to_string(), None),
        None => (REVOKED.to_string(), None),
    };
    if status == row.status && confirm_url == row.confirm_url {
        return Ok(row);
    }
    altinn_system_user::update_status(
        &state.pool,
        company_id,
        &id,
        &status,
        confirm_url.as_deref(),
    )
    .await?;
    Ok(altinn_system_user::get(&state.pool, company_id)
        .await?
        .unwrap_or(row))
}

pub async fn status(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let row = altinn_system_user::get(&state.pool, company_id).await?;
    Ok(Json(view(&state, row.as_ref())))
}

/// Never creates a request, so it is safe to run whenever the page opens.
pub async fn check(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let row = altinn_system_user::get(&state.pool, company_id).await?;
    let (Some(rail), Some(row)) = (state.system_user.clone(), row.clone()) else {
        return Ok(Json(view(&state, row.as_ref())));
    };
    let row = refresh(&state, &rail, company_id, row).await?;
    Ok(Json(view(&state, Some(&row))))
}

pub async fn request(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    crate::terms::require_accepted(&state, company_id).await?;
    let Some(rail) = state.system_user.clone() else {
        return Err(ApiError::BadRequest(
            "Altinn-tilkobling er ikke satt opp.".into(),
        ));
    };
    let by = person
        .name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or(&person.sub);

    let mut existing = altinn_system_user::get(&state.pool, company_id).await?;
    if let Some(row) = existing.clone()
        && [PENDING, OUTDATED].contains(&row.status.as_str())
    {
        // An open request is checked, never replaced by a second one, unless
        // it is Outdated: that one is deleted below and asked for again.
        let row = refresh(&state, &rail, company_id, row).await?;
        if row.status != OUTDATED {
            return Ok(Json(view(&state, Some(&row))));
        }
        existing = Some(row);
    }
    if let Some(row) = &existing
        && let Some(id) = &row.altinn_request_id
        && ![ACCEPTED, TIMED_OUT, REVOKED].contains(&row.status.as_str())
    {
        rail.client
            .delete(&rail.tokens, id)
            .await
            .map_err(|e| refused(company_id, e))?;
    }

    let settings = regnmed_db::company_settings(&state.pool, company_id).await?;
    let redirect = state
        .portal_base
        .as_deref()
        .map(|base| format!("{}/", base.trim_end_matches('/')));
    let outcome = rail
        .client
        .create(&rail.tokens, &settings.orgnumber, redirect.as_deref())
        .await
        .map_err(|e| refused(company_id, e))?;
    let row = match outcome {
        CreateOutcome::Requested(request) => SystemUserRow {
            altinn_request_id: Some(request.id),
            status: request.status,
            confirm_url: request.confirm_url,
        },
        // Any earlier request id is not this approval's, and checking it would
        // report a live approval as revoked.
        CreateOutcome::AlreadyApproved => SystemUserRow {
            altinn_request_id: None,
            status: ACCEPTED.into(),
            confirm_url: None,
        },
    };
    altinn_system_user::save(&state.pool, company_id, &row, by).await?;
    Ok(Json(view(&state, Some(&row))))
}

// --- An accounting firm's client system user (klient-systembruker) ---
//
// - GET  /firms/{id}/altinn/client-system-user          where it stands + clients
// - POST /firms/{id}/altinn/client-system-user          request it {pakke}
// - POST /firms/{id}/altinn/client-system-user/check    ask Altinn: status + clients
//
// All firm-admin only, 404 for anyone else. The firm approves in Altinn and
// delegates its clients there; regnmed only mirrors what Altinn says.

use regnmed_db::altinn_agent::{self, AgentRow};
use regnmed_gov::altinn_system_user::AGENT_PACKAGES;

/// `listing_failed`: the last check could not read the clients from Altinn,
/// so none are counted as delegated until one succeeds.
async fn firm_view(
    state: &AppState,
    firm_id: Uuid,
    listing_failed: bool,
) -> Result<Value, ApiError> {
    let row = altinn_agent::get(&state.pool, firm_id).await?;
    let status = row.as_ref().map(|r| r.status.as_str());
    let clients: Vec<Value> = altinn_agent::client_lines(&state.pool, firm_id)
        .await?
        .into_iter()
        .map(|c| {
            json!({
                "orgnr": c.orgnumber,
                "navn": c.name,
                "oppdrag": c.engaged,
                "delegert": c.delegated,
            })
        })
        .collect();
    Ok(json!({
        "tilgjengelig": state.system_user.is_some(),
        "status": status,
        "godkjent": status == Some(ACCEPTED),
        // Only a request regnmed sent says which package Altinn has.
        "tilgangspakke": row
            .as_ref()
            .filter(|r| r.altinn_request_id.is_some())
            .map(|r| &r.access_package),
        "tilgangspakker": AGENT_PACKAGES,
        "godkjenningslenke": row
            .as_ref()
            .filter(|r| r.status == PENDING)
            .and_then(|r| r.confirm_url.as_deref()),
        "klienter_sjekket": row.as_ref().and_then(|r| r.clients_checked_at),
        "klienter": clients,
        "klientliste_feilet": listing_failed,
    }))
}

/// Firm admin of a regnskapsfører firm. A revisjon firm is refused: every
/// filing on this rail is reporting, and an auditor's engagement is read-only.
async fn require_agent_firm(
    state: &AppState,
    person: &AuthPerson,
    firm_id: Uuid,
) -> Result<String, ApiError> {
    crate::firm_members::require_firm_admin(state, person.person_id, firm_id).await?;
    let (orgnumber, kind) = altinn_agent::firm(&state.pool, firm_id).await?;
    if kind != "regnskap" {
        return Err(ApiError::BadRequest(
            "Klient-systembruker i Altinn gjelder regnskapsførerforetak. Et revisjonsoppdrag \
             i regnmed er lesetilgang, og leverer ingenting til myndighetene."
                .into(),
        ));
    }
    Ok(orgnumber)
}

/// Mirrors the request's status, then — only while approved — the clients
/// Altinn lists. Revocation in Altinn (the system user deleted, a client
/// removed, the regnskapsfører relation ended in Enhetsregisteret) shows up
/// here as a status that is not `Accepted` or a client that is gone, and
/// either takes the client out of `altinn_agent::route` at once.
///
/// A client listing Maskinporten or Altinn REFUSES clears the clients (fail
/// closed): a deleted system user, or an approval regnmed has no request to
/// recheck, shows up as exactly that. A timeout or a 5xx keeps the last
/// list. Answers whether the listing failed.
async fn refresh_agent(
    state: &AppState,
    rail: &SystemUserRail,
    firm_id: Uuid,
    firm_orgnumber: &str,
    row: AgentRow,
) -> Result<bool, ApiError> {
    let failed = |e: anyhow::Error| {
        eprintln!("altinn client system user for firm {firm_id}: {e:#}");
        ApiError::BadRequest("Altinn svarte ikke som forventet. Prøv igjen senere.".into())
    };
    let open = [PENDING, ACCEPTED, REVOKED].contains(&row.status.as_str());
    if let Some(id) = row.altinn_request_id.clone().filter(|_| open) {
        let current = rail
            .client
            .agent_status(&rail.tokens, &id)
            .await
            .map_err(failed)?;
        let (status, confirm_url) = match current {
            Some(current) => (
                current.status,
                current.confirm_url.or_else(|| row.confirm_url.clone()),
            ),
            None if row.status == PENDING => (TIMED_OUT.to_string(), None),
            None => (REVOKED.to_string(), None),
        };
        if status != row.status || confirm_url != row.confirm_url {
            altinn_agent::update_status(&state.pool, firm_id, &id, &status, confirm_url.as_deref())
                .await?;
        }
    }
    if altinn_agent::get(&state.pool, firm_id)
        .await?
        .is_some_and(|r| r.status == ACCEPTED)
    {
        let listed = rail
            .clients
            .delegated_clients(&rail.client_tokens, firm_orgnumber)
            .await;
        match listed {
            Ok(clients) => altinn_agent::replace_clients(&state.pool, firm_id, &clients).await?,
            Err(e) => {
                eprintln!("altinn client list for firm {firm_id}: {e:#}");
                // A refusal is about the access itself: no client is filed
                // for until a listing succeeds. A timeout or a 5xx is not,
                // and keeps the last answer.
                if regnmed_gov::maskinporten::is_refused(&e) {
                    altinn_agent::replace_clients(&state.pool, firm_id, &[]).await?;
                }
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub async fn firm_status(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require_agent_firm(&state, &person, firm_id).await?;
    Ok(Json(firm_view(&state, firm_id, false).await?))
}

/// Never creates a request, so the portal runs it whenever the card opens.
pub async fn firm_check(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let orgnumber = require_agent_firm(&state, &person, firm_id).await?;
    let row = altinn_agent::get(&state.pool, firm_id).await?;
    let mut listing_failed = false;
    if let (Some(rail), Some(row)) = (state.system_user.clone(), row) {
        listing_failed = refresh_agent(&state, &rail, firm_id, &orgnumber, row).await?;
    }
    Ok(Json(firm_view(&state, firm_id, listing_failed).await?))
}

#[derive(serde::Deserialize)]
pub struct AgentRequest {
    #[serde(rename = "pakke")]
    package: String,
}

pub async fn firm_request(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
    Json(body): Json<AgentRequest>,
) -> Result<Json<Value>, ApiError> {
    let orgnumber = require_agent_firm(&state, &person, firm_id).await?;
    if !AGENT_PACKAGES.contains(&body.package.as_str()) {
        return Err(ApiError::BadRequest(format!(
            "Ukjent tilgangspakke. Velg én av: {}.",
            AGENT_PACKAGES.join(", ")
        )));
    }
    let Some(rail) = state.system_user.clone() else {
        return Err(ApiError::BadRequest(
            "Altinn-tilkobling er ikke satt opp.".into(),
        ));
    };
    let failed = |e: anyhow::Error| {
        eprintln!("altinn client system user for firm {firm_id}: {e:#}");
        ApiError::BadRequest("Altinn svarte ikke som forventet. Prøv igjen senere.".into())
    };

    let existing = altinn_agent::get(&state.pool, firm_id).await?;
    // Also without a request id: saving a new row would drop the clients.
    if existing.as_ref().is_some_and(|row| row.status == ACCEPTED) {
        return Err(ApiError::BadRequest(
            "Byrået har alt godkjent regnmed i Altinn. En klient-systembruker kan ikke \
             endres — skal tilgangspakken byttes, slett den i Altinn først."
                .into(),
        ));
    }
    if let Some(row) = existing
        && let Some(id) = row.altinn_request_id.clone()
    {
        // An open request is checked, never replaced by a second one.
        if row.status == PENDING {
            let listing_failed = refresh_agent(&state, &rail, firm_id, &orgnumber, row).await?;
            return Ok(Json(firm_view(&state, firm_id, listing_failed).await?));
        }
        // Rejected (or another final answer): Altinn answers a new request
        // with the old one until it is deleted.
        if ![TIMED_OUT, REVOKED].contains(&row.status.as_str()) {
            rail.client
                .delete(&rail.tokens, &id)
                .await
                .map_err(failed)?;
        }
    }

    let redirect = state
        .portal_base
        .as_deref()
        .map(|base| format!("{}/", base.trim_end_matches('/')));
    let outcome = rail
        .client
        .create_agent(&rail.tokens, &orgnumber, &body.package, redirect.as_deref())
        .await
        .map_err(failed)?;
    let row = match outcome {
        CreateOutcome::Requested(request) => AgentRow {
            altinn_request_id: Some(request.id),
            access_package: body.package,
            status: request.status,
            confirm_url: request.confirm_url,
            clients_checked_at: None,
        },
        // The package is the one Altinn already has, which may not be the
        // one asked for now; the clients check shows what is delegated.
        CreateOutcome::AlreadyApproved => AgentRow {
            altinn_request_id: None,
            access_package: body.package,
            status: ACCEPTED.into(),
            confirm_url: None,
            clients_checked_at: None,
        },
    };
    altinn_agent::save(&state.pool, firm_id, &row, person.display()).await?;
    Ok(Json(firm_view(&state, firm_id, false).await?))
}
