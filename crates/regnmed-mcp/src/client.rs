//! The HTTP side: the customer's own machine identity, and one call.
//!
//! regnmed issues no API keys (docs/integrations.md). The agent carries a
//! `client_credentials` client the customer registered in the IdP, and
//! what that identity may do is decided by the grant in regnmed's own
//! database — not here, and not by the token.

use std::pin::Pin;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

/// A request body. `Raa` carries its own content type because the API
/// decides what a body IS from that header: XML is a SAF-T file, JSON is
/// an envelope, and an inbox upload is stored with the type it arrived
/// as.
pub enum Body {
    Json(Value),
    Raw {
        bytes: Vec<u8>,
        content_type: String,
    },
}

enum Auth {
    /// A token someone else obtained — for a test run, or an agent that
    /// already holds one.
    Statisk(String),
    Client {
        token_url: String,
        client_id: String,
        secret: String,
        scope: Option<String>,
    },
}

/// Hands a request to the API without a socket. `/mcp` runs inside the API,
/// and its calls still pass the same router and the same guards.
pub type InProcess = Box<
    dyn Fn(reqwest::Request) -> Pin<Box<dyn Future<Output = Result<reqwest::Response>> + Send>>
        + Send
        + Sync,
>;

pub struct Client {
    http: reqwest::Client,
    in_process: Option<InProcess>,
    base: String,
    /// The company the tools act for when a call does not name one.
    pub company: Option<String>,
    auth: Auth,
    cache: tokio::sync::Mutex<Option<(String, Instant)>>,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Client {
    /// Reads the configuration from the environment, the way every MCP
    /// server is configured. Fails LOUDLY and says which variable is
    /// missing: a server that starts without credentials only fails
    /// later, inside a tool call, where the agent cannot tell a
    /// configuration error from a permission one.
    pub async fn from_env() -> Result<Self> {
        let base = env("REGNMED_API")
            .unwrap_or_else(|| "https://api.regnmed.no".to_string())
            .trim_end_matches('/')
            .to_string();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;

        let auth = match (
            env("REGNMED_TOKEN"),
            env("REGNMED_CLIENT_ID"),
            env("REGNMED_CLIENT_SECRET"),
        ) {
            (Some(token), _, _) => Auth::Statisk(token),
            (None, Some(client_id), Some(secret)) => {
                let token_url = match env("REGNMED_TOKEN_URL") {
                    Some(url) => url,
                    None => {
                        let issuer = env("REGNMED_ISSUER")
                            .unwrap_or_else(|| "https://id.regnmed.no".to_string());
                        discover_token_endpoint(&http, issuer.trim_end_matches('/')).await?
                    }
                };
                Auth::Client {
                    token_url,
                    client_id,
                    secret,
                    scope: env("REGNMED_SCOPE"),
                }
            }
            _ => bail!(
                "mangler legitimasjon: sett REGNMED_CLIENT_ID og REGNMED_CLIENT_SECRET \
                 (klienten kunden registrerte i regnid), eller REGNMED_TOKEN for et \
                 ferdig token"
            ),
        };

        Ok(Self {
            http,
            in_process: None,
            base,
            company: env("REGNMED_COMPANY"),
            auth,
            cache: tokio::sync::Mutex::new(None),
        })
    }

    /// A client for one agent's own credentials — the hosted worker
    /// (docs/agent.md §8.3), which holds many agents' secrets and so
    /// cannot read them from process-global environment variables.
    /// Same `client_credentials` flow as the customer's own MCP server:
    /// one authentication path, used by both rails.
    pub async fn with_client_credentials(
        base: &str,
        company: Option<String>,
        issuer: &str,
        client_id: &str,
        secret: &str,
    ) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        let token_url = discover_token_endpoint(&http, issuer.trim_end_matches('/')).await?;
        Ok(Self {
            http,
            in_process: None,
            base: base.trim_end_matches('/').to_string(),
            company,
            auth: Auth::Client {
                token_url,
                client_id: client_id.to_string(),
                secret: secret.to_string(),
                scope: None,
            },
            cache: tokio::sync::Mutex::new(None),
        })
    }

    /// An explicitly configured client. Used by the end-to-end test,
    /// which must not go through process-global environment variables:
    /// tests in one binary share them, and a flaky configuration is
    /// worse than no test.
    pub fn new(base: &str, company: Option<String>, token: &str) -> Self {
        Self {
            http: reqwest::Client::new(),
            in_process: None,
            base: base.trim_end_matches('/').to_string(),
            company,
            auth: Auth::Statisk(token.to_string()),
            cache: tokio::sync::Mutex::new(None),
        }
    }

