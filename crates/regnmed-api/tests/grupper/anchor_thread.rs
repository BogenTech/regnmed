//! Threads anchored on a document (#96): a question asked beside the
//! bilag reaches the person it concerns, the answer reaches the asker,
//! the count stands on the anchor, and whoever may not read the anchor
//! may not read its thread either. Requires DATABASE_URL (skips
//! otherwise).

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn call(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", content_type)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get(state: &AppState, uri: &str, bearer: &str) -> (StatusCode, Value) {
    call(state, "GET", uri, bearer, "application/json", Vec::new()).await
}

async fn post(state: &AppState, uri: &str, bearer: &str, body: Value) -> (StatusCode, Value) {
    let body = body.to_string().into_bytes();
    call(state, "POST", uri, bearer, "application/json", body).await
}

/// The bell's thread items.
async fn bell(state: &AppState, bearer: &str) -> Vec<Value> {
    let (status, body) = get(state, "/notifications", bearer).await;
    assert_eq!(status, StatusCode::OK);
    body["varsler"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["type"] == "trad")
        .cloned()
        .collect()
}

#[tokio::test]
async fn a_question_on_a_bilag_is_answered_beside_it() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Tråd AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    let mut tokens = Vec::new();
    for (name, role) in [
        ("Kari Bokfører", Some("bokforing")),
        ("Ola Ansatt", Some("ansatt")),
        ("Per Ansatt", Some("ansatt")),
        ("Frida Fremmed", None),
    ] {
        let sub = format!("test|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(name), None)
            .await
            .unwrap();
        if let Some(role) = role {
            regnmed_db::ensure_company_member(&state.pool, company, person, role)
                .await
                .unwrap();
        }
        tokens.push(idp.token(&sub, name));
    }
    let [kari, ola, per, frida] = [&tokens[0], &tokens[1], &tokens[2], &tokens[3]];
    let base = format!("/companies/{company}/threads");

    // Ola's own claim, and a document in the innboks.
    let (status, made) = call(
        &state,
        "POST",
        &format!(
            "/companies/{company}/expenses/utlegg?filename=taxi.txt&dato=2026-07-01&belop_ore=62500&beskrivelse=Taxi"
        ),
        ola,
        "text/plain",
        b"kvittering: taxi 625,00 kr".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let expense = made["expense_id"].as_str().unwrap().to_string();
    let (status, doc) = call(
        &state,
        "POST",
        &format!("/companies/{company}/inbox?filename=faktura.txt"),
        kari,
        "text/plain",
        b"faktura fra leverandor".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{doc}");
    let document = doc["document_id"].as_str().unwrap().to_string();

    // Kari asks about Ola's claim. Nothing is said into the void.
    let (status, _) = post(
        &state,
        &format!("{base}/expense/{expense}"),
        kari,
        json!({ "tekst": "  " }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = post(
        &state,
        &format!("{base}/expense/{expense}"),
        kari,
        json!({ "tekst": "Hvilket kundebesøk var taxien til?" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Who may not read the anchor may not read its thread. Per may read
    // only his own claims; Frida nothing; an unknown kind or an anchor
    // from nowhere does not exist.
    for (bearer, uri) in [
        (per, format!("{base}/expense/{expense}")),
        (frida, format!("{base}/expense/{expense}")),
        (kari, format!("{base}/budget/{expense}")),
        (kari, format!("{base}/voucher/{}", Uuid::new_v4())),
        (kari, format!("{base}/invoice/{document}")),
    ] {
        let (status, _) = get(&state, &uri, bearer).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
    let (status, _) = post(
        &state,
        &format!("{base}/expense/{expense}"),
        per,
        json!({ "tekst": "Hei" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // An ansatt does not read the innboks, so not its threads either.
    let (status, _) = get(&state, &format!("{base}/inbox/{document}"), ola).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Per's list of his own claims does not count Ola's.
    let (_, listed) = get(&state, &format!("{base}/expense"), per).await;
    assert_eq!(listed["traader"], json!([]));

    // The question reaches Ola -- it is his claim -- and nobody else's bell.
    let waiting = bell(&state, ola).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["anker"], "expense");
    assert_eq!(waiting[0]["anchor_id"], expense.as_str());
    assert_eq!(waiting[0]["fra"], "Kari Bokfører");
    assert_eq!(waiting[0]["uleste"], 1);
    assert!(bell(&state, kari).await.is_empty());
    assert!(bell(&state, per).await.is_empty());
    let (_, listed) = get(&state, &format!("{base}/expense"), ola).await;
    assert_eq!(listed["traader"][0]["anchor_id"], expense.as_str());
    assert_eq!(listed["traader"][0]["uleste"], 1);

    // Ola answers beside the claim; the answer reaches Kari.
    let (status, thread) = get(&state, &format!("{base}/expense/{expense}"), ola).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(thread["meldinger"][0]["egen"], false);
    let (status, _) = post(
        &state,
        &format!("{base}/expense/{expense}"),
        ola,
        json!({ "tekst": "Møtet hos Nordlys AS 1. juli." }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        bell(&state, ola).await.is_empty(),
        "answering reads the thread"
    );
    let waiting = bell(&state, kari).await;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0]["tekst"], "Møtet hos Nordlys AS 1. juli.");
    let (_, listed) = get(&state, &format!("{base}/expense"), kari).await;
    assert_eq!(listed["traader"][0]["meldinger"], 2);
    assert_eq!(listed["traader"][0]["uleste"], 1);

    // Reading moves the mark; the count and the bell follow.
    let (status, thread) = get(&state, &format!("{base}/expense/{expense}"), kari).await;
    assert_eq!(status, StatusCode::OK);
    let last = thread["meldinger"][1]["tidspunkt"].clone();
    let (status, _) = post(
        &state,
        &format!("{base}/expense/{expense}/read"),
        kari,
        json!({ "until": last }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(bell(&state, kari).await.is_empty());
    let (_, listed) = get(&state, &format!("{base}/expense"), kari).await;
    assert_eq!(listed["traader"][0]["uleste"], 0);

    // The innboks shows a thread on its document, and the bell's
    // «Marker alle som lest» clears threads too.
    let (status, _) = post(
        &state,
        &format!("{base}/inbox/{document}"),
        kari,
        json!({ "tekst": "Venter på kreditnota før denne bokføres." }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, listed) = get(&state, &format!("{base}/inbox"), kari).await;
    assert_eq!(listed["traader"][0]["anchor_id"], document.as_str());
    assert_eq!(listed["traader"][0]["meldinger"], 1);
    post(
        &state,
        &format!("{base}/expense/{expense}"),
        ola,
        json!({ "tekst": "Kvitteringen er lagt ved." }),
    )
    .await;
    assert_eq!(bell(&state, kari).await.len(), 1);
    let (status, _) = post(&state, "/chat/read-all", kari, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(bell(&state, kari).await.is_empty());

    // A message is never edited: a correction is a new one.
    let edited = sqlx::query("update anchor_message set body = 'x' where company_id = $1")
        .bind(company)
        .execute(&state.pool)
        .await;
    assert!(edited.is_err());
}
