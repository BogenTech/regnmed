//! Sending the a-melding through the API (docs/lonn.md, «Innsendingssporet»),
//! against a mock of Skatteetaten shaped like the real test environment.
//!
//! What must not break: a failed send is retried with the SAME body and
//! idempotency key; a delivered run is not sent a second time unless as a
//! replacement; the feedback is stored; and only LONN_KJOR may send.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use regnmed_api::{AmeldingRail, AppState, router};

#[derive(Default)]
struct Skatteetaten {
    fail_next: bool,
    /// (idempotencyKey, body) per call that reached the API.
    calls: Vec<(String, serde_json::Value)>,
    /// Bodies of Altinn Events subscriptions created; the n-th gets id 42 + n.
    subscriptions: Vec<serde_json::Value>,
    /// Subscription ids Altinn no longer has (GET answers 404).
    lost: Vec<i64>,
    /// Times the tilbakemelding itself was fetched.
    feedback_fetches: usize,
    /// The next tilbakemelding, when a test needs a specific one.
    next_feedback: Option<serde_json::Value>,
    /// Unique per mock, as real dialog ids are: the test database is
    /// shared, and a fixed id would match other tests' submissions.
    dialog_id: String,
}

async fn mock_skatteetaten() -> (String, Arc<Mutex<Skatteetaten>>) {
    let seen = Arc::new(Mutex::new(Skatteetaten {
        dialog_id: Uuid::new_v4().to_string(),
        ..Default::default()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let feedback = format!("{base}/tb/v1/forsendelser/t-info");
    let app = Router::new()
        .route(
            "/token",
            post(|| async { Json(serde_json::json!({"access_token": "t", "expires_in": 120})) }),
        )
        .route(
            "/v1/innsending/{period}/{org}",
            post(
                |State(seen): State<Arc<Mutex<Skatteetaten>>>,
                 Path((_period, _org)): Path<(String, String)>,
                 headers: HeaderMap,
                 Json(body): Json<serde_json::Value>| async move {
                    let mut s = seen.lock().unwrap();
                    if std::mem::take(&mut s.fail_next) {
                        return (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({})));
                    }
                    let melding = body["leveranse"]["meldingsId"].clone();
                    s.calls
                        .push((headers["idempotencyKey"].to_str().unwrap().into(), body));
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "dialogId": s.dialog_id, "forsendelseId": "t-sub", "meldingsId": melding
                        })),
                    )
                },
            ),
        )
        .route(
            "/dp/enduser/dialogs/{id}",
            get(move || {
                let feedback = feedback.clone();
                async move {
                    Json(serde_json::json!({"transmissions": [{
                        "type": "Information", "relatedTransmissionId": "t-sub",
                        "attachments": [{"urls": [{"url": feedback, "consumerType": "Api"}]}]
                    }]}))
                }
            }),
        )
        .route(
            "/authentication/api/v1/exchange/maskinporten",
            get(|| async { "\"altinn-token\"" }),
        )
        .route(
            "/events/api/v1/subscriptions",
            post(
                |State(seen): State<Arc<Mutex<Skatteetaten>>>,
                 headers: HeaderMap,
                 Json(body): Json<serde_json::Value>| async move {
                    // The Events API takes the exchanged token only.
                    assert_eq!(headers["authorization"], "Bearer altinn-token");
                    let end_point = body["endPoint"].clone();
                    let mut s = seen.lock().unwrap();
                    s.subscriptions.push(body);
                    let id = 41 + s.subscriptions.len() as i64;
                    (
                        StatusCode::CREATED,
                        Json(serde_json::json!({"id": id, "endPoint": end_point, "validated": false})),
                    )
                },
            ),
        )
        .route(
            "/events/api/v1/subscriptions/{id}",
            get(
                |State(seen): State<Arc<Mutex<Skatteetaten>>>,
                 Path(id): Path<i64>| async move {
                    let s = seen.lock().unwrap();
                    if s.lost.contains(&id) || id < 42 || id > 41 + s.subscriptions.len() as i64 {
                        return Err(StatusCode::NOT_FOUND);
                    }
                    Ok(Json(serde_json::json!({
                        "id": id, "endPoint": "https://regnmed.test/webhooks/altinn", "validated": true
                    })))
                },
            ),
        )
        .route(
            "/tb/v1/forsendelser/t-info",
            get(|State(seen): State<Arc<Mutex<Skatteetaten>>>| async move {
                let mut s = seen.lock().unwrap();
                s.feedback_fetches += 1;
                if let Some(feedback) = s.next_feedback.take() {
                    return Json(feedback);
                }
                let melding = s.calls[0].1["leveranse"]["meldingsId"].clone();
                Json(serde_json::json!({"mottak": [{"mottattLeveranse": [
                    {"meldingsId": melding, "mottakstatus": "mottatt", "avvik": []}
                ]}]}))
            }),
        )
        .with_state(seen.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, seen)
}

