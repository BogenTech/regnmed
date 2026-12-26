//! Machine access: who gets in, and what they have done
//! (docs/integrations.md, #45).
//!
//! - GET    /companies/{id}/integrations              grants + usage today
//! - POST   /companies/{id}/integrations              grant access (admin)
//! - POST   /companies/{id}/integrations/{iid}/revoke revoke (admin)
//! - GET    /companies/{id}/integrations/log          changing calls
//! - PUT    /companies/{id}/integrations/personal-agents  allow them or not (admin)
//!
//! Granting and revoking require admin — that is letting a robot into the
//! company's books. Reading the list and the log requires only access: a
//! revisor must be able to see which machines have written.
//!
//! Since #101 the grant carries a ROLE NAME, the same vocabulary a
//! member gets, `admin` included when the owner decides it. The ceiling
//! is `Rett::kan_delegeres`, enforced where access is resolved
//! (`access::slaa_opp`) rather than by a shorter list of roles here: a
//! machine does the work, but never widens anyone's access.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, Role, require};
use crate::auth::{ApiError, AuthPerson};

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::IntegrationRead).await?;
    let rows = regnmed_db::list_integrations(&state.pool, company_id).await?;
    let personal = regnmed_db::list_personal_agents(&state.pool, company_id).await?;
    Ok(Json(json!({
        // The programs the company's people have signed in themselves
        // (docs/agent.md «Koble til agenten din»). They hold no grant.
        "personal_agents": {
            // Where one connects. Null = this installation has no such door.
            "url": state.verifier.mcp_resource(),
            "allowed": regnmed_db::personal_agents_allowed(&state.pool, company_id).await?,
            "agents": personal.iter().map(|a| json!({
                "integration_id": a.integration_id,
                "name": a.name,
                "client_id": a.client_id,
                "owner": a.owner,
                "first_used": a.first_used.to_string(),
                "last_used": a.last_used.to_string(),
                "calls_today": a.calls_today,
            })).collect::<Vec<_>>(),
        },
        "integrasjoner": rows.iter().map(|g| json!({
            "grant_id": g.grant_id,
            "integration_id": g.integration_id,
            "person_id": g.person_id,
            "client_id": g.client_id,
            "navn": g.name,
            "kontakt": g.contact,
            "access": g.access,
            "valid_from": g.valid_from.to_string(),
            "valid_to": g.valid_to.map(|d| d.to_string()),
            "aktiv": g.valid_to.is_none(),
            "created_by": g.created_by,
            "revoked_by": g.revoked_by,
            "rate_limit_min": g.rate_limit_min,
            "kall_i_dag": g.calls_today,
            "avatar_farge": g.avatar_color,
            "avatar_ikon": g.avatar_icon,
            "system_prompt": g.system_prompt,
            "llm": g.llm.as_ref().map(|(lev, model)| json!({
                "leverandor": lev, "modell": model
            })),
            "klient_lagret": g.client_secret_stored,
        })).collect::<Vec<_>>(),
        // The face's colours are served from the code that validates
        // them, so the picker cannot offer one the server rejects.
        "farger": regnmed_db::AVATAR_FARGER,
        // Whether this installation can store a provider key at all
        // (docs/agent.md §8) — the portal offers the form only then.
        "llm_tilgjengelig": state.sealing_key.is_some(),
        // Whether this installation can create an agent's identity for
        // the customer (docs/agent.md §8.6). False means the portal has
        // to ask for a client_id, as it always did.
        "kan_opprette": state.regnid.is_some() && state.sealing_key.is_some(),
        "leverandorer": regnmed_db::agentllm::LEVERANDORER
            .iter()
            .map(|(name, url)| json!({ "navn": name, "base_url": url }))
            .collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct PersonalAgentsRequest {
    allowed: bool,
}

/// Turns personal agents on or off for the whole company. Off takes effect
/// on the next call: the company is then unknown to every one of them.
pub async fn set_personal_agents(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<PersonalAgentsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::IntegrationAdmin,
    )
    .await?;
    regnmed_db::set_personal_agents_allowed(
        &state.pool,
        company_id,
        request.allowed,
        person.display(),
    )
    .await?;
    Ok(Json(json!({ "allowed": request.allowed })))
}

#[derive(Deserialize)]
pub struct GrantRequest {
    /// The client_id the IdP issues tokens for — the token's `sub`.
    client_id: String,
    #[serde(rename = "navn")]
    name: String,
    #[serde(rename = "kontakt")]
    contact: Option<String>,
    /// A role name, exactly as a member gets one: a built-in role or one
    /// of the company's own (#101). `revisor` is not assignable here any
    /// more than it is to a person — it follows a revisjonsoppdrag.
    access: String,
}

/// The roles an owner may hand a machine.
///
/// `revisor` is absent for the same reason it is absent for people: it
/// comes from an oppdrag, never from an assignment. `ukjent` is not a
/// role. Everything else is on the table — including `admin`, which is
/// the revision #101 made explicitly: the ceiling is
/// [`Rett::kan_delegeres`], enforced in the access lookup, not a
/// shorter list of roles here.
const TILDELBARE: [Role; 5] = [
    Role::Employee,
    Role::Read,
    Role::Payroll,
    Role::Bookkeeping,
    Role::Admin,
];

/// Refuses a role name that is neither built-in nor one of the
/// company's own ACTIVE roles. Without this a typo would be stored and
/// then resolve to `Rolle::Ukjent` — an integration with a grant and no
/// access, which looks like a bug in the API rather than in the request.
async fn require_valid_role(
    state: &AppState,
    company_id: Uuid,
    name: &str,
) -> Result<(), ApiError> {
    let name = name.trim();
    if TILDELBARE.iter().any(|r| r.slug() == name) {
        return Ok(());
    }
    let own = regnmed_db::roles::list_roller(&state.pool, company_id).await?;
    if own.iter().any(|r| r.active && r.name == name) {
        return Ok(());
    }
    let choice: Vec<&str> = TILDELBARE
        .iter()
        .map(|r| r.slug())
        .chain(own.iter().filter(|r| r.active).map(|r| r.name.as_str()))
        .collect();
    Err(ApiError::BadRequest(format!(
        "«{name}» er ingen rolle i dette selskapet — velg en av: {}",
        choice.join(", ")
    )))
}

pub async fn grant(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<GrantRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::IntegrationAdmin,
    )
    .await?;
    require_valid_role(&state, company_id, &request.access).await?;
    let by = person.display().to_string();
    let id = regnmed_db::grant_integration(
        &state.pool,
        company_id,
        &request.client_id,
        &request.name,
        request.contact.as_deref(),
        &request.access,
        &by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "integration_id": id })))
}

