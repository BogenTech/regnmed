//! OIDC relying party: token verification and the authenticated-person
//! extractor.
//!
//! regnmed never sees a password and never bakes in IdP specifics — any
//! OIDC-compliant issuer works (networco-id today). The token proves
//! *identity only*; authorization is resolved from regnmed's own tables
//! (see `regnmed_db::tenancy`).

use anyhow::{Context, Result, bail};
use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::{StatusCode, header, request::Parts};
use axum::response::{IntoResponse, Response};
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::AppState;

/// Claims regnmed reads from an access token — identity only, no roles.
#[derive(Debug, Deserialize)]
pub struct TokenClaims {
    pub sub: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    /// The program the token was issued to (RFC 9068).
    #[serde(default)]
    pub client_id: Option<String>,
}

#[derive(Deserialize)]
struct DiscoveryDoc {
    issuer: String,
    jwks_uri: String,
}

pub struct Verifier {
    issuer: String,
    audience: Option<String>,
    /// The address of `/mcp`, and the audience of the tokens issued for it.
    /// None = this installation has no hosted MCP server.
    mcp_resource: Option<String>,
    jwks: RwLock<JwkSet>,
    /// None when the JWKS was loaded statically (dev/tests) — no refresh.
    jwks_uri: Option<String>,
    http: reqwest::Client,
}

