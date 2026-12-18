//! Maskinporten: OAuth2 tokens for machine-to-machine access to
//! Norwegian government APIs (Digdir).
//!
//! Flow (RFC 7523 JWT grant): sign a short-lived assertion with the key
//! registered on our Maskinporten client, POST it to the token endpoint,
//! receive an access token scoped to e.g.
//! `skatteetaten:mvameldingvalidering`. Tokens are cached until shortly
//! before expiry.
//!
//! A **systembruker** token ([`TokenProvider::token_for_systemuser`]) is
//! the same grant plus a Rich Authorization Request naming the customer
//! that owns the system user (docs.digdir.no, «Systembruker for
//! virksomheter»). Maskinporten answers only if that customer has
//! approved a system user for our system in Altinn; Skatteetaten's
//! innrapportering APIs (a-melding, skattekort, RF-1086) refuse anything
//! else. One customer per token, so the cache is per customer.
//!
//! An accounting firm's **client system user** (klient-systembruker) is
//! the same grant naming the FIRM, plus [`AGENT_EXTERNAL_REF`]. The token
//! never names the client: the API learns it from the party in the call,
//! and Altinn checks that the client delegated itself to the firm's
//! system user. Which of the two a filing goes through is a [`Route`],
//! decided by regnmed's own authorization (docs/gov.md).
//!
//! Environments: test `https://test.maskinporten.no`, production
//! `https://maskinporten.no`. Client registration happens in Digdir's
//! Samarbeidsportalen; see docs/gov.md for the operational steps.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::Deserialize;

#[derive(Clone)]
pub struct MaskinportenConfig {
    /// Token endpoint, e.g. `https://test.maskinporten.no/token`.
    pub token_endpoint: String,
    /// The `aud` of the grant assertion — the Maskinporten issuer,
    /// e.g. `https://test.maskinporten.no/`.
    pub audience: String,
    /// Our client id (UUID from Samarbeidsportalen).
    pub client_id: String,
    /// RS256 private key registered on the client (PEM).
    pub encoding_key: EncodingKey,
    /// Key id, when the client has multiple registered keys.
    pub kid: Option<String>,
    /// Space-separated scopes, e.g. `skatteetaten:mvameldingvalidering`.
    pub scopes: String,
}

impl MaskinportenConfig {
    /// Reads MASKINPORTEN_TOKEN_ENDPOINT, MASKINPORTEN_AUDIENCE,
    /// MASKINPORTEN_CLIENT_ID, MASKINPORTEN_KEY_FILE (PEM path),
    /// MASKINPORTEN_KID (optional) and MASKINPORTEN_SCOPES.
    pub fn from_env() -> Result<Self> {
        let var = |name: &str| {
            std::env::var(name).with_context(|| format!("{name} is not set — see docs/gov.md"))
        };
        let key_file = var("MASKINPORTEN_KEY_FILE")?;
        let pem = std::fs::read(&key_file)
            .with_context(|| format!("reading MASKINPORTEN_KEY_FILE {key_file}"))?;
        Ok(Self {
            token_endpoint: var("MASKINPORTEN_TOKEN_ENDPOINT")?,
            audience: var("MASKINPORTEN_AUDIENCE")?,
            client_id: var("MASKINPORTEN_CLIENT_ID")?,
            encoding_key: EncodingKey::from_rsa_pem(&pem).context("parsing RS256 private key")?,
            kid: std::env::var("MASKINPORTEN_KID").ok(),
            scopes: var("MASKINPORTEN_SCOPES")?,
        })
    }
}

/// The `externalRef` of every firm's client system user. Altinn defaults
/// it to the org number, which a firm's OWN standard system user (the firm
/// as a regnmed company) already uses, so the two would be ambiguous.
pub const AGENT_EXTERNAL_REF: &str = "regnmed-klient";

/// An answer that asking again will not change: Maskinporten refused the
/// grant, or Altinn answered 401/403. Unlike a timeout or a 5xx, it is a
/// statement about the access itself.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// Whether `e` is, or was caused by, a [`Refused`].
pub fn is_refused(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| cause.is::<Refused>())
}

/// Whose system user a call for a customer goes through (docs/gov.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// The customer's own standard system user.
    Own,
    /// The client system user of the accounting firm with this org number.
    Firm(String),
}

static OWN: Route = Route::Own;

