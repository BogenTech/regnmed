//! Receiving EHF over Peppol (docs/efaktura.md §3.8): a signed event
//! becomes an inbox document holding the provider's XML unchanged, exactly once, and
//! the provider hears "read" only after it is stored. Needs DATABASE_URL;
//! skips otherwise.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use regnmed_db::job::{self, Runtime};
use regnmed_db::peppol_worker::{EventAction, handle_provider_event};
use regnmed_gov::recommand::Recommand;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, test_state, unique_orgnumber};
use crate::peppol_dispatch::hmac_hex;

#[derive(Clone, Default)]
struct Mock {
    /// document id → (provider company id, xml)
    documents: Arc<Mutex<HashMap<String, (String, String)>>>,
    read: Arc<Mutex<Vec<String>>>,
    fail_read: Arc<AtomicBool>,
    receiver: Arc<AtomicBool>,
}

async fn provider(mock: &Mock) -> Arc<Recommand> {
    let app = Router::new()
        .route(
            "/api/v1/documents/{id}",
            get(|State(m): State<Mock>, Path(id): Path<String>| async move {
                let (company, xml) = m.documents.lock().unwrap()[&id].clone();
                Json(json!({ "success": true, "document": {
                    "id": id, "direction": "incoming", "companyId": company,
                    "senderId": "0192:974760673", "xml": xml,
                }}))
            }),
        )
        .route(
            "/api/v1/documents/{id}/mark-as-read",
            post(|State(m): State<Mock>, Path(id): Path<String>| async move {
                if m.fail_read.load(Ordering::SeqCst) {
                    return (StatusCode::BAD_GATEWAY, Json(json!({ "success": false })));
                }
                m.read.lock().unwrap().push(id);
                (StatusCode::OK, Json(json!({ "success": true })))
            }),
        )
        .route(
            "/api/v1/inbox",
            get(|State(m): State<Mock>| async move {
                let read = m.read.lock().unwrap().clone();
                let unread: Vec<Value> = m
                    .documents
                    .lock()
                    .unwrap()
                    .keys()
                    .filter(|id| !read.contains(id))
                    .map(|id| json!({ "id": id }))
                    .collect();
                Json(json!({ "success": true, "documents": unread }))
            }),
        )
        .route(
            "/api/v1/companies/{id}",
            get(|Path(id): Path<String>| async move {
                Json(json!({ "success": true, "company": { "id": id, "isVerified": true } }))
            })
            .put(
                |State(m): State<Mock>, Path(id): Path<String>, Json(body): Json<Value>| async move {
                    let receive = body["isSmpRecipient"].as_bool().unwrap();
                    m.receiver.store(receive, Ordering::SeqCst);
                    Json(json!({ "success": true,
                        "company": { "id": id, "isSmpRecipient": receive } }))
                },
            ),
        )
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Arc::new(Recommand::new("k", "s", Some(&base)).unwrap())
}

/// A company with a verified sender at the provider.
async fn receiving_company(pool: &PgPool) -> (Uuid, String, String) {
    let orgnumber = unique_orgnumber();
    let company = regnmed_db::create_company(pool, &orgnumber, "Mottaker AS")
        .await
        .unwrap();
    let provider_company = format!("c_{}", Uuid::new_v4().simple());
    regnmed_db::peppol::insert_sender(pool, company, &provider_company, true)
        .await
        .unwrap();
    (company, provider_company, orgnumber)
}

/// Deliberately untidy bytes -- CRLF, trailing spaces, no final newline --
/// so a store that re-serializes or trims would show.
fn ehf(buyer: &str, number: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\
<Invoice xmlns=\"urn:oasis:names:specification:ubl:schema:xsd:Invoice-2\" \
xmlns:cac=\"urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2\" \
xmlns:cbc=\"urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2\">  \r\n\
  <cbc:ID>{number}</cbc:ID>\r\n\
  <cbc:IssueDate>2026-11-30</cbc:IssueDate>\r\n\
  <cbc:DocumentCurrencyCode>NOK</cbc:DocumentCurrencyCode>\r\n\
  <cac:AccountingSupplierParty><cac:Party><cbc:EndpointID schemeID=\"0192\">974760673</cbc:EndpointID>\
<cac:PartyLegalEntity><cbc:RegistrationName>Leverandøren AS</cbc:RegistrationName></cac:PartyLegalEntity>\
</cac:Party></cac:AccountingSupplierParty>\r\n\
  <cac:AccountingCustomerParty><cac:Party><cbc:EndpointID schemeID=\"0192\">{buyer}</cbc:EndpointID>\
</cac:Party></cac:AccountingCustomerParty>\r\n\
  <cac:TaxTotal><cbc:TaxAmount currencyID=\"NOK\">25.00</cbc:TaxAmount></cac:TaxTotal>\r\n\
  <cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID=\"NOK\">100.00</cbc:TaxExclusiveAmount>\
<cbc:PayableAmount currencyID=\"NOK\">125.00</cbc:PayableAmount></cac:LegalMonetaryTotal>\r\n\
</Invoice>  "
    )
}

