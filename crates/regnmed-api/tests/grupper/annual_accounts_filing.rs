//! «Godkjenn og send» for the årsregnskap (docs/aarsregnskap.md), against a
//! mock of ID-porten and Brønnøysundregistrenes Altinn app. Requires
//! DATABASE_URL; skips otherwise.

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
use regnmed_gov::altinn_app::AppClient;
use regnmed_gov::idporten::IdportenClient;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{KID, TestIdp, make_invoiceable, test_state, unique_orgnumber};
use regnmed_api::{AppState, IdportenRail, router};

const PID: &str = "01010112345";
const ID_TOKEN: &str = "idporten-access-token-secret";
const ALTINN_TOKEN: &str = "altinn-token-secret";

#[derive(Default)]
struct Mock {
    base: String,
    nonce: String,
    challenge: String,
    signing_key: Option<EncodingKey>,
    /// `Utfylling`, `Signering`, or empty once the process has ended.
    task: &'static str,
    data: Vec<Value>,
    puts: HashMap<String, Vec<u8>>,
    /// Every `process/next` body's action, in order.
    actions: Vec<String>,
    /// Every bearer token an app call carried.
    bearers: Vec<String>,
    creates: usize,
    deletes: usize,
    validation: Vec<Value>,
    sign_fails: Option<u16>,
    /// Sign answers 200, but the process is not read as ended.
    sign_lags: bool,
    /// The next PUT of a form, and the next confirm, answer this once.
    put_fails: Option<u16>,
    confirm_fails: Option<u16>,
}

type Shared = Arc<Mutex<Mock>>;

fn instance(m: &Mock) -> Value {
    let process = if m.task.is_empty() {
        json!({ "currentTask": null, "ended": "2026-05-12T10:00:00Z" })
    } else {
        json!({ "currentTask": { "elementId": m.task, "name": m.task } })
    };
    json!({ "id": "50001/guid", "data": m.data, "process": process })
}

fn bearer(m: &Shared, headers: &HeaderMap) {
    let value = headers["authorization"].to_str().unwrap().to_string();
    m.lock().unwrap().bearers.push(value);
}

