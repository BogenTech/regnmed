//! A company approves regnmed in Altinn (docs/gov.md): requested once,
//! checked afterwards, and never without the customer terms or admin right.
//! Requires DATABASE_URL; skips otherwise.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, test_state, unique_orgnumber};
use regnmed_api::{AppState, router};

struct Filed {
    id: String,
    status: String,
    body: Value,
}

/// Behaves like Altinn's controller: one request per default externalRef
/// until it times out or is deleted.
#[derive(Default)]
struct Altinn {
    requests: Vec<Filed>,
    created: usize,
    refuse_with: Option<&'static str>,
    /// Change requests; `body` carries the `system-user-id` it was sent for.
    changes: Vec<Filed>,
}

impl Altinn {
    fn set_status(&mut self, status: &str) {
        self.requests.last_mut().unwrap().status = status.into();
    }
}

type Mock = Arc<Mutex<Altinn>>;

/// Altinn's answer to a change request: `requiredRights`, and a link on
/// am.ui like TT02's.
fn change_answer(change: &Filed) -> Value {
    json!({
        "id": change.id,
        "systemUserId": change.body["systemUserId"],
        "status": change.status,
        "confirmUrl": format!(
            "https://am.ui.tt02.altinn.no/accessmanagement/ui/systemuser/changerequest?id={}",
            change.id
        ),
        "requiredRights": change.body["requiredRights"],
    })
}

fn answer(request: &Filed) -> Value {
    json!({
        "id": request.id,
        "status": request.status,
        "confirmUrl": format!("https://authn.ui.tt02.altinn.no/confirm?id={}", request.id),
        "rights": request.body["rights"],
    })
}

async fn mock_altinn() -> (String, Mock) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock = Mock::default();
    let path = "/authentication/api/v1/systemuser/request/vendor";
    let app = Router::new()
        .route(
            "/token",
            post(|| async { Json(json!({"access_token": "t", "expires_in": 120})) }),
        )
        .route(
            path,
            post(
                |State(m): State<Mock>, Json(body): Json<Value>| async move {
                    let mut m = m.lock().unwrap();
                    if let Some(code) = m.refuse_with {
                        return (StatusCode::BAD_REQUEST, Json(json!({ "code": code })));
                    }
                    assert!(body.get("externalRef").is_none(), "tokens need the default");
                    if let Some(open) = m.requests.iter().find(|r| r.status != "Timedout") {
                        return (StatusCode::OK, Json(answer(open)));
                    }
                    m.created += 1;
                    let filed = Filed {
                        id: Uuid::new_v4().to_string(),
                        status: "New".into(),
                        body,
                    };
                    let reply = answer(&filed);
                    m.requests.push(filed);
                    (StatusCode::CREATED, Json(reply))
                },
            ),
        )
        .route(
            &format!("{path}/{{id}}"),
            get(|State(m): State<Mock>, Path(id): Path<String>| async move {
                let m = m.lock().unwrap();
                match m.requests.iter().find(|r| r.id == id) {
                    Some(r) => (StatusCode::OK, Json(answer(r))),
                    None => (StatusCode::NOT_FOUND, Json(json!({ "code": "AUTH-00010" }))),
                }
            })
            .delete(|State(m): State<Mock>, Path(id): Path<String>| async move {
                m.lock().unwrap().requests.retain(|r| r.id != id);
                StatusCode::ACCEPTED
            }),
        )
        // An approved request's id is the system user's id (TT02, 2026-12-03).
        .route(
            "/authentication/api/v1/systemuser/vendor/byquery",
            get(
                |State(m): State<Mock>,
                 Query(q): Query<std::collections::HashMap<String, String>>| async move {
                    assert_eq!(q["system-id"], "935115086_regnmed");
                    let m = m.lock().unwrap();
                    match m.requests.iter().find(|r| {
                        r.status == "Accepted" && r.body["partyOrgNo"] == q["orgno"].as_str()
                    }) {
                        Some(r) => (
                            StatusCode::OK,
                            Json(json!({ "id": r.id, "userType": "standard" })),
                        ),
                        None => (StatusCode::NOT_FOUND, Json(json!({ "status": 404 }))),
                    }
                },
            ),
        )
        .route(
            "/authentication/api/v1/systemuser/changerequest/vendor",
            post(
                |State(m): State<Mock>,
                 Query(q): Query<std::collections::HashMap<String, String>>,
                 Json(mut body): Json<Value>| async move {
                    let mut m = m.lock().unwrap();
                    let user = &q["system-user-id"];
                    assert!(m.requests.iter().any(|r| &r.id == user), "an existing user");
                    assert_ne!(&q["correlation-id"], user);
                    body["systemUserId"] = user.as_str().into();
                    let filed = Filed {
                        id: q["correlation-id"].clone(),
                        status: "New".into(),
                        body,
                    };
                    let reply = change_answer(&filed);
                    m.changes.push(filed);
                    (StatusCode::CREATED, Json(reply))
                },
            ),
        )
        .route(
            "/authentication/api/v1/systemuser/changerequest/vendor/{id}",
            get(|State(m): State<Mock>, Path(id): Path<String>| async move {
                let m = m.lock().unwrap();
                match m.changes.iter().find(|r| r.id == id) {
                    Some(r) => (StatusCode::OK, Json(change_answer(r))),
                    None => (StatusCode::NOT_FOUND, Json(json!({ "code": "AUTH-00010" }))),
                }
            }),
        )
        .with_state(mock.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, mock)
}

