//! End-to-end marketplace onboarding against mocked registries: a local
//! server plays Enhetsregisteret and Finanstilsynets register
//! (BRREG_API_URL / FINANSTILSYNET_API_URL point at it), so the whole
//! flow — preview, company onboarding with seeded kontoplan, firm
//! creation gated on autorisasjon — runs without the internet.
//! Requires DATABASE_URL (skips otherwise).

use crate::common::{TestIdp, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

/// Valid orgnrs for the mock registry (checksum must pass regardless).
const COMPANY_ORGNUMBER: &str = "923609016"; // in BRREG, no autorisasjon
const FIRM_ORGNUMBER: &str = "974760673"; // in BRREG, autorisert regnskap
const DELETED_ORGNUMBER: &str = "971524960"; // slettet in BRREG
const AVVIKLING_ORGNUMBER: &str = "915933149"; // under avvikling in BRREG

/// One mock serving both registries' URL shapes.
async fn start_mock_registries() -> String {
    use axum::routing::get;
    let app = axum::Router::new()
        .route(
            "/enheter/{orgnumber}",
            get(|axum::extract::Path(orgnumber): axum::extract::Path<String>| async move {
                let body = match orgnumber.as_str() {
                    COMPANY_ORGNUMBER => serde_json::json!({
                        "organisasjonsnummer": COMPANY_ORGNUMBER,
                        "navn": "TESTSELSKAP AS",
                        "organisasjonsform": {"kode": "AS", "beskrivelse": "Aksjeselskap"},
                        "naeringskode1": {"kode": "62.010", "beskrivelse": "Programmeringstjenester"},
                        "registrertIMvaregisteret": true,
                        "registrertIForetaksregisteret": true,
                        // Independent dates: the mva registration is a
                        // year later than the foretaksregister one.
                        "registreringsdatoForetaksregisteret": "2019-03-04",
                        "registreringsdatoMerverdiavgiftsregisteret": "2020-06-15",
                        "forretningsadresse": {
                            "adresse": ["Storgata 1"],
                            "postnummer": "0155",
                            "poststed": "OSLO"
                        },
                        "epostadresse": "post@testselskap.no",
                        "kapital": {"belop": 30000.0, "antallAksjer": 1000,
                                    "type": "Aksjekapital", "valuta": "NOK"},
                        "konkurs": false
                    }),
                    AVVIKLING_ORGNUMBER => serde_json::json!({
                        "organisasjonsnummer": AVVIKLING_ORGNUMBER,
                        "navn": "AVVIKLES AS",
                        "organisasjonsform": {"kode": "AS", "beskrivelse": "Aksjeselskap"},
                        "underAvvikling": true,
                        "konkurs": false
                    }),
                    FIRM_ORGNUMBER => serde_json::json!({
                        "organisasjonsnummer": FIRM_ORGNUMBER,
                        "navn": "TALL & ORDEN REGNSKAP AS",
                        "organisasjonsform": {"kode": "AS", "beskrivelse": "Aksjeselskap"},
                        "registrertIMvaregisteret": true,
                        "konkurs": false
                    }),
                    DELETED_ORGNUMBER => serde_json::json!({
                        "organisasjonsnummer": DELETED_ORGNUMBER,
                        "navn": "SLETTET AS",
                        "slettedato": "2020-01-01"
                    }),
                    _ => return (StatusCode::NOT_FOUND, axum::Json(serde_json::json!({}))),
                };
                (StatusCode::OK, axum::Json(body))
            }),
        )
        .route(
            "/legal-entities/search",
            get(
                |axum::extract::Query(query): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let hits = if query.get("query").map(String::as_str) == Some(FIRM_ORGNUMBER) {
                        serde_json::json!([{
                            "legalEntityId": 7,
                            "legalEntityType": "Company",
                            "organisationNumber": FIRM_ORGNUMBER,
                            "name": "TALL & ORDEN REGNSKAP AS"
                        }])
                    } else {
                        serde_json::json!([])
                    };
                    axum::Json(serde_json::json!({ "page": 1, "legalEntities": hits }))
                },
            ),
        )
        .route(
            "/legal-entities",
            get(|| async {
                axum::Json(serde_json::json!({
                    "hitsReturned": 1,
                    "legalEntities": [{
                        "legalEntityId": 7,
                        "organisationNumber": FIRM_ORGNUMBER,
                        "licences": [{
                            "licensedEntity": {"legalEntityId": 7},
                            "licenceType": {"code": "REGS"},
                            "serviceProviderType": "Licensed"
                        }]
                    }]
                }))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {bearer}"));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let response = router(state.clone())
        .oneshot(
            builder
                .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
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
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn onboarding_from_registries_end_to_end() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let mock = start_mock_registries().await;
    // Process-wide env: this is the only test in the binary, so no race.
    unsafe {
        std::env::set_var("BRREG_API_URL", &mock);
        std::env::set_var("FINANSTILSYNET_API_URL", &mock);
    }

    let sub = format!("test|{}", Uuid::new_v4());
    let token = idp.token(&sub, "Grunnlegger Gro");

    // Clean slate: earlier runs may have onboarded these orgnrs.
    for orgnumber in [COMPANY_ORGNUMBER, FIRM_ORGNUMBER] {
        sqlx::query("update company set orgnr = $2 where orgnr = $1")
            .bind(orgnumber)
            .bind(unique_orgnumber())
            .execute(&state.pool)
            .await
            .unwrap();
        sqlx::query("update firm set orgnr = $2 where orgnr = $1")
            .bind(orgnumber)
            .bind(unique_orgnumber())
            .execute(&state.pool)
            .await
            .unwrap();
    }

    // Preview shows registry facts and autorisasjon flags.
    let (status, preview) = request(
        &state,
        "GET",
        &format!("/registry/enheter/{COMPANY_ORGNUMBER}"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {preview}");
    assert_eq!(preview["navn"], "TESTSELSKAP AS");
    assert_eq!(preview["autorisasjon"]["regnskap"], false);

    // Invalid checksum is rejected before any lookup.
    let (status, _) = request(&state, "GET", "/registry/enheter/923609017", &token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // A valid number nobody has says so in words: the portal shows them.
    let (status, body) = request(&state, "GET", "/registry/enheter/953748886", &token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "orgnr finnes ikke i Enhetsregisteret");

    // Onboard: company created with registry name, creator is admin,
    // kontoplan seeded with reskontro flags.
    let (status, onboarded) = request(
        &state,
        "POST",
        "/companies",
        &token,
        Some(serde_json::json!({ "orgnr": COMPANY_ORGNUMBER })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {onboarded}");
    assert_eq!(onboarded["navn"], "TESTSELSKAP AS");
    assert_eq!(onboarded["seeded_accounts"], 17);
    let company_id = onboarded["company_id"].as_str().unwrap();

    // Master data is taken from the register rather than asked for: the
    // salgsdokument needs the address (§5-1-2), and the rest has a named
    // consumer (næringskode → #11, aksjekapital → #43).
    let (status, settings) = request(
        &state,
        "GET",
        &format!("/companies/{company_id}/settings"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["address"], "Storgata 1, 0155 OSLO");
    assert_eq!(settings["email"], "post@testselskap.no");
    assert_eq!(settings["orgform"], "AS");

    let (naering, capital, shares): (Option<String>, Option<i64>, Option<i64>) = sqlx::query_as(
        "select naeringskode, aksjekapital_ore, antall_aksjer from company where id = $1::uuid",
    )
    .bind(company_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(naering.as_deref(), Some("62.010"));
    // 30 000 kr as integer øre — the registry sends a JSON float.
    assert_eq!(capital, Some(3_000_000));
    assert_eq!(shares, Some(1000));

    // The two registers have INDEPENDENT dates, so the timeline has one
    // row per change. A document dated between them must carry only the
    // påtegning that applied then (#81) — the whole point of the dating.
    let history = settings["registrering_historikk"].as_array().unwrap();
    assert_eq!(history.len(), 2, "en rad per endring: {history:?}");
    assert_eq!(history[1]["valid_from"], "2019-03-04");
    assert_eq!(history[1]["mva_registrert"], false);
    assert_eq!(history[1]["foretaksregistrert"], true);
    assert_eq!(history[0]["valid_from"], "2020-06-15");
    assert_eq!(history[0]["mva_registrert"], true);
    assert_eq!(history[0]["kilde"], "brreg");

    let (status, me) = request(&state, "GET", "/me", &token, None).await;
    assert_eq!(status, StatusCode::OK);
    let mine = me["companies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["company_id"] == company_id)
        .expect("creator has access");
    assert_eq!(mine["access"], "admin");

    let customer_flag: Option<String> = sqlx::query_scalar(
        "select reskontro_kind from account
         where company_id = $1::uuid and number = '1500'",
    )
    .bind(company_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(customer_flag.as_deref(), Some("kunde"));

    // Double onboarding and deleted enheter are rejected.
    let (status, _) = request(
        &state,
        "POST",
        "/companies",
        &token,
        Some(serde_json::json!({ "orgnr": COMPANY_ORGNUMBER })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "already onboarded");
    let (status, _) = request(
        &state,
        "POST",
        "/companies",
        &token,
        Some(serde_json::json!({ "orgnr": DELETED_ORGNUMBER })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "slettet enhet");
    // Avvikling is not konkurs, so the konkurs check does not catch it —
    // but an enhet being wound up is not a going concern to onboard.
    let (status, body) = request(
        &state,
        "POST",
        "/companies",
        &token,
        Some(serde_json::json!({ "orgnr": AVVIKLING_ORGNUMBER })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "under avvikling: {body}");
    assert!(
        body["error"].as_str().unwrap_or("").contains("avvikling"),
        "the refusal names the reason: {body}"
    );

    // Firm creation refuses a deleted enhet before the autorisasjon
    // gate is even consulted (registry-facts parity with companies).
    let (status, body) = request(
        &state,
        "POST",
        "/firms",
        &token,
        Some(serde_json::json!({ "orgnr": DELETED_ORGNUMBER, "kind": "regnskap" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "slettet enhet: {body}");
    assert!(
        body["error"].as_str().unwrap_or("").contains("slettet"),
        "the refusal names the reason: {body}"
    );

    // Firm creation is gated on Finanstilsynet: the company orgnr (no
    // autorisasjon) is refused; the firm orgnr passes and is recorded.
    let (status, _) = request(
        &state,
        "POST",
        "/firms",
        &token,
        Some(serde_json::json!({ "orgnr": COMPANY_ORGNUMBER, "kind": "regnskap" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no autorisasjon");

    let (status, firm) = request(
        &state,
        "POST",
        "/firms",
        &token,
        Some(serde_json::json!({ "orgnr": FIRM_ORGNUMBER, "kind": "regnskap" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {firm}");
    assert_eq!(firm["navn"], "TALL & ORDEN REGNSKAP AS");
    let verified_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("select autorisasjon_verified_at from firm where orgnr = $1")
            .bind(FIRM_ORGNUMBER)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert!(verified_at.is_some(), "verification moment recorded");
}
