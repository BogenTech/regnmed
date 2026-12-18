//! An accounting firm's client system user in Altinn (docs/gov.md,
//! «Klient-systembruker»): requested by a firm admin, its clients read
//! from Altinn, and used for a company only while regnmed's engagement AND
//! Altinn's delegation both hold. Requires DATABASE_URL; skips otherwise.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use regnmed_db::altinn_agent::Acting;
use regnmed_gov::maskinporten::Route;
use serde_json::{Value, json};
use std::collections::HashMap;
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, test_state};
use regnmed_api::{AppState, router};

/// Altinn as far as a client system user needs it.
#[derive(Default)]
struct Altinn {
    /// (id, status, body)
    requests: Vec<(String, String, Value)>,
    /// What authorizedparties lists for the firm's client system user.
    clients: Vec<String>,
    /// Every grant assertion Maskinporten received, decoded.
    grants: Vec<Value>,
    /// Altinn's error code for the next agent request.
    refuse_with: Option<&'static str>,
    /// What authorizedparties answers instead of the list: 403 as after the
    /// system user is deleted, 503 as when Altinn is down.
    listing_fails: Option<StatusCode>,
}

type Mock = Arc<Mutex<Altinn>>;

fn answer(id: &str, status: &str) -> Value {
    json!({
        "id": id,
        "status": status,
        "confirmUrl": format!("https://authn.ui.tt02.altinn.no/confirm?id={id}"),
    })
}

fn claims(assertion: &str) -> Value {
    use base64::Engine;
    let payload = assertion.split('.').nth(1).unwrap();
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn mock_altinn() -> (String, Mock) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock = Mock::default();
    let agent = "/authentication/api/v1/systemuser/request/vendor/agent";
    let app = Router::new()
        .route(
            "/token",
            post(
                |State(m): State<Mock>,
                 Form(form): Form<std::collections::HashMap<String, String>>| async move {
                    m.lock().unwrap().grants.push(claims(&form["assertion"]));
                    Json(json!({"access_token": "mp", "expires_in": 120}))
                },
            ),
        )
        .route(
            agent,
            post(
                |State(m): State<Mock>, Json(body): Json<Value>| async move {
                    let mut m = m.lock().unwrap();
                    if let Some(code) = m.refuse_with {
                        return (StatusCode::BAD_REQUEST, Json(json!({ "code": code })));
                    }
                    let id = Uuid::new_v4().to_string();
                    m.requests.push((id.clone(), "New".into(), body));
                    (StatusCode::CREATED, Json(answer(&id, "New")))
                },
            ),
        )
        .route(
            &format!("{agent}/{{id}}"),
            get(|State(m): State<Mock>, Path(id): Path<String>| async move {
                let m = m.lock().unwrap();
                match m.requests.iter().find(|r| r.0 == id) {
                    Some(r) => (StatusCode::OK, Json(answer(&r.0, &r.1))),
                    None => (StatusCode::NOT_FOUND, Json(json!({ "code": "AUTH-00010" }))),
                }
            }),
        )
        .route(
            "/authentication/api/v1/exchange/maskinporten",
            get(|| async { "\"altinn-token\"" }),
        )
        .route(
            "/accessmanagement/api/v1/enduser/authorizedparties",
            get(
                |State(m): State<Mock>, Query(q): Query<HashMap<String, String>>| async move {
                    let m = m.lock().unwrap();
                    if let Some(status) = m.listing_fails {
                        return (status, Json(json!({})));
                    }
                    // Two pages whenever there is more than one client.
                    let (page, next) = match q.get("page") {
                        None if m.clients.len() > 1 => (
                            &m.clients[..1],
                            json!("/accessmanagement/api/v1/enduser/authorizedparties?page=2"),
                        ),
                        None => (&m.clients[..], Value::Null),
                        Some(_) => (&m.clients[1..], Value::Null),
                    };
                    let parties: Vec<Value> = page
                        .iter()
                        .map(|org| json!({"organizationNumber": org, "type": "Organization"}))
                        .collect();
                    (
                        StatusCode::OK,
                        Json(json!({"links": {"next": next}, "data": [parties]})),
                    )
                },
            ),
        )
        // Skatteetaten's trekkpålegg list, for a filing driven end to end.
        .route(
            "/api/trekkpaalegg/v1/{trekkpliktig}",
            get(|| async { Json(json!([])) }),
        )
        .with_state(mock.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, mock)
}

