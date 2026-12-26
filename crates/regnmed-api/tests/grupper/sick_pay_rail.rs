//! The inntektsmelding rail through the API (docs/inntektsmelding.md, #184):
//! forespørsler fetched from a mock of Nav's sykepenger API, a suggested
//! answer, Nav's own rules checked before anything is sent, Ny then
//! Endring, Nav's status, and who may see any of it.
//!
//! The mock answers in the shapes Nav's test environment sent on
//! 2026-12-16 (`regnmed-gov::sick_pay`'s fixtures; `opprettetTid` without
//! an offset).
//!
//! Requires DATABASE_URL — skips politely otherwise.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use regnmed_api::{AppState, router};

// STOR DREGG, Dolly's synthetic person in Nav's test environment.
const SICK: &str = "06848599377";
const NAV_REF: &str = "6f1d2c1e-6b0f-4d1e-9a51-2f6a0e1f9b11";

#[derive(Default)]
struct Nav {
    status: &'static str,
    unit: String,
    asked_for: Vec<String>,
    bearer: Option<String>,
    submitted: Vec<Value>,
    outcomes: HashMap<String, &'static str>,
    /// The sykmelding runs longer, with the status unchanged.
    extended: bool,
    /// Nav takes the inntektsmelding but answers with something unreadable.
    garbled: bool,
    /// Settlement reports (#490): metadata and the CSV as ISO-8859-1 bytes.
    reports: Vec<(Value, Vec<u8>)>,
    /// Each search's request body.
    searched: Vec<Value>,
}

type Mock = Arc<Mutex<Nav>>;

fn forespoersel(unit: &str, status: &str, extended: bool) -> Value {
    let sick_to = if extended { "2026-11-15" } else { "2026-10-31" };
    json!({
        "loepenr": 7,
        "navReferanseId": NAV_REF,
        "orgnr": unit,
        "fnr": SICK,
        "status": status,
        "sykmeldingsperioder": [{"fom": "2026-10-05", "tom": sick_to}],
        "egenmeldingsperioder": [{"fom": "2026-10-01", "tom": "2026-10-02"}],
        "inntektsdato": "2026-10-01",
        "arbeidsgiverperiodePaakrevd": true,
        "inntektPaakrevd": true,
        "opprettetTid": "2026-11-02T09:15:00.536710"
    })
}