#[derive(Deserialize)]
pub struct AgentRequest {
    #[serde(rename = "navn")]
    name: String,
    /// A role name, exactly as a member gets one.
    access: String,
    #[serde(rename = "kontakt")]
    contact: Option<String>,
    #[serde(rename = "avatar_farge")]
    avatar_color: Option<String>,
    #[serde(rename = "avatar_ikon")]
    avatar_icon: Option<String>,
    /// Extra instructions on top of the role prompt.
    system_prompt: Option<String>,
    /// An EXISTING client_id, for an agent the customer runs themselves
    /// (docs/agent.md §8, the first rail). Left out, the identity is
    /// created for them — which is the whole point of this endpoint.
    client_id: Option<String>,
    /// The model. Optional: an agent may be created now and given a
    /// provider later, and an agent on the customer's own machine never
    /// needs one here at all.
    #[serde(rename = "leverandor")]
    supplier: Option<String>,
    base_url: Option<String>,
    #[serde(rename = "modell")]
    model: Option<String>,
    #[serde(rename = "api_nokkel")]
    api_key: Option<String>,
}

/// Creates a fresh machine identity in regnid and returns its client_id
/// and secret -- the one step a customer cannot do for themselves
/// (docs/agent.md §8.6). regnmed's own provisioning secret is the only
/// system-wide credential; each agent still gets an identity of its own.
async fn provision_identity(state: &AppState, name: &str) -> Result<(String, String), ApiError> {
    let Some(cfg) = state.regnid.as_ref() else {
        return Err(ApiError::BadRequest(
            "denne installasjonen kan ikke opprette agentidentiteter selv — \
             oppgi en client_id fra påloggingstjenesten (docs/agent.md §8.6)"
                .into(),
        ));
    };
    // The secret has to be stored sealed, so refuse before creating
    // anything we would then have to throw away.
    if state.sealing_key.is_none() {
        return Err(ApiError::BadRequest(
            "vertsagenter er ikke satt opp på denne installasjonen \
             (AGENT_SEALING_KEY mangler)"
                .into(),
        ));
    }
    let client_id = format!("agent-{}", Uuid::now_v7().simple());
    let client = regnmed_gov::regnid::Regnid::new(
        cfg.base_url
            .as_deref()
            .unwrap_or_else(|| state.verifier.issuer()),
        &cfg.client_id,
        &cfg.client_secret,
    )
    .create_machine_client(
        &client_id,
        name.trim(),
        state.verifier.audience().unwrap_or_default(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok((client.client_id, client.client_secret))
}

/// Creates an agent in one call: identity, access, face, instructions
/// and model (docs/agent.md §8.6).
///
/// This is the same thing `grant` does, plus the two steps a customer
/// could not do for themselves — registering the OIDC client and
/// storing its secret. Nothing about the authorization model changes:
/// the agent is still a `person` with a grant, and the role on that
/// grant is still what every call it makes is checked against.
///
/// Order matters for what a half-finished run leaves behind. The IdP
/// client is created FIRST, because a machine client with no grant can
/// get a token and do nothing at all — it is inert. The reverse order
/// would leave the customer looking at an agent in their own list that
/// can never authenticate.
pub async fn create_agent(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<AgentRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::IntegrationAdmin,
    )
    .await?;
    require_valid_role(&state, company_id, &request.access).await?;
    let by = person.display().to_string();

    let oppgitt = request
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());

    // Provision only when no client_id was given. A customer bringing
    // their own agent keeps the identity they already have.
    let (client_id, secret) = match oppgitt {
        Some(client_id) => (client_id.to_string(), None),
        None => {
            let (client_id, secret) = provision_identity(&state, &request.name).await?;
            (client_id, Some(secret))
        }
    };

    let integration_id = regnmed_db::grant_integration(
        &state.pool,
        company_id,
        &client_id,
        &request.name,
        request.contact.as_deref(),
        &request.access,
        &by,
    )
    .await
    .map_err(ApiError::domain)?;

    // The face and the instructions are one update, and a failure here
    // is not worth losing the agent over: it is editable afterwards
    // from the same card, so say what went wrong and keep the agent.
    let mut warnings: Vec<String> = Vec::new();
    let har_metadata = request.avatar_color.is_some()
        || request.avatar_icon.is_some()
        || request.system_prompt.is_some()
        || request.contact.is_some();
    if har_metadata
        && let Err(e) = regnmed_db::update_integration(
            &state.pool,
            company_id,
            integration_id,
            &request.name,
            request.contact.as_deref(),
            request.avatar_color.as_deref(),
            request.avatar_icon.as_deref(),
            request.system_prompt.as_deref(),
        )
        .await
    {
        warnings.push(format!("agenten ble opprettet, men {e:#}"));
    }

    if let Some(secret) = secret {
        let key = state
            .sealing_key
            .as_ref()
            .expect("sjekket før klienten ble opprettet");
        regnmed_db::agentllm::sett_klienthemmelighet(
            &state.pool,
            key,
            company_id,
            integration_id,
            &secret,
        )
        .await
        .map_err(ApiError::domain)?;
    }

    // The model, when the form carried one. Partial model fields are a
    // mistake worth naming rather than storing half of.
    let model = request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let api_key = request
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty());
    match (model, api_key) {
        (Some(model), Some(api_key)) => {
            let Some(key) = state.sealing_key.as_ref() else {
                return Err(ApiError::BadRequest(
                    "vertsagenter er ikke satt opp på denne installasjonen \
                     (AGENT_SEALING_KEY mangler)"
                        .into(),
                ));
            };
            regnmed_db::agentllm::sett_llm(
                &state.pool,
                key,
                company_id,
                integration_id,
                request.supplier.as_deref().unwrap_or("openai"),
                request.base_url.as_deref(),
                model,
                api_key,
                &by,
            )
            .await
            .map_err(ApiError::domain)?;
        }
        (None, None) => {}
        _ => {
            warnings.push(
                "agenten ble opprettet uten modell — både modell og API-nøkkel må oppgis".into(),
            );
        }
    }

    Ok(Json(json!({
        "integration_id": integration_id,
        "client_id": client_id,
        // Whether this agent can work on its own, or is waiting for
        // somebody to finish setting it up.
        "klar": model.is_some() && api_key.is_some(),
        "advarsler": warnings,
    })))
}