async fn call(
    state: &AppState,
    token: &str,
    method: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn rail(idp: &TestIdp, base: &str) -> Arc<regnmed_api::SystemUserRail> {
    Arc::new(regnmed_api::SystemUserRail {
        tokens: regnmed_gov::maskinporten::TokenProvider::new(
            regnmed_gov::maskinporten::MaskinportenConfig {
                token_endpoint: format!("{base}/token"),
                audience: "https://test.maskinporten.no/".into(),
                client_id: "regnmed-test".into(),
                encoding_key: idp.encoding_key.clone(),
                kid: None,
                scopes: regnmed_gov::altinn_system_user::SCOPES.into(),
            },
        ),
        client: regnmed_gov::altinn_system_user::SystemUserClient::new(base, "935115086_regnmed"),
        client_tokens: regnmed_gov::maskinporten::TokenProvider::new(
            regnmed_gov::maskinporten::MaskinportenConfig {
                token_endpoint: format!("{base}/token"),
                audience: "https://test.maskinporten.no/".into(),
                client_id: "regnmed-test".into(),
                encoding_key: idp.encoding_key.clone(),
                kid: None,
                scopes: regnmed_gov::altinn_system_user::CLIENTS_SCOPE.into(),
            },
        ),
        clients: regnmed_gov::altinn_system_user::ClientsLister::new(base),
    })
}

async fn company_with(state: &AppState, idp: &TestIdp, role: &str) -> (Uuid, String) {
    let orgnumber = std::iter::repeat_with(unique_orgnumber)
        .find(|n| regnmed_core::orgnumber::is_valid(n))
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &orgnumber, "Altinn AS")
        .await
        .unwrap();
    let sub = format!("user|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Bruker"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, role)
        .await
        .unwrap();
    (company, idp.token(&sub, "Bruker"))
}

