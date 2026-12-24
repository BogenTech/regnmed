//! «Godkjenn og send» for the skattemelding (docs/skattemelding.md), against
//! a mock of ID-porten, Skatteetaten's skattemelding API and the Altinn app
//! `skd/formueinntekt-skattemelding-v2`. Requires DATABASE_URL; skips
//! otherwise.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::NaiveDate;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use regnmed_core::Ore;
use regnmed_core::secret::SealingKey;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use regnmed_db::tax_return_filing::Rail;
use regnmed_gov::altinn_app::AppClient;
use regnmed_gov::idporten::IdportenClient;
use regnmed_gov::tax_return::TaxReturnClient;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{KID, TestIdp, make_invoiceable, test_state, unique_orgnumber};
use regnmed_api::{AppState, IdportenRail, router};

const PID: &str = "01010112345";
const ID_TOKEN: &str = "idporten-access-token-secret";
const ALTINN_TOKEN: &str = "altinn-token-secret";
const PARTY_NUMBER: &str = "3001217497";
const DOCUMENT_ID: &str = "SKI:755:14847";

#[derive(Default)]
struct Mock {
    base: String,
    nonce: String,
    challenge: String,
    signing_key: Option<EncodingKey>,
    /// `Task_1`, `Task_2`, `Task_3`, or empty once the process has ended.
    task: &'static str,
    data: Vec<Value>,
    posted: HashMap<String, Vec<u8>>,
    /// Every `process/next` body's action, in order; "" for none.
    actions: Vec<String>,
    /// Bearer tokens Altinn's app saw, and Skatteetaten's API saw.
    altinn_bearers: Vec<String>,
    api_bearers: Vec<String>,
    creates: usize,
    deletes: usize,
    create_body: Value,
    /// The envelope sent to the control.
    validated: Vec<u8>,
    /// The control answers `validertMedFeil`.
    control_fails: bool,
    /// The next confirm answers this once.
    confirm_fails: Option<u16>,
    /// Skatteetaten's answer rejects the filing.
    answer_rejects: bool,
    /// Someone confirms in Altinn as soon as filling is left.
    confirmed_in_altinn: bool,
    /// The party has no draft until `klargjoerpart` is called, as in TT02.
    unprepared: bool,
    prepares: usize,
    /// klargjoerpart's verdict when it is not OK.
    prepare_refusal: Option<&'static str>,
    /// Hands out the owner's personlig skattemelding (an enkeltpersonforetak).
    personal: bool,
    /// The innehaver's birth date in Enhetsregisteret's role register.
    owner_born: &'static str,
    /// Whom Skatteetaten's API was asked about, per call.
    api_taxpayers: Vec<String>,
    /// The instance's substatus label, as Skatteetaten sets it.
    substatus: Option<&'static str>,
}

type Shared = Arc<Mutex<Mock>>;

/// The skattemelding Skatteetaten drafted, as `hent gjeldende` returns it.
const RETURN: &str = r#"<?xml version="1.0" encoding="UTF-8"?><skattemelding xmlns="urn:no:skatteetaten:fastsetting:formueinntekt:skattemelding:upersonlig:ekstern:v5"><partsnummer>3001217497</partsnummer><inntektsaar>2025</inntektsaar></skattemelding>"#;

/// The owner's draft, as Skatteetaten names the party in a personlig one.
const PERSONAL_RETURN: &str = r#"<?xml version="1.0" encoding="UTF-8"?><skattemelding xmlns="urn:no:skatteetaten:fastsetting:formueinntekt:skattemelding:ekstern:v12"><partsreferanse>3001217497</partsreferanse><inntektsaar>2025</inntektsaar></skattemelding>"#;

/// The year's result before tax in setup(): 10 000 kr of sales.
const INCOME_KR: i64 = 10_000;

fn control_answer(ok: bool) -> String {
    let result = if ok { "validertOK" } else { "validertMedFeil" };
    let findings = if ok {
        String::new()
    } else {
        "<aarsakTilValidertMedFeil>avvikNaeringsopplysninger</aarsakTilValidertMedFeil>\
         <avvikVedValidering><avvik><avvikstype>manglerSkattemelding</avvikstype>\
         <sti>naering/x</sti></avvik></avvikVedValidering>"
            .into()
    };
    format!(
        "<skattemeldingOgNaeringsspesifikasjonResponse \
         xmlns=\"no:skatteetaten:fastsetting:formueinntekt:skattemeldingognaeringsspesifikasjon:response:v2\">\
         <resultatAvValidering>{result}</resultatAvValidering>{findings}\
         </skattemeldingOgNaeringsspesifikasjonResponse>"
    )
}

fn instance(m: &Mock) -> Value {
    let process = if m.task.is_empty() {
        json!({ "currentTask": null, "ended": "2026-05-12T10:00:00Z" })
    } else {
        json!({ "currentTask": { "elementId": m.task, "name": m.task } })
    };
    let status = m
        .substatus
        .map(|label| json!({ "substatus": { "label": label } }));
    json!({ "id": "50001/guid", "data": m.data, "process": process, "status": status })
}

fn altinn_bearer(m: &Shared, headers: &HeaderMap) {
    let value = headers["authorization"].to_str().unwrap().to_string();
    m.lock().unwrap().altinn_bearers.push(value);
}