#[derive(Deserialize)]
pub struct EndreRequest {
    #[serde(rename = "navn")]
    name: String,
    #[serde(rename = "kontakt")]
    contact: Option<String>,
    #[serde(rename = "avatar_farge")]
    avatar_color: Option<String>,
    #[serde(rename = "avatar_ikon")]
    avatar_icon: Option<String>,
    /// Extra instructions for this agent, on top of the role prompt
    /// (docs/agent.md §8.6). Empty clears them.
    system_prompt: Option<String>,
}

/// Rename an agent and give it a face (docs/agent.md §8.1). Takes
/// `IntegrasjonAdmin` like the grant itself: a name is what the trail
/// shows for everything the robot does, so changing it is administering
/// machine access, not decoration.
pub async fn endre(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, integration_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<EndreRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::IntegrationAdmin,
    )
    .await?;
    regnmed_db::update_integration(
        &state.pool,
        company_id,
        integration_id,
        &request.name,
        request.contact.as_deref(),
        request.avatar_color.as_deref(),
        request.avatar_icon.as_deref(),
        request.system_prompt.as_deref(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "navn": request.name.trim() })))
}

#[derive(Deserialize)]
pub struct RoleRequest {
    access: String,
}

/// Changes an agent's role. One call, because that is how the user
/// thinks about it; underneath it is still revoke plus a new grant, so
/// the dated trail keeps the old role true for the time it applied.
pub async fn role(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, integration_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<RoleRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::IntegrationAdmin,
    )
    .await?;
    require_valid_role(&state, company_id, &request.access).await?;
    regnmed_db::endre_integrasjonsrolle(
        &state.pool,
        company_id,
        integration_id,
        &request.access,
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "access": request.access.trim() })))
}