async fn mock_server(idp: &TestIdp) -> Shared {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock: Shared = Arc::new(Mutex::new(Mock {
        base: base.clone(),
        signing_key: Some(idp.encoding_key.clone()),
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
        .route(
            "/authentication/api/v1/exchange/id-porten",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], format!("Bearer {ID_TOKEN}"));
                format!("\"{ALTINN_TOKEN}\"")
            }),
        )
        .route(
            "/instances",
            post(|State(m): State<Shared>, headers: HeaderMap, Json(body): Json<Value>| async move {
                bearer(&m, &headers);
                let mut m = m.lock().unwrap();
                assert!(body["instanceOwner"]["organisationNumber"].is_string());
                m.creates += 1;
                m.task = "Utfylling";
                // The app creates both forms with the instance (autoCreate).
                m.data = vec![
                    json!({ "id": "h", "dataType": "Hovedskjema", "contentType": "application/xml" }),
                    json!({ "id": "u", "dataType": "Underskjema", "contentType": "application/xml" }),
                ];
                (StatusCode::CREATED, Json(instance(&m)))
            }),
        )
        .route(
            "/instances/{party}/{guid}",
            get(|State(m): State<Shared>| async move { Json(instance(&m.lock().unwrap())) })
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
                    bearer(&m, &headers);
                    let mut m = m.lock().unwrap();
                    let filename = headers["content-disposition"]
                        .to_str()
                        .unwrap()
                        .split("filename=")
                        .nth(1)
                        .unwrap()
                        .to_string();
                    let id = format!("v{}", m.data.len());
                    m.puts.insert(id.clone(), body.to_vec());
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
            put(
                |State(m): State<Shared>,
                 headers: HeaderMap,
                 Path((_, _, id)): Path<(String, String, String)>,
                 body: Bytes| async move {
                    bearer(&m, &headers);
                    assert_eq!(headers["content-type"], "application/xml");
                    let mut m = m.lock().unwrap();
                    if let Some(status) = m.put_fails.take() {
                        return StatusCode::from_u16(status).unwrap();
                    }
                    m.puts.insert(id, body.to_vec());
                    StatusCode::OK
                },
            )
            .get(
                |Path((_, _, id)): Path<(String, String, String)>| async move {
                    match id.as_str() {
                        "sig" => format!(r#"{{"signeeInfo":{{"personNumber":"{PID}"}}}}"#),
                        _ => "%PDF-skjemaet".to_string(),
                    }
                },
            ),
        )
        .route(
            "/instances/{party}/{guid}/validate",
            get(|State(m): State<Shared>| async move {
                Json(Value::Array(m.lock().unwrap().validation.clone()))
            }),
        )
        .route(
            "/instances/{party}/{guid}/process/next",
            put(
                |State(m): State<Shared>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    bearer(&m, &headers);
                    let mut m = m.lock().unwrap();
                    let action = body["action"].as_str().unwrap_or_default().to_string();
                    m.actions.push(action.clone());
                    match (m.task, action.as_str()) {
                        ("Utfylling", "confirm") => {
                            if let Some(status) = m.confirm_fails.take() {
                                return StatusCode::from_u16(status).unwrap();
                            }
                            m.task = "Signering";
                            m.data.push(json!({
                                "id": "pdf", "dataType": "ref-data-as-pdf",
                                "contentType": "application/pdf",
                            }));
                            StatusCode::OK
                        }
                        ("Signering", "sign") => {
                            if let Some(status) = m.sign_fails.take() {
                                return StatusCode::from_u16(status).unwrap();
                            }
                            if m.sign_lags {
                                return StatusCode::OK;
                            }
                            m.task = "";
                            m.data.push(json!({
                                "id": "sig", "dataType": "signature",
                                "contentType": "application/json",
                            }));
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
    company: Uuid,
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

/// A company with 2025 closed and disposed, and the filing rail on.
async fn setup_with(note_code: Option<&str>) -> Option<Setup> {
    let idp = TestIdp::new();
    let mut state = test_state(&idp).await?;
    let mock = mock_server(&idp).await;
    let base = mock.lock().unwrap().base.clone();
    let key = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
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
        annual_accounts: Some(Arc::new(regnmed_db::annual_accounts_filing::Rail {
            client: AppClient::new(base.clone(), format!("{base}/instances")),
            key: SealingKey::from_hex(key).unwrap(),
            lock_wait: Duration::from_millis(150),
            machine_note_code: note_code.map(str::to_string),
            today: || NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
        })),
        tax_return: None,
    }));
    let orgnumber = std::iter::repeat_with(unique_orgnumber)
        .find(|n| regnmed_core::orgnumber::is_valid(n))
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &orgnumber, "Årsregnskap AS")
        .await
        .unwrap();
    sqlx::query("update company set orgform = 'AS' where id = $1")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1920", "Bank"),
        ("2000", "Aksjekapital"),
        ("2050", "Annen egenkapital"),
        ("3000", "Salgsinntekt"),
        ("8800", "Disponering"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    post_voucher(
        &state,
        company,
        date(2025, 3, 1),
        &[("1920", 30_000_00), ("2000", -30_000_00)],
    )
    .await;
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
        company,
        token,
    })
}

async fn setup() -> Option<Setup> {
    setup_with(Some("10")).await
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

fn request() -> Value {
    request_with(b"%PDF-1.4 notene")
}

fn request_with(notes: &[u8]) -> Value {
    json!({
        "year": 2025,
        "fastsatt_dato": "2026-05-10",
        "bekreftet_av": "Kari Nordmann",
        "smaa_foretak": true,
        "revisjon_valgt_bort": true,
        "autorisert_regnskapsforer": false,
        "aarsverk": "1,5",
        "noter_pdf": STANDARD.encode(notes),
    })
}

fn base(s: &Setup) -> String {
    format!("/companies/{}/annual-accounts-filings", s.company)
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
        "openid altinn:instances.read altinn:instances.write",
        "only what the Altinn app needs"
    );
    let mut m = s.mock.lock().unwrap();
    m.nonce = param("nonce");
    m.challenge = param("code_challenge");
    param("state")
}