fn received(document: &str) -> Vec<u8> {
    json!({ "eventType": "document.received", "documentId": document,
            "teamId": "team_1", "companyId": "ignored" })
    .to_string()
    .into_bytes()
}

async fn inbox_rows(pool: &PgPool, company: Uuid) -> Vec<regnmed_db::InboxRow> {
    regnmed_db::list_inbox(pool, company, None, None)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_received_ehf_lands_byte_identical_once_and_is_read_after() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let mock = Mock::default();
    let provider = provider(&mock).await;
    let (company, provider_company, orgnumber) = receiving_company(pool).await;
    let xml = ehf(&orgnumber, "F-77");
    let id = format!("doc_{}", Uuid::new_v4().simple());
    mock.documents
        .lock()
        .unwrap()
        .insert(id.clone(), (provider_company.clone(), xml.clone()));

    // The acknowledgement fails: the document is stored, and NOT read.
    mock.fail_read.store(true, Ordering::SeqCst);
    assert_eq!(
        handle_provider_event(pool, Some(&provider), Some("team_1"), &received(&id), 1).await,
        EventAction::Retry
    );
    assert!(mock.read.lock().unwrap().is_empty());
    let rows = inbox_rows(pool, company).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, "peppol");
    assert_eq!(rows[0].uploaded_by, "Peppol 0192:974760673");
    assert_eq!(rows[0].filename, "EHF-faktura F-77.xml");
    assert_eq!(rows[0].peppol_warning, None);
    let (_, content_type, bytes) = regnmed_db::get_inbox_document(pool, company, rows[0].id)
        .await
        .unwrap();
    assert_eq!(content_type, "application/xml");
    assert_eq!(bytes, xml.as_bytes(), "the provider's XML, unchanged");

    // The redelivery stores nothing new and now acknowledges.
    mock.fail_read.store(false, Ordering::SeqCst);
    for _ in 0..2 {
        assert_eq!(
            handle_provider_event(pool, Some(&provider), Some("team_1"), &received(&id), 2).await,
            EventAction::Ack
        );
    }
    assert_eq!(
        inbox_rows(pool, company).await.len(),
        1,
        "a replay is a no-op"
    );
    assert!(mock.read.lock().unwrap().contains(&id));

    // The same bytes under another provider id join the same document.
    let again = format!("doc_{}", Uuid::new_v4().simple());
    mock.documents
        .lock()
        .unwrap()
        .insert(again.clone(), (provider_company, xml));
    let stored = regnmed_db::peppol_receive::receive(pool, &provider, &again)
        .await
        .unwrap();
    assert_eq!(stored.inbox_document_id, rows[0].id);
    assert_eq!(inbox_rows(pool, company).await.len(), 1);

    // The existing suggestion works on what arrived.
    let suggestion = regnmed_core::ehf_import::parse(&String::from_utf8(bytes).unwrap()).unwrap();
    assert_eq!(suggestion.invoice_number, "F-77");
    assert_eq!(suggestion.gross_ore, 12_500);
}