/// A [`TokenProvider`] bound to a [`Route`]: what every filing client
/// takes, so no call site can skip choosing.
pub struct SystemUserTokens<'a> {
    provider: &'a TokenProvider,
    route: &'a Route,
}

impl SystemUserTokens<'_> {
    /// The firm whose client system user these tokens act as; `None` for
    /// the company's own system user.
    pub fn firm(&self) -> Option<&str> {
        match self.route {
            Route::Own => None,
            Route::Firm(firm) => Some(firm),
        }
    }

    /// The token for a call whose party is `orgnumber`.
    pub async fn token_for_systemuser(&self, orgnumber: &str) -> Result<String> {
        match self.route {
            Route::Own => self.provider.token_for_systemuser(orgnumber).await,
            Route::Firm(firm) => self.provider.token_for_agent(firm).await,
        }
    }

    pub fn route(&self) -> &Route {
        self.route
    }
}

/// Fetches and caches Maskinporten access tokens.
pub struct TokenProvider {
    config: MaskinportenConfig,
    http: reqwest::Client,
    /// Keyed by the system user's owner org number and externalRef; `None`
    /// is our own organisation's plain token.
    cache: Mutex<HashMap<Option<SystemUserKey>, CachedToken>>,
}

/// A system user's owner org number and externalRef.
type SystemUserKey = (String, Option<&'static str>);

struct CachedToken {
    access_token: String,
    valid_until: Instant,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
}

impl TokenProvider {
    pub fn new(config: MaskinportenConfig) -> Self {
        Self {
            config,
            http: reqwest::Client::new(),
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// A valid access token — cached, or freshly fetched with a signed
    /// JWT grant.
    pub async fn token(&self) -> Result<String> {
        self.fetch(None).await
    }

    /// A token carrying the system user that `orgnumber` (the customer,
    /// or for a client system user the accounting firm) has approved for
    /// our system in Altinn.
    pub async fn token_for_systemuser(&self, orgnumber: &str) -> Result<String> {
        anyhow::ensure!(
            regnmed_core::orgnumber::is_valid(orgnumber),
            "invalid org number for system user token: {orgnumber}"
        );
        self.fetch(Some((orgnumber, None))).await
    }

    /// The client system user `firm_orgnumber` has approved for our system.
    pub async fn token_for_agent(&self, firm_orgnumber: &str) -> Result<String> {
        anyhow::ensure!(
            regnmed_core::orgnumber::is_valid(firm_orgnumber),
            "invalid org number for client system user token: {firm_orgnumber}"
        );
        self.fetch(Some((firm_orgnumber, Some(AGENT_EXTERNAL_REF))))
            .await
    }

    pub fn via<'a>(&'a self, route: &'a Route) -> SystemUserTokens<'a> {
        SystemUserTokens {
            provider: self,
            route,
        }
    }

    /// The customer's own system user: background work for a company
    /// with no firm in the picture, tests and the CLI.
    pub fn own(&self) -> SystemUserTokens<'_> {
        self.via(&OWN)
    }

    async fn fetch(&self, systemuser: Option<(&str, Option<&'static str>)>) -> Result<String> {
        let key = systemuser.map(|(org, ext)| (org.to_owned(), ext));
        if let Some(cached) = self.cache.lock().unwrap().get(&key)
            && cached.valid_until > Instant::now()
        {
            return Ok(cached.access_token.clone());
        }

        let assertion = self.grant_assertion(systemuser)?;
        let response = self
            .http
            .post(&self.config.token_endpoint)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", assertion.as_str()),
            ])
            .send()
            .await
            .context("requesting Maskinporten token")?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let message = format!("Maskinporten token request failed ({status}): {body}");
            // A 4xx (MP-303 for a system user that no longer exists) will not
            // change by asking again; a 5xx might.
            if status.is_client_error() {
                return Err(Refused(message).into());
            }
            anyhow::bail!(message);
        }
        let token: TokenResponse = response.json().await.context("parsing token response")?;

        // Refresh a bit early so a token never expires mid-request.
        let valid_until = Instant::now() + Duration::from_secs(token.expires_in.saturating_sub(30));
        self.cache.lock().unwrap().insert(
            key,
            CachedToken {
                access_token: token.access_token.clone(),
                valid_until,
            },
        );
        Ok(token.access_token)
    }

    /// The signed JWT grant. Maskinporten requires exp − iat ≤ 120 s.
    fn grant_assertion(&self, systemuser: Option<(&str, Option<&str>)>) -> Result<String> {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = self.config.kid.clone();
        let now = chrono::Utc::now().timestamp();
        let mut claims = serde_json::json!({
            "aud": self.config.audience,
            "iss": self.config.client_id,
            "scope": self.config.scopes,
            "iat": now,
            "exp": now + 120,
            "jti": uuid::Uuid::new_v4().to_string(),
        });
        if let Some((org, external_ref)) = systemuser {
            // A standard system user keeps Altinn's default externalRef (the
            // org number), so it is left out; a client system user names its own.
            let mut details = serde_json::json!({
                "type": "urn:altinn:systemuser",
                "systemuser_org": {
                    "authority": "iso6523-actorid-upis",
                    "ID": format!("0192:{org}"),
                },
            });
            if let Some(external_ref) = external_ref {
                details["externalRef"] = external_ref.into();
            }
            claims["authorization_details"] = serde_json::json!([details]);
        }
        jsonwebtoken::encode(&header, &claims, &self.config.encoding_key)
            .context("signing Maskinporten grant")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use rsa::PrivateKey;
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use rsa::traits::PublicKeyParts;

    pub(crate) fn test_config(
        token_endpoint: &str,
    ) -> (MaskinportenConfig, jsonwebtoken::DecodingKey) {
        let private = PrivateKey::new(&mut rand::rng(), 2048).unwrap();
        let pem = private.to_pkcs1_pem(rsa::pkcs1::LineEnding::LF).unwrap();
        let decoding = jsonwebtoken::DecodingKey::from_rsa_components(
            &URL_SAFE_NO_PAD.encode(private.n_bytes()),
            &URL_SAFE_NO_PAD.encode(private.e_bytes()),
        )
        .unwrap();
        let config = MaskinportenConfig {
            token_endpoint: token_endpoint.into(),
            audience: "https://test.maskinporten.no/".into(),
            client_id: "client-123".into(),
            encoding_key: EncodingKey::from_rsa_pem(pem.as_bytes()).unwrap(),
            kid: Some("key-1".into()),
            scopes: "skatteetaten:mvameldingvalidering".into(),
        };
        (config, decoding)
    }

    /// The key Samarbeidsportalen/openssl actually hands you is PKCS#8
    /// (`BEGIN PRIVATE KEY`), not PKCS#1 (`BEGIN RSA PRIVATE KEY`) which
    /// the other tests here generate. Both must sign, not only load: the
    /// library reads the key inside first when it signs.
    #[test]
    fn accepts_both_pkcs1_and_pkcs8_private_keys() {
        use rsa::pkcs8::EncodePrivateKey;
        let private = PrivateKey::new(&mut rand::rng(), 2048).unwrap();
        let sign = |pem: &str| {
            let key = EncodingKey::from_rsa_pem(pem.as_bytes()).unwrap();
            jsonwebtoken::encode(&Header::new(Algorithm::RS256), &"grant", &key).unwrap()
        };

        let pkcs1 = private.to_pkcs1_pem(rsa::pkcs1::LineEnding::LF).unwrap();
        assert!(pkcs1.contains("BEGIN RSA PRIVATE KEY"));

        let pkcs8 = private.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap();
        assert!(pkcs8.contains("BEGIN PRIVATE KEY"));
        assert_eq!(
            sign(&pkcs8),
            sign(&pkcs1),
            "PKCS#8 is the format the real Maskinporten key is stored in"
        );
    }

    #[test]
    fn grant_assertion_has_the_required_claims() {
        let (config, decoding) = test_config("http://unused.invalid/token");
        let provider = TokenProvider::new(config);
        let assertion = provider.grant_assertion(None).unwrap();

        let mut validation = jsonwebtoken::Validation::new(Algorithm::RS256);
        validation.set_audience(&["https://test.maskinporten.no/"]);
        validation.validate_exp = true;
        let token =
            jsonwebtoken::decode::<serde_json::Value>(&assertion, &decoding, &validation).unwrap();

        assert_eq!(token.header.kid.as_deref(), Some("key-1"));
        assert_eq!(token.claims["iss"], "client-123");
        assert_eq!(token.claims["scope"], "skatteetaten:mvameldingvalidering");
        let iat = token.claims["iat"].as_i64().unwrap();
        let exp = token.claims["exp"].as_i64().unwrap();
        assert!(exp - iat <= 120, "Maskinporten rejects grants over 120 s");
        assert!(token.claims["jti"].is_string());
        assert!(
            token.claims.get("authorization_details").is_none(),
            "a plain token must not claim a system user"
        );
    }

    /// The RAR shape from Digdir's «Systembruker for virksomheter»:
    /// type urn:altinn:systemuser, customer org in ISO 6523 form.
    #[test]
    fn systemuser_grant_names_the_customer() {
        let (config, decoding) = test_config("http://unused.invalid/token");
        let provider = TokenProvider::new(config);
        let assertion = provider.grant_assertion(Some(("935115086", None))).unwrap();

        let mut validation = jsonwebtoken::Validation::new(Algorithm::RS256);
        validation.set_audience(&["https://test.maskinporten.no/"]);
        let token =
            jsonwebtoken::decode::<serde_json::Value>(&assertion, &decoding, &validation).unwrap();
        assert_eq!(
            token.claims["authorization_details"],
            serde_json::json!([{
                "type": "urn:altinn:systemuser",
                "systemuser_org": {"authority": "iso6523-actorid-upis", "ID": "0192:935115086"},
            }])
        );
        assert_eq!(token.claims["scope"], "skatteetaten:mvameldingvalidering");
    }

    /// A firm's client system user: the FIRM in systemuser_org, never the
    /// client, and our externalRef so it is not the firm's own system user.
    #[test]
    fn agent_grant_names_the_firm_and_its_external_ref() {
        let (config, decoding) = test_config("http://unused.invalid/token");
        let provider = TokenProvider::new(config);
        let assertion = provider
            .grant_assertion(Some(("935115086", Some(AGENT_EXTERNAL_REF))))
            .unwrap();
        let mut validation = jsonwebtoken::Validation::new(Algorithm::RS256);
        validation.set_audience(&["https://test.maskinporten.no/"]);
        let token =
            jsonwebtoken::decode::<serde_json::Value>(&assertion, &decoding, &validation).unwrap();
        assert_eq!(
            token.claims["authorization_details"],
            serde_json::json!([{
                "type": "urn:altinn:systemuser",
                "systemuser_org": {"authority": "iso6523-actorid-upis", "ID": "0192:935115086"},
                "externalRef": "regnmed-klient",
            }])
        );
    }

    #[tokio::test]
    async fn systemuser_token_refuses_an_invalid_org_number() {
        let (config, _) = test_config("http://unused.invalid/token");
        let provider = TokenProvider::new(config);
        let err = provider
            .token_for_systemuser("935115087")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("invalid org number"), "{err}");
    }

    /// Full token flow against a local mock of the token endpoint,
    /// including the cache: two calls, one upstream request.
    #[tokio::test]
    async fn fetches_and_caches_tokens() {
        use axum::{Form, Json, Router, routing::post};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        let hits = Arc::new(AtomicU32::new(0));
        let hits_in_handler = hits.clone();
        let app = Router::new().route(
            "/token",
            post(
                move |Form(form): Form<std::collections::HashMap<String, String>>| {
                    let hits = hits_in_handler.clone();
                    async move {
                        assert_eq!(
                            form["grant_type"],
                            "urn:ietf:params:oauth:grant-type:jwt-bearer"
                        );
                        assert!(
                            form["assertion"].split('.').count() == 3,
                            "JWS compact form"
                        );
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "access_token": "test-access-token",
                            "token_type": "Bearer",
                            "expires_in": 120,
                        }))
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let (config, _) = test_config(&format!("http://{addr}/token"));
        let provider = TokenProvider::new(config);
        assert_eq!(provider.token().await.unwrap(), "test-access-token");
        assert_eq!(provider.token().await.unwrap(), "test-access-token");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "second call served from cache"
        );

        // A system user token is a different token: it must not be served
        // from the plain token's cache entry, and is cached per customer.
        provider.token_for_systemuser("935115086").await.unwrap();
        provider.token_for_systemuser("935115086").await.unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2, "one fetch per customer");
        provider.token_for_systemuser("974760673").await.unwrap();
        assert_eq!(
            hits.load(Ordering::SeqCst),
            3,
            "another customer, another token"
        );
        // The firm's client system user is not its own system user.
        provider.token_for_agent("974760673").await.unwrap();
        provider
            .via(&Route::Firm("974760673".into()))
            .token_for_systemuser("935115086")
            .await
            .unwrap();
        assert_eq!(
            hits.load(Ordering::SeqCst),
            4,
            "one agent token per firm, whatever the client"
        );
    }
}
