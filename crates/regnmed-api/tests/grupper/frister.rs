//! Frister from Skatteetaten (docs/frister.md), through the API: «Hent
//! frister» against a mock of the two documented endpoints, the terms,
//! the call in the §7.1 register, the daily schedule, and nøkkeltall
//! marking a computed mva deadline that Skatteetaten has.
//!
//! The answers are in the shape of Skatteetaten's documentation example
//! (Skatteetaten/api-dokumentasjon, docs/api/frister.md).
//!
//! Requires DATABASE_URL — skips politely otherwise.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use regnmed_api::{AppState, router};

#[derive(Default)]
struct Skatteetaten {
    /// `kommende`: None answers 403 FRI-005, like an access not granted.
    upcoming: Option<Value>,
    calls: Vec<String>,
    bearer: Option<String>,
}

type Mock = Arc<Mutex<Skatteetaten>>;

async fn mock_skatteetaten() -> (String, Mock) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock = Mock::default();
    let app = Router::new()
        .route(
            "/token",
            post(|| async { Json(json!({"access_token": "systembruker-token", "expires_in": 120})) }),
        )
        .route(
            "/v1/{package}/{org}/kommende",
            get(
                |State(m): State<Mock>,
                 Path((package, org)): Path<(String, String)>,
                 RawQuery(query): RawQuery,
                 headers: HeaderMap| async move {
                    let mut m = m.lock().unwrap();
                    m.calls.push(format!(
                        "{package}/{org}/kommende?{}",
                        query.unwrap_or_default()
                    ));
                    m.bearer = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    match &m.upcoming {
                        Some(answer) => (StatusCode::OK, answer.to_string()),
                        None => (
                            StatusCode::FORBIDDEN,
                            json!({"kode": "FRI-005", "melding": "Feil i forbindelse med autorisering.",
                                   "korrelasjonsid": "k-1"})
                            .to_string(),
                        ),
                    }
                },
            ),
        )
        .route(
            "/v1/{package}/{org}/forfalte",
            get(
                |State(m): State<Mock>, Path((package, org)): Path<(String, String)>| async move {
                    m.lock()
                        .unwrap()
                        .calls
                        .push(format!("{package}/{org}/forfalte"));
                    // Nothing overdue: Skatteetaten's 404 FRI-007.
                    (
                        StatusCode::NOT_FOUND,
                        json!({"kode": "FRI-007",
                               "melding": "Ingen frister funnet for angitt organisasjonsnummer"})
                        .to_string(),
                    )
                },
            ),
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
                .body(if body.is_null() {
                    Body::empty()
                } else {
                    Body::from(body.to_string())
                })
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

#[tokio::test]
async fn frister_are_fetched_stored_scheduled_and_confirm_the_computed_ones() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let orgnumber = std::iter::repeat_with(unique_orgnumber)
        .find(|n| regnmed_core::orgnumber::is_valid(n))
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &orgnumber, "Frister AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    let mut tokens = Vec::new();
    for role in ["admin", "les"] {
        let sub = format!("{role}|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(role), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, role)
            .await
            .unwrap();
        tokens.push(idp.token(&sub, role));
    }
    let (admin, reader) = (&tokens[0], &tokens[1]);
    let base = format!("/companies/{company}");
    let fetch = format!("{base}/frister/fetch");

    // Without the rail: nothing fetched, and the button says so.
    let (code, body) = call(
        &state,
        reader,
        "GET",
        &format!("{base}/frister"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        (body["satt_opp"].clone(), body["hentet"].clone()),
        (json!(false), Value::Null)
    );
    let (code, body) = call(&state, admin, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("ikke satt opp"),
        "{body}"
    );

    let (mock, skatteetaten) = mock_skatteetaten().await;
    state.deadlines = Some(Arc::new(regnmed_db::deadlines::Rail {
        tokens: regnmed_gov::maskinporten::TokenProvider::new(
            regnmed_gov::maskinporten::MaskinportenConfig {
                token_endpoint: format!("{mock}/token"),
                audience: "https://test.maskinporten.no/".into(),
                client_id: "regnmed-test".into(),
                encoding_key: idp.encoding_key.clone(),
                kid: None,
                scopes: regnmed_gov::deadlines::SCOPES.into(),
            },
        ),
        client: regnmed_gov::deadlines::DeadlinesClient::new(format!("{mock}/v1")),
    }));

    // Reading is a report; calling Skatteetaten is not.
    let (code, _) = call(&state, reader, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    // A call on the company's behalf needs the terms, here and in the job.
    let (code, body) = call(&state, admin, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("kundevilkårene"),
        "{body}"
    );
    let rail = state.deadlines.clone().unwrap();
    let e = regnmed_db::deadlines::fetch(
        &state.pool,
        company,
        &rail,
        "arbeider",
        regnmed_db::altinn_agent::Acting::Unattended,
    )
    .await
    .unwrap_err();
    assert!(format!("{e:#}").contains("kundevilkår"), "{e:#}");
    assert!(skatteetaten.lock().unwrap().calls.is_empty());
    let (code, body) = call(
        &state,
        admin,
        "POST",
        &format!("{base}/terms/accept"),
        json!({ "versjon": *regnmed_api::terms::VERSION }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");

    // A refusal comes back in Skatteetaten's words, and stays visible.
    let (code, body) = call(&state, admin, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["error"],
        "Skatteetaten ga ikke fristene: 403 Forbidden: Feil i forbindelse med autorisering. \
         (FRI-005). Korrelasjons-id k-1"
    );
    let (_, body) = call(
        &state,
        reader,
        "GET",
        &format!("{base}/frister"),
        Value::Null,
    )
    .await;
    assert_eq!(body["hentet"], Value::Null);
    assert!(
        body["siste_feil"]["melding"]
            .as_str()
            .unwrap()
            .contains("FRI-005"),
        "{body}"
    );

    // The next computed mva deadline, which Skatteetaten will have.
    let (code, figures) = call(
        &state,
        reader,
        "GET",
        &format!("{base}/reports/nokkeltall"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{figures}");
    assert_eq!(
        figures["frister"][0]["skatteetaten"],
        Value::Null,
        "nothing fetched yet"
    );
    let vat_deadline = figures["frister"][0]["frist"].as_str().unwrap().to_string();
    skatteetaten.lock().unwrap().upcoming = Some(json!({
        "kilder": [
            {"kilde": "skatt", "status": "OK", "frister": [{
                "tittel": "Husk å levere skattemeldingen for selskap.",
                "aktivitetsbeskrivelse": "Det er mulig å søke utsatt frist.",
                "aktivitetstype": "rapporteringskrav",
                "frist": "2099-05-31"}]},
            {"kilde": "merverdiavgift", "status": "OK", "frister": [{
                "tittel": "Lever mva-melding", "aktivitetstype": "rapporteringskrav",
                "frist": vat_deadline}]},
        ],
        "virksomhet": orgnumber,
    }));
    let (code, body) = call(&state, admin, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["satt_opp"], true);
    assert!(body["hentet"].is_string());
    assert_eq!(
        body["siste_feil"],
        Value::Null,
        "a success clears the failure"
    );
    assert_eq!(body["forfalte"], json!([]), "FRI-007 is no deadlines");
    let upcoming = body["kommende"].as_array().unwrap();
    assert_eq!(upcoming.len(), 2);
    assert_eq!(upcoming[0]["kilde"], "merverdiavgift", "soonest first");
    assert_eq!(
        upcoming[1]["tittel"],
        "Husk å levere skattemeldingen for selskap."
    );
    assert_eq!(
        upcoming[1]["beskrivelse"],
        "Det er mulig å søke utsatt frist."
    );
    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    {
        let m = skatteetaten.lock().unwrap();
        assert_eq!(m.bearer.as_deref(), Some("Bearer systembruker-token"));
        assert!(
            m.calls.contains(&format!(
                "regnskapssystem/{orgnumber}/kommende?fraOgMed={today}"
            )),
            "{:?}",
            m.calls
        );
        assert!(
            m.calls
                .contains(&format!("regnskapssystem/{orgnumber}/forfalte"))
        );
    }

    // Nøkkeltall: the computed deadline Skatteetaten has is confirmed, the
    // next one (not in its list) is not.
    let (_, figures) = call(
        &state,
        reader,
        "GET",
        &format!("{base}/reports/nokkeltall"),
        Value::Null,
    )
    .await;
    assert_eq!(figures["frister"][0]["skatteetaten"], true, "{figures}");
    assert_eq!(figures["frister"][1]["skatteetaten"], false, "{figures}");

    // Daily from now on, and both calls in the §7.1 register -- THAT one
    // failed, never why.
    let scheduled: bool = sqlx::query_scalar(
        "select exists (select 1 from schedule where company_id = $1 and kind = 'deadline_fetch')",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert!(scheduled);
    let (code, register) = call(
        &state,
        reader,
        "GET",
        &format!("{base}/authority-calls"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{register}");
    let text = register.to_string();
    assert_eq!(
        text.matches("\"frister\"").count(),
        4,
        "form and reference: {text}"
    );
    assert!(!text.contains("FRI-005"), "{text}");

    // A stored answer a stricter reading rejects is shown as a failure,
    // never as «no deadlines».
    sqlx::query(
        "with f as (insert into deadline_fetch (id, company_id, requested_by)
                    values (gen_random_uuid(), $1, 'test') returning id)
         insert into deadline_fetch_outcome (fetch_id, ok, upcoming, overdue)
         select id, true, '{\"kilder\": [], \"virksomhet\": \"999999999\"}', '{\"kilder\": []}'
         from f",
    )
    .bind(company)
    .execute(&state.pool)
    .await
    .unwrap();
    let (_, body) = call(
        &state,
        reader,
        "GET",
        &format!("{base}/frister"),
        Value::Null,
    )
    .await;
    assert_eq!(body["hentet"], Value::Null, "{body}");
    assert_eq!(body["kommende"], json!([]));
    assert!(
        body["siste_feil"]["melding"]
            .as_str()
            .unwrap()
            .contains("kan ikke leses"),
        "{body}"
    );
}