impl Verifier {
    /// Configuration from the environment:
    /// - `OIDC_ISSUER` (required) — standard discovery via
    ///   `/.well-known/openid-configuration`.
    /// - `OIDC_AUDIENCE` (optional) — enforced when set.
    /// - `OIDC_JWKS_FILE` (dev/tests only) — load the JWKS from disk
    ///   instead of discovery. Signatures are still fully validated.
    pub async fn from_env() -> Result<Self> {
        let issuer = std::env::var("OIDC_ISSUER").context("OIDC_ISSUER is not set")?;
        let audience = std::env::var("OIDC_AUDIENCE").ok();
        if let Ok(path) = std::env::var("OIDC_JWKS_FILE") {
            let raw = std::fs::read_to_string(&path)
                .with_context(|| format!("reading OIDC_JWKS_FILE {path}"))?;
            let jwks: JwkSet = serde_json::from_str(&raw).context("parsing OIDC_JWKS_FILE")?;
            return Ok(Self::from_jwks(&issuer, audience, jwks));
        }
        // A pod that just started may not resolve the IdP yet (test's
        // homelab DNS answered EAI_AGAIN twice on 2026-11-09), and the IdP
        // may be restarting in the same rollout: retry for ~30 s before
        // giving up, instead of crash-looping on the first miss.
        let mut delay = std::time::Duration::from_secs(1);
        for attempt in 1.. {
            match Self::discover(&issuer, audience.clone()).await {
                Ok(v) => return Ok(v),
                Err(e) if attempt < 6 => {
                    eprintln!(
                        "OIDC discovery attempt {attempt} failed, retrying in {delay:?}: {e:#}"
                    );
                    tokio::time::sleep(delay).await;
                    delay *= 2;
                }
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    pub async fn discover(issuer: &str, audience: Option<String>) -> Result<Self> {
        let http = reqwest::Client::new();
        let url = format!(
            "{}/.well-known/openid-configuration",
            issuer.trim_end_matches('/')
        );
        let doc: DiscoveryDoc = http
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .with_context(|| format!("fetching OIDC discovery document from {url}"))?;
        if doc.issuer.trim_end_matches('/') != issuer.trim_end_matches('/') {
            bail!(
                "issuer mismatch: configured {issuer}, discovery document says {}",
                doc.issuer
            );
        }
        let jwks: JwkSet = http
            .get(&doc.jwks_uri)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .with_context(|| format!("fetching JWKS from {}", doc.jwks_uri))?;
        Ok(Self {
            // Validate against the discovery document's exact issuer value —
            // that is the string the IdP puts in the `iss` claim.
            issuer: doc.issuer,
            audience,
            mcp_resource: None,
            jwks: RwLock::new(jwks),
            jwks_uri: Some(doc.jwks_uri),
            http,
        })
    }

    /// The issuer this API validates tokens from. Also the address of
    /// the IdP itself, which is why provisioning an agent's identity
    /// does not need a second URL to be configured and kept in step.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// The audience this API REQUIRES, when it requires one. A client
    /// created without it authenticates and then gets 401 on every
    /// call, so whoever creates one must read it from here rather than
    /// from a constant that can drift (CLAUDE.md point 56).
    pub fn audience(&self) -> Option<&str> {
        self.audience.as_deref()
    }

    pub fn from_jwks(issuer: &str, audience: Option<String>, jwks: JwkSet) -> Self {
        Self {
            issuer: issuer.to_string(),
            audience,
            mcp_resource: None,
            jwks: RwLock::new(jwks),
            jwks_uri: None,
            http: reqwest::Client::new(),
        }
    }

    /// Turns `/mcp` on at `resource`. The two audiences must differ and both
    /// be required: what holds a personal agent to its ceiling is that its
    /// token is worth nothing outside `/mcp`.
    pub fn with_mcp(mut self, resource: Option<String>) -> Result<Self> {
        if let Some(resource) = &resource {
            match &self.audience {
                None => bail!("MCP_RESOURCE_URL needs OIDC_AUDIENCE to be set"),
                Some(a) if a == resource => {
                    bail!("MCP_RESOURCE_URL and OIDC_AUDIENCE must be different")
                }
                Some(_) => {}
            }
            let url = reqwest::Url::parse(resource).context("MCP_RESOURCE_URL is not a URL")?;
            if url.path() != "/mcp" || url.query().is_some() || url.fragment().is_some() {
                bail!("MCP_RESOURCE_URL must be the public address of /mcp");
            }
        }
        self.mcp_resource = resource;
        Ok(self)
    }

    pub fn mcp_resource(&self) -> Option<&str> {
        self.mcp_resource.as_deref()
    }

    pub async fn verify(&self, token: &str) -> Result<TokenClaims> {
        self.verify_for(token, self.audience.as_deref()).await
    }

    /// A token issued for `/mcp`, and only that.
    pub async fn verify_mcp(&self, token: &str) -> Result<TokenClaims> {
        let resource = self.mcp_resource().context("no hosted MCP server here")?;
        self.verify_for(token, Some(resource)).await
    }

    async fn verify_for(&self, token: &str, audience: Option<&str>) -> Result<TokenClaims> {
        let header = decode_header(token).context("malformed token header")?;
        // Asymmetric signatures only: an IdP never signs access tokens with
        // a shared secret its relying parties also hold, and accepting HS*
        // here would let anyone with the public JWKS forge tokens.
        if !matches!(
            header.alg,
            Algorithm::RS256
                | Algorithm::RS384
                | Algorithm::RS512
                | Algorithm::ES256
                | Algorithm::ES384
                | Algorithm::EdDSA
        ) {
            bail!("token algorithm {:?} is not accepted", header.alg);
        }
        let kid = header.kid.as_deref().context("token header has no kid")?;

        let key = match self.decoding_key(kid).await {
            Some(key) => key,
            None => {
                // Unknown kid usually means the IdP rotated its keys.
                self.refresh_jwks().await?;
                self.decoding_key(kid)
                    .await
                    .context("token signed with a key not in the issuer's JWKS")?
            }
        };

        let mut validation = Validation::new(header.alg);
        validation.set_issuer(&[&self.issuer]);
        // Required, not only compared: the library lets a token through when a
        // claim it should check is missing or of the wrong type
        // (GHSA-h395-gr6q-cpjc).
        match audience {
            Some(aud) => {
                validation.set_audience(&[aud]);
                validation.set_required_spec_claims(&["exp", "iss", "aud"]);
            }
            None => {
                validation.validate_aud = false;
                validation.set_required_spec_claims(&["exp", "iss"]);
            }
        }

        let data = decode::<TokenClaims>(token, &key, &validation).context("token rejected")?;
        Ok(data.claims)
    }

    async fn decoding_key(&self, kid: &str) -> Option<DecodingKey> {
        let jwks = self.jwks.read().await;
        jwks.find(kid)
            .and_then(|jwk| DecodingKey::from_jwk(jwk).ok())
    }

    async fn refresh_jwks(&self) -> Result<()> {
        let Some(uri) = &self.jwks_uri else {
            return Ok(());
        };
        let fresh: JwkSet = self
            .http
            .get(uri)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        *self.jwks.write().await = fresh;
        Ok(())
    }
}

/// The authenticated principal, provisioned just-in-time on first sight
/// of a new OIDC subject. Add this as a handler argument to protect a
/// route.
///
/// A machine client (docs/integrations.md, #45) arrives the same way —
/// the token proves identity, and whether that identity is a human or a
/// robot is something OUR database knows, not the token. When it is a
/// robot, this extractor is also where the rate limit is enforced and
/// the call is logged: one seam, so no endpoint can forget.
#[derive(Debug)]
pub struct AuthPerson {
    pub person_id: Uuid,
    pub sub: String,
    pub name: Option<String>,
    pub email: Option<String>,
    /// Set when the caller is a registered integration.
    pub integration: Option<IntegrationCaller>,
    /// Set when the caller has support access to the company this request
    /// is about (docs/auth.md §8): what `created_by` says instead of a name.
    support: Option<String>,
}

#[derive(Debug, Clone)]
pub struct IntegrationCaller {
    pub id: Uuid,
    pub name: String,
    /// The person a personal agent acts for (docs/agent.md).
    pub acts_for: Option<Uuid>,
}

/// Put on a request by the `/mcp` handler and by nothing else: an extension
/// is set in code and cannot be sent over the wire. It says the token was
/// issued for `/mcp`, so the caller is the program and not the person.
#[derive(Clone, Copy)]
pub(crate) struct ThroughMcp;

/// How a program is named in the audit trail: the host that publishes its
/// description, or the id it is registered with.
fn program_name(client_id: &str) -> &str {
    client_id
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .unwrap_or(client_id)
}

impl AuthPerson {
    /// Whose hours, claims and payslips are "my own": for a personal agent
    /// the person it acts for. Never for deciding access or authorship —
    /// those are `person_id`, the caller itself.
    pub fn own_id(&self) -> Uuid {
        self.integration
            .as_ref()
            .and_then(|i| i.acts_for)
            .unwrap_or(self.person_id)
    }

    /// Refuses BogenTech's own staff on support access, where the right is the
    /// ordinary one but the act is the customer's: filing to an authority.
    pub fn refuse_support(&self) -> Result<(), ApiError> {
        match self.support {
            Some(_) => Err(ApiError::Forbidden(
                "støttetilgang kan ikke sende inn til myndighetene — kunden må gjøre det selv",
            )),
            None => Ok(()),
        }
    }

    /// What `created_by` should say. For a robot the audit trail names
    /// the robot — that is the whole point of giving it an identity.
    /// BogenTech's staff are marked as such, never as someone at the customer.
    pub fn display(&self) -> &str {
        if let Some(label) = &self.support {
            return label;
        }
        match &self.integration {
            Some(i) => &i.name,
            None => self.name.as_deref().unwrap_or(&self.sub),
        }
    }
}

impl FromRequestParts<AppState> for AuthPerson {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header_value = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or(ApiError::Unauthorized("missing Authorization header"))?;
        let token = header_value
            .strip_prefix("Bearer ")
            .ok_or(ApiError::Unauthorized("expected a Bearer token"))?;

        let through_mcp = parts.extensions.get::<ThroughMcp>().is_some();
        let claims = if through_mcp {
            state.verifier.verify_mcp(token).await
        } else {
            state.verifier.verify(token).await
        }
        .map_err(|_| ApiError::Unauthorized("invalid token"))?;

        // A registered machine client never gets its name and e-mail
        // from the token: those belong to the registration an admin
        // made, and a token must not be able to rename the robot.
        let mut integration = regnmed_db::integration_by_sub(&state.pool, &claims.sub).await?;
        // A personal agent's row is reached through its owner's token only.
        if integration.as_ref().is_some_and(|i| i.acts_for.is_some()) {
            return Err(ApiError::Unauthorized("invalid token"));
        }
        let mut person_id = match &integration {
            Some(i) => i.person_id,
            None => {
                regnmed_db::ensure_person(
                    &state.pool,
                    &claims.sub,
                    claims.name.as_deref(),
                    claims.email.as_deref(),
                )
                .await?
            }
        };
        // A person's own token through /mcp was given to a program: the
        // caller is that program, acting for them.
        if through_mcp && integration.is_none() {
            let client_id = claims
                .client_id
                .as_deref()
                .filter(|c| !c.is_empty())
                .ok_or(ApiError::Unauthorized("the token names no client"))?;
            let agent = regnmed_db::ensure_personal_agent(
                &state.pool,
                person_id,
                client_id,
                program_name(client_id),
            )
            .await?;
            person_id = agent.person_id;
            integration = Some(agent);
        }

        if let Some(i) = &integration {
            // Frugality is a product principle, so a runaway integration
            // must not be able to spend the whole memory budget
            // (docs/frugality.md). The limiter is per process and says
            // so in the docs — with several replicas the effective
            // ceiling is per replica.
            if !state.rate.allow(i.id, i.rate_limit_min) {
                return Err(ApiError::TooManyRequests);
            }
            let company_id = company_id_from_path(&parts.uri.path());
            let pool = state.pool.clone();
            let (id, method, path) = (i.id, parts.method.to_string(), parts.uri.path().to_string());
            let personal = i.acts_for.is_some();
            // Logged as accepted; a handler that rejects the call later
            // still leaves the attempt visible, which is the point.
            tokio::spawn(async move {
                // The company is shown who used it. A personal agent that
                // only named it, and was refused, is none of its business.
                let company_id = match company_id {
                    Some(c) if personal => regnmed_db::company_roles(&pool, person_id, c)
                        .await
                        .is_ok_and(|roles| !roles.is_empty())
                        .then_some(c),
                    other => other,
                };
                if let Err(e) =
                    regnmed_db::log_integration_call(&pool, id, company_id, &method, &path, 200)
                        .await
                {
                    eprintln!("integrasjonslogg feilet: {e:#}");
                }
            });
        }

        // Support access (docs/auth.md §8) exists only on a company's own
        // paths, and only for a request that is logged here first: the guard
        // reads what this leaves in the request's scope, nothing else.
        let mut support = None;
        if integration.is_none()
            && let Some(company_id) = company_id_from_path(parts.uri.path())
            && let Some(active) = regnmed_db::support_access::active_for(&state.pool, person_id)
                .await?
                .into_iter()
                .find(|a| a.company_id == company_id)
        {
            regnmed_db::support_access::log(
                &state.pool,
                active.id,
                parts.method.as_str(),
                parts.uri.path(),
            )
            .await?;
            support = Some(format!("BogenTech støtte ({})", active.person_name));
            crate::access::admit_support(person_id, active);
        }

        Ok(AuthPerson {
            support,
            person_id,
            sub: claims.sub,
            name: integration.as_ref().map(|i| i.name.clone()).or(claims.name),
            // An address on the caller would redeem the person's invitations.
            email: claims.email.filter(|_| integration.is_none()),
            integration: integration.map(|i| IntegrationCaller {
                id: i.id,
                name: i.name,
                acts_for: i.acts_for,
            }),
        })
    }
}

pub enum ApiError {
    Unauthorized(&'static str),
    /// The integration spent its per-minute budget.
    TooManyRequests,
    /// Also covers "exists but you have no access" — a caller without
    /// access must not learn whether the company exists.
    NotFound,
    /// Known company, insufficient access level (e.g. revisor 'les'
    /// calling a mutating endpoint).
    Forbidden(&'static str),
    BadRequest(String),
    Internal(anyhow::Error),
}

impl ApiError {
    /// What a failed domain call means to the caller (#63). The messages
    /// regnmed-db and regnmed-core write (`bail!`, `ensure!`, a trigger's
    /// `raise exception`) are for the user: a 400 with the text. A fault in
    /// the database or the document store is ours: logged, and answered
    /// with a 500 that says nothing about tables or hosts.
    pub fn domain(err: impl Into<anyhow::Error>) -> Self {
        let err = err.into();
        if err.downcast_ref::<regnmed_db::StoreFault>().is_some() {
            return ApiError::Internal(err);
        }
        // What our own code said on top of the database's error, if anything.
        let mut said = Vec::new();
        for cause in err.chain() {
            let Some(sql) = cause.downcast_ref::<sqlx::Error>() else {
                said.push(cause.to_string());
                continue;
            };
            if matches!(sql, sqlx::Error::RowNotFound) {
                return ApiError::NotFound;
            }
            let Some(db) = sql.as_database_error() else {
                return ApiError::Internal(err);
            };
            match db.code().as_deref() {
                // raise_exception: a rule of ours, in our words.
                Some("P0001") => said.push(db.message().to_string()),
                // A constraint the code foresaw and put into words.
                Some(code) if code.starts_with("23") && !said.is_empty() => {}
                // A value no check caught earlier (check_violation), or a code
                // that does not exist (foreign_key_violation): still the
                // caller's input, but the constraint's name is for the log.
                Some("23514" | "23503") => {
                    eprintln!("input refused by a constraint: {err:#}");
                    said.push(
                        "en av verdiene er ikke gyldig — se over feltene og prøv igjen".into(),
                    );
                }
                _ => return ApiError::Internal(err),
            }
            return ApiError::BadRequest(said.join(": "));
        }
        ApiError::BadRequest(said.join(": "))
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        ApiError::Internal(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::TooManyRequests => (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "for mange kall — vent litt" })),
            )
                .into_response(),
            ApiError::Unauthorized(msg) => {
                (StatusCode::UNAUTHORIZED, Json(json!({ "error": msg }))).into_response()
            }
            ApiError::NotFound => {
                (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" }))).into_response()
            }
            ApiError::Forbidden(msg) => {
                (StatusCode::FORBIDDEN, Json(json!({ "error": msg }))).into_response()
            }
            ApiError::BadRequest(msg) => {
                (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
            }
            ApiError::Internal(err) => {
                // Log the detail server-side; never leak it to the client.
                eprintln!("internal error: {err:#}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "internal error" })),
                )
                    .into_response()
            }
        }
    }
}

/// Pulls the company id out of `/companies/{id}/…` so a logged call
/// says which client it touched. Paths without one log as global.
fn company_id_from_path(path: &str) -> Option<Uuid> {
    let mut parts = path.trim_start_matches('/').split('/');
    (parts.next()? == "companies")
        .then(|| parts.next())
        .flatten()
        .and_then(|id| Uuid::parse_str(id).ok())
}

/// A per-process token bucket per integration: refills continuously,
/// holds at most one minute's worth. Deliberately in memory — a rate
/// limiter that needs its own datastore would cost more than the budget
/// it protects (docs/frugality.md).
#[derive(Default)]
pub struct RateLimiter {
    buckets: std::sync::Mutex<std::collections::HashMap<Uuid, (f64, std::time::Instant)>>,
}

impl RateLimiter {
    pub fn allow(&self, integration_id: Uuid, per_minute: i32) -> bool {
        let capacity = per_minute.max(1) as f64;
        let now = std::time::Instant::now();
        let mut buckets = match self.buckets.lock() {
            Ok(b) => b,
            // A poisoned lock must not lock everyone out of the API.
            Err(poisoned) => poisoned.into_inner(),
        };
        let entry = buckets.entry(integration_id).or_insert((capacity, now));
        let elapsed = now.duration_since(entry.1).as_secs_f64();
        entry.0 = (entry.0 + elapsed * capacity / 60.0).min(capacity);
        entry.1 = now;
        if entry.0 >= 1.0 {
            entry.0 -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod rate_tests {
    use super::*;

    #[test]
    fn bucket_lets_the_budget_through_and_then_stops() {
        let limiter = RateLimiter::default();
        let id = Uuid::now_v7();
        for i in 0..5 {
            assert!(limiter.allow(id, 5), "kall {i} skal slippe gjennom");
        }
        assert!(
            !limiter.allow(id, 5),
            "det sjette kallet i minuttet stoppes"
        );
        // Another integration has its own budget.
        assert!(limiter.allow(Uuid::now_v7(), 5));
    }
}