async fn accept_terms(state: &AppState, token: &str, company: Uuid) {
    let (status, body) = call(
        state,
        token,
        "POST",
        &format!("/companies/{company}/terms/accept"),
        json!({ "versjon": *regnmed_api::terms::VERSION }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_company_requests_approval_once_and_sees_it_complete() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    state.portal_base = Some("https://portal.example/".into());
    let (company, token) = company_with(&state, &idp, "admin").await;
    let uri = format!("/companies/{company}/altinn/system-user");

    let (status, body) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("kundevilkår"),
        "{body}"
    );
    assert_eq!(altinn.lock().unwrap().created, 0);

    accept_terms(&state, &token, company).await;
    let (status, body) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["godkjent"], false);
    assert!(
        body["godkjenningslenke"]
            .as_str()
            .unwrap()
            .contains("altinn.no")
    );
    {
        let m = altinn.lock().unwrap();
        assert_eq!(m.requests[0].body["redirectUrl"], "https://portal.example/");
        let requested: Vec<&str> = m.requests[0].body["rights"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["resource"][0]["value"].as_str().unwrap())
            .collect();
        assert_eq!(
            requested,
            regnmed_gov::altinn_system_user::RESOURCES.to_vec()
        );
    }

    // Checking again does not open a second request.
    let (_, body) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(body["status"], "New");
    assert!(body["godkjenningslenke"].is_string());
    assert_eq!(altinn.lock().unwrap().created, 1);

    altinn.lock().unwrap().set_status("Accepted");
    let (_, body) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(body["godkjent"], true);
    assert!(body["godkjenningslenke"].is_null());
    let (_, read) = call(&state, &token, "GET", &uri, Value::Null).await;
    assert_eq!(read["godkjent"], true);
    assert_eq!(altinn.lock().unwrap().created, 1);

    // The customer removes the system user in Altinn, which removes the request.
    altinn.lock().unwrap().requests.clear();
    let (_, revoked) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(revoked["godkjent"], false);
    assert!(revoked["godkjenningslenke"].is_string());
    assert_eq!(altinn.lock().unwrap().created, 2);
}

#[tokio::test]
async fn a_pending_request_for_fewer_rights_is_replaced() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    call(&state, &token, "POST", &uri, json!({})).await;
    // Filed before regnmed asked for more than three rights.
    let old = {
        let mut m = altinn.lock().unwrap();
        let filed = m.requests.last_mut().unwrap();
        filed.body["rights"].as_array_mut().unwrap().truncate(3);
        filed.id.clone()
    };

    // Opening the page shows it is outdated, without asking for anything.
    let (_, checked) = call(&state, &token, "POST", &format!("{uri}/check"), json!({})).await;
    assert_eq!(checked["status"], "Outdated");
    assert!(checked["godkjenningslenke"].is_null());
    assert_eq!(altinn.lock().unwrap().created, 1);

    let (status, again) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["status"], "New");
    assert!(again["godkjenningslenke"].is_string());
    {
        let m = altinn.lock().unwrap();
        assert_eq!((m.created, m.requests.len()), (2, 1));
        assert_ne!(m.requests[0].id, old);
    }

    // Asking again finds it outdated on its own, without a check first.
    altinn.lock().unwrap().requests[0].body["rights"]
        .as_array_mut()
        .unwrap()
        .truncate(3);
    let (_, replaced) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(replaced["status"], "New");
    let m = altinn.lock().unwrap();
    assert_eq!((m.created, m.requests.len()), (3, 1));
    assert_eq!(
        m.requests[0].body["rights"].as_array().unwrap().len(),
        regnmed_gov::altinn_system_user::RESOURCES.len()
    );
}