async fn mock_nav() -> (String, Mock) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock = Mock::default();
    let app = Router::new()
        .route(
            "/token",
            post(|| async { Json(json!({"access_token": "nav-token", "expires_in": 120})) }),
        )
        .route(
            "/v1/forespoersler",
            post(
                |State(m): State<Mock>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    let mut m = m.lock().unwrap();
                    m.bearer = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    let unit = body["orgnr"].as_str().unwrap().to_string();
                    m.asked_for.push(unit.clone());
                    Json(if unit == m.unit {
                        json!([forespoersel(&unit, m.status, m.extended)])
                    } else {
                        json!([])
                    })
                },
            ),
        )
        .route(
            "/v1/inntekt",
            get(|| async {
                Json(json!({
                    "inntektPerMaaned": {"2026-07": 40000.0, "2026-08": 40000.0, "2026-09": 40000.0},
                    "gjennomsnittAvMaaneder": 40000.0
                }))
            }),
        )
        .route(
            "/v1/inntektsmelding",
            post(|State(m): State<Mock>, Json(body): Json<Value>| async move {
                let mut m = m.lock().unwrap();
                let id = Uuid::new_v4().to_string();
                m.outcomes.insert(id.clone(), "GODKJENT");
                m.submitted.push(body);
                let answer = if m.garbled {
                    "<html>".to_string()
                } else {
                    json!({ "innsendingId": id }).to_string()
                };
                (StatusCode::CREATED, answer)
            }),
        )
        .route(
            "/v1/inntektsmelding/{id}",
            get(|State(m): State<Mock>, Path(id): Path<String>| async move {
                let m = m.lock().unwrap();
                Json(json!({
                    "id": id, "navReferanseId": NAV_REF, "status": m.outcomes[&id]
                }))
            }),
        )
        .route(
            "/api/rapport/v1",
            post(|State(m): State<Mock>, Json(body): Json<Value>| async move {
                let mut m = m.lock().unwrap();
                let after = body["etterId"].as_i64().unwrap_or(0);
                m.searched.push(body);
                Json(Value::Array(
                    m.reports
                        .iter()
                        .filter(|(r, _)| r["id"].as_i64().unwrap() > after)
                        .map(|(r, _)| r.clone())
                        .collect(),
                ))
            }),
        )
        .route(
            "/api/rapport/v1/{id}/innhold",
            get(|State(m): State<Mock>, Path(id): Path<i64>| async move {
                let m = m.lock().unwrap();
                m.reports
                    .iter()
                    .find(|(r, _)| r["id"] == id)
                    .map(|(_, csv)| csv.clone())
                    .unwrap()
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
async fn a_forespoersel_is_fetched_answered_and_corrected() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let valid = || {
        std::iter::repeat_with(unique_orgnumber)
            .find(|n| regnmed_core::orgnumber::is_valid(n))
            .unwrap()
    };
    let (orgnumber, unit) = (valid(), valid());
    let company = regnmed_db::create_company(&state.pool, &orgnumber, "Sykepenger AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    let mut tokens = Vec::new();
    for role in ["admin", "revisor", "lonn"] {
        let sub = format!("{role}|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(role), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, role)
            .await
            .unwrap();
        tokens.push(idp.token(&sub, role));
    }
    let (admin, auditor, payroll) = (&tokens[0], &tokens[1], &tokens[2]);
    let base = format!("/companies/{company}");
    let list = format!("{base}/payroll/sick-pay");
    let fetch = format!("{list}/fetch");

    for (nin, name, unit) in [
        (SICK, "Stor Dregg", Some(unit.as_str())),
        ("26829398612", "Uten Virksomhet", None),
    ] {
        let (code, body) = call(
            &state,
            admin,
            "POST",
            &format!("{base}/employees"),
            json!({"fodselsnummer": nin, "navn": name, "ansatt_fra": "2025-01-01",
                   "manedslonn_ore": 4_000_000, "trekk_type": "prosent",
                   "trekk_prosent_bp": 3500, "virksomhet_orgnr": unit}),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{body}");
    }

    // Without the rail the page says so, and names who Nav cannot ask about.
    let (code, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["satt_opp"], false);
    assert_eq!(body["uten_underenhet"][0]["navn"], "Uten Virksomhet");
    let (code, body) = call(&state, admin, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("ikke satt opp"),
        "{body}"
    );

    let (mock, nav) = mock_nav().await;
    nav.lock().unwrap().unit = unit.clone();
    nav.lock().unwrap().status = "AKTIV";
    // The settlement API is opt-in (NAV_SETTLEMENT_API_URL); it is turned
    // on below, where the reports are tested.
    let rail = |settlement: bool| {
        let tokens = |scopes: &str| {
            regnmed_gov::maskinporten::TokenProvider::new(
                regnmed_gov::maskinporten::MaskinportenConfig {
                    token_endpoint: format!("{mock}/token"),
                    audience: "https://test.maskinporten.no/".into(),
                    client_id: "regnmed-test".into(),
                    encoding_key: idp.encoding_key.clone(),
                    kid: None,
                    scopes: scopes.into(),
                },
            )
        };
        Some(Arc::new(regnmed_db::sick_pay::Rail {
            tokens: tokens(regnmed_gov::sick_pay::SCOPES),
            client: regnmed_gov::sick_pay::SickPayClient::new(mock.clone()),
            settlement: settlement.then(|| regnmed_db::nav_settlement::Settlement {
                tokens: tokens(regnmed_gov::nav_settlement::SCOPES),
                client: regnmed_gov::nav_settlement::SettlementClient::new(mock.clone()),
            }),
        }))
    };
    state.sick_pay = rail(false);

    // A revisor reads payroll, but not who is sick.
    for (method, uri) in [("GET", &list), ("POST", &fetch)] {
        let (code, _) = call(&state, auditor, method, uri, Value::Null).await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{method} {uri}");
    }
    // A call on the company's behalf needs the terms accepted.
    let (code, body) = call(&state, admin, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("kundevilkår"),
        "{body}"
    );
    assert!(nav.lock().unwrap().asked_for.is_empty());
    let (code, body) = call(
        &state,
        admin,
        "POST",
        &format!("{base}/terms/accept"),
        json!({ "versjon": *regnmed_api::terms::VERSION }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");

    // The lønn role fetches: one call per underenhet, stored once.
    for new in [1, 0] {
        let (code, body) = call(&state, payroll, "POST", &fetch, Value::Null).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(
            (body["antall"].as_u64(), body["nye"].as_u64()),
            (Some(1), Some(new))
        );
    }
    assert_eq!(
        nav.lock().unwrap().asked_for,
        vec![unit.clone(), unit.clone()]
    );
    assert_eq!(
        nav.lock().unwrap().bearer.as_deref(),
        Some("Bearer nav-token")
    );
    let scheduled: bool = sqlx::query_scalar(
        "select exists (select 1 from schedule where company_id = $1 and kind = 'sick_pay_fetch')",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert!(scheduled);

    let (code, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let request = &body["forespoersler"][0];
    assert_eq!(request["status"], "AKTIV");
    assert_eq!(request["ansatt"]["navn"], "Stor Dregg");
    assert!(!body.to_string().contains(SICK), "{body}");

    // The suggestion: 2 days of egenmelding, 2 days at work, then the
    // sykmelding's first 14 -- 16 in all.
    let draft = format!("{list}/{NAV_REF}/draft");
    let (code, body) = call(&state, payroll, "GET", &draft, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body["agp_forslag"],
        json!([{"fom": "2026-10-01", "tom": "2026-10-02"}, {"fom": "2026-10-05", "tom": "2026-10-18"}])
    );
    assert_eq!(body["nav"]["gjennomsnitt_ore"], 4_000_000);
    assert_eq!(body["refusjon_forslag_ore"], 4_000_000);
    assert!(!body.to_string().contains(SICK), "{body}");

    let submit = format!("{list}/{NAV_REF}/submit");
    let answer = json!({
        "agp": [{"fom": "2026-10-01", "tom": "2026-10-02"}, {"fom": "2026-10-05", "tom": "2026-10-18"}],
        "inntekt_ore": 4_000_000,
        "refusjon": {"beloep_per_maaned_ore": 4_000_000}
    });
    // Nav needs the employer's phone, and a revisor may not send.
    let (code, body) = call(&state, payroll, "POST", &submit, answer.clone()).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("telefonnummer"),
        "{body}"
    );
    let (code, _) = call(&state, auditor, "POST", &submit, answer.clone()).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let settings = format!("{base}/settings");
    let (code, _) = call(&state, admin, "PUT", &settings, json!({"telefon": "1234"})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, body) = call(
        &state,
        admin,
        "PUT",
        &settings,
        json!({"telefon": "22 22 22 22"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (_, body) = call(&state, admin, "GET", &settings, Value::Null).await;
    assert_eq!(body["telefon"], "22222222");
    assert_eq!(body["name"], "Sykepenger AS");

    // Nav's own rules refuse before Nav sees anything.
    let mut too_much = answer.clone();
    too_much["refusjon"]["beloep_per_maaned_ore"] = json!(4_000_001);
    let (code, body) = call(&state, payroll, "POST", &submit, too_much).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("høyere enn"),
        "{body}"
    );
    assert!(nav.lock().unwrap().submitted.is_empty());

    let (code, body) = call(&state, payroll, "POST", &submit, answer.clone()).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let first: Uuid = body["innsending"].as_str().unwrap().parse().unwrap();
    let sent = nav.lock().unwrap().submitted[0].clone();
    assert_eq!(sent["aarsakInnsending"], "Ny");
    assert_eq!(sent["arbeidsgiverTlf"], "22222222");
    assert_eq!(sent["sykmeldtFnr"], SICK);
    assert_eq!(sent["inntekt"]["beloep"], 40000.0);
    // Not a second one while Nav has not answered the first.
    let (code, body) = call(&state, payroll, "POST", &submit, answer.clone()).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("ikke svart"),
        "{body}"
    );
    let (code, body) = call(
        &state,
        payroll,
        "POST",
        &format!("{list}/submissions/{first}/status"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "GODKJENT");

    // Nav marks it answered; the next fetch stores that, and a correction
    // goes as Endring.
    nav.lock().unwrap().status = "BESVART";
    let (code, body) = call(&state, payroll, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["nye"], 1);
    let (code, body) = call(&state, payroll, "POST", &submit, answer.clone()).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let second = body["innsending"].as_str().unwrap().to_string();
    assert_eq!(
        nav.lock().unwrap().submitted[1]["aarsakInnsending"],
        "Endring"
    );
    let (_, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    let request = &body["forespoersler"][0];
    assert_eq!(request["status"], "BESVART");
    assert_eq!(request["innsendinger"].as_array().unwrap().len(), 2);

    // Nav extends the sykmelding without changing the status: a new
    // version all the same, and the draft shows Nav's periods now.
    nav.lock().unwrap().extended = true;
    let (code, body) = call(&state, payroll, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["nye"], 1);
    let (_, body) = call(&state, payroll, "GET", &draft, Value::Null).await;
    assert_eq!(body["sykmeldt"][0]["tom"], "2026-11-15", "{body}");

    // Another company's submission, or none, is a 404, never a status.
    let (code, body) = call(
        &state,
        payroll,
        "POST",
        &format!("{list}/submissions/{}/status", Uuid::new_v4()),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::NOT_FOUND, "{body}");
    let (code, body) = call(
        &state,
        payroll,
        "POST",
        &format!("{list}/submissions/{second}/status"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "GODKJENT");

    // The refund claim (#490): October from the first answer (weekdays
    // 10-19..10-30 after the arbeidsgiverperiode), November once the
    // extended sick leave is approved (11-02..11-13). 10 days each of
    // 40 000 kr × 12 / 260, on 1576 against 5800.
    let receivable = || async {
        sqlx::query_scalar::<_, i64>(
            "select coalesce(sum(e.amount_ore), 0)::bigint from entry e
               join account a on a.id = e.account_id
              where a.company_id = $1 and a.number = '1576'",
        )
        .bind(company)
        .fetch_one(&state.pool)
        .await
        .unwrap()
    };
    let (_, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    assert_eq!(body["refusjon"]["grunnlag"], "claim");
    assert_eq!(
        body["refusjon"]["krav"],
        json!([
            {"forespoersel": NAV_REF, "maaned": "2026-11-01", "krav_ore": 1_846_154},
            {"forespoersel": NAV_REF, "maaned": "2026-10-01", "krav_ore": 1_846_154},
        ])
    );
    assert_eq!(receivable().await, 2 * 1_846_154);

    // A correction that stops the refund from 11-09 books the difference
    // as a new voucher: November falls to 11-02..11-06.
    let mut stop = answer.clone();
    stop["refusjon"]["endringer"] = json!([{"beloep_ore": 0, "startdato": "2026-11-09"}]);
    let (code, body) = call(&state, payroll, "POST", &submit, stop).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let third = body["innsending"].as_str().unwrap().to_string();
    let (code, body) = call(
        &state,
        payroll,
        "POST",
        &format!("{list}/submissions/{third}/status"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "GODKJENT");
    assert_eq!(receivable().await, 1_846_154 + 923_077);
    let changed: Vec<(i64, String)> = sqlx::query_as(
        "select c.amount_ore, v.description from sick_pay_refund_claim c
           join voucher v on v.id = c.voucher_id
          where c.company_id = $1 order by c.created_at",
    )
    .bind(company)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(changed.len(), 3, "{changed:?}");
    assert_eq!(changed[2].0, 923_077 - 1_846_154);
    assert_eq!(changed[2].1, "Endret refusjonskrav sykepenger 11/2026");
    assert!(changed.iter().all(|(_, d)| !d.contains("Stor Dregg")));

    // Nav pays (#490): a settlement report with the sykepenger for
    // October and Stor Dregg's feriepenger. One voucher dated the payment
    // day: 1920 the sum, 1576 the sykepenger, 5800 the rest. Whatever the
    // payment and the estimate differ by stays visible on 1576.
    let balance = |account: &'static str| {
        let pool = state.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "select coalesce(sum(e.amount_ore), 0)::bigint from entry e
                   join account a on a.id = e.account_id
                  where a.company_id = $1 and a.number = $2",
            )
            .bind(company)
            .bind(account)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    // Off until configured: no call to Nav, and no failure to report.
    let (_, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    assert_eq!(body["refusjon"]["oppgjor_satt_opp"], false);
    assert!(nav.lock().unwrap().searched.is_empty());
    state.sick_pay = rail(true);

    let refund_before = balance("5800").await;
    let line = |code: &str, ore: &str| {
        format!(
            "0220;{orgnumber};{unit};{code};{SICK};20261019;12345678901;STOR DREGG S\u{d8}RENSEN   ;20261031;{ore};0000000000 ;00000000"
        )
    };
    let latin1 = |text: String| -> Vec<u8> {
        text.chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap())
            .collect()
    };
    let csv = latin1(format!(
        "{}\r\n{}\r\n",
        line("4", "0002000000 "),
        line("H", "0000050000 ")
    ));
    // Report 76 was paid before the company used the rail (its first
    // booked claim is October's, dated 31.10): kept, never booked again.
    nav.lock().unwrap().reports.push((
        json!({"id": 76, "orgnr": orgnumber, "type": "ref-arbg", "datoValutert": "2026-09-01",
               "belop": "500.00", "opprettet": "2026-09-02T06:30:00Z", "arkivert": false}),
        latin1(format!("{}\r\n", line("4", "0000050000 "))),
    ));
    nav.lock().unwrap().reports.push((
        json!({"id": 77, "orgnr": orgnumber, "type": "ref-arbg", "datoValutert": "2026-12-01",
               "bankkonto": "12345678901", "belop": "20500.00",
               "opprettet": "2026-12-02T06:30:00Z", "arkivert": false}),
        csv.clone(),
    ));
    let (code, body) = call(&state, payroll, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        (&body["oppgjor"], &body["oppgjor_ikke_bokfort"]),
        (&json!(1), &json!(1)),
        "{body}"
    );
    assert_eq!(body["feilet"], json!([]), "{body}");
    assert_eq!(balance("1920").await, 2_050_000);
    assert_eq!(balance("1576").await, 1_846_154 + 923_077 - 2_000_000);
    assert_eq!(balance("5800").await, refund_before - 50_000);
    // The voucher's documentation names no one: who was paid sykepenger
    // is behind the sick-pay right.
    let (voucher_date, filename, content): (chrono::NaiveDate, String, Vec<u8>) = sqlx::query_as(
        "select v.voucher_date, a.filename, a.content
           from nav_settlement_report r join voucher v on v.id = r.voucher_id
           join attachment a on a.voucher_id = v.id
          where r.company_id = $1 and r.nav_id = 77",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(voucher_date.to_string(), "2026-12-01");
    assert_eq!(filename, "oppgjorsrapport-77.txt");
    let content = String::from_utf8(content).unwrap();
    assert!(
        content.contains("4 Sykepenger: 1 linje(r), 20000,00 kr"),
        "{content}"
    );
    assert!(
        !content.contains(SICK) && !content.contains("DREGG"),
        "{content}"
    );
    let (_, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    assert_eq!(body["refusjon"]["oppgjor_satt_opp"], true);
    // Claimed against paid for the person it is about: the rest is what
    // stands on 1576. The report from before the start does not count.
    assert_eq!(
        body["refusjon"]["per_ansatt"],
        json!([{"ansatt": "Stor Dregg", "ikke_fordelt": false,
                "krav_ore": 2_769_231, "betalt_ore": 2_000_000}])
    );
    assert_eq!(body["refusjon"]["saldo_ore"], 769_231);
    assert!(!body["refusjon"].to_string().contains(SICK), "{body}");
    let reports = &body["refusjon"]["oppgjor"];
    assert_eq!(
        reports[0],
        json!({"rapport": 77, "utbetalt": "2026-12-01", "belop_ore": 2_050_000,
               "mot_krav_ore": 2_000_000, "avgiftsfradrag_ore": 2_050_000,
               "bilag": reports[0]["bilag"],
               "ikke_bokfort": null, "avvist_fordi": null})
    );
    assert_eq!(reports[1]["ikke_bokfort"], "before_start");
    assert_eq!(reports[1]["bilag"], Value::Null);
    // The old system reported that month's avgift, so nothing comes off here.
    assert_eq!(reports[1]["avgiftsfradrag_ore"], 0);
    assert!(!body.to_string().contains(SICK), "{body}");
    // Nav's own file is there for the sick-pay right, logged, byte for
    // byte -- and not for a revisor.
    let report_uri = format!("{list}/settlements/77");
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .uri(&report_uri)
                .header("authorization", format!("Bearer {payroll}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), csv.as_slice());
    let (code, _) = call(&state, auditor, "GET", &report_uri, Value::Null).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let (code, _) = call(
        &state,
        payroll,
        "GET",
        &format!("{list}/settlements/9"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    // The next fetch asks only for newer reports, for this employer, and
    // books nothing twice.
    let (code, body) = call(&state, payroll, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["oppgjor"], 0, "{body}");
    let last = nav.lock().unwrap().searched.last().cloned().unwrap();
    assert_eq!(last["etterId"], 77);
    assert_eq!(last["orgnr"], orgnumber.as_str());
    assert_eq!(balance("1920").await, 2_050_000);

    // A report whose lines do not add up to what Nav says it paid is kept
    // and shown for a person to book by hand, and does not hold back the
    // reports after it.
    nav.lock().unwrap().reports.push((
        json!({"id": 78, "orgnr": orgnumber, "type": "ref-arbg", "datoValutert": "2027-01-04",
               "belop": "1.00", "opprettet": "2027-01-05T06:30:00Z", "arkivert": false}),
        latin1(format!("{}\r\n", line("4", "0000050000 "))),
    ));
    let (code, body) = call(&state, payroll, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["feilet"], json!([]), "{body}");
    assert_eq!(body["oppgjor_ikke_bokfort"], 1, "{body}");
    let (_, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    let refused = &body["refusjon"]["oppgjor"][0];
    assert_eq!(refused["ikke_bokfort"], "refused", "{body}");
    let reason = refused["avvist_fordi"].as_str().unwrap();
    assert!(reason.contains("Nav oppgir"), "{reason}");
    assert!(
        !reason.contains("DREGG") && !reason.contains(SICK),
        "{reason}"
    );
    assert_eq!(balance("1920").await, 2_050_000);

    // The basis is the regnskapsfører's choice, not a revisor's; with
    // 'payment' nothing more is booked.
    let basis = format!("{list}/refund-basis");
    let (code, _) = call(
        &state,
        auditor,
        "PUT",
        &basis,
        json!({"grunnlag": "payment"}),
    )
    .await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let (code, _) = call(
        &state,
        payroll,
        "PUT",
        &basis,
        json!({"grunnlag": "kanskje"}),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, body) = call(
        &state,
        payroll,
        "PUT",
        &basis,
        json!({"grunnlag": "payment"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");

    // On the payment basis, sykepenger settle what is still open on 1576
    // from before the switch (2 769 231 claimed, 2 000 000 paid), and only
    // the rest is income on 5800 -- not all of it twice.
    let refund_before = balance("5800").await;
    nav.lock().unwrap().reports.push((
        json!({"id": 79, "orgnr": orgnumber, "type": "ref-arbg", "datoValutert": "2027-02-01",
               "belop": "10000.00", "opprettet": "2027-02-02T06:30:00Z", "arkivert": false}),
        latin1(format!("{}\r\n", line("4", "0001000000 "))),
    ));
    let (code, body) = call(&state, payroll, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["oppgjor"], 1, "{body}");
    assert_eq!(balance("1576").await, 0);
    assert_eq!(balance("5800").await, refund_before - (1_000_000 - 769_231));
    assert_eq!(balance("1920").await, 3_050_000);

    // Back on the claim basis, Nav pays for someone regnmed has no claim
    // for. The balance is a sum; the comparison says who it belongs to, and
    // that the transition payment only lowered 1576 as a whole.
    let (code, body) = call(&state, payroll, "PUT", &basis, json!({"grunnlag": "claim"})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let other = "17912099997";
    nav.lock().unwrap().reports.push((
        json!({"id": 80, "orgnr": orgnumber, "type": "ref-arbg", "datoValutert": "2027-02-15",
               "belop": "1000.00", "opprettet": "2027-02-16T06:30:00Z", "arkivert": false}),
        latin1(format!(
            "{}\r\n",
            line("4", "0000100000 ").replace(SICK, other)
        )),
    ));
    let (code, body) = call(&state, payroll, "POST", &fetch, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (_, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    let refund = &body["refusjon"];
    assert_eq!(
        refund["per_ansatt"],
        json!([
            {"ansatt": null, "ikke_fordelt": false, "krav_ore": 0, "betalt_ore": 100_000},
            {"ansatt": "Stor Dregg", "ikke_fordelt": false,
             "krav_ore": 2_769_231, "betalt_ore": 2_000_000},
            {"ansatt": null, "ikke_fordelt": true, "krav_ore": 0, "betalt_ore": 769_231},
        ])
    );
    let left: i64 = refund["per_ansatt"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["krav_ore"].as_i64().unwrap() - e["betalt_ore"].as_i64().unwrap())
        .sum();
    assert_eq!(left, balance("1576").await);
    assert_eq!(refund["saldo_ore"], left);
    assert!(!refund.to_string().contains(other), "{refund}");

    // Nav takes it but the answer cannot be read: «ukjent», not «ikke
    // sendt», since Nav may have it.
    nav.lock().unwrap().garbled = true;
    let (code, body) = call(&state, payroll, "POST", &submit, answer.clone()).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("uvisst"), "{body}");
    nav.lock().unwrap().garbled = false;
    let (_, body) = call(&state, payroll, "GET", &list, Value::Null).await;
    assert_eq!(
        body["forespoersler"][0]["innsendinger"][0]["status"],
        "ukjent"
    );

    // A send still out (no answer recorded yet) blocks another: the
    // second of two clicks.
    sqlx::query(
        "insert into sick_pay_submission
             (id, company_id, nav_reference_id, kind, request, submitted_by, person_id)
         select $2, company_id, nav_reference_id, kind, request, submitted_by, person_id
           from sick_pay_submission where id = $1",
    )
    .bind(first)
    .bind(Uuid::now_v7())
    .execute(&state.pool)
    .await
    .unwrap();
    let sent = nav.lock().unwrap().submitted.len();
    let (code, body) = call(&state, payroll, "POST", &submit, answer).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("ikke svart"),
        "{body}"
    );
    assert_eq!(nav.lock().unwrap().submitted.len(), sent);

    // The §7.1 register shows THAT regnmed called Nav, readable by a
    // revisor, and never who is sick.
    let (code, register) = call(
        &state,
        auditor,
        "GET",
        &format!("{base}/authority-calls"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{register}");
    let text = register.to_string();
    assert_eq!(text.matches("\"inntektsmelding\"").count(), 5, "{text}");
    assert_eq!(
        text.matches("\"sykepenger-foresporsler\"").count(),
        9,
        "{text}"
    );
    // Each fetch after the settlement API was turned on asked Nav for reports.
    assert_eq!(text.matches("\"oppgjorsrapport\"").count(), 5, "{text}");
    // Two drafts asked for Nav's income; four statuses were asked for,
    // one by the fetch that found the Endring still MOTTATT.
    assert_eq!(text.matches("\"sykepenger-oppslag\"").count(), 6, "{text}");
    assert!(
        !text.contains("Stor Dregg") && !text.contains(SICK),
        "{text}"
    );

    // Every read of the stored forespørsler is logged.
    let reads: i64 =
        sqlx::query_scalar("select count(*) from sick_pay_access_log where company_id = $1")
            .bind(company)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(
        reads, 12,
        "nine lists, two drafts and one settlement report"
    );
}