    /// A client for one request to `/mcp`, carrying the caller's own token.
    pub fn in_process(http: reqwest::Client, token: &str, send: InProcess) -> Self {
        Self {
            http,
            in_process: Some(send),
            // Never resolved: a request needs a host to be a URL.
            base: "http://regnmed.internal".to_string(),
            company: None,
            auth: Auth::Statisk(token.to_string()),
            cache: tokio::sync::Mutex::new(None),
        }
    }

    async fn token(&self) -> Result<String> {
        match &self.auth {
            Auth::Statisk(t) => Ok(t.clone()),
            Auth::Client {
                token_url,
                client_id,
                secret,
                scope,
            } => {
                let mut cache = self.cache.lock().await;
                if let Some((token, utloper)) = cache.as_ref()
                    && *utloper > Instant::now()
                {
                    return Ok(token.clone());
                }
                // client_secret_post: the secret travels in the body,
                // which is what regnid accepts today (BogenTech/regnid#2
                // tracks client_secret_basic).
                let mut form = vec![
                    ("grant_type", "client_credentials"),
                    ("client_id", client_id.as_str()),
                    ("client_secret", secret.as_str()),
                ];
                if let Some(scope) = scope {
                    form.push(("scope", scope.as_str()));
                }
                let response = self.http.post(token_url).form(&form).send().await?;
                let status = response.status();
                let text = response.text().await?;
                if !status.is_success() {
                    bail!("tokenet ble nektet av {token_url} ({status}): {text}");
                }
                let json: Value = serde_json::from_str(&text)
                    .with_context(|| format!("uventet svar fra {token_url}: {text}"))?;
                let token = json["access_token"]
                    .as_str()
                    .ok_or_else(|| anyhow!("svaret fra {token_url} har ingen access_token"))?
                    .to_string();
                // A minute's margin, so a token never expires in flight.
                let lifetime = json["expires_in"]
                    .as_u64()
                    .unwrap_or(300)
                    .saturating_sub(60);
                *cache = Some((
                    token.clone(),
                    Instant::now() + Duration::from_secs(lifetime.max(5)),
                ));
                Ok(token)
            }
        }
    }

    /// One call. Returns the body as text whatever the status — the
    /// caller turns a 4xx into something the agent can read, because
    /// regnmed's error messages say what to do and swallowing them would
    /// leave the agent guessing.
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        query: &[(String, String)],
        body: Option<Body>,
    ) -> Result<(u16, String)> {
        let response = self.send(method, path, query, body).await?;
        let status = response.status().as_u16();
        Ok((status, response.text().await?))
    }

    /// One call whose answer is a file (a receipt): the status, the
    /// content type the API stored it with, and the bytes.
    pub async fn call_bytes(&self, path: &str) -> Result<(u16, String, Vec<u8>)> {
        let response = self.send("GET", path, &[], None).await?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        Ok((status, content_type, response.bytes().await?.to_vec()))
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        query: &[(String, String)],
        body: Option<Body>,
    ) -> Result<reqwest::Response> {
        let url = format!("{}{path}", self.base);
        let mut req = match method {
            "GET" => self.http.get(&url),
            "POST" => self.http.post(&url),
            "PUT" => self.http.put(&url),
            "DELETE" => self.http.delete(&url),
            annet => bail!("ukjent metode {annet}"),
        };
        if !query.is_empty() {
            req = req.query(query);
        }
        req = req.bearer_auth(self.token().await?);
        req = match body {
            None => req,
            Some(Body::Json(v)) => req.json(&v),
            Some(Body::Raw {
                bytes,
                content_type,
            }) => req
                .header(reqwest::header::CONTENT_TYPE, content_type)
                .body(bytes),
        };
        match &self.in_process {
            Some(send) => send(req.build()?).await,
            None => Ok(req.send().await?),
        }
    }
}

async fn discover_token_endpoint(http: &reqwest::Client, issuer: &str) -> Result<String> {
    let url = format!("{issuer}/.well-known/openid-configuration");
    let json: Value = http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fant ikke IdP-en på {url}"))?
        .json()
        .await
        .with_context(|| format!("{url} svarte ikke med OIDC-metadata"))?;
    json["token_endpoint"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("{url} oppgir ingen token_endpoint — sett REGNMED_TOKEN_URL"))
}