#[tokio::test]
async fn an_approval_missing_newer_rights_is_updated_by_a_change_request() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    state.portal_base = Some("https://portal.example".into());
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    let check = format!("{uri}/check");
    let change = format!("{uri}/change");
    let all = regnmed_gov::altinn_system_user::RESOURCES;
    call(&state, &token, "POST", &uri, json!({})).await;
    // Approved before regnmed asked for more than three rights.
    let user = {
        let mut m = altinn.lock().unwrap();
        let filed = m.requests.last_mut().unwrap();
        filed.body["rights"].as_array_mut().unwrap().truncate(3);
        filed.status = "Accepted".into();
        filed.id.clone()
    };

    let (_, checked) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(checked["godkjent"], true);
    assert_eq!(checked["mangler_rettigheter"], json!(all[3..]));
    assert!(checked["endringslenke"].is_null());
    assert!(altinn.lock().unwrap().changes.is_empty());

    let (status, asked) = call(&state, &token, "POST", &change, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{asked}");
    assert_eq!(asked["endringsstatus"], "New");
    assert!(
        asked["endringslenke"]
            .as_str()
            .unwrap()
            .contains("altinn.no")
    );
    {
        let m = altinn.lock().unwrap();
        assert_eq!(m.changes.len(), 1);
        let body = &m.changes[0].body;
        assert_eq!(body["systemUserId"], user.as_str());
        assert_eq!(body["redirectUrl"], "https://portal.example/");
        let required: Vec<&str> = body["requiredRights"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["resource"][0]["value"].as_str().unwrap())
            .collect();
        assert_eq!(required, all.to_vec());
    }

    // An open change request is shown, never sent twice.
    let (_, again) = call(&state, &token, "POST", &change, json!({})).await;
    assert!(again["endringslenke"].is_string());
    let (_, read) = call(&state, &token, "GET", &uri, Value::Null).await;
    assert!(read["endringslenke"].is_string());
    assert_eq!(read["mangler_rettigheter"], json!(all[3..]));
    assert_eq!(altinn.lock().unwrap().changes.len(), 1);

    // A rejected one can be sent again.
    altinn.lock().unwrap().changes[0].status = "Rejected".into();
    let (_, rejected) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(rejected["endringsstatus"], "Rejected");
    assert!(rejected["endringslenke"].is_null());
    assert_eq!(rejected["godkjent"], true);
    call(&state, &token, "POST", &change, json!({})).await;
    assert_eq!(altinn.lock().unwrap().changes.len(), 2);

    // Approved: nothing is missing, and nothing more is asked for.
    altinn.lock().unwrap().changes[1].status = "Accepted".into();
    let (_, done) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(done["endringsstatus"], "Accepted");
    assert_eq!(done["mangler_rettigheter"], json!([]));
    let (_, nothing) = call(&state, &token, "POST", &change, json!({})).await;
    assert_eq!(nothing["mangler_rettigheter"], json!([]));
    assert_eq!(altinn.lock().unwrap().changes.len(), 2);
    // Once accepted, the change request is not asked about again.
    altinn.lock().unwrap().changes.clear();
    let (_, later) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(later["mangler_rettigheter"], json!([]));
    assert_eq!(later["godkjent"], true);
}

/// Altinn accepts a change request with nothing to change (TT02,
/// 2026-12-03), so regnmed must not send one.
#[tokio::test]
async fn an_approval_with_every_right_asks_for_no_change() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    call(&state, &token, "POST", &uri, json!({})).await;
    altinn.lock().unwrap().set_status("Accepted");

    let (_, checked) = call(&state, &token, "POST", &format!("{uri}/check"), json!({})).await;
    assert_eq!(checked["mangler_rettigheter"], json!([]));
    let (status, body) = call(&state, &token, "POST", &format!("{uri}/change"), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["endringslenke"].is_null());
    assert!(altinn.lock().unwrap().changes.is_empty());
}

#[tokio::test]
async fn a_revoked_approval_is_shown_without_requesting_a_new_one() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    let check = format!("{uri}/check");
    call(&state, &token, "POST", &uri, json!({})).await;
    altinn.lock().unwrap().set_status("Accepted");

    let (status, approved) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["godkjent"], true);

    altinn.lock().unwrap().requests.clear();
    let (_, revoked) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(revoked["status"], "Revoked");
    assert_eq!(revoked["godkjent"], false);
    assert!(revoked["godkjenningslenke"].is_null());
    let (_, stored) = call(&state, &token, "GET", &uri, Value::Null).await;
    assert_eq!(stored["status"], "Revoked");
    let (_, unchanged) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(unchanged["status"], "Revoked");
    assert_eq!(altinn.lock().unwrap().created, 1);

    let (_, again) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(again["status"], "New");
    assert!(again["godkjenningslenke"].is_string());
    assert_eq!(altinn.lock().unwrap().created, 2);
}

#[tokio::test]
async fn a_stray_not_found_does_not_leave_an_approval_revoked() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    let check = format!("{uri}/check");
    call(&state, &token, "POST", &uri, json!({})).await;
    altinn.lock().unwrap().set_status("Accepted");
    call(&state, &token, "POST", &check, json!({})).await;

    let filed = std::mem::take(&mut altinn.lock().unwrap().requests);
    let (_, gone) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(gone["status"], "Revoked");

    altinn.lock().unwrap().requests = filed;
    let (_, back) = call(&state, &token, "POST", &check, json!({})).await;
    assert_eq!(back["godkjent"], true);
}

