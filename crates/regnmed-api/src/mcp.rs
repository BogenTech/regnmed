//! `POST /mcp` — a person's own agent (Claude, ChatGPT, …) signs in and
//! works in regnmed (docs/agent.md «Koble til agenten din»).
//!
//! This is the door and nothing else. The protocol and the tools are
//! `regnmed-mcp`, and every tool call goes through this API's own router
//! with the caller's own token, so there is no second way into the ledger.
//! What a token issued for `/mcp` may do is settled where every other caller
//! is settled: the extractor (`auth.rs`) and the access lookup (`access.rs`).

use std::sync::Arc;

use anyhow::Context;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use regnmed_mcp::Server;
use regnmed_mcp::client::Client;
use regnmed_mcp::http::Headers;
use serde_json::json;
use tower::ServiceExt;

use crate::AppState;
use crate::auth::ThroughMcp;

/// Who the person is. What the agent may do is not a scope: regnmed's own
/// access rules decide it.
const SCOPES: [&str; 2] = ["openid", "profile"];

/// No tool sends a file, so a message is small.
const MAX_BODY: usize = 1024 * 1024;

/// The largest answer a tool may fetch; a receipt is at most 20 MB.
const MAX_ANSWER: usize = 25 * 1024 * 1024;

#[derive(Clone)]
struct Mcp {
    state: AppState,
    /// The whole API, called without a socket.
    api: Router,
    resource: Arc<str>,
    /// Where a client learns how to sign in (RFC 9728).
    metadata: Arc<str>,
    http: reqwest::Client,
}

/// Puts `/mcp` in front of the API when the installation has an address for
/// it, and changes nothing otherwise.
pub fn mount(api: Router, state: AppState) -> Router {
    let Some(resource) = state.verifier.mcp_resource() else {
        return api;
    };
    // `with_mcp` has checked that the path is /mcp.
    let origin = resource.trim_end_matches("/mcp");
    let mcp = Mcp {
        metadata: format!("{origin}/.well-known/oauth-protected-resource/mcp").into(),
        resource: resource.into(),
        api: api.clone(),
        http: reqwest::Client::new(),
        state,
    };
    let doors = Router::new()
        .route("/mcp", post(call))
        .route("/.well-known/oauth-protected-resource", get(metadata))
        .route("/.well-known/oauth-protected-resource/mcp", get(metadata))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(axum::middleware::from_fn(crate::herding::security_headers))
        .layer(crate::catch_panic_layer())
        .with_state(mcp);
    api.merge(doors)
}

/// Public by design: which login service issues tokens for `/mcp`.
async fn metadata(State(mcp): State<Mcp>) -> Json<serde_json::Value> {
    Json(json!({
        "resource": &*mcp.resource,
        "authorization_servers": [mcp.state.verifier.issuer()],
        "scopes_supported": SCOPES,
        "bearer_methods_supported": ["header"],
        "resource_name": "regnmed",
    }))
}

fn sign_in(mcp: &Mcp, refused: bool) -> Response {
    let mut challenge = format!(
        "Bearer resource_metadata=\"{}\", scope=\"{}\"",
        mcp.metadata,
        SCOPES.join(" ")
    );
    if refused {
        challenge.push_str(", error=\"invalid_token\"");
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, challenge)],
        Json(json!({ "error": "sign in to use this server" })),
    )
        .into_response()
}

async fn call(State(mcp): State<Mcp>, headers: HeaderMap, body: Bytes) -> Response {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    // A web page is not a client of this server, so a browser that names
    // another site is refused before anything is read (DNS rebinding).
    let own = mcp.resource.trim_end_matches("/mcp");
    if headers.contains_key(header::ORIGIN) && text("origin") != Some(own) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(token) = text("authorization").and_then(|v| v.strip_prefix("Bearer ")) else {
        return sign_in(&mcp, false);
    };
    if mcp.state.verifier.verify_mcp(token).await.is_err() {
        return sign_in(&mcp, true);
    }

    let api = mcp.api.clone();
    let client = Client::in_process(
        mcp.http.clone(),
        token,
        Box::new(move |request| {
            let api = api.clone();
            Box::pin(async move {
                let mut request = axum::http::Request::<reqwest::Body>::try_from(request)?;
                request.extensions_mut().insert(ThroughMcp);
                let answer = api.oneshot(request.map(Body::new)).await?;
                let (parts, body) = answer.into_parts();
                let bytes = to_bytes(body, MAX_ANSWER)
                    .await
                    .context("the answer is too large")?;
                Ok(axum::http::Response::from_parts(parts, bytes).into())
            })
        }),
    );
    let protocol = Headers {
        version: text("mcp-protocol-version"),
        method: text("mcp-method"),
        name: text("mcp-name"),
    };
    let (status, answer) = Server::hosted(client).handle_http(protocol, &body).await;
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    match answer {
        Some(answer) => (status, Json(answer)).into_response(),
        None => status.into_response(),
    }
}