async fn mock_server(idp: &TestIdp) -> Shared {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock: Shared = Arc::new(Mutex::new(Mock {
        base: base.clone(),
        signing_key: Some(idp.encoding_key.clone()),
        // PID's birth date.
        owner_born: "1901-01-01",
        ..Default::default()
    }));
    let jwks = idp.jwks.clone();
    let app = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(|State(m): State<Shared>| async move {
                let base = m.lock().unwrap().base.clone();
                Json(json!({
                    "issuer": base,
                    "authorization_endpoint": format!("{base}/authorize"),
                    "token_endpoint": format!("{base}/token"),
                    "jwks_uri": format!("{base}/jwks"),
                }))
            }),
        )
        .route(
            "/jwks",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/token",
            post(|State(m): State<Shared>, body: String| async move {
                let m = m.lock().unwrap();
                let form: HashMap<String, String> =
                    reqwest::Url::parse(&format!("http://form.invalid/?{body}"))
                        .unwrap()
                        .query_pairs()
                        .into_owned()
                        .collect();
                let digest = Sha256::digest(form["code_verifier"].as_bytes());
                if URL_SAFE_NO_PAD.encode(digest) != m.challenge {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "invalid_grant" })),
                    );
                }
                let now = chrono::Utc::now().timestamp();
                let claims = json!({
                    "iss": m.base, "aud": "client", "sub": "pairwise-sub",
                    "acr": "idporten-loa-high", "auth_time": now, "exp": now + 120,
                    "nonce": m.nonce, "pid": PID,
                });
                let mut header = Header::new(Algorithm::RS256);
                header.kid = Some(KID.into());
                let id_token = encode(&header, &claims, m.signing_key.as_ref().unwrap()).unwrap();
                (
                    StatusCode::OK,
                    Json(json!({
                        "access_token": ID_TOKEN, "id_token": id_token, "expires_in": 120,
                    })),
                )
            }),
        )
        // Skatteetaten's skattemelding API, on the person's own token.
        .route(
            "/api/skattemelding/v2/{year}/{taxpayer}",
            get(|State(m): State<Shared>, Path((_, taxpayer)): Path<(String, String)>, headers: HeaderMap| async move {
                let bearer = headers["authorization"].to_str().unwrap().to_string();
                let mut m = m.lock().unwrap();
                m.api_bearers.push(bearer);
                m.api_taxpayers.push(taxpayer);
                if m.unprepared {
                    return (StatusCode::FORBIDDEN, "Skatteplikt ikke registrert".to_string());
                }
                let (kind, draft) = if m.personal {
                    ("skattemeldingPersonligUtkast", PERSONAL_RETURN)
                } else {
                    ("skattemeldingUpersonligUtkast", RETURN)
                };
                (StatusCode::OK, format!(
                    r#"<skattemeldingOgNaeringsspesifikasjonforespoerselResponse xmlns="no:skatteetaten:fastsetting:formueinntekt:skattemeldingognaeringsspesifikasjon:forespoersel:response:v2"><dokumenter><skattemeldingdokument><id>{DOCUMENT_ID}</id><encoding>utf-8</encoding><content>{}</content><type>{kind}</type></skattemeldingdokument></dokumenter></skattemeldingOgNaeringsspesifikasjonforespoerselResponse>"#,
                    STANDARD.encode(draft)
                ))
            }),
        )
        .route(
            "/api/skattemelding/v2/klargjoerpart/{year}/{orgnumber}",
            post(|State(m): State<Shared>| async move {
                let mut m = m.lock().unwrap();
                m.prepares += 1;
                if let Some(status) = m.prepare_refusal {
                    return Json(json!({ "status": status }));
                }
                m.unprepared = false;
                Json(json!({ "status": "OK" }))
            }),
        )
        .route(
            "/api/skattemelding/v2/valider/{year}/{taxpayer}",
            post(
                |State(m): State<Shared>, Path((_, taxpayer)): Path<(String, String)>, headers: HeaderMap, body: Bytes| async move {
                    let mut m = m.lock().unwrap();
                    m.api_taxpayers.push(taxpayer);
                    let bearer = headers["authorization"].to_str().unwrap().to_string();
                    m.api_bearers.push(bearer);
                    m.validated = body.to_vec();
                    control_answer(!m.control_fails)
                },
            ),
        )
        // Enhetsregisteret's role register, for an enkeltpersonforetak.
        .route(
            "/enheter/{orgnumber}/roller",
            get(|State(m): State<Shared>| async move {
                let born = m.lock().unwrap().owner_born;
                Json(json!({ "rollegrupper": [{
                    "type": { "kode": "INNH" },
                    "roller": [{
                        "type": { "kode": "INNH" },
                        "person": { "fodselsdato": born, "erDoed": false },
                        "fratraadt": false,
                    }],
                }]}))
            }),
        )
        .route(
            "/authentication/api/v1/exchange/id-porten",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], format!("Bearer {ID_TOKEN}"));
                format!("\"{ALTINN_TOKEN}\"")
            }),
        )
        .route(
            "/instances",
            post(
                |State(m): State<Shared>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    altinn_bearer(&m, &headers);
                    let mut m = m.lock().unwrap();
                    m.creates += 1;
                    m.create_body = body;
                    m.task = "Task_1";
                    // The app creates its own form with the instance (autoCreate).
                    m.data = vec![json!({
                        "id": "app", "dataType": "Skattemeldingsapp_v2",
                        "contentType": "application/xml",
                    })];
                    (StatusCode::CREATED, Json(instance(&m)))
                },
            ),
        )
        .route(
            "/instances/{party}/{guid}",
            get(|State(m): State<Shared>, headers: HeaderMap| async move {
                altinn_bearer(&m, &headers);
                Json(instance(&m.lock().unwrap()))
            })
            .delete(|State(m): State<Shared>| async move {
                m.lock().unwrap().deletes += 1;
                StatusCode::OK
            }),
        )
        .route(
            "/instances/{party}/{guid}/data",
            post(
                |State(m): State<Shared>,
                 headers: HeaderMap,
                 Query(q): Query<HashMap<String, String>>,
                 body: Bytes| async move {
                    altinn_bearer(&m, &headers);
                    let mut m = m.lock().unwrap();
                    let filename = headers["content-disposition"]
                        .to_str()
                        .unwrap()
                        .split("filename=")
                        .nth(1)
                        .unwrap()
                        .to_string();
                    let id = format!("d{}", m.data.len());
                    m.posted.insert(id.clone(), body.to_vec());
                    m.data.push(json!({
                        "id": id, "dataType": q["dataType"], "filename": filename,
                        "contentType": headers["content-type"].to_str().unwrap(),
                    }));
                    StatusCode::CREATED
                },
            ),
        )
        .route(
            "/instances/{party}/{guid}/data/{id}",
            get(
                |State(m): State<Shared>, Path((_, _, id)): Path<(String, String, String)>| async move {
                    assert_eq!(id, "answer");
                    control_answer(!m.lock().unwrap().answer_rejects)
                },
            ),
        )
        .route(
            "/instances/{party}/{guid}/process/next",
            put(
                |State(m): State<Shared>, headers: HeaderMap, body: Bytes| async move {
                    altinn_bearer(&m, &headers);
                    let mut m = m.lock().unwrap();
                    let action = serde_json::from_slice::<Value>(&body)
                        .ok()
                        .and_then(|b| b["action"].as_str().map(str::to_string))
                        .unwrap_or_default();
                    m.actions.push(action.clone());
                    match (m.task, action.as_str()) {
                        ("Task_1", "") => {
                            m.task = if m.confirmed_in_altinn { "Task_3" } else { "Task_2" };
                            StatusCode::OK
                        }
                        ("Task_2", "confirm") => {
                            if let Some(status) = m.confirm_fails.take() {
                                return StatusCode::from_u16(status).unwrap();
                            }
                            m.task = "Task_3";
                            StatusCode::OK
                        }
                        _ => StatusCode::CONFLICT,
                    }
                },
            ),
        )
        .with_state(mock.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    mock
}