fn rail(idp: &TestIdp, base: &str) -> Arc<regnmed_api::SystemUserRail> {
    let config = |scopes: &str| regnmed_gov::maskinporten::MaskinportenConfig {
        token_endpoint: format!("{base}/token"),
        audience: "https://test.maskinporten.no/".into(),
        client_id: "regnmed-test".into(),
        encoding_key: idp.encoding_key.clone(),
        kid: None,
        scopes: scopes.into(),
    };
    Arc::new(regnmed_api::SystemUserRail {
        tokens: regnmed_gov::maskinporten::TokenProvider::new(config(
            regnmed_gov::altinn_system_user::SCOPES,
        )),
        client: regnmed_gov::altinn_system_user::SystemUserClient::new(base, "935115086_regnmed"),
        client_tokens: regnmed_gov::maskinporten::TokenProvider::new(config(
            regnmed_gov::altinn_system_user::CLIENTS_SCOPE,
        )),
        clients: regnmed_gov::altinn_system_user::ClientsLister::new(base),
    })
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

use crate::common::valid_orgnumber;

async fn person(state: &AppState, idp: &TestIdp) -> (Uuid, String) {
    let sub = format!("user|{}", Uuid::new_v4());
    let id = regnmed_db::ensure_person(&state.pool, &sub, Some("Bruker"), None)
        .await
        .unwrap();
    (id, idp.token(&sub, "Bruker"))
}

struct Setup {
    idp: TestIdp,
    /// The mock's base URL, for further rails.
    base: String,
    state: AppState,
    altinn: Mock,
    firm: Uuid,
    firm_orgnumber: String,
    admin: (Uuid, String),
    client: Uuid,
    client_orgnumber: String,
}

async fn setup(kind: &str) -> Option<Setup> {
    let idp = TestIdp::new();
    let mut state = test_state(&idp).await?;
    let (base, altinn) = mock_altinn().await;
    state.system_user = Some(rail(&idp, &base));
    let firm_orgnumber = valid_orgnumber();
    let firm = regnmed_db::ensure_firm(&state.pool, &firm_orgnumber, "Byrå AS", kind)
        .await
        .unwrap();
    let admin = person(&state, &idp).await;
    regnmed_db::ensure_firm_member(&state.pool, firm, admin.0, "admin")
        .await
        .unwrap();
    let client_orgnumber = valid_orgnumber();
    let client = regnmed_db::create_company(&state.pool, &client_orgnumber, "Klient AS")
        .await
        .unwrap();
    regnmed_db::ensure_engagement(&state.pool, firm, client, kind)
        .await
        .unwrap();
    Some(Setup {
        idp,
        base,
        state,
        altinn,
        firm,
        firm_orgnumber,
        admin,
        client,
        client_orgnumber,
    })
}

/// The route, logged against a placeholder subject.
async fn route_of(pool: &sqlx::PgPool, company: Uuid, acting: Acting) -> anyhow::Result<Route> {
    regnmed_db::altinn_agent::route(pool, company, acting, "test", Uuid::nil()).await
}

const PACKAGE: &str = "regnskapsforer-med-signeringsrettighet";

/// Requests, approves and checks; afterwards the client is delegated.
async fn connect(s: &Setup) -> Value {
    let uri = format!("/firms/{}/altinn/client-system-user", s.firm);
    let (status, body) = call(
        &s.state,
        &s.admin.1,
        "POST",
        &uri,
        json!({ "pakke": PACKAGE }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    s.altinn.lock().unwrap().requests[0].1 = "Accepted".into();
    s.altinn.lock().unwrap().clients = vec![s.client_orgnumber.clone()];
    let (status, body) = call(
        &s.state,
        &s.admin.1,
        "POST",
        &format!("{uri}/check"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn a_firm_connects_and_sees_its_delegated_clients() {
    let Some(s) = setup("regnskap").await else {
        return;
    };
    let uri = format!("/firms/{}/altinn/client-system-user", s.firm);

    let (status, body) = call(
        &s.state,
        &s.admin.1,
        "POST",
        &uri,
        json!({ "pakke": "skattegrunnlag" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, pending) = call(
        &s.state,
        &s.admin.1,
        "POST",
        &uri,
        json!({ "pakke": PACKAGE }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pending}");
    assert_eq!(pending["status"], "New");
    assert!(
        pending["godkjenningslenke"]
            .as_str()
            .unwrap()
            .contains("altinn.no")
    );
    assert_eq!(pending["klienter"][0]["delegert"], false);
    {
        let m = s.altinn.lock().unwrap();
        let body = &m.requests[0].2;
        assert_eq!(body["partyOrgNo"], s.firm_orgnumber);
        assert_eq!(body["externalRef"], "regnmed-klient");
        assert_eq!(
            body["accessPackages"],
            json!([{ "urn": format!("urn:altinn:accesspackage:{PACKAGE}") }]),
            "ONE package: packages on a client system user are AND"
        );
    }

    let connected = connect(&s).await;
    assert_eq!(connected["godkjent"], true);
    assert_eq!(connected["tilgangspakke"], PACKAGE);
    assert_eq!(
        connected["klienter"],
        json!([{ "orgnr": s.client_orgnumber, "navn": "Klient AS", "oppdrag": true, "delegert": true }])
    );
    // Listing the clients used the FIRM's client system user, never a client's.
    let grants = s.altinn.lock().unwrap().grants.clone();
    let listing = grants
        .iter()
        .find(|g| g["scope"] == regnmed_gov::altinn_system_user::CLIENTS_SCOPE)
        .expect("a clients token");
    assert_eq!(
        listing["authorization_details"][0]["systemuser_org"]["ID"],
        format!("0192:{}", s.firm_orgnumber)
    );
    assert_eq!(
        listing["authorization_details"][0]["externalRef"],
        "regnmed-klient"
    );

    // An approved client system user cannot be replaced from regnmed.
    let (status, _) = call(
        &s.state,
        &s.admin.1,
        "POST",
        &uri,
        json!({ "pakke": PACKAGE }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(s.altinn.lock().unwrap().requests.len(), 1);
}

#[tokio::test]
async fn the_firm_token_needs_engagement_delegation_and_a_firm_member() {
    let Some(s) = setup("regnskap").await else {
        return;
    };
    let pool = &s.state.pool;
    let firm_route = Route::Firm(s.firm_orgnumber.clone());
    let route = |acting| route_of(pool, s.client, acting);

    // Engagement, but nothing approved in Altinn.
    assert_eq!(route(Acting::Person(s.admin.0)).await.unwrap(), Route::Own);

    connect(&s).await;
    assert_eq!(route(Acting::Person(s.admin.0)).await.unwrap(), firm_route);
    // A webhook or a scheduled fetch: regnmed following up a filing.
    assert_eq!(route(Acting::FollowUp).await.unwrap(), firm_route);

    // Someone who comes through the company's own membership does not file
    // in the firm's name.
    let (staff, _) = person(&s.state, &s.idp).await;
    regnmed_db::ensure_company_member(pool, s.client, staff, "admin")
        .await
        .unwrap();
    assert_eq!(route(Acting::Person(staff)).await.unwrap(), Route::Own);

    // Another company the firm has an engagement with, but Altinn does not
    // list as delegated.
    let other = regnmed_db::create_company(pool, &valid_orgnumber(), "Udelegert AS")
        .await
        .unwrap();
    regnmed_db::ensure_engagement(pool, s.firm, other, "regnskap")
        .await
        .unwrap();
    assert_eq!(
        route_of(pool, other, Acting::Person(s.admin.0))
            .await
            .unwrap(),
        Route::Own
    );

    // The company's own approved system user wins: the company gave it.
    sqlx::query(
        "insert into altinn_system_user (company_id, status, requested_by)
         values ($1, 'Accepted', 'test')",
    )
    .bind(s.client)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(route(Acting::Person(s.admin.0)).await.unwrap(), Route::Own);
    sqlx::query("update altinn_system_user set status = 'Revoked' where company_id = $1")
        .bind(s.client)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(route(Acting::Person(s.admin.0)).await.unwrap(), firm_route);

    // The engagement ends: the firm's token is gone the same day.
    sqlx::query(
        "update engagement set valid_to = current_date where firm_id = $1 and company_id = $2",
    )
    .bind(s.firm)
    .bind(s.client)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(route(Acting::Person(s.admin.0)).await.unwrap(), Route::Own);
    assert_eq!(route(Acting::FollowUp).await.unwrap(), Route::Own);
}

#[tokio::test]
async fn revocation_in_altinn_takes_the_client_out_at_the_next_check() {
    let Some(s) = setup("regnskap").await else {
        return;
    };
    let pool = &s.state.pool;
    let check = format!("/firms/{}/altinn/client-system-user/check", s.firm);
    connect(&s).await;
    let firm_route = Route::Firm(s.firm_orgnumber.clone());
    assert_eq!(
        route_of(pool, s.client, Acting::FollowUp).await.unwrap(),
        firm_route
    );

    // The firm removes the client from its system user in Altinn.
    s.altinn.lock().unwrap().clients.clear();
    let (_, body) = call(&s.state, &s.admin.1, "POST", &check, json!({})).await;
    assert_eq!(body["klienter"][0]["delegert"], false);
    assert_eq!(
        route_of(pool, s.client, Acting::FollowUp).await.unwrap(),
        Route::Own
    );

    // Delegated again, then the firm deletes the whole system user.
    s.altinn.lock().unwrap().clients = vec![s.client_orgnumber.clone()];
    call(&s.state, &s.admin.1, "POST", &check, json!({})).await;
    assert_eq!(
        route_of(pool, s.client, Acting::FollowUp).await.unwrap(),
        firm_route
    );
    s.altinn.lock().unwrap().requests.clear();
    let (_, body) = call(&s.state, &s.admin.1, "POST", &check, json!({})).await;
    assert_eq!(body["status"], "Revoked");
    assert_eq!(body["klienter"][0]["delegert"], false);
    assert_eq!(
        route_of(pool, s.client, Acting::FollowUp).await.unwrap(),
        Route::Own
    );
}

#[tokio::test]
async fn only_a_regnskap_firm_admin_reaches_the_client_system_user() {
    let Some(s) = setup("regnskap").await else {
        return;
    };
    let uri = format!("/firms/{}/altinn/client-system-user", s.firm);
    let (employee, employee_token) = person(&s.state, &s.idp).await;
    regnmed_db::ensure_firm_member(&s.state.pool, s.firm, employee, "ansatt")
        .await
        .unwrap();
    let (_, stranger) = person(&s.state, &s.idp).await;
    for token in [&employee_token, &stranger] {
        let (status, _) = call(&s.state, token, "GET", &uri, Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call(&s.state, token, "POST", &uri, json!({ "pakke": PACKAGE })).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call(&s.state, token, "POST", &format!("{uri}/check"), json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert!(s.altinn.lock().unwrap().requests.is_empty());

    let Some(audit) = setup("revisjon").await else {
        return;
    };
    let (status, body) = call(
        &audit.state,
        &audit.admin.1,
        "POST",
        &format!("/firms/{}/altinn/client-system-user", audit.firm),
        json!({ "pakke": PACKAGE }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(audit.altinn.lock().unwrap().requests.is_empty());
}

#[tokio::test]
async fn a_client_list_altinn_refuses_leaves_no_client_delegated() {
    let Some(s) = setup("regnskap").await else {
        return;
    };
    let check = format!("/firms/{}/altinn/client-system-user/check", s.firm);
    connect(&s).await;

    // Altinn is down: the last list stands.
    s.altinn.lock().unwrap().listing_fails = Some(StatusCode::SERVICE_UNAVAILABLE);
    let (status, body) = call(&s.state, &s.admin.1, "POST", &check, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["klientliste_feilet"], true);
    assert_eq!(body["klienter"][0]["delegert"], true);
    assert_eq!(
        route_of(&s.state.pool, s.client, Acting::FollowUp)
            .await
            .unwrap(),
        Route::Firm(s.firm_orgnumber.clone())
    );

    // The firm deletes the system user in Altinn; the request still reads
    // Accepted, but the client listing is refused.
    s.altinn.lock().unwrap().listing_fails = Some(StatusCode::FORBIDDEN);
    let (status, body) = call(&s.state, &s.admin.1, "POST", &check, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["klientliste_feilet"], true);
    assert_eq!(body["klienter"][0]["delegert"], false);
    assert_eq!(
        route_of(&s.state.pool, s.client, Acting::FollowUp)
            .await
            .unwrap(),
        Route::Own
    );
}

#[tokio::test]
async fn an_approval_altinn_reported_cannot_be_replaced_and_names_no_package() {
    let Some(s) = setup("regnskap").await else {
        return;
    };
    let uri = format!("/firms/{}/altinn/client-system-user", s.firm);

    // Both of Altinn's "it exists" answers are an approval regnmed did not
    // request, so the package is not named.
    for code in ["AUTH-00004", "AUTH-00006"] {
        sqlx::query("delete from altinn_agent_client where firm_id = $1")
            .bind(s.firm)
            .execute(&s.state.pool)
            .await
            .unwrap();
        sqlx::query("update altinn_agent_system_user set status = 'Rejected' where firm_id = $1")
            .bind(s.firm)
            .execute(&s.state.pool)
            .await
            .unwrap();
        s.altinn.lock().unwrap().refuse_with = Some(code);
        let (status, body) = call(
            &s.state,
            &s.admin.1,
            "POST",
            &uri,
            json!({ "pakke": PACKAGE }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{code}: {body}");
        assert_eq!(body["godkjent"], true, "{code}");
        assert!(body["tilgangspakke"].is_null(), "{code}: {body}");
    }

    s.altinn.lock().unwrap().clients = vec![s.client_orgnumber.clone()];
    call(
        &s.state,
        &s.admin.1,
        "POST",
        &format!("{uri}/check"),
        json!({}),
    )
    .await;
    let (status, _) = call(
        &s.state,
        &s.admin.1,
        "POST",
        &uri,
        json!({ "pakke": PACKAGE }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        regnmed_db::altinn_agent::clients(&s.state.pool, s.firm)
            .await
            .unwrap(),
        std::slice::from_ref(&s.client_orgnumber),
        "a refused second request keeps the delegated clients"
    );
}

#[tokio::test]
async fn the_client_list_is_read_across_pages() {
    let Some(s) = setup("regnskap").await else {
        return;
    };
    let other = valid_orgnumber();
    connect(&s).await;
    s.altinn.lock().unwrap().clients = vec![s.client_orgnumber.clone(), other.clone()];
    let check = format!("/firms/{}/altinn/client-system-user/check", s.firm);
    call(&s.state, &s.admin.1, "POST", &check, json!({})).await;
    let mut expected = vec![s.client_orgnumber.clone(), other];
    expected.sort();
    assert_eq!(
        regnmed_db::altinn_agent::clients(&s.state.pool, s.firm)
            .await
            .unwrap(),
        expected
    );
}

/// A real filing endpoint («Hent trekkpålegg») end to end: the token
/// Maskinporten is asked for names the FIRM only for an active member of
/// it, and the call route is logged against the fetch.
#[tokio::test]
async fn a_fetch_uses_the_firm_only_for_an_active_member_of_it() {
    let Some(mut s) = setup("regnskap").await else {
        return;
    };
    connect(&s).await;
    s.state.garnishment = Some(Arc::new(regnmed_db::garnishment::Rail {
        tokens: regnmed_gov::maskinporten::TokenProvider::new(
            regnmed_gov::maskinporten::MaskinportenConfig {
                token_endpoint: format!("{}/token", s.base),
                audience: "https://test.maskinporten.no/".into(),
                client_id: "regnmed-test".into(),
                encoding_key: s.idp.encoding_key.clone(),
                kid: None,
                scopes: regnmed_gov::garnishment::SCOPES.into(),
            },
        ),
        client: regnmed_gov::garnishment::GarnishmentClient::new(format!(
            "{}/api/trekkpaalegg/v1",
            s.base
        )),
    }));
    // The client's own administrator, who also once worked at the firm.
    let staff = person(&s.state, &s.idp).await;
    regnmed_db::ensure_company_member(&s.state.pool, s.client, staff.0, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_firm_member(&s.state.pool, s.firm, staff.0, "ansatt")
        .await
        .unwrap();
    sqlx::query("update firm_member set active = false where firm_id = $1 and person_id = $2")
        .bind(s.firm)
        .bind(staff.0)
        .execute(&s.state.pool)
        .await
        .unwrap();
    let (status, body) = call(
        &s.state,
        &staff.1,
        "POST",
        &format!("/companies/{}/terms/accept", s.client),
        json!({ "versjon": *regnmed_api::terms::VERSION }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let fetch = format!("/companies/{}/payroll/garnishments/fetch", s.client);
    let grant_for = |who: &str| {
        let grants = s.altinn.lock().unwrap().grants.clone();
        grants
            .into_iter()
            .rev()
            .find(|g| g["scope"] == regnmed_gov::garnishment::SCOPES)
            .unwrap_or_else(|| panic!("no trekkpålegg token for {who}"))
    };

    let (status, body) = call(&s.state, &s.admin.1, "POST", &fetch, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let grant = grant_for("the firm admin");
    assert_eq!(
        grant["authorization_details"][0]["systemuser_org"]["ID"],
        format!("0192:{}", s.firm_orgnumber)
    );
    assert_eq!(
        grant["authorization_details"][0]["externalRef"],
        "regnmed-klient"
    );

    let (status, body) = call(&s.state, &staff.1, "POST", &fetch, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let grant = grant_for("the client's staff");
    assert_eq!(
        grant["authorization_details"][0]["systemuser_org"]["ID"],
        format!("0192:{}", s.client_orgnumber),
        "an inactive firm member files as the company itself"
    );
    assert!(
        grant["authorization_details"][0]
            .get("externalRef")
            .is_none()
    );

    let logged: Vec<(Option<String>, Option<Uuid>)> = sqlx::query_as(
        "select firm_orgnr, person_id from altinn_call_route
         where company_id = $1 and subject = 'garnishment_fetch' order by created_at",
    )
    .bind(s.client)
    .fetch_all(&s.state.pool)
    .await
    .unwrap();
    assert_eq!(
        logged,
        [
            (Some(s.firm_orgnumber.clone()), Some(s.admin.0)),
            (None, Some(staff.0)),
        ]
    );
}

/// Each route keeps its own Events subscription (migration 0146): another
/// system user's is not ours to read or delete, so a switch back finds the
/// one this route made instead of subscribing again.
#[tokio::test]
async fn each_route_finds_its_own_event_subscription() {
    let Some(s) = setup("regnskap").await else {
        return;
    };
    use regnmed_db::amelding_submission::{event_subscription, record_event_subscription};
    let (pool, company) = (&s.state.pool, s.client);
    let (resource, kind, endpoint) = (
        regnmed_gov::altinn_events::AMELDING_RESOURCE,
        regnmed_gov::altinn_events::TRANSMISSION_CREATED,
        "https://api.test.regnmed.no/webhooks/altinn",
    );
    let other_firm = valid_orgnumber();
    let lookup = |firm: Option<String>| async move {
        event_subscription(pool, company, resource, kind, endpoint, firm.as_deref())
            .await
            .unwrap()
    };
    record_event_subscription(pool, company, 1, resource, kind, endpoint, None, "test")
        .await
        .unwrap();
    record_event_subscription(
        pool,
        company,
        2,
        resource,
        kind,
        endpoint,
        Some(&s.firm_orgnumber),
        "test",
    )
    .await
    .unwrap();
    // The firm's newer row does not hide the company's own.
    assert_eq!(lookup(None).await, Some(1));
    assert_eq!(lookup(Some(s.firm_orgnumber.clone())).await, Some(2));
    // A firm that never subscribed has nothing to reuse.
    assert_eq!(lookup(Some(other_firm)).await, None);
}