#[tokio::test]
async fn an_approval_without_a_request_is_not_called_revoked() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    altinn.lock().unwrap().refuse_with = Some("AUTH-00006");
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    call(&state, &token, "POST", &uri, json!({})).await;

    let (_, checked) = call(&state, &token, "POST", &format!("{uri}/check"), json!({})).await;
    assert_eq!(checked["godkjent"], true);
    assert_eq!(checked["kontrollerbar"], false);
    // Its rights are unknown, so nothing is called missing or asked for.
    assert_eq!(checked["mangler_rettigheter"], json!([]));
    let (status, _) = call(&state, &token, "POST", &format!("{uri}/change"), json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(altinn.lock().unwrap().changes.is_empty());
}

#[tokio::test]
async fn an_approval_made_after_a_rejection_does_not_inherit_its_request() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    call(&state, &token, "POST", &uri, json!({})).await;
    altinn.lock().unwrap().set_status("Rejected");
    call(&state, &token, "POST", &uri, json!({})).await;

    // The customer creates the system user directly in Altinn.
    altinn.lock().unwrap().refuse_with = Some("AUTH-00004");
    let (_, approved) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(approved["godkjent"], true);
    assert!(altinn.lock().unwrap().requests.is_empty());

    let (_, checked) = call(&state, &token, "POST", &format!("{uri}/check"), json!({})).await;
    assert_eq!(checked["status"], "Accepted");
}

#[tokio::test]
async fn a_rejected_request_can_be_sent_again() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    call(&state, &token, "POST", &uri, json!({})).await;
    altinn.lock().unwrap().set_status("Rejected");
    let (_, rejected) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(rejected["status"], "Rejected");
    assert!(rejected["godkjenningslenke"].is_null());

    let (_, again) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(again["status"], "New");
    assert!(again["godkjenningslenke"].is_string());
    let m = altinn.lock().unwrap();
    assert_eq!((m.created, m.requests.len()), (2, 1));
}

#[tokio::test]
async fn a_request_altinn_no_longer_has_can_be_sent_again() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    call(&state, &token, "POST", &uri, json!({})).await;
    altinn.lock().unwrap().requests.clear();

    let (status, expired) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{expired}");
    assert_eq!(expired["status"], "Timedout");
    assert!(expired["godkjenningslenke"].is_null());

    let (_, again) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(again["status"], "New");
    assert_eq!(altinn.lock().unwrap().created, 2);
}

#[tokio::test]
async fn an_existing_approval_in_altinn_is_recognised() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    altinn.lock().unwrap().refuse_with = Some("AUTH-00006");
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let uri = format!("/companies/{company}/altinn/system-user");
    let (status, body) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["godkjent"], true);
}

#[tokio::test]
async fn only_a_company_admin_can_connect_altinn() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, reader) = company_with(&state, &idp, "bokforing").await;
    let (other, _) = company_with(&state, &idp, "admin").await;
    let uri = format!("/companies/{company}/altinn/system-user");
    let (status, _) = call(&state, &reader, "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&state, &reader, "POST", &format!("{uri}/check"), json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&state, &reader, "POST", &format!("{uri}/change"), json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let foreign = format!("/companies/{other}/altinn/system-user");
    let (status, _) = call(&state, &reader, "GET", &foreign, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(altinn.lock().unwrap().created, 0);
}

/// A pending row with no request id has nothing to check, so asking again
/// files a request instead of answering with the empty row forever.
#[tokio::test]
async fn a_pending_row_without_a_request_id_can_be_requested() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let (company, token) = company_with(&state, &idp, "admin").await;
    accept_terms(&state, &token, company).await;
    let row = regnmed_db::altinn_system_user::SystemUserRow {
        status: "New".into(),
        ..Default::default()
    };
    regnmed_db::altinn_system_user::save(&state.pool, company, &row, "test")
        .await
        .unwrap();

    let uri = format!("/companies/{company}/altinn/system-user");
    let (status, body) = call(&state, &token, "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["godkjenningslenke"].is_string(), "{body}");
    assert_eq!(altinn.lock().unwrap().created, 1);
}