struct Setup {
    state: AppState,
    idp: TestIdp,
    mock: Shared,
    rail: Arc<Rail>,
    company: Uuid,
    orgnumber: String,
    token: String,
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

async fn post_voucher(s: &AppState, company: Uuid, day: NaiveDate, lines: &[(&str, i64)]) {
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: day,
        description: "Bilag".into(),
        reverses: None,
        entries: lines
            .iter()
            .map(|(account, ore)| EntryDraft {
                account_number: account.to_string(),
                amount: Ore(*ore),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            })
            .collect(),
    };
    regnmed_db::post_voucher(&s.pool, company, &draft, "test")
        .await
        .unwrap();
}

/// An AS with 2025 closed and disposed, and the filing rail on.
async fn setup() -> Option<Setup> {
    setup_as("AS").await
}

/// An AS with 30 000 aksjekapital, or an enkeltpersonforetak whose owner
/// put in 30 000 earlier and took out 2 000 this year.
async fn setup_as(org_form: &str) -> Option<Setup> {
    let sole = org_form == "ENK";
    let idp = TestIdp::new();
    let mut state = test_state(&idp).await?;
    let mock = mock_server(&idp).await;
    let base = mock.lock().unwrap().base.clone();
    let key = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
    // As against Skatteetaten's test environment.
    let mut tax = TaxReturnClient::new(base.clone());
    tax.prepares_parties = true;
    let rail = Arc::new(Rail {
        client: AppClient::new(base.clone(), format!("{base}/instances")),
        tax,
        key: SealingKey::from_hex(key).unwrap(),
        lock_wait: Duration::from_millis(150),
    });
    state.idporten = Some(Arc::new(IdportenRail {
        client: IdportenClient::new(
            base.clone(),
            "client",
            "client-secret",
            "https://test.regnmed.invalid/mva-godkjenning",
        )
        .unwrap(),
        key: SealingKey::from_hex(key).unwrap(),
        local_worker: None,
        annual_accounts: None,
        tax_return: Some(rail.clone()),
    }));
    let orgnumber = std::iter::repeat_with(unique_orgnumber)
        .find(|n| regnmed_core::orgnumber::is_valid(n))
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &orgnumber, "Skattemelding AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    // After the fixture, which states AS.
    sqlx::query("update company set orgform = $2 where id = $1")
        .bind(company)
        .bind(org_form)
        .execute(&state.pool)
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1920", "Bank"),
        ("2000", "Aksjekapital"),
        ("2050", "Annen egenkapital"),
        ("2060", "Privatuttak"),
        ("3000", "Salgsinntekt"),
        ("8800", "Disponering"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    // An åpningsbalanse inside the year: where equity stood, not a change.
    regnmed_db::post_opening_balance(
        &state.pool,
        company,
        date(2025, 1, 1),
        &[
            ("1920".into(), 30_000_00),
            ((if sole { "2050" } else { "2000" }).into(), -30_000_00),
        ],
        "test",
    )
    .await
    .unwrap();
    post_voucher(
        &state,
        company,
        date(2025, 6, 1),
        &[("1920", 10_000_00), ("3000", -10_000_00)],
    )
    .await;
    post_voucher(
        &state,
        company,
        date(2025, 12, 31),
        &[("8800", 10_000_00), ("2050", -10_000_00)],
    )
    .await;
    if sole {
        post_voucher(
            &state,
            company,
            date(2025, 8, 1),
            &[("2060", 2_000_00), ("1920", -2_000_00)],
        )
        .await;
        mock.lock().unwrap().personal = true;
        unsafe {
            std::env::set_var("BRREG_API_URL", &base);
        }
    }
    let token = member(&state, &idp, company, "admin").await;
    let (status, body) = call(
        &state,
        &token,
        "POST",
        &format!("/companies/{company}/terms/accept"),
        json!({ "versjon": *regnmed_api::terms::VERSION }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Some(Setup {
        state,
        idp,
        mock,
        rail,
        company,
        orgnumber,
        token,
    })
}

async fn member(state: &AppState, idp: &TestIdp, company: Uuid, role: &str) -> String {
    let sub = format!("user|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Nordmann"), None)
        .await
        .unwrap();
    if !role.is_empty() {
        regnmed_db::ensure_company_member(&state.pool, company, person, role)
            .await
            .unwrap();
    }
    idp.token(&sub, "Kari Nordmann")
}

async fn call(
    state: &AppState,
    token: &str,
    method: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value) {
    let (status, bytes) = call_raw(state, token, method, uri, body).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn call_raw(
    state: &AppState,
    token: &str,
    method: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Vec<u8>) {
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
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 24)
        .await
        .unwrap();
    (status, bytes.to_vec())
}

fn base(s: &Setup) -> String {
    format!("/companies/{}/tax-return-filings", s.company)
}

/// Where the portal would send the person, as the mock remembers it.
fn sign_in(s: &Setup, authorize_url: &str) -> String {
    let url = reqwest::Url::parse(authorize_url).unwrap();
    let param = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .unwrap()
    };
    assert_eq!(param("acr_values"), "idporten-loa-high");
    assert_eq!(
        param("prompt"),
        "login",
        "an old session is not an approval"
    );
    assert_eq!(
        param("scope"),
        "openid skatteetaten:formueinntekt/skattemelding altinn:instances.read altinn:instances.write",
    );
    let mut m = s.mock.lock().unwrap();
    m.nonce = param("nonce");
    m.challenge = param("code_challenge");
    param("state")
}

/// A create body with every statement the filing needs.
fn stated(year: i32) -> Value {
    json!({
        "year": year,
        "smaa_foretak": true,
        "uten_underskudd_og_konsernbidrag": true,
        "ikke_boersnotert": true,
        "uten_ytelser_mellom_aksjonaer_og_selskap": true,
    })
}

async fn start(s: &Setup) -> (String, String) {
    let (status, body) = call(&s.state, &s.token, "POST", &base(s), stated(2025)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let login = sign_in(s, body["authorize_url"].as_str().unwrap());
    (body["filing"]["id"].as_str().unwrap().to_string(), login)
}

async fn approve(s: &Setup, token: &str, id: &str, login: &str) -> (StatusCode, Value) {
    call(
        &s.state,
        token,
        "POST",
        &format!("{}/{id}/approve", base(s)),
        json!({ "code": "the-code", "state": login }),
    )
    .await
}

async fn reauthorize(s: &Setup, id: &str) -> String {
    let (status, body) = call(
        &s.state,
        &s.token,
        "POST",
        &format!("{}/{id}/authorize", base(s)),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    sign_in(s, body["authorize_url"].as_str().unwrap())
}

async fn read(s: &Setup, id: &str) -> Value {
    call(
        &s.state,
        &s.token,
        "GET",
        &format!("{}/{id}", base(s)),
        Value::Null,
    )
    .await
    .1
}

/// Runs the worker's reconciliation round until the filing leaves `sendt`.
/// The round sweeps every filing in the shared database and skips one whose
/// lock is held, and in a parallel run another test's round holds ours: one
/// call proves nothing, so poll (CLAUDE.md's testing policy). 30 s like
/// `settled`: under load one round took several seconds.
async fn reconciled(s: &Setup, id: &str) -> Value {
    let started = std::time::Instant::now();
    loop {
        regnmed_db::tax_return_filing::reconcile(&s.state.pool, &s.rail)
            .await
            .unwrap();
        let filing = read(s, id).await;
        if filing["status"] != "sendt" || started.elapsed() > Duration::from_secs(30) {
            return filing;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The job runs in the background: wait, in wall time, until it settles.
async fn settled(s: &Setup, id: &str) -> Value {
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(30) {
        let busy =
            regnmed_db::tax_return_filing::job_open(&s.state.pool, s.company, id.parse().unwrap())
                .await
                .unwrap();
        let filing = read(s, id).await;
        let moving = ["godkjent", "oppretter_instans", "instans_opprettet"]
            .contains(&filing["status"].as_str().unwrap());
        if !moving && !busy {
            return filing;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the filing {id} never settled");
}

async fn file(s: &Setup, id: &str, name: &str) -> Vec<u8> {
    let (status, bytes) = call_raw(
        &s.state,
        &s.token,
        "GET",
        &format!("{}/{id}/files/{name}", base(s)),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{name}");
    bytes
}

fn document(envelope: &str, kind: &str) -> String {
    let start = envelope
        .find(&format!("<type>{kind}</type>"))
        .unwrap_or_else(|| panic!("{kind} in {envelope}"));
    let content = &envelope[start..];
    let content = &content[content.find("<content>").unwrap() + 9..];
    let content = &content[..content.find("</content>").unwrap()];
    String::from_utf8(STANDARD.decode(content).unwrap()).unwrap()
}

/// The whole road: controlled by Skatteetaten on the person's own token,
/// filed in Altinn on the exchanged one, and the answer collected after
/// the person has left.
#[tokio::test]
async fn the_tax_return_is_controlled_filed_and_answered() {
    let Some(s) = setup().await else { return };
    let (_, preview) = call(
        &s.state,
        &s.token,
        "GET",
        &format!("/companies/{}/reports/skattemelding?year=2025", s.company),
        Value::Null,
    )
    .await;
    assert_eq!(preview["innsending_mulig"], true, "{preview}");
    assert_eq!(
        preview["inntekt_for_skatt_ore"],
        INCOME_KR * 100,
        "{preview}"
    );
    assert_eq!(preview["formue_ore"], 40_000_00, "{preview}");
    assert_eq!(preview["gjeld_ore"], 0, "{preview}");

    let (id, login) = start(&s).await;
    assert!(
        login.ends_with(".skattemelding"),
        "the portal must know which form to return to: {login}"
    );
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "sendt", "{filing}");
    assert_eq!(filing["godkjent_av"], "Kari Nordmann");

    let envelope = file(&s, &id, "konvolutt").await;
    let basis = String::from_utf8(file(&s, &id, "grunnlag").await).unwrap();
    {
        let m = s.mock.lock().unwrap();
        assert_eq!(
            m.validated, envelope,
            "what was controlled is what is stored"
        );
        let uploaded = m
            .data
            .iter()
            .find(|d| d["dataType"] == "skattemeldingOgNaeringsspesifikasjon")
            .expect("the envelope went in");
        assert_eq!(uploaded["filename"], "skattemelding.xml");
        assert_eq!(uploaded["contentType"], "text/xml");
        assert_eq!(
            m.posted[uploaded["id"].as_str().unwrap()],
            envelope,
            "what was stored is what was sent"
        );
        assert_eq!(m.create_body["dataValues"]["inntektsaar"], "2025");
        assert_eq!(
            m.create_body["instanceOwner"]["organisationNumber"],
            s.orgnumber
        );
        assert_eq!(m.creates, 1);
        assert_eq!(m.actions, ["", "confirm"]);
        assert!(
            m.api_bearers
                .iter()
                .all(|b| b == &format!("Bearer {ID_TOKEN}")),
            "Skatteetaten's API reads with the person's own token: {:?}",
            m.api_bearers
        );
        assert!(
            m.altinn_bearers
                .iter()
                .all(|b| b == &format!("Bearer {ALTINN_TOKEN}")),
            "only the exchanged token reaches the app: {:?}",
            m.altinn_bearers
        );
        assert_eq!(m.deletes, 0);
    }
    let envelope = String::from_utf8(envelope).unwrap();
    assert!(envelope.contains("<innsendingstype>komplett</innsendingstype>"));
    assert!(envelope.contains(&format!(
        "<dokumentidentifikator>{DOCUMENT_ID}</dokumentidentifikator>"
    )));
    // Skatteetaten's draft, with the income from the ledger and nothing else.
    let corporate_return = document(&envelope, "skattemeldingUpersonlig");
    let income = format!(
        "<inntektOgUnderskudd><inntekt><naeringsinntekt><beloepSomHeltall>{INCOME_KR}</beloepSomHeltall>"
    );
    assert_eq!(
        corporate_return
            .replacen(&income, "", 1)
            .split("<inntektOgUnderskudd>")
            .count(),
        1,
        "{corporate_return}"
    );
    assert!(corporate_return.contains(&income), "{corporate_return}");
    // The bank balance is the formue; there is no debt.
    assert!(
        corporate_return.contains(
            "<verdiFoerEventuellVerdsettingsrabatt><beloepSomHeltall>40000</beloepSomHeltall>"
        ),
        "{corporate_return}"
    );
    assert!(!corporate_return.contains("<gjeld>"), "{corporate_return}");
    // The stated answers, and the totals Skatteetaten derives.
    assert!(
        corporate_return.contains("<erBoersnotert>false</erBoersnotert>"),
        "{corporate_return}"
    );
    assert!(
        corporate_return.contains(
            "<samletVerdiBakAksjeneISelskapet><beloep><beloepSomHeltall>40000</beloepSomHeltall>"
        ),
        "{corporate_return}"
    );
    assert!(
        corporate_return.starts_with(RETURN.split("</inntektsaar>").next().unwrap()),
        "{corporate_return}"
    );
    assert!(
        basis.contains("regnskapslovensReglerForSmaaForetak"),
        "{basis}"
    );
    // The opening balance is the 1.1 equity; the year's only change is the result.
    assert!(
        basis
            .contains("<inngaaendeEgenkapital>\n      <beloep>\n        <beloep>30000.00</beloep>"),
        "{basis}"
    );
    assert!(!basis.contains("kontantinnskudd"), "{basis}");
    // The approved figures, with Skatteetaten's partsnummer and nothing else.
    let sent_spec = document(&envelope, "naeringsspesifikasjon");
    assert_eq!(
        sent_spec,
        basis.replace(
            "<partsreferanse>0</partsreferanse>",
            &format!("<partsreferanse>{PARTY_NUMBER}</partsreferanse>")
        )
    );
    // Its tax result is the income the skattemelding carries.
    assert!(
        sent_spec.contains(&format!(
            "<skattemessigResultat>\n      <beloep>\n        <beloep>{INCOME_KR}.00</beloep>"
        )),
        "{sent_spec}"
    );

    // Skatteetaten answers a few minutes later; the worker's round finds it.
    {
        let mut m = s.mock.lock().unwrap();
        m.task = "";
        m.data.push(json!({
            "id": "answer", "dataType": "tilbakemelding", "contentType": "text/xml",
        }));
    }
    let filing = reconciled(&s, &id).await;
    assert_eq!(filing["status"], "kvittert", "{filing}");
    assert_eq!(filing["avvik"], json!([]), "{filing}");
    assert_eq!(
        String::from_utf8(file(&s, &id, "tilbakemelding").await).unwrap(),
        control_answer(true)
    );
    let names: Vec<_> = filing["filer"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["navn"].as_str().unwrap().to_string())
        .collect();
    for name in [
        "grunnlag",
        "konvolutt",
        "validering",
        "kvittering",
        "tilbakemelding",
    ] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }

    // One skattemelding a year from regnmed: the next is refused with why.
    let (status, body) = call(&s.state, &s.token, "POST", &base(&s), stated(2025)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("er sendt fra regnmed"), "{body}");
}

/// Skatteetaten's control objects: nothing reaches Altinn, and what was
/// controlled is kept with the answer.
#[tokio::test]
async fn a_control_with_findings_stops_it_before_altinn() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().control_fails = true;
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "avvik", "{filing}");
    let findings = filing["avvik"].to_string();
    assert!(findings.contains("avvikNaeringsopplysninger"), "{findings}");
    assert!(
        findings.contains("manglerSkattemelding: naering/x"),
        "{findings}"
    );
    assert_eq!(filing["kan_vaere_sendt"], false);
    file(&s, &id, "konvolutt").await;
    file(&s, &id, "validering").await;
    let m = s.mock.lock().unwrap();
    assert_eq!(m.creates, 0, "nothing in Altinn");
    assert!(m.actions.is_empty());
}

/// A confirm that got no answer may have filed it. It is never sent again:
/// the next sign-in finds it still waiting, deletes the draft and says so.
#[tokio::test]
async fn a_confirm_without_an_answer_is_never_sent_again() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().confirm_fails = Some(502);
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "uavklart", "{filing}");
    assert_eq!(filing["kan_avbrytes"], false, "it may be filed");
    assert_eq!(
        filing["kan_godkjennes"], true,
        "a new sign-in reads it back"
    );

    let login = reauthorize(&s, &id).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "avbrutt", "{filing}");
    assert!(
        filing["melding"]
            .as_str()
            .unwrap()
            .contains("Bekreftelsen fikk ikke sikkert svar"),
        "{filing}"
    );
    let m = s.mock.lock().unwrap();
    assert_eq!(m.actions, ["", "confirm"], "the confirm went once");
    assert_eq!(m.deletes, 1, "the draft is gone before the filing closes");
}

/// A sent filing whose held token ran out is collected by a new sign-in,
/// and the confirm is not repeated.
#[tokio::test]
async fn a_new_sign_in_collects_an_answer_that_came_late() {
    let Some(s) = setup().await else { return };
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(settled(&s, &id).await["status"], "sendt");
    sqlx::query("delete from tax_return_filing_grant where filing_id = $1")
        .bind(id.parse::<Uuid>().unwrap())
        .execute(&s.state.pool)
        .await
        .unwrap();
    {
        let mut m = s.mock.lock().unwrap();
        m.task = "";
        m.data.push(json!({
            "id": "answer", "dataType": "tilbakemelding", "contentType": "text/xml",
        }));
    }
    let login = reauthorize(&s, &id).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "kvittert", "{filing}");
    let m = s.mock.lock().unwrap();
    assert_eq!(m.actions, ["", "confirm"], "confirmed once");
    assert_eq!(m.creates, 1);
}

/// Skatteetaten's answer rejects the filing: it is not shown as received,
/// and the year can be sent again.
#[tokio::test]
async fn a_rejected_answer_leaves_the_year_open() {
    let Some(s) = setup().await else { return };
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(settled(&s, &id).await["status"], "sendt");
    {
        let mut m = s.mock.lock().unwrap();
        m.task = "";
        m.answer_rejects = true;
        m.data.push(json!({
            "id": "answer", "dataType": "tilbakemelding", "contentType": "text/xml",
        }));
    }
    let filing = reconciled(&s, &id).await;
    assert_eq!(filing["status"], "avvist", "{filing}");
    assert!(
        filing["avvik"].to_string().contains("manglerSkattemelding"),
        "{filing}"
    );
    assert!(filing["kvittert_at"].is_string(), "{filing}");

    let (status, body) = call(&s.state, &s.token, "POST", &base(&s), stated(2025)).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "a rejected year is sent again: {body}"
    );
    assert_ne!(body["filing"]["id"], id.as_str());
}