async fn start(s: &Setup) -> (String, String) {
    let (status, body) = call(&s.state, &s.token, "POST", &base(s), request()).await;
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

/// The job runs in the background: wait, in wall time, until it settles.
async fn settled(s: &Setup, id: &str) -> Value {
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(30) {
        let busy = regnmed_db::annual_accounts_filing::job_open(
            &s.state.pool,
            s.company,
            id.parse().unwrap(),
        )
        .await
        .unwrap();
        let (_, filing) = call(
            &s.state,
            &s.token,
            "GET",
            &format!("{}/{id}", base(s)),
            Value::Null,
        )
        .await;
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

async fn annual_accounts_check(s: &Setup) -> regnmed_core::audit::Check {
    regnmed_db::annual_accounts_filing::audit_check(&s.state.pool, s.company)
        .await
        .unwrap()
}

/// The whole road: filled, validated, confirmed, signed by the person's own
/// token, and everything Altinn handed back kept with its hash.
#[tokio::test]
async fn the_annual_accounts_are_signed_with_the_persons_own_token() {
    let Some(s) = setup().await else { return };
    let (id, login) = start(&s).await;
    assert!(
        login.ends_with(".arsregnskap"),
        "the portal must know which form to return to: {login}"
    );
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "signert", "{filing}");
    assert_eq!(filing["godkjent_av"], "Kari Nordmann");
    assert_eq!(filing["mangler"], json!([]), "{filing}");

    let main = file(&s, &id, "hovedskjema").await;
    let sub = file(&s, &id, "underskjema").await;
    {
        let m = s.mock.lock().unwrap();
        // The wire: one instance, the stored bytes in the app's own
        // elements, the notes as an attachment, then confirm and sign.
        assert_eq!(m.creates, 1);
        assert_eq!(m.puts["h"], main, "what was approved is what was sent");
        assert_eq!(m.puts["u"], sub);
        let attachment = m
            .data
            .iter()
            .find(|d| d["dataType"] == "Vedlegg")
            .expect("the notes went as Vedlegg");
        assert_eq!(attachment["filename"], "noter.pdf");
        assert_eq!(attachment["contentType"], "application/pdf");
        assert_eq!(m.actions, ["confirm", "sign"]);
        assert!(
            m.bearers
                .iter()
                .all(|b| b == &format!("Bearer {ALTINN_TOKEN}")),
            "only the exchanged Altinn token reaches the app: {:?}",
            m.bearers
        );
        assert_eq!(m.deletes, 0);
    }
    let main = String::from_utf8(main).unwrap();
    assert!(main.contains(r#"<noteMaskinellBehandling orid="37499">10</noteMaskinellBehandling>"#));
    assert!(main.contains(r#"<systemNavn orid="39007">regnmed, versjon "#));
    assert!(main.contains(r#"<fastsettelsedato orid="17105">2026-05-10</fastsettelsedato>"#));
    assert!(
        String::from_utf8(sub)
            .unwrap()
            .contains(r#"<antallAarsverk orid="37467">1.5</antallAarsverk>"#)
    );

    // Every file carries the hash of its own bytes.
    let files = filing["filer"].as_array().unwrap();
    let names: Vec<_> = files.iter().map(|f| f["navn"].as_str().unwrap()).collect();
    assert!(
        !names.contains(&"signatur"),
        "the signature names the signer"
    );
    assert_eq!(
        filing["signatur_sha256"],
        hex::encode(Sha256::digest(
            format!(r#"{{"signeeInfo":{{"personNumber":"{PID}"}}}}"#).as_bytes()
        )),
        "its hash is kept instead"
    );
    for name in [
        "hovedskjema",
        "underskjema",
        "noter",
        "skjema_pdf",
        "kvittering",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
        let meta = files.iter().find(|f| f["navn"] == name).unwrap();
        let bytes = file(&s, &id, name).await;
        assert_eq!(
            meta["sha256"],
            hex::encode(Sha256::digest(&bytes)),
            "{name}"
        );
    }
    assert_eq!(
        String::from_utf8(file(&s, &id, "kvittering").await).unwrap(),
        instance(&s.mock.lock().unwrap()).to_string(),
        "Altinn's own record of the ended instance"
    );

    // The audit report names the signer and every file's hash.
    let check = annual_accounts_check(&s).await;
    assert!(check.ok, "{}", check.detail);
    assert!(
        check.detail.starts_with("2025 signert av Kari Nordmann"),
        "{}",
        check.detail
    );
    for f in files {
        assert!(check.detail.contains(f["sha256"].as_str().unwrap()), "{f}");
    }

    // Nothing of the person's token or national ID stays behind.
    let left: String = sqlx::query_scalar(
        "select coalesce((select string_agg(detail::text, ' ') from annual_accounts_filing_event
                          where filing_id = $1), '')
             || coalesce((select string_agg(sealed::text, ' ') from annual_accounts_filing_grant
                          where filing_id = $1), '')",
    )
    .bind(id.parse::<Uuid>().unwrap())
    .fetch_one(&s.state.pool)
    .await
    .unwrap();
    assert!(
        !left.contains(ID_TOKEN) && !left.contains(ALTINN_TOKEN) && !left.contains(PID),
        "{left}"
    );
    let stored: Vec<Vec<u8>> =
        sqlx::query_scalar("select content from annual_accounts_filing_file where filing_id = $1")
            .bind(id.parse::<Uuid>().unwrap())
            .fetch_all(&s.state.pool)
            .await
            .unwrap();
    assert!(
        stored
            .iter()
            .all(|b| !String::from_utf8_lossy(b).contains(PID)),
        "no stored file carries the national ID"
    );
    let grants: i64 = sqlx::query_scalar(
        "select count(*) from annual_accounts_filing_grant where filing_id = $1",
    )
    .bind(id.parse::<Uuid>().unwrap())
    .fetch_one(&s.state.pool)
    .await
    .unwrap();
    assert_eq!(grants, 0);

    // A filed year stays filed, and the file for filing by hand still works.
    let (status, body) = call(&s.state, &s.token, "POST", &base(&s), request()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("er sendt inn"), "{body}");
    let (status, _) = call_raw(
        &s.state,
        &s.token,
        "GET",
        &format!(
            "/companies/{}/reports/arsregnskap?year=2025&format=xml&aarsverk=1",
            s.company
        ),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

/// A sign that got no answer may have landed. It is never sent again: the
/// next sign-in finds the form still waiting, deletes the draft and says so.
#[tokio::test]
async fn a_sign_without_an_answer_is_never_sent_again() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().sign_fails = Some(502);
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

    let (status, body) = call(
        &s.state,
        &s.token,
        "POST",
        &format!("{}/{id}/authorize", base(&s)),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let login = sign_in(&s, body["authorize_url"].as_str().unwrap());
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "avbrutt", "{filing}");
    assert!(
        filing["melding"]
            .as_str()
            .unwrap()
            .contains("Signeringen fikk ikke sikkert svar")
    );
    let m = s.mock.lock().unwrap();
    assert_eq!(m.actions, ["confirm", "sign"], "the sign went once");
    assert_eq!(m.deletes, 1, "the draft is gone before the filing closes");
}

/// Altinn said yes to the sign but the form does not read as ended. That
/// is not a draft: it is never signed again and never deleted.
#[tokio::test]
async fn an_accepted_sign_is_never_undone() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().sign_lags = true;
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "uavklart", "{filing}");
    assert!(
        filing["melding"]
            .as_str()
            .unwrap()
            .contains("Altinn godtok signeringen")
    );

    let (status, body) = call(
        &s.state,
        &s.token,
        "POST",
        &format!("{}/{id}/authorize", base(&s)),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let login = sign_in(&s, body["authorize_url"].as_str().unwrap());
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "uavklart", "{filing}");
    let m = s.mock.lock().unwrap();
    assert_eq!(m.actions, ["confirm", "sign"], "signed once");
    assert_eq!(m.deletes, 0, "a form Altinn accepted is not a draft");
}

async fn create(s: &Setup, body: Value) -> (String, String) {
    let (status, body) = call(&s.state, &s.token, "POST", &base(s), body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let login = sign_in(s, body["authorize_url"].as_str().unwrap());
    (body["filing"]["id"].as_str().unwrap().to_string(), login)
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

/// Altinn refuses a step after the instance exists. Sending the same bytes
/// again would be refused again, so the draft goes, the filing closes, and
/// a new filing for the year can start and be signed.
#[tokio::test]
async fn a_refused_step_leaves_a_way_to_file_again() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().put_fails = Some(400);
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "avbrutt", "{filing}");
    assert!(
        filing["avvik"][0]
            .as_str()
            .unwrap()
            .contains("Altinn svarte 400"),
        "{filing}"
    );
    assert_eq!(
        s.mock.lock().unwrap().deletes,
        1,
        "the refused draft is removed"
    );

    let (again, login) = create(&s, request()).await;
    assert_ne!(again, id);
    let (status, body) = approve(&s, &s.token, &again, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(settled(&s, &again).await["status"], "signert");
    assert_eq!(s.mock.lock().unwrap().creates, 2);
}

/// A person who found the form delivered in Altinn closes the year: no new
/// filing for it from regnmed.
#[tokio::test]
async fn a_person_found_it_delivered_and_the_year_stays_filed() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().sign_fails = Some(502);
    let (id, login) = start(&s).await;
    approve(&s, &s.token, &id, &login).await;
    assert_eq!(settled(&s, &id).await["status"], "uavklart");
    let check = annual_accounts_check(&s).await;
    assert!(
        !check.ok && check.detail.contains("uavklart"),
        "{}",
        check.detail
    );
    let (status, body) = call(
        &s.state,
        &s.token,
        "POST",
        &format!("{}/{id}/close-unresolved", base(&s)),
        json!({ "funn": "levert", "notat": "Står som innsendt i Altinn.", "sjekket_altinn": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "lukket_etter_kontroll");
    let check = annual_accounts_check(&s).await;
    assert!(
        check.ok && check.detail.contains("levert ifølge"),
        "{}",
        check.detail
    );

    // The stored files cannot be changed afterwards.
    let mut tx = s.state.pool.begin().await.unwrap();
    let refused =
        sqlx::query("update annual_accounts_filing_file set content = 'x' where filing_id = $1")
            .bind(id.parse::<Uuid>().unwrap())
            .execute(&mut *tx)
            .await;
    assert!(refused.is_err(), "the stored files are append-only");
    drop(tx);
    let (status, body) = call(
        &s.state,
        &s.token,
        "POST",
        &base(&s),
        request_with(b"%PDF-ny"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("er sendt inn"), "{body}");
}

/// A filed year takes a stated correction: a new complete årsregnskap that
/// goes the whole road again. The same files, a year never filed and a
/// correction after the limit are refused. The clock is passed in, so the
/// test does not expire with the limit.
#[tokio::test]
async fn a_filed_year_is_corrected_with_a_new_filing() {
    use regnmed_db::annual_accounts_filing::{self as filings, Prepared, SentFile};
    let Some(s) = setup().await else { return };
    let person: Uuid = sqlx::query_scalar(
        "select person_id from company_member where company_id = $1 and role = 'admin' limit 1",
    )
    .bind(s.company)
    .fetch_one(&s.state.pool)
    .await
    .unwrap();
    let prepare = async |year: i32, files: &[SentFile], today: NaiveDate| {
        filings::prepare(
            &s.state.pool,
            s.company,
            year,
            "1,5",
            files,
            true,
            today,
            person,
            "Kari Nordmann",
        )
        .await
        .unwrap()
    };
    let refused = |p: Prepared| match p {
        Prepared::Refused(why) => why,
        Prepared::Ready(f) => panic!("{} was accepted", f.id),
    };
    let in_time = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    let too_late = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();

    let why = refused(prepare(2025, &[], in_time).await);
    assert!(why.contains("ikke sendt fra regnmed"), "{why}");

    let (first, login) = start(&s).await;
    approve(&s, &s.token, &first, &login).await;
    assert_eq!(settled(&s, &first).await["status"], "signert");

    let sent = async |notes: Option<&[u8]>| {
        let mut files = Vec::new();
        for (name, content_type) in [
            ("hovedskjema", "application/xml"),
            ("underskjema", "application/xml"),
            ("noter", "application/pdf"),
        ] {
            let content = match notes {
                Some(n) if name == "noter" => n.to_vec(),
                _ => file(&s, &first, name).await,
            };
            files.push(SentFile {
                name,
                content_type,
                content,
            });
        }
        files
    };
    let why = refused(prepare(2025, &sent(None).await, in_time).await);
    assert!(why.contains("ingenting å korrigere"), "{why}");
    let new_notes = sent(Some(b"%PDF-1.4 rettede noter")).await;
    let why = refused(prepare(2025, &new_notes, too_late).await);
    assert!(why.contains("31.12.2026"), "{why}");

    let Prepared::Ready(correction) = prepare(2025, &new_notes, in_time).await else {
        panic!("the correction was refused");
    };
    let id = correction.id.to_string();
    let view = read(&s, &id).await;
    assert_eq!(view["korrigerer"], first, "{view}");
    assert_eq!(view["levert"], false);
    assert_eq!(view["kan_godkjennes"], true);

    // Left open past the limit, or until next year's accounts are filed,
    // it can no longer be signed.
    let pool = &s.state.pool;
    let events = filings::events(pool, correction.id).await.unwrap();
    for (day, closed) in [(in_time, false), (too_late, true)] {
        let why = filings::correction_refused(pool, &correction, &events, day)
            .await
            .unwrap();
        assert_eq!(why.is_some(), closed, "{day}: {why:?}");
    }
    let next = Uuid::now_v7();
    let set_year = async |year: i32| {
        // The rows are append-only, so the test takes the guard off for it.
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("set local session_replication_role = replica")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("update annual_accounts_filing set year = $2 where id = $1")
            .bind(next)
            .bind(year)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    sqlx::query(
        "insert into annual_accounts_filing
             (id, company_id, year, employees_fte, requested_by_person, requested_by)
         values ($1, $2, 2026, '1', $3, 'Kari Nordmann')",
    )
    .bind(next)
    .bind(s.company)
    .bind(person)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into annual_accounts_filing_event (id, filing_id, kind, detail)
         values ($1, $2, 'signert', '{}')",
    )
    .bind(Uuid::now_v7())
    .bind(next)
    .execute(pool)
    .await
    .unwrap();
    let blocked = read(&s, &id).await;
    assert_eq!(blocked["kan_godkjennes"], false, "{blocked}");
    let (status, body) = call(
        &s.state,
        &s.token,
        "POST",
        &format!("{}/{id}/authorize", base(&s)),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("2026 er sendt inn"), "{body}");
    set_year(2030).await;

    let (status, body) = call(
        &s.state,
        &s.token,
        "POST",
        &format!("{}/{id}/authorize", base(&s)),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let login = sign_in(&s, body["authorize_url"].as_str().unwrap());
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filed = settled(&s, &id).await;
    assert_eq!(filed["status"], "signert", "{filed}");
    assert_eq!(s.mock.lock().unwrap().creates, 2, "its own Altinn instance");
    let check = annual_accounts_check(&s).await;
    assert!(
        check.ok
            && check
                .detail
                .contains("2025 (korrigert årsregnskap) signert av"),
        "{}",
        check.detail
    );
    let (_, listed) = call(
        &s.state,
        &s.token,
        "GET",
        &format!("{}?year=2025", base(&s)),
        Value::Null,
    )
    .await;
    assert_eq!(listed["filings"][0]["id"], id, "the last one filed counts");
}

/// The notes drafted from the ledger: kept as the person wrote them, filed
/// as a PDF, and held back while a blank is open or the figures have moved.
#[tokio::test]
async fn the_saved_notes_are_filed_when_they_are_ready() {
    let Some(s) = setup().await else { return };
    let path = format!("/companies/{}/reports/arsregnskap/noter", s.company);
    let get = async || {
        let (status, body) = call(
            &s.state,
            &s.token,
            "GET",
            &format!("{path}?year=2025"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    let save = async |notes: &Value, shown: &Value| {
        call(
            &s.state,
            &s.token,
            "PUT",
            &path,
            json!({ "year": 2025, "noter": notes, "forslag": shown["forslag"] }),
        )
        .await
    };
    let file_it = async || {
        let mut body = request();
        body.as_object_mut().unwrap().remove("noter_pdf");
        call(&s.state, &s.token, "POST", &base(&s), body).await
    };

    let draft = get().await;
    assert!(draft["lagret"].is_null());
    assert_eq!(draft["forslag"][0]["tittel"], "Regnskapsprinsipper");
    let (status, body) = file_it().await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("må ha noter"), "{body}");

    let mut notes = draft["forslag"].clone();
    notes
        .as_array_mut()
        .unwrap()
        .push(json!({ "tittel": "Garantier", "tekst": "Garantiforpliktelser | [FYLL UT: beløp]" }));
    let (status, body) = save(&notes, &draft).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = file_it().await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("ikke fylt ut"), "{body}");

    for n in notes.as_array_mut().unwrap() {
        let text = n["tekst"].as_str().unwrap();
        fill_blanks(n, text.to_string());
    }

    // The books move while the person writes, inside the year the notes
    // describe: saving from the old page must not hide it.
    regnmed_db::ensure_account(&s.state.pool, s.company, "1370", "Lån til styremedlemmer")
        .await
        .unwrap();
    post_voucher(
        &s.state,
        s.company,
        date(2025, 12, 31),
        &[("1370", 1_000_00), ("1920", -1_000_00)],
    )
    .await;
    let (status, body) = save(&notes, &draft).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let changed = get().await;
    assert_eq!(
        changed["lagret"]["endret_siden"],
        json!(["Lån og sikkerhet til ledende personer"]),
        "{changed}"
    );
    let (status, body) = file_it().await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("endret etter"), "{body}");

    let (status, body) = save(&notes, &changed).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = file_it().await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let filed = file(&s, body["filing"]["id"].as_str().unwrap(), "noter").await;
    let text = regnmed_core::pdftext::extract(&filed).expect("readable");
    assert!(
        text.contains("Garantier") && text.contains("12 000"),
        "{text}"
    );
}

/// Fills every blank in a note.
fn fill_blanks(note: &mut Value, mut text: String) {
    while let Some(from) = text.find("[FYLL UT") {
        let to = from + text[from..].find(']').expect("a closed blank");
        text.replace_range(from..=to, "12 000");
    }
    note["tekst"] = json!(text);
}

/// New files replace an open filing. With a draft in Altinn, the new
/// filing deletes it before anything else, so the old notes are never
/// signed in place of the new ones.
#[tokio::test]
async fn new_files_replace_an_open_filing_and_its_draft() {
    let Some(s) = setup().await else { return };
    // Without a draft: the old filing simply closes.
    let (first, _) = start(&s).await;
    let (second, login) = create(&s, request_with(b"%PDF-1.4 rettede noter")).await;
    assert_ne!(first, second);
    assert_eq!(read(&s, &first).await["status"], "avbrutt");

    // With a draft: a missing right stops it after the instance exists.
    s.mock.lock().unwrap().confirm_fails = Some(403);
    approve(&s, &s.token, &second, &login).await;
    let stuck = settled(&s, &second).await;
    assert_eq!(stuck["status"], "feilet", "{stuck}");
    assert_eq!(stuck["kan_vaere_sendt"], true);

    let notes = b"%PDF-1.4 notene, tredje gang";
    let (third, login) = create(&s, request_with(notes)).await;
    assert_eq!(read(&s, &second).await["status"], "avbrutt");
    let (status, body) = approve(&s, &s.token, &third, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(settled(&s, &third).await["status"], "signert");
    let m = s.mock.lock().unwrap();
    assert_eq!(m.deletes, 1, "the old draft went first");
    assert_eq!(m.creates, 2);
    let attachment = m.data.iter().find(|d| d["dataType"] == "Vedlegg").unwrap();
    let id = attachment["id"].as_str().unwrap();
    assert_eq!(m.puts[id], notes, "the new notes, not the old ones");
}

/// A sign Altinn refused cannot land, so it does not keep corrected files
/// out: the new filing deletes the old draft and signs the new notes.
#[tokio::test]
async fn a_refused_sign_does_not_block_new_files() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().sign_fails = Some(403);
    let (id, login) = start(&s).await;
    approve(&s, &s.token, &id, &login).await;
    let stuck = settled(&s, &id).await;
    assert_eq!(stuck["status"], "feilet", "{stuck}");
    assert_eq!(stuck["mangler_altinn_rett"], true);

    let notes = b"%PDF-1.4 rettede noter";
    let (again, login) = create(&s, request_with(notes)).await;
    let (status, body) = approve(&s, &s.token, &again, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(settled(&s, &again).await["status"], "signert");
    let m = s.mock.lock().unwrap();
    assert_eq!(m.deletes, 1, "the old draft went first");
    let attachment = m.data.iter().find(|d| d["dataType"] == "Vedlegg").unwrap();
    assert_eq!(m.puts[attachment["id"].as_str().unwrap()], notes);
}

/// A replacement replaced before its worker ran still passes on the draft
/// it was to delete, so the oldest draft is never left behind.
#[tokio::test]
async fn a_draft_is_not_forgotten_down_a_chain_of_replacements() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().confirm_fails = Some(403);
    let (first, login) = start(&s).await;
    approve(&s, &s.token, &first, &login).await;
    assert_eq!(settled(&s, &first).await["status"], "feilet");
    let (second, _) = create(&s, request_with(b"%PDF-1.4 andre")).await;
    let (third, login) = create(&s, request_with(b"%PDF-1.4 tredje")).await;
    assert_eq!(read(&s, &second).await["status"], "avbrutt");
    let (status, body) = approve(&s, &s.token, &third, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(settled(&s, &third).await["status"], "signert");
    assert_eq!(s.mock.lock().unwrap().deletes, 1, "the first draft went");
}

/// The app's own rules are asked before anything moves to signing.
#[tokio::test]
async fn the_apps_own_validation_stops_it_before_signing() {
    let Some(s) = setup().await else { return };
    s.mock.lock().unwrap().validation = vec![
        json!({ "severity": 2, "description": "Bare et råd" }),
        json!({ "severity": 1, "description": "Summen av eiendeler stemmer ikke" }),
    ];
    let (id, login) = start(&s).await;
    let (status, body) = approve(&s, &s.token, &id, &login).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let filing = settled(&s, &id).await;
    assert_eq!(filing["status"], "avvik", "{filing}");
    assert_eq!(filing["avvik"], json!(["Summen av eiendeler stemmer ikke"]));
    let m = s.mock.lock().unwrap();
    assert!(m.actions.is_empty(), "nothing moved: {:?}", m.actions);
    assert_eq!(m.deletes, 1, "the unsent draft is removed");
}

/// Who may do what, and what is refused rather than guessed. Every body
/// here is valid, so a refusal is the guard's and not the JSON extractor's.
#[tokio::test]
async fn only_a_person_with_the_right_files_and_nothing_is_guessed() {
    let Some(s) = setup().await else { return };
    let reader = member(&s.state, &s.idp, s.company, "les").await;
    let stranger = member(&s.state, &s.idp, s.company, "").await;
    let (status, body) = call(&s.state, &reader, "POST", &base(&s), request()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _) = call(&s.state, &stranger, "POST", &base(&s), request()).await;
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
    let (status, body) = approve(&s, &colleague, &id, &login).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = approve(&s, &reader, &id, &login).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // What the company has not stated is refused, never assumed.
    for (change, says) in [
        (json!({ "smaa_foretak": false }), "små foretak"),
        (json!({ "aarsverk": " " }), "årsverk"),
        (json!({ "noter_pdf": STANDARD.encode(b"not a pdf") }), "PDF"),
        (
            json!({ "revisjon_valgt_bort": false }),
            "revisjonsberetningen",
        ),
        (json!({ "fastsatt_dato": "2099-01-01" }), "fram i tid"),
    ] {
        let mut body = request();
        for (k, v) in change.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (status, answer) = call(&s.state, &s.token, "POST", &base(&s), body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{change}: {answer}");
        assert!(answer.to_string().contains(says), "{change}: {answer}");
    }
}

/// Without Brønnøysund's answer on `noteMaskinellBehandling` nothing is
/// filed from regnmed, and the preview says why. Filing by hand still works.
#[tokio::test]
async fn without_the_note_code_nothing_is_filed() {
    let Some(s) = setup_with(None).await else {
        return;
    };
    let (status, body) = call(&s.state, &s.token, "POST", &base(&s), request()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.to_string().contains("noteMaskinellBehandling"),
        "{body}"
    );
    let (_, preview) = call(
        &s.state,
        &s.token,
        "GET",
        &format!("/companies/{}/reports/arsregnskap?year=2025", s.company),
        Value::Null,
    )
    .await;
    assert_eq!(preview["innsending_mulig"], false, "{preview}");
    assert!(
        preview["innsending"]
            .as_str()
            .unwrap()
            .contains("noteMaskinellBehandling")
    );
    assert_eq!(
        preview["hindringer"],
        json!([]),
        "the figures themselves are fine"
    );
    assert_eq!(s.mock.lock().unwrap().creates, 0);
}