#[tokio::test]
async fn what_cannot_be_read_or_placed_is_never_dropped() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let mock = Mock::default();
    let provider = provider(&mock).await;
    let (company, provider_company, _) = receiving_company(pool).await;

    // Not an invoice, and an invoice addressed to someone else: both land,
    // with a warning.
    let order = format!("doc_{}", Uuid::new_v4().simple());
    let misrouted = format!("doc_{}", Uuid::new_v4().simple());
    mock.documents.lock().unwrap().extend([
        (
            order.clone(),
            (provider_company.clone(), "<Order/>".to_string()),
        ),
        (
            misrouted.clone(),
            (provider_company, ehf("923609016", "M-1")),
        ),
    ]);
    for id in [&order, &misrouted] {
        assert_eq!(
            handle_provider_event(pool, Some(&provider), None, &received(id), 1).await,
            EventAction::Ack
        );
    }
    let rows = inbox_rows(pool, company).await;
    assert_eq!(rows.len(), 2);
    for row in &rows {
        let warning = row.peppol_warning.as_deref().expect("a warning");
        assert!(
            warning.contains("Kan ikke leses") || warning.contains("923609016"),
            "{warning}"
        );
    }

    // A document for a company that is not ours stays unread at the
    // provider: retried, and found again by the inbox poll.
    let stray = format!("doc_{}", Uuid::new_v4().simple());
    mock.documents
        .lock()
        .unwrap()
        .insert(stray.clone(), ("c_unknown".into(), "<Invoice/>".into()));
    assert_eq!(
        handle_provider_event(pool, Some(&provider), None, &received(&stray), 1).await,
        EventAction::Retry
    );
    assert!(!mock.read.lock().unwrap().contains(&stray));
    // The queue gives up after a few deliveries; the inbox poll does not.
    assert_eq!(
        handle_provider_event(pool, Some(&provider), None, &received(&stray), 5).await,
        EventAction::Ack
    );
    assert!(!mock.read.lock().unwrap().contains(&stray));
    regnmed_db::peppol_receive::receive_inbox(pool, &provider)
        .await
        .unwrap();
    assert!(!mock.read.lock().unwrap().contains(&stray));
    // A person can see it: one row, however many times it was retried.
    let seen: Vec<(String, String)> = sqlx::query_as(
        "select provider_company_id, reason from peppol_unroutable where provider_document_id = $1",
    )
    .bind(&stray)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "c_unknown");
}

#[tokio::test]
async fn an_upload_the_same_bytes_join_keeps_its_own_source() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let mock = Mock::default();
    let provider = provider(&mock).await;
    let (company, provider_company, _) = receiving_company(pool).await;
    // Bytes that would earn a Peppol warning, uploaded by hand first.
    let xml = format!("<Order>{}</Order>", Uuid::new_v4());
    let (uploaded, _) = regnmed_db::upload_inbox_document(
        pool,
        company,
        "bestilling.xml",
        "application/xml",
        xml.as_bytes(),
        "Kari",
        None,
        false,
    )
    .await
    .unwrap();
    let id = format!("doc_{}", Uuid::new_v4().simple());
    mock.documents
        .lock()
        .unwrap()
        .insert(id.clone(), (provider_company, xml));
    let stored = regnmed_db::peppol_receive::receive(pool, &provider, &id)
        .await
        .unwrap();
    assert_eq!(stored.inbox_document_id, uploaded, "joined, not doubled");
    let rows = inbox_rows(pool, company).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, "opplasting");
    assert_eq!(rows[0].uploaded_by, "Kari");
    assert_eq!(rows[0].peppol_warning, None);
}

#[tokio::test]
async fn the_inbox_poll_recovers_a_lost_webhook() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let mock = Mock::default();
    let provider = provider(&mock).await;
    let (company, provider_company, orgnumber) = receiving_company(pool).await;
    let id = format!("doc_{}", Uuid::new_v4().simple());
    mock.documents
        .lock()
        .unwrap()
        .insert(id.clone(), (provider_company, ehf(&orgnumber, "L-1")));
    regnmed_db::peppol_receive::receive_inbox(pool, &provider)
        .await
        .unwrap();
    assert_eq!(inbox_rows(pool, company).await.len(), 1);
    assert!(mock.read.lock().unwrap().contains(&id));
}