/// TT02 holds no draft for most test parties and says «Skatteplikt ikke
/// registrert» (seen 2026-12-04): the party is prepared once, then filed.
#[tokio::test]
async fn a_test_party_without_a_draft_is_prepared_first() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().unprepared = true;
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "sendt", "{filing}");
    assert_eq!(s.mock.lock().unwrap().prepares, 1);
}

/// A party TT02 will not prepare: the person sees both of Skatteetaten's
/// answers, and nothing is sent.
#[tokio::test]
async fn a_party_test_cannot_prepare_says_why() {
    let Some(s) = setup().await else { return };
    {
        let mut m = s.mock.lock().unwrap();
        m.unprepared = true;
        m.prepare_refusal = Some("KLARGJOER_PART_ER_IKKE_STOETTET_FOR_INNTEKTSAAR");
    }
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "feilet", "{filing}");
    let said = filing["melding"].as_str().unwrap();
    assert!(said.contains("Skatteplikt ikke registrert"), "{said}");
    assert!(
        said.contains("KLARGJOER_PART_ER_IKKE_STOETTET_FOR_INNTEKTSAAR"),
        "{said}"
    );
    assert_eq!(s.mock.lock().unwrap().creates, 0);
}

/// Confirmed in Altinn itself, not by regnmed: sent, but in nobody's name.
#[tokio::test]
async fn a_confirm_made_in_altinn_names_nobody() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().confirmed_in_altinn = true;
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(settled(&s, &id).await["status"], "uavklart");

    let login = reauthorize(&s, &id).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "sendt", "{filing}");
    assert_eq!(filing["godkjent_av"], Value::Null, "{filing}");
    assert_eq!(filing["bekreftet_i_altinn"], true, "{filing}");
    assert_eq!(
        s.mock.lock().unwrap().actions,
        [""],
        "regnmed never confirmed"
    );
}