async fn call(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: &str,
) -> (StatusCode, serde_json::Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let code = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        code,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

struct Fixture {
    state: AppState,
    skatteetaten: Arc<Mutex<Skatteetaten>>,
    orgnumber: String,
    /// `/companies/{c}/payroll/{run}/amelding/submissions`
    submissions: String,
    admin: String,
    auditor: String,
}

/// A company with a MOD11-valid number, one complete employee and a March
/// run, wired to the mock Skatteetaten.
async fn setup(events_endpoint: Option<&str>) -> Option<Fixture> {
    let idp = TestIdp::new();
    let mut state = test_state(&idp).await?;
    let (base, skatteetaten) = mock_skatteetaten().await;
    state.amelding = Some(Arc::new(AmeldingRail {
        tokens: regnmed_gov::maskinporten::TokenProvider::new(
            regnmed_gov::maskinporten::MaskinportenConfig {
                token_endpoint: format!("{base}/token"),
                audience: "https://test.maskinporten.no/".into(),
                client_id: "regnmed-test".into(),
                encoding_key: idp.encoding_key.clone(),
                kid: None,
                scopes: regnmed_gov::amelding::SCOPES.into(),
            },
        ),
        client: regnmed_gov::amelding::AmeldingClient::new(base.clone(), format!("{base}/dp")),
        events: regnmed_gov::altinn_events::EventsClient::new(base.clone()),
        events_endpoint: events_endpoint.map(str::to_string),
    }));

    // A real company has a MOD11-valid number; the systembruker token needs one.
    let orgnumber = std::iter::repeat_with(unique_orgnumber)
        .find(|n| regnmed_core::orgnumber::is_valid(n))
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &orgnumber, "Innsendingstest AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("5000", "Lønn"),
        ("5090", "Feriepenger"),
        ("5400", "Arbeidsgiveravgift"),
        ("2600", "Forskuddstrekk"),
        ("2770", "Skyldig arbeidsgiveravgift"),
        ("2930", "Skyldig lønn"),
        ("2940", "Skyldige feriepenger"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let mut tokens = Vec::new();
    for role in ["admin", "revisor"] {
        let sub = format!("{role}|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(role), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, role)
            .await
            .unwrap();
        tokens.push(idp.token(&sub, role));
    }
    let admin = &tokens[0];
    // Filing on the company's behalf needs its acceptance of the terms.
    let (code, accepted) = call(
        &state,
        "POST",
        &format!("/companies/{company}/terms/accept"),
        admin,
        &serde_json::json!({ "versjon": *regnmed_api::terms::VERSION }).to_string(),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{accepted}");

    // 40 000 kr at 35 % and sone I: whole kroner throughout.
    let (code, created) = call(
        &state,
        "POST",
        &format!("/companies/{company}/employees"),
        admin,
        r#"{"fodselsnummer":"26829398612","navn":"Kari Utvikler","ansatt_fra":"2026-01-01",
            "manedslonn_ore":4000000,"trekk_type":"prosent","trekk_prosent_bp":3500,
            "virksomhet_orgnr":"974760673","yrkeskode":"2512101","stillingsprosent_bp":10000,
            "timer_per_uke_hundredeler":3750,"arbeidstidsordning":"ikkeSkift",
            "ansettelsesform":"fast","siste_lonnsendring":"2026-01-01"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{created}");
    let employee: Uuid = created["employee_id"].as_str().unwrap().parse().unwrap();
    let run = regnmed_db::payroll::run_payroll(
        &state.pool,
        company,
        2026,
        3,
        chrono::NaiveDate::from_ymd_opt(2026, 3, 25).unwrap(),
        "I",
        &[regnmed_db::payroll::PayrollEntry {
            employee_id: employee,
            gross_ore: None,
            holiday_pay_ore: 0,
            holiday_pay_supplement_ore: None,
            from_timesheet: false,
            holiday_pay_exempt: false,
            settle_holiday_pay: false,
        }],
        "Test",
    )
    .await
    .unwrap();
    let submissions = format!(
        "/companies/{company}/payroll/{}/amelding/submissions",
        run.id
    );

    Some(Fixture {
        state,
        skatteetaten,
        orgnumber,
        submissions,
        admin: tokens[0].clone(),
        auditor: tokens[1].clone(),
    })
}

#[tokio::test]
async fn a_stated_over_60_supplement_is_withheld_through_the_api() {
    let Some(Fixture {
        state,
        submissions,
        admin,
        ..
    }) = setup(None).await
    else {
        return;
    };
    let company: Uuid = submissions.split('/').nth(2).unwrap().parse().unwrap();
    let employee = regnmed_db::payroll::list_ansatte(&state.pool, company)
        .await
        .unwrap()[0]
        .id;
    let body = serde_json::json!({
        "ar": 2026, "maned": 4, "utbetalt_dato": "2026-04-25", "sone": "I",
        "linjer": [{
            "employee_id": employee,
            "feriepenger_ore": 1_000_000,
            "holiday_pay_supplement_ore": 200_000,
        }],
    });
    let (code, preview) = call(
        &state,
        "POST",
        &format!("/companies/{company}/payroll?preview=true"),
        &admin,
        &body.to_string(),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{preview}");
    // 35 % of 40 000 kr pay + the 2 000 kr supplement.
    assert_eq!(preview["linjer"][0]["forskuddstrekk_ore"], 1_470_000);
}

#[tokio::test]
async fn the_api_honours_the_exempt_mark_on_a_leaving_payout() {
    let Some(f) = setup(None).await else { return };
    let company = f.submissions.split('/').nth(2).unwrap();
    let (code, listed) = call(
        &f.state,
        "GET",
        &format!("/companies/{company}/employees"),
        &f.admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{listed}");
    let employee = listed["ansatte"][0]["id"].as_str().unwrap();
    let (code, ended) = call(
        &f.state,
        "PUT",
        &format!("/companies/{company}/employees/{employee}/end"),
        &f.admin,
        r#"{"ansatt_til":"2026-04-30","sluttarsak":"arbeidstakerHarSagtOppSelv"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{ended}");

    // March and April each accrue 4 080 kr, all paid out in the earning year.
    let preview = |exempt: bool| {
        serde_json::json!({
            "ar": 2026, "maned": 4, "utbetalt_dato": "2026-04-25", "sone": "I",
            "linjer": [{
                "employee_id": employee,
                "feriepenger_ore": 816_000,
                "feriepenger_trekkfri": exempt,
            }],
        })
        .to_string()
    };
    let uri = format!("/companies/{company}/payroll?preview=true");
    let (code, withheld) = call(&f.state, "POST", &uri, &f.admin, &preview(false)).await;
    assert_eq!(code, StatusCode::OK, "{withheld}");
    assert_eq!(withheld["linjer"][0]["forskuddstrekk_ore"], 1_685_600);
    assert_eq!(withheld["linjer"][0]["feriepenger_trekkfri"], false);

    let (code, exempt) = call(&f.state, "POST", &uri, &f.admin, &preview(true)).await;
    assert_eq!(code, StatusCode::OK, "{exempt}");
    assert_eq!(exempt["linjer"][0]["forskuddstrekk_ore"], 1_400_000);
    assert_eq!(exempt["linjer"][0]["feriepenger_trekkfri"], true);
}

#[tokio::test]
async fn an_amelding_is_sent_once_retried_unchanged_and_its_feedback_stored() {
    let Some(Fixture {
        state,
        skatteetaten,
        submissions,
        admin,
        auditor,
        ..
    }) = setup(None).await
    else {
        return;
    };
    let (admin, auditor) = (&admin, &auditor);

    // Only LONN_KJOR sends; the revisor may read the record.
    let (code, _) = call(&state, "POST", &submissions, auditor, "{}").await;
    assert_eq!(code, StatusCode::FORBIDDEN);

    // Skatteetaten is down: refused, recorded, nothing counted.
    skatteetaten.lock().unwrap().fail_next = true;
    let (code, failed) = call(&state, "POST", &submissions, admin, "{}").await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{failed}");
    assert!(
        failed["error"].as_str().unwrap().contains("sendes uendret"),
        "{failed}"
    );
    let (_, listed) = call(&state, "GET", &submissions, auditor, "").await;
    assert_eq!(listed["innsendinger"][0]["status"], "ikke_levert");
    assert!(
        listed["innsendinger"][0]["siste_feil"]
            .as_str()
            .unwrap()
            .contains("503")
    );

    // The retry is the SAME melding: one submission, delivered.
    let (code, sent) = call(&state, "POST", &submissions, admin, "{}").await;
    assert_eq!(code, StatusCode::OK, "{sent}");
    assert_eq!(sent["status"], "levert");
    assert_eq!(sent["id"], listed["innsendinger"][0]["id"]);
    {
        let s = skatteetaten.lock().unwrap();
        assert_eq!(s.calls.len(), 1);
        assert_eq!(s.calls[0].1["leveranse"]["meldingsId"], sent["melding_id"]);
    }

    // A second plain send would ADD to the month: refused.
    let (code, again) = call(&state, "POST", &submissions, admin, "{}").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        again["error"].as_str().unwrap().contains("allerede levert"),
        "{again}"
    );

    // Feedback: fetched, stored, this melding's verdict surfaced.
    let (code, fed) = call(
        &state,
        "POST",
        &format!("{submissions}/{}/feedback", sent["id"].as_str().unwrap()),
        admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{fed}");
    assert_eq!(fed["status"], "tilbakemelding");
    assert_eq!(fed["tilbakemelding"]["mottakstatus"], "mottatt");
    assert_eq!(fed["tilbakemelding"]["avvik"], serde_json::json!([]));

    // A replacement: a new melding pointing at the first, new key.
    let (code, replaced) = call(&state, "POST", &submissions, admin, r#"{"erstatt":true}"#).await;
    assert_eq!(code, StatusCode::OK, "{replaced}");
    assert_eq!(replaced["erstatter_melding_id"], sent["melding_id"]);
    let s = skatteetaten.lock().unwrap();
    assert_eq!(s.calls.len(), 2);
    assert_ne!(
        s.calls[0].0, s.calls[1].0,
        "a replacement has its own idempotency key"
    );
    assert_eq!(
        s.calls[1].1["leveranse"]["erstatterMeldingsId"],
        sent["melding_id"]
    );
}

/// A month WITHOUT a payroll run (F108): previewed, sent and answered
/// through `/payroll/months/{yyyy-mm}/amelding`, with the arbeidsforhold
/// alone. A month that has a run is the run's to report.
#[tokio::test]
async fn a_month_without_a_run_is_sent_with_the_arbeidsforhold_alone() {
    let Some(Fixture {
        state,
        skatteetaten,
        submissions,
        admin,
        auditor,
        ..
    }) = setup(None).await
    else {
        return;
    };
    let (admin, auditor) = (&admin, &auditor);
    let company = submissions.split('/').nth(2).unwrap();
    let april = format!("/companies/{company}/payroll/months/2026-04/amelding");

    let (code, preview) = call(&state, "GET", &april, admin, "").await;
    assert_eq!(code, StatusCode::OK, "{preview}");
    assert_eq!(preview["leverbar"], true, "{preview}");
    assert_eq!(preview["kalendermaaned"], "2026-04");
    assert_eq!(preview["inntektsmottakere"], 1);
    assert_eq!(preview["arbeidsgiveravgift_ore"], 0);

    for (month, expected) in [("2026-13", "ugyldig måned"), ("2026-3", "ugyldig måned")] {
        let uri = format!("/companies/{company}/payroll/months/{month}/amelding");
        let (code, body) = call(&state, "GET", &uri, admin, "").await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{month}");
        assert!(body["error"].as_str().unwrap().contains(expected), "{body}");
    }
    // March has a run: its melding reports the month.
    let march = format!("/companies/{company}/payroll/months/2026-03/amelding");
    let (code, body) = call(&state, "GET", &march, admin, "").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("rapporterer allerede 03/2026 — send a-meldingen fra den"),
        "{body}"
    );

    let (code, _) = call(
        &state,
        "POST",
        &format!("{april}/submissions"),
        auditor,
        "{}",
    )
    .await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let (code, sent) = call(&state, "POST", &format!("{april}/submissions"), admin, "{}").await;
    assert_eq!(code, StatusCode::OK, "{sent}");
    assert_eq!(
        (&sent["status"], &sent["periode"]),
        (&"levert".into(), &"2026-04".into())
    );
    {
        let s = skatteetaten.lock().unwrap();
        let leveranse = &s.calls[0].1["leveranse"];
        assert_eq!(leveranse["kalendermaaned"], "2026-04");
        let body = leveranse.to_string();
        assert!(body.contains("arbeidsforholdId"), "{body}");
        assert!(!body.contains("loennsutbetalingsdato"), "{body}");
        assert!(!body.contains("\"inntekt\""), "{body}");
    }
    let (_, listed) = call(&state, "GET", &format!("{april}/submissions"), auditor, "").await;
    assert_eq!(listed["innsendinger"].as_array().unwrap().len(), 1);
    // The run's submissions are not the month's.
    let (_, runs) = call(&state, "GET", &submissions, auditor, "").await;
    assert_eq!(runs["innsendinger"], serde_json::json!([]));

    let (code, fed) = call(
        &state,
        "POST",
        &format!(
            "{april}/submissions/{}/feedback",
            sent["id"].as_str().unwrap()
        ),
        admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{fed}");
    assert_eq!(fed["tilbakemelding"]["mottakstatus"], "mottatt");
}

/// Found against Skatteetaten's test environment: a melding for one month
/// can put an avvik on ANOTHER month, and the delivery there still says
/// `mottatt` with no avvik of its own. The month's standing is what counts,
/// and the newest submission decides it however late an answer is fetched.
/// The pension agreement and the premium through the API (#46): read with
/// LONN_LES, written only by who may register and run payroll, and shown in
/// the a-melding they change.
#[tokio::test]
async fn pension_is_registered_by_payroll_and_reaches_the_amelding() {
    let Some(f) = setup(None).await else { return };
    let run = f.submissions.trim_end_matches("/amelding/submissions");
    let base = format!("{}/pension", run.rsplit_once('/').unwrap().0);
    let agreement =
        r#"{"leverandor_id":"953748886","leverandor":"Pensjon 1","fra":"2026-01-01"}"#.to_string();
    let premium = r#"{"betalt":"2026-03-10","belop_ore":100000,"notat":"Faktura 7"}"#.to_string();
    let some = Uuid::new_v4();
    // The auditor reads payroll and changes nothing.
    let end = r#"{"til":"2026-12-31"}"#.to_string();
    let empty = String::new();
    for (method, uri, body) in [
        ("POST", format!("{base}/agreements"), &agreement),
        ("PUT", format!("{base}/agreements/{some}"), &end),
        ("DELETE", format!("{base}/agreements/{some}"), &empty),
        ("POST", format!("{base}/premiums"), &premium),
        ("POST", format!("{base}/premiums/{some}/cancel"), &empty),
    ] {
        let (code, _) = call(&f.state, method, &uri, &f.auditor, body).await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{method} {uri}");
    }
    let (code, shown) = call(&f.state, "GET", &base, &f.auditor, "").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(shown["plikt"]["ser_ut_til"], true, "{shown}");
    assert_eq!(shown["avtaler"], serde_json::json!([]));

    let post = async |path: &str, body: &str| {
        call(&f.state, "POST", &format!("{base}{path}"), &f.admin, body).await
    };
    let (code, refused) = post("/premiums", &premium).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{refused}");
    let (code, added) = post("/agreements", &agreement).await;
    assert_eq!(code, StatusCode::OK, "{added}");
    let (code, paid) = post("/premiums", &premium).await;
    assert_eq!(code, StatusCode::OK, "{paid}");
    // 14,1 % of 1 000 kr.
    assert_eq!(paid["arbeidsgiveravgift_ore"], 14_100);
    let (_, draft) = call(&f.state, "GET", &format!("{run}/amelding"), &f.admin, "").await;
    assert_eq!(draft["leverbar"], true, "{draft}");
    assert_eq!(draft["pensjonspremie_ore"], 100_000);
    assert_eq!(
        draft["pensjonsinnretninger"],
        serde_json::json!(["953748886"])
    );

    // Another company's ids are not reachable through this one.
    let other = setup(None).await.unwrap();
    let other_base = other
        .submissions
        .rsplit_once("/payroll/")
        .map(|(company, _)| format!("{company}/payroll/pension"))
        .unwrap();
    let id = |v: &serde_json::Value| v["id"].as_str().unwrap().to_string();
    for uri in [
        format!("{other_base}/agreements/{}", id(&added)),
        format!("{other_base}/premiums/{}/cancel", id(&paid)),
    ] {
        let method = if uri.ends_with("cancel") {
            "POST"
        } else {
            "DELETE"
        };
        let (code, _) = call(&other.state, method, &uri, &other.admin, "").await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{uri}");
    }

    let (code, back) = post(&format!("/premiums/{}/cancel", id(&paid)), "").await;
    assert_eq!(code, StatusCode::OK, "{back}");
    assert_eq!(back["arbeidsgiveravgift_ore"], -14_100);
    let own = format!("{base}/agreements/{}", id(&added));
    let (code, _) = call(&f.state, "PUT", &own, &f.admin, &end).await;
    assert_eq!(code, StatusCode::OK);
    let (_, shown) = call(&f.state, "GET", &base, &f.admin, "").await;
    assert_eq!(shown["avtaler"][0]["til"], "2026-12-31");
    assert_eq!(shown["premier"][0]["annullert"], true);
    let (code, _) = call(&f.state, "DELETE", &own, &f.admin, "").await;
    assert_eq!(code, StatusCode::OK);
}

#[tokio::test]
async fn an_avvik_on_another_month_is_shown_until_a_replacement_clears_it() {
    let Some(f) = setup(None).await else {
        return;
    };
    let (state, admin) = (&f.state, &f.admin);
    let company = f.submissions.split('/').nth(2).unwrap();
    let april = format!("/companies/{company}/payroll/months/2026-04/amelding/submissions");
    let employment = Uuid::new_v4().to_string();
    let clean = |month: &str| {
        serde_json::json!({
            "kalendermaaned": month,
            "mottattPeriode": {"avvik": [], "virksomhet": []},
        })
    };
    let missing = serde_json::json!({
        "kalendermaaned": "2026-03",
        "mottattPeriode": {"avvik": [], "virksomhet": [{"avvik": [], "inntektsmottaker": [{
            "avvik": [],
            "norskIdentifikator": "26829398612",
            "arbeidsforhold": [{"arbeidsforholdId": employment, "avvik": [{
                "id": "MAGNET_EDAG-108",
                "navn": "Opplysninger om arbeidsforhold mangler.",
                "detaljer": "Arbeidsforhold for 26829398612 må rapporteres hver måned.",
                "alvorlighetsgrad": "oeyeblikkelig",
            }]}],
        }]}]},
    });
    let answer = |uri: String, body: serde_json::Value| {
        f.skatteetaten.lock().unwrap().next_feedback = Some(body);
        async move {
            let (code, fed) = call(state, "POST", &uri, admin, "").await;
            assert_eq!(code, StatusCode::OK, "{fed}");
        }
    };
    let id = |sent: &serde_json::Value| sent["id"].as_str().unwrap().to_string();
    let march_avvik = || async {
        let (_, listed) = call(state, "GET", &f.submissions, admin, "").await;
        let months = listed["amelding_maaneder"].as_array().unwrap().clone();
        months.iter().find(|m| m["periode"] == "2026-03").unwrap()["avvik"]
            .as_array()
            .unwrap()
            .clone()
    };

    let (_, march) = call(state, "POST", &f.submissions, admin, "{}").await;
    answer(
        format!("{}/{}/feedback", f.submissions, id(&march)),
        serde_json::json!({"mottak": [clean("2026-03")]}),
    )
    .await;
    assert_eq!(march_avvik().await, Vec::<serde_json::Value>::new());

    // April's answer puts an avvik on March; March's delivery stays clean.
    let (_, first_april) = call(state, "POST", &april, admin, "{}").await;
    answer(
        format!("{april}/{}/feedback", id(&first_april)),
        serde_json::json!({"mottak": [clean("2026-04"), missing.clone()]}),
    )
    .await;
    let avvik = march_avvik().await;
    assert_eq!(avvik.len(), 1, "{avvik:?}");
    assert_eq!(avvik[0]["id"], "MAGNET_EDAG-108");
    assert_eq!(avvik[0]["arbeidsforhold_id"], employment);
    assert!(
        !serde_json::Value::Array(avvik.clone())
            .to_string()
            .contains("26829398612"),
        "the national ID stays out of the summary"
    );
    assert_eq!(
        avvik[0]["detaljer"],
        "Arbeidsforhold for *********** må rapporteres hver måned."
    );
    let (_, payroll) = call(
        state,
        "GET",
        &format!("/companies/{company}/payroll"),
        admin,
        "",
    )
    .await;
    assert_eq!(
        payroll["amelding_maaneder"][0]["avvik"][0]["id"],
        "MAGNET_EDAG-108"
    );
    assert_eq!(payroll["avgift_ikke_meldt"], serde_json::json!([]));

    // April's replacement is sent first but answered last, still carrying
    // the old avvik: March's newer replacement decides.
    let (_, second_april) = call(state, "POST", &april, admin, r#"{"erstatt":true}"#).await;
    let (_, replacement) = call(state, "POST", &f.submissions, admin, r#"{"erstatt":true}"#).await;
    answer(
        format!("{}/{}/feedback", f.submissions, id(&replacement)),
        serde_json::json!({"mottak": [clean("2026-03")]}),
    )
    .await;
    assert_eq!(march_avvik().await, Vec::<serde_json::Value>::new());
    answer(
        format!("{april}/{}/feedback", id(&second_april)),
        serde_json::json!({"mottak": [clean("2026-04"), missing]}),
    )
    .await;
    assert_eq!(march_avvik().await, Vec::<serde_json::Value>::new());
}

/// The feedback arrives as an Altinn event: the first delivery subscribes
/// the company once, and an event naming the dialog makes regnmed fetch
/// and store the feedback through its OWN authenticated client. The event
/// is never trusted: unknown dialogs and other resources change nothing.
#[tokio::test]
async fn the_feedback_arrives_as_an_altinn_event() {
    let Some(f) = setup(Some("https://regnmed.test/webhooks/altinn")).await else {
        return;
    };
    let (state, admin) = (&f.state, &f.admin);

    let (code, sent) = call(state, "POST", &f.submissions, admin, "{}").await;
    assert_eq!(code, StatusCode::OK, "{sent}");
    {
        let s = f.skatteetaten.lock().unwrap();
        assert_eq!(s.subscriptions.len(), 1, "subscribed on the first delivery");
        let sub = &s.subscriptions[0];
        assert_eq!(sub["endPoint"], "https://regnmed.test/webhooks/altinn");
        assert_eq!(
            sub["subjectFilter"],
            format!("urn:altinn:organization:identifier-no:{}", f.orgnumber)
        );
        assert_eq!(
            sub["typeFilter"],
            "dialogporten.dialog.transmission.created.v1"
        );
    }

    // Altinn validates the endpoint before it sends anything.
    let (code, _) = call(
        state,
        "POST",
        "/webhooks/altinn",
        "",
        r#"{"id":"v","source":"https://platform.altinn.no/events/api/v1/subscriptions/42",
            "type":"platform.events.validatesubscription","specversion":"1.0"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    let dialog = f.skatteetaten.lock().unwrap().dialog_id.clone();
    let event = |resource: &str, dialog: &str| {
        format!(
            r#"{{"type":"dialogporten.dialog.transmission.created.v1",
                "resource":"urn:altinn:resource:{resource}","resourceinstance":"{dialog}"}}"#
        )
    };

    // Events that name nothing of ours are answered and ignored.
    for other in [
        event("ske-innrapportering-amelding", "nope"),
        event("something-else", &dialog),
    ] {
        let (code, _) = call(state, "POST", "/webhooks/altinn", "", &other).await;
        assert_eq!(code, StatusCode::OK);
    }
    assert_eq!(f.skatteetaten.lock().unwrap().feedback_fetches, 0);

    // The feedback transmission: fetched and stored, no button pressed.
    let feedback_event = event("ske-innrapportering-amelding", &dialog);
    let (code, _) = call(state, "POST", "/webhooks/altinn", "", &feedback_event).await;
    assert_eq!(code, StatusCode::OK);
    let (_, listed) = call(state, "GET", &f.submissions, admin, "").await;
    assert_eq!(listed["innsendinger"][0]["status"], "tilbakemelding");
    assert_eq!(
        listed["innsendinger"][0]["tilbakemelding"]["mottakstatus"],
        "mottatt"
    );

    // The same event again fetches nothing: the submission no longer waits.
    call(state, "POST", "/webhooks/altinn", "", &feedback_event).await;
    assert_eq!(f.skatteetaten.lock().unwrap().feedback_fetches, 1);

    // A replacement does not subscribe the company a second time.
    let (code, _) = call(state, "POST", &f.submissions, admin, r#"{"erstatt":true}"#).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(f.skatteetaten.lock().unwrap().subscriptions.len(), 1);

    // Altinn loses the subscription while our row stays (311032240 in TT02,
    // November 2026): the next delivery notices the 404 and subscribes
    // again, and the one after that keeps the new subscription.
    f.skatteetaten.lock().unwrap().lost.push(42);
    let (code, _) = call(state, "POST", &f.submissions, admin, r#"{"erstatt":true}"#).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(f.skatteetaten.lock().unwrap().subscriptions.len(), 2);
    let (code, _) = call(state, "POST", &f.submissions, admin, r#"{"erstatt":true}"#).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(f.skatteetaten.lock().unwrap().subscriptions.len(), 2);
}

/// Correcting a run through the API: undone only by who may run payroll,
/// with a reason, and the new run's melding replaces the old one's.
#[tokio::test]
async fn a_run_is_reversed_and_run_again_through_the_api() {
    let Some(Fixture {
        state,
        skatteetaten,
        submissions,
        admin,
        auditor,
        ..
    }) = setup(None).await
    else {
        return;
    };
    let (admin, auditor) = (&admin, &auditor);
    let company = submissions.split('/').nth(2).unwrap();
    let run = submissions.split('/').nth(4).unwrap();
    let (code, sent) = call(&state, "POST", &submissions, admin, "{}").await;
    assert_eq!(code, StatusCode::OK, "{sent}");

    let uri = format!("/companies/{company}/payroll/{run}/reverse");
    let why = r#"{"begrunnelse":"Feil brutto"}"#;
    let (code, _) = call(&state, "POST", &uri, auditor, why).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let (code, _) = call(&state, "POST", &uri, admin, r#"{"begrunnelse":" "}"#).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, undone) = call(&state, "POST", &uri, admin, why).await;
    assert_eq!(code, StatusCode::OK, "{undone}");
    // Another company's run is unknown, not forbidden.
    let stranger = format!("/companies/{}/payroll/{run}/reverse", Uuid::new_v4());
    let (code, _) = call(&state, "POST", &stranger, admin, why).await;
    assert_eq!(code, StatusCode::NOT_FOUND);

    let list = format!("/companies/{company}/payroll");
    let (_, listed) = call(&state, "GET", &list, auditor, "").await;
    let reversed = &listed["kjoringer"][0];
    assert_eq!(reversed["tilbakefort"]["voucher_id"], undone["voucher_id"]);
    assert_eq!(reversed["tilbakefort"]["begrunnelse"], "Feil brutto");
    assert_eq!(reversed["tilbakefort"]["gjelder_i_amelding"], true);

    let employee = reversed["ansatte"][0]["employee_id"].as_str().unwrap();
    let body = serde_json::json!({
        "ar": 2026, "maned": 3, "utbetalt_dato": "2026-03-25", "sone": "I",
        "linjer": [{ "employee_id": employee, "brutto_ore": 4_500_000 }],
    })
    .to_string();
    let (code, again) = call(&state, "POST", &list, admin, &body).await;
    assert_eq!(code, StatusCode::OK, "{again}");
    assert_eq!(again["kjoring"]["erstatter_kjoring"], run);

    let new_run = again["kjoring"]["id"].as_str().unwrap();
    let submissions = format!("{list}/{new_run}/amelding/submissions");
    let (code, corrected) = call(&state, "POST", &submissions, admin, "{}").await;
    assert_eq!(code, StatusCode::OK, "{corrected}");
    assert_eq!(corrected["erstatter_melding_id"], sent["melding_id"]);
    assert_eq!(
        skatteetaten.lock().unwrap().calls[1].1["leveranse"]["erstatterMeldingsId"],
        sent["melding_id"]
    );
    let (_, listed) = call(&state, "GET", &list, auditor, "").await;
    let old = listed["kjoringer"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["id"] == run)
        .unwrap();
    assert_eq!(old["tilbakefort"]["gjelder_i_amelding"], false);
}
