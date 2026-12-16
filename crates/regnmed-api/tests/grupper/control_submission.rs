//! SAF-T delivered to Skatteetaten in a control (#183, docs/saft/README.md
//! «Levering ved kontroll»): the year's file goes to the control's dialog,
//! what was sent is recorded by SHA-256 before the call, and a file
//! Skatteetaten does not accept is never sent in.
//!
//! Requires DATABASE_URL — skips politely otherwise.

use crate::common::{TestIdp, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::NaiveDate;
use regnmed_core::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn call(
    state: &AppState,
    token: &str,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    let body = match body {
        Some(v) => {
            request = request.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let response = router(state.clone())
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// The control whose upload the mock fails validation for.
const BAD_DIALOG: &str = "00000000-0000-4000-8000-000000000bad";

/// Every call as "METHOD path body".
type Calls = Arc<Mutex<Vec<String>>>;

/// Skatteetaten's four calls, answered like its examples.
async fn mock_skatteetaten() -> (String, Calls) {
    use axum::extract::{Path, State};
    use axum::routing::{get, post, put};
    let calls: Calls = Arc::default();
    let bad = Arc::new(Mutex::new(false));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new()
        .route(
            "/token",
            post(|| async { axum::Json(json!({"access_token": "t", "expires_in": 120})) }),
        )
        .route(
            "/api/v1/innsendinger",
            post({
                let bad = bad.clone();
                move |State(c): State<Calls>, body: String| async move {
                    *bad.lock().unwrap() = body.contains(BAD_DIALOG);
                    c.lock().unwrap().push(format!("POST innsendinger {body}"));
                    axum::Json(json!({"id": "8d53faf7-08db-43f1-9307-9b42e713e5d4",
                        "status": "UNDER_INNSENDING", "opplastinger": []}))
                }
            }),
        )
        .route(
            "/api/v1/innsendinger/{id}/opplastinger",
            post(
                |State(c): State<Calls>, Path(id): Path<String>, body: String| async move {
                    c.lock().unwrap().push(format!("POST {id}/opplastinger {body}"));
                    axum::Json(json!({"id": "6df3", "status": "LASTER_OPP"}))
                },
            ),
        )
        .route(
            "/api/v1/innsendinger/{id}",
            get(move || {
                let bad = *bad.lock().unwrap();
                async move {
                    if bad {
                        axum::Json(json!({"id": "8d53", "status": "VALIDERING_FEILET",
                            "opplastinger": [{"id": "6df3", "status": "VALIDERING_FEILET",
                                "feilliste": [{"kode": "GLD_010", "melding": "Ugyldig XML"}]}]}))
                    } else {
                        axum::Json(json!({"id": "8d53", "status": "KLAR_TIL_INNSENDING",
                            "opplastinger": [{"id": "6df3", "status": "VALIDERT_OK", "feilliste": []}]}))
                    }
                }
            }),
        )
        .route(
            "/api/v1/innsending",
            put(|State(c): State<Calls>, body: String| async move {
                c.lock().unwrap().push(format!("PUT innsending {body}"));
                axum::Json(json!({"dialogId": "3fa85f64-5717-4562-b3fc-2c963f66afa6",
                    "forsendelseId": "2dc69668-86c1-4837-a363-32ab35cbb8c4"}))
            }),
        )
        .with_state(calls.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, calls)
}

#[tokio::test]
async fn the_years_saft_goes_to_the_control_and_its_hash_is_kept() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Kontor"), None)
        .await
        .unwrap();
    let orgnumber = std::iter::repeat_with(unique_orgnumber)
        .find(|n| regnmed_core::orgnumber::is_valid(n))
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &orgnumber, "Kontroll AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    let token = idp.token(&sub, "Kari Kontor");
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [("1920", "Bank"), ("3000", "Salgsinntekt")] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let line = |account: &str, ore: i64| EntryDraft {
        account_number: account.into(),
        amount: Ore(ore),
        vat_code: None,
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    };
    regnmed_db::post_voucher(
        &state.pool,
        company,
        &VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: NaiveDate::from_ymd_opt(2026, 3, 1).unwrap(),
            description: "Salg".into(),
            reverses: None,
            entries: vec![line("1920", 100_00), line("3000", -100_00)],
        },
        "test",
    )
    .await
    .unwrap();

    let base = format!("/companies/{company}/saft");
    let submit = format!("{base}/submit?year=2026");
    let good = json!({"dialogid": "3fa85f64-5717-4562-b3fc-2c963f66afa6",
                      "epost": "kari@example.no"});

    // No rail: says so, and points at the download.
    let (status, body) = call(&state, &token, "POST", &submit, Some(good.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("ikke satt opp"),
        "{body}"
    );

    let (mock, calls) = mock_skatteetaten().await;
    let mut client =
        regnmed_gov::control_submission::ControlSubmissionClient::new(format!("{mock}/api/v1"));
    client.poll_interval = std::time::Duration::from_millis(1);
    state.control_submission = Some(Arc::new(regnmed_db::control_submission::Rail {
        tokens: regnmed_gov::maskinporten::TokenProvider::new(
            regnmed_gov::maskinporten::MaskinportenConfig {
                token_endpoint: format!("{mock}/token"),
                audience: "https://test.maskinporten.no/".into(),
                client_id: "regnmed-test".into(),
                encoding_key: idp.encoding_key.clone(),
                kid: None,
                scopes: regnmed_gov::control_submission::SCOPES.into(),
            },
        ),
        client,
    }));

    // The terms first; nothing reaches Skatteetaten, nothing is stored.
    let (status, body) = call(&state, &token, "POST", &submit, Some(good.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("kundevilkår"),
        "{body}"
    );
    assert!(calls.lock().unwrap().is_empty());
    let (status, _) = call(
        &state,
        &token,
        "POST",
        &format!("/companies/{company}/terms/accept"),
        Some(json!({ "versjon": *regnmed_api::terms::VERSION })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = call(&state, &token, "POST", &submit, Some(good)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "levert", "{body}");
    assert_eq!(
        body["forsendelse_id"],
        "2dc69668-86c1-4837-a363-32ab35cbb8c4"
    );
    let seen = calls.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "{seen:?}");
    // The name from the token, the e-mail given over the token's.
    assert!(seen[0].contains("\"navn\":\"Kari Kontor\""), "{seen:?}");
    assert!(
        seen[0].contains("\"epostadresse\":\"kari@example.no\""),
        "{seen:?}"
    );
    let uploaded = seen[1]
        .strip_prefix("POST 8d53faf7-08db-43f1-9307-9b42e713e5d4/opplastinger ")
        .unwrap();
    assert!(uploaded.contains(&orgnumber), "the company's own SAF-T");
    // The hash and size on record are those of the bytes that went.
    assert_eq!(
        body["sha256"],
        hex::encode(regnmed_core::hash::sha256(uploaded.as_bytes()))
    );
    assert_eq!(body["storrelse"], uploaded.len());
    assert_eq!(
        seen[2],
        "PUT innsending \"8d53faf7-08db-43f1-9307-9b42e713e5d4\""
    );

    // A file Skatteetaten does not accept is never sent in, and says why.
    calls.lock().unwrap().clear();
    let (status, body) = call(
        &state,
        &token,
        "POST",
        &submit,
        Some(json!({"dialogid": BAD_DIALOG, "epost": "kari@example.no"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("Ugyldig XML (GLD_010)"),
        "{body}"
    );
    assert!(!calls.lock().unwrap().iter().any(|c| c.starts_with("PUT")));

    let (status, list) = call(&state, &token, "GET", &format!("{base}/submissions"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["innsending_mulig"], true);
    let rows = list["innsendinger"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{list}");
    assert_eq!(rows[0]["status"], "feilet");
    assert!(
        rows[0]["feil"].as_str().unwrap().contains("Ugyldig XML"),
        "{list}"
    );
    assert_eq!(rows[1]["status"], "levert");
    assert_eq!(rows[1]["regnskapsar"], 2026);

    // A reader may see the deliveries but not deliver.
    let reader_sub = format!("test|{}", Uuid::new_v4());
    let reader = regnmed_db::ensure_person(&state.pool, &reader_sub, Some("Les Leser"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, reader, "les")
        .await
        .unwrap();
    let reader_token = idp.token(&reader_sub, "Les Leser");
    let (status, _) = call(
        &state,
        &reader_token,
        "GET",
        &format!("{base}/submissions"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &state,
        &reader_token,
        "POST",
        &submit,
        Some(json!({"dialogid": "3fa85f64-5717-4562-b3fc-2c963f66afa6",
                    "epost": "les@example.no"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