/// Who may do what, and what the books must say first. Every body here is
/// valid, so a refusal is the guard's and not the JSON extractor's.
#[tokio::test]
async fn only_a_person_with_the_right_files_a_finished_year() {
    let Some(s) = setup().await else { return };
    let reader = member(&s.state, &s.idp, s.company, "les").await;
    let stranger = member(&s.state, &s.idp, s.company, "").await;
    let body = stated(2025);
    let (status, answer) = call(&s.state, &reader, "POST", &base(&s), body.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    let (status, _) = call(&s.state, &stranger, "POST", &base(&s), body).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a stranger learns nothing");
    let (status, _) = call(
        &s.state,
        &stranger,
        "GET",
        &format!("{}?year=2025", base(&s)),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Only the person who started a sign-in can finish it.
    let (id, login) = start(&s).await;
    let colleague = member(&s.state, &s.idp, s.company, "admin").await;
    let (status, answer) = approve(&s, &colleague, &id, &login).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");

    // A year that is not over is refused.
    let this_year = chrono::Datelike::year(&chrono::Utc::now());
    let (status, answer) = call(&s.state, &s.token, "POST", &base(&s), stated(this_year)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(answer.to_string().contains("ikke over"), "{answer}");

    // Without each statement nothing starts.
    for (statement, why) in [
        ("uten_underskudd_og_konsernbidrag", "konsernbidrag"),
        ("ikke_boersnotert", "børsnotert"),
        ("uten_ytelser_mellom_aksjonaer_og_selskap", "aksjonærer"),
    ] {
        let mut body = stated(2025);
        body[statement] = json!(false);
        let (status, answer) = call(&s.state, &s.token, "POST", &base(&s), body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert!(answer.to_string().contains(why), "{statement}: {answer}");
    }

    // The books changed after the person started: the approval is refused.
    post_voucher(
        &s.state,
        s.company,
        date(2025, 12, 31),
        &[("1920", 1_00), ("2050", -1_00)],
    )
    .await;
    let (status, answer) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(answer.to_string().contains("endret"), "{answer}");

    // Aksjekapital that came in without money (here a fondsemisjon) is no
    // kontantinnskudd: refused, not misfiled.
    post_voucher(
        &s.state,
        s.company,
        date(2025, 12, 31),
        &[("2050", 5_000_00), ("2000", -5_000_00)],
    )
    .await;
    let (status, answer) = call(&s.state, &s.token, "POST", &base(&s), stated(2025)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(
        answer
            .to_string()
            .contains("5000 kr i 2025 uten innbetaling"),
        "{answer}"
    );
}

/// A filing from before every statement was asked for (here one from
/// #404, which asked only about losses) cannot be approved: it would go
/// out komplett with answers nobody gave. Starting anew replaces it.
#[tokio::test]
async fn a_filing_without_every_statement_is_replaced() {
    let Some(s) = setup().await else { return };
    let (current, _) = start(&s).await;
    let current: Uuid = current.parse().unwrap();
    let legacy = Uuid::now_v7();
    let pool = &s.state.pool;
    sqlx::query(
        "insert into tax_return_filing (id, company_id, year, requested_by_person, requested_by)
         select $1, company_id, year, requested_by_person, requested_by
           from tax_return_filing where id = $2",
    )
    .bind(legacy)
    .bind(current)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into tax_return_filing_file (filing_id, name, sent, content_type, content, sha256)
         select $1, name, sent, content_type, content, sha256
           from tax_return_filing_file where filing_id = $2 and name = 'grunnlag'",
    )
    .bind(legacy)
    .bind(current)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into tax_return_filing_event (id, filing_id, kind, detail)
         values ($1, $2, 'opprettet',
                 '{\"smaaforetak\": true, \"uten_underskudd_og_konsernbidrag\": true}')",
    )
    .bind(Uuid::now_v7())
    .bind(legacy)
    .execute(pool)
    .await
    .unwrap();
    let id = legacy.to_string();

    assert_eq!(read(&s, &id).await["kan_godkjennes"], false);
    let (status, body) = call(
        &s.state,
        &s.token,
        "POST",
        &format!("{}/{id}/authorize", base(&s)),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = call(&s.state, &s.token, "POST", &base(&s), stated(2025)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_ne!(body["filing"]["id"], id.as_str(), "not reused");
    assert_eq!(read(&s, &id).await["status"], "avbrutt");
}

/// A create body with the statements an enkeltpersonforetak's owner makes.
fn owner_stated(year: i32) -> Value {
    json!({
        "year": year,
        "uten_regnskapsplikt": true,
        "annen_naering": true,
        "hele_inntekten_til_innehaveren": true,
        "drevet_hele_aaret": true,
        "erstatter_mellomlagrede_endringer": true,
    })
}

/// An enkeltpersonforetak's næringsspesifikasjon goes with the owner's own
/// skattemelding: fetched, controlled and filed on their fødselsnummer,
/// ikkeKomplett, and the number is nowhere in what regnmed keeps.
#[tokio::test]
async fn a_sole_proprietor_files_with_the_owners_own_return() {
    let Some(s) = setup_as("ENK").await else {
        return;
    };
    let (_, preview) = call(
        &s.state,
        &s.token,
        "GET",
        &format!("/companies/{}/reports/skattemelding?year=2025", s.company),
        Value::Null,
    )
    .await;
    assert_eq!(preview["innsending_mulig"], true, "{preview}");
    assert_eq!(preview["frist"], "2026-05-31", "{preview}");
    assert_eq!(
        preview["enkeltpersonforetak"]["privatuttak_ore"], 2_000_00,
        "{preview}"
    );
    assert_eq!(
        preview["enkeltpersonforetak"]["personinntekt_ore"],
        INCOME_KR * 100,
        "no kundefordringer, nothing to skjerme: {preview}"
    );

    // An AS's statements are not an owner's.
    let (status, body) = call(&s.state, &s.token, "POST", &base(&s), stated(2025)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = call(&s.state, &s.token, "POST", &base(&s), owner_stated(2025)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let login = sign_in(&s, body["authorize_url"].as_str().unwrap());
    let id = body["filing"]["id"].as_str().unwrap().to_string();
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "sendt", "{filing}");

    let envelope = String::from_utf8(file(&s, &id, "konvolutt").await).unwrap();
    for wanted in [
        "<innsendingstype>ikkeKomplett</innsendingstype>",
        "<dokumenttype>skattemeldingPersonlig</dokumenttype>",
    ] {
        assert!(envelope.contains(wanted), "{wanted} missing in {envelope}");
    }
    // The owner's draft goes back untouched: they finish it themselves.
    assert_eq!(
        document(&envelope, "skattemeldingPersonlig"),
        PERSONAL_RETURN
    );
    let specification = document(&envelope, "naeringsspesifikasjon");
    for wanted in [
        "<virksomhetstype>enkeltpersonforetak</virksomhetstype>",
        "<id>privatkonto</id>",
        "<partsreferanse>3001217497</partsreferanse>",
    ] {
        assert!(
            specification.contains(wanted),
            "{wanted} missing in {specification}"
        );
    }
    {
        let m = s.mock.lock().unwrap();
        assert_eq!(m.create_body["instanceOwner"]["personNumber"], PID);
        assert!(m.create_body["instanceOwner"]["organisationNumber"].is_null());
        assert!(
            !m.api_taxpayers.is_empty() && m.api_taxpayers.iter().all(|t| t == PID),
            "{:?}",
            m.api_taxpayers
        );
    }
    // The number reached Skatteetaten and Altinn, and nothing regnmed keeps.
    let kept: Vec<String> = sqlx::query_scalar(
        "select detail::text from tax_return_filing_event where filing_id = $1::uuid
         union all
         select encode(content, 'escape') from tax_return_filing_file where filing_id = $1::uuid",
    )
    .bind(&id)
    .fetch_all(&s.state.pool)
    .await
    .unwrap();
    assert!(!kept.is_empty());
    assert!(kept.iter().all(|k| !k.contains(PID)), "{kept:?}");
    let sealed: Option<Option<Vec<u8>>> = sqlx::query_scalar(
        "select sealed_national_id from tax_return_filing_grant where filing_id = $1::uuid",
    )
    .bind(&id)
    .fetch_optional(&s.state.pool)
    .await
    .unwrap();
    assert!(
        sealed.flatten().is_none(),
        "gone once the token is Altinn's"
    );

    // A new sign-in over a grant that still holds the sealed number takes
    // the number away with it, as 0147's check requires.
    let person: uuid::Uuid = sqlx::query_scalar(
        "select person_id from tax_return_filing_grant where filing_id = $1::uuid",
    )
    .bind(&id)
    .fetch_one(&s.state.pool)
    .await
    .unwrap();
    sqlx::query(
        "update tax_return_filing_grant set kind = 'idporten', sealed_national_id = '\\x00'
         where filing_id = $1::uuid",
    )
    .bind(&id)
    .execute(&s.state.pool)
    .await
    .unwrap();
    let filing_id: uuid::Uuid = id.parse().unwrap();
    regnmed_db::tax_return_filing::save_login(
        &s.state.pool,
        filing_id,
        person,
        &[1; 32],
        b"sealed",
        chrono::Utc::now() + chrono::Duration::minutes(5),
    )
    .await
    .unwrap();
    let sealed: Option<Vec<u8>> = sqlx::query_scalar(
        "select sealed_national_id from tax_return_filing_grant where filing_id = $1::uuid",
    )
    .bind(&id)
    .fetch_one(&s.state.pool)
    .await
    .unwrap();
    assert!(sealed.is_none(), "a sign-in keeps no owner number");

    // Back to the Altinn token the worker holds while it waits for an answer.
    sqlx::query(
        "update tax_return_filing_grant set kind = 'altinn', state_sha256 = null, sealed = $2
         where filing_id = $1::uuid",
    )
    .bind(&id)
    .bind(regnmed_core::secret::seal(&s.rail.key, b"altinn-token").unwrap())
    .execute(&s.state.pool)
    .await
    .unwrap();

    // ikkeKomplett gets no answer document. Skatteetaten marks the instance
    // «Tilgjengelig» once the draft is ready, and that is the receipt
    // (TT02 2026-12-19: without this the filing waited for ever).
    regnmed_db::tax_return_filing::reconcile(&s.state.pool, &s.rail)
        .await
        .unwrap();
    let filing = read(&s, &id).await;
    assert_eq!(filing["status"], "sendt", "no substatus yet: {filing}");
    s.mock.lock().unwrap().substatus = Some("Tilgjengelig");
    let filing = reconciled(&s, &id).await;
    assert_eq!(filing["status"], "kvittert", "{filing}");
    assert!(filing["kvittert_at"].is_string(), "{filing}");
    assert!(
        String::from_utf8(file(&s, &id, "kvittering").await)
            .unwrap()
            .contains("Tilgjengelig")
    );
}

/// Only the innehaver approves: someone else with the right in regnmed
/// signs in as themselves, and nothing is approved or sent.
#[tokio::test]
async fn only_the_owner_approves_a_sole_proprietors_return() {
    let Some(s) = setup_as("ENK").await else {
        return;
    };
    s.mock.lock().unwrap().owner_born = "1985-11-23";
    let (status, body) = call(&s.state, &s.token, "POST", &base(&s), owner_stated(2025)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let login = sign_in(&s, body["authorize_url"].as_str().unwrap());
    let id = body["filing"]["id"].as_str().unwrap().to_string();
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("Bare innehaveren"), "{body}");
    let filing = read(&s, &id).await;
    assert_eq!(filing["status"], "opprettet", "{filing}");
    assert_eq!(s.mock.lock().unwrap().creates, 0);
}