async fn call(
    state: &regnmed_api::AppState,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let response = regnmed_api::router(state.clone())
        .oneshot(request)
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
async fn receiving_is_an_admins_logged_and_reversible_decision() {
    let idp = TestIdp::new();
    let Some(base) = test_state(&idp).await else {
        return;
    };
    let state = regnmed_api::AppState {
        peppol_webhook_secret: Some("webhook-secret".into()),
        ..base
    };
    let pool = &state.pool;
    let mock = Mock::default();
    let runtime = Runtime {
        peppol: Some(provider(&mock).await),
        ..Default::default()
    };
    let company = regnmed_db::create_company(pool, &unique_orgnumber(), "Velger AS")
        .await
        .unwrap();
    let mut tokens = HashMap::new();
    for role in ["admin", "bokforing"] {
        let sub = format!("test|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(pool, &sub, Some(role), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(pool, company, person, role)
            .await
            .unwrap();
        tokens.insert(role, idp.token(&sub, role));
    }
    let path = format!("/companies/{company}/peppol/receiver");
    let on = Some(json!({ "mottar": true }));

    let (status, _) = call(&state, "POST", &path, &tokens["bokforing"], on.clone()).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a member who is not an admin"
    );
    let (status, body) = call(&state, "POST", &path, &tokens["admin"], on.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no sender yet: {body}");

    regnmed_db::peppol::insert_sender(
        pool,
        company,
        &format!("c_{}", Uuid::new_v4().simple()),
        true,
    )
    .await
    .unwrap();
    for (receive, expected) in [(true, true), (false, false)] {
        let (status, body) = call(
            &state,
            "POST",
            &path,
            &tokens["admin"],
            Some(json!({ "mottar": receive })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        let mut id: Uuid = body["job_id"].as_str().unwrap().parse().unwrap();
        // regnmed-db's job test sweeps EVERY queued job in the database, so
        // ours can be taken. Any job applies the newest decision; run our own.
        let claimed = match job::claim(pool, id, "test-worker").await.unwrap() {
            Some(claimed) => claimed,
            None => {
                id = job::create(
                    pool,
                    company,
                    job::Kind::PeppolReceiverSetup,
                    None,
                    "test",
                    None,
                )
                .await
                .unwrap();
                job::claim(pool, id, "test-worker").await.unwrap().unwrap()
            }
        };
        job::process(pool, &claimed, "test-worker", &runtime)
            .await
            .unwrap();
        let done = job::get(pool, company, id).await.unwrap().unwrap();
        assert_eq!(done.status, "done", "{:?}", done.error);
        assert_eq!(mock.receiver.load(Ordering::SeqCst), expected);
        let (_, status) = call(&state, "GET", &path, &tokens["admin"], None).await;
        assert_eq!(status["onsket"], expected);
        assert_eq!(status["registrert"], expected);
    }
    let (_, status) = call(&state, "GET", &path, &tokens["admin"], None).await;
    let log = status["endringer"].as_array().unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0]["mottar"], false, "newest first");
    assert_eq!(log[0]["av"], "admin");
}

#[tokio::test]
async fn a_forged_receive_event_is_refused_and_a_signed_one_queued() {
    let idp = TestIdp::new();
    let Some(base) = test_state(&idp).await else {
        return;
    };
    let Some(nats) = crate::common::start_nats().await else {
        return;
    };
    let js = regnmed_api::mailq::connect(&nats.url, None, None)
        .await
        .unwrap();
    regnmed_mail::peppol_events::ensure_stream(&js)
        .await
        .unwrap();
    let state = regnmed_api::AppState {
        mailq: Some(js.clone()),
        peppol_webhook_secret: Some("webhook-secret".into()),
        ..base
    };
    let body = received("doc_forged");
    let send = |signature: String| {
        let state = state.clone();
        let body = body.clone();
        async move {
            regnmed_api::router(state)
                .oneshot(
                    Request::post("/webhooks/recommand")
                        .header("x-signature", format!("sha256={signature}"))
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        }
    };
    let queued = || {
        let js = js.clone();
        async move {
            js.get_stream(regnmed_mail::peppol_events::STREAM)
                .await
                .unwrap()
                .info()
                .await
                .unwrap()
                .state
                .messages
        }
    };
    // Signed with the wrong secret, and the right secret over other bytes.
    assert_eq!(
        send(hmac_hex(b"other", &body)).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(hmac_hex(b"webhook-secret", b"{}")).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(queued().await, 0, "nothing forged reaches the queue");
    assert_eq!(
        send(hmac_hex(b"webhook-secret", &body)).await,
        StatusCode::OK
    );
    assert_eq!(queued().await, 1, "the signed event is queued");
}