pub async fn revoke(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, integration_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::IntegrationAdmin,
    )
    .await?;
    let by = person.display().to_string();
    regnmed_db::revoke_integration(&state.pool, company_id, integration_id, &by)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "revoked": true })))
}

pub async fn log(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::IntegrationRead).await?;
    let rows = regnmed_db::integration_calls(&state.pool, company_id).await?;
    Ok(Json(json!({
        "kall": rows.iter().map(|c| json!({
            "navn": c.name,
            "method": c.method,
            "path": c.path,
            "status": c.status,
            "tidspunkt": c.created_at.to_rfc3339(),
        })).collect::<Vec<_>>(),
    })))
}

// ---- Vertsagent: kundens egen LLM-leverandør (docs/agent.md §8) ----

#[derive(Deserialize)]
pub struct LlmRequest {
    #[serde(rename = "leverandor")]
    supplier: String,
    base_url: Option<String>,
    #[serde(rename = "modell")]
    model: String,
    /// The customer's own key. Goes in sealed and never comes back out:
    /// [`llm`] reports whether one is set, never what it is.
    #[serde(rename = "api_nokkel")]
    api_key: String,
}

/// The provider this agent uses, and whether a key is stored. The key
/// itself has no route out of here — see docs/agent.md §8.
pub async fn llm(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, integration_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::IntegrationRead).await?;
    let config = regnmed_db::agentllm::hent_llm(&state.pool, company_id, integration_id).await?;
    Ok(Json(json!({
        // Without a sealing key the rail is off, and the portal says so
        // rather than offering a form that would store a key we cannot
        // protect.
        "tilgjengelig": state.sealing_key.is_some(),
        "leverandorer": regnmed_db::agentllm::LEVERANDORER
            .iter()
            .map(|(name, url)| json!({ "navn": name, "base_url": url }))
            .collect::<Vec<_>>(),
        // Whether the worker can authenticate AS this agent at all.
        // Without it a model is configured but nothing can run it, and
        // the portal must be able to say which half is missing.
        "klient_lagret": regnmed_db::agentllm::har_klienthemmelighet(
            &state.pool, integration_id).await?,
        "oppsett": config.filter(|o| o.active).map(|o| json!({
            "leverandor": o.supplier,
            "base_url": o.base_url,
            "modell": o.model,
            "satt_av": o.set_by,
            "satt_at": o.created_at.to_rfc3339(),
            "nokkel_lagret": true,
        })),
    })))
}

async fn set_model(
    state: &AppState,
    key: &regnmed_core::secret::SealingKey,
    company_id: Uuid,
    integration_id: Uuid,
    request: &LlmRequest,
    by: &str,
) -> Result<(), ApiError> {
    regnmed_db::agentllm::sett_llm(
        &state.pool,
        key,
        company_id,
        integration_id,
        &request.supplier,
        request.base_url.as_deref(),
        &request.model,
        &request.api_key,
        by,
    )
    .await
    .map_err(ApiError::domain)
}

/// Records the provider and seals the key. Takes `IntegrasjonAdmin`:
/// this decides which company the ledger's contents are sent to, and
/// whose bill they are sent on.
pub async fn sett_llm(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, integration_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<LlmRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::IntegrationAdmin,
    )
    .await?;
    let Some(key) = state.sealing_key.as_ref() else {
        return Err(ApiError::BadRequest(
            "vertsagenter er ikke satt opp på denne installasjonen (AGENT_SEALING_KEY mangler)"
                .into(),
        ));
    };
    // The worker logs in AS the agent, so it needs the agent's own
    // secret. An agent made with «Ny agent» has it; one registered by
    // hand with its own client_id never gave it to us, and regnid keeps
    // only a hash. Nobody should be asked for it: the agent is moved to
    // a fresh identity in the background -- same name, face, role and
    // instructions -- and the old identity's grant is ended LAST, so a
    // failure on the way leaves the old agent exactly as it was.
    let mut integration_id = integration_id;
    if !regnmed_db::agentllm::har_klienthemmelighet(&state.pool, integration_id).await? {
        let old = regnmed_db::list_integrations(&state.pool, company_id)
            .await?
            .into_iter()
            .find(|g| g.integration_id == integration_id && g.valid_to.is_none())
            .ok_or(ApiError::NotFound)?;
        let (client_id, secret) = provision_identity(&state, &old.name).await?;
        let new_id = regnmed_db::grant_integration(
            &state.pool,
            company_id,
            &client_id,
            &old.name,
            old.contact.as_deref(),
            &old.access,
            person.display(),
        )
        .await
        .map_err(ApiError::domain)?;
        // Everything after the new grant either completes or ends that
        // grant again: a model the provider check refuses (a bad
        // address, say) must not leave a second, half-made agent.
        let moved = async {
            regnmed_db::update_integration(
                &state.pool,
                company_id,
                new_id,
                &old.name,
                old.contact.as_deref(),
                old.avatar_color.as_deref(),
                old.avatar_icon.as_deref(),
                old.system_prompt.as_deref(),
            )
            .await
            .map_err(ApiError::domain)?;
            regnmed_db::agentllm::sett_klienthemmelighet(
                &state.pool,
                key,
                company_id,
                new_id,
                &secret,
            )
            .await
            .map_err(ApiError::domain)?;
            set_model(&state, key, company_id, new_id, &request, person.display()).await?;
            Ok::<(), ApiError>(())
        }
        .await;
        if let Err(e) = moved {
            let _ =
                regnmed_db::revoke_integration(&state.pool, company_id, new_id, person.display())
                    .await;
            return Err(e);
        }
        regnmed_db::revoke_integration(&state.pool, company_id, integration_id, person.display())
            .await
            .map_err(ApiError::domain)?;
        integration_id = new_id;
    } else {
        set_model(
            &state,
            key,
            company_id,
            integration_id,
            &request,
            person.display(),
        )
        .await?;
    }
    Ok(Json(
        json!({ "leverandor": request.supplier, "integration_id": integration_id }),
    ))
}

/// Turns the agent's model off. The row stays: which provider held this
/// company's data, and when, outlives the decision to stop using it.
pub async fn fjern_llm(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, integration_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::IntegrationAdmin,
    )
    .await?;
    regnmed_db::agentllm::fjern_llm(&state.pool, company_id, integration_id, person.display())
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "aktiv": false })))
}
