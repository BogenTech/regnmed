//! The yearly statement to each employee (skatteforvaltningsforskriften
//! § 7-13-2; docs/lonn.md «Sammenstillingen til de ansatte», #367).
//!
//! What must not break: the figures are what the a-meldinger Skatteetaten
//! TOOK reported -- not undelivered, rejected or replaced ones, and never a
//! recomputation from payroll; a fødselsnummer appears only in that
//! person's own PDF; no access is 404; and sending puts the PDF on the
//! mail rail and in the send log.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use regnmed_api::{AppState, router};
use regnmed_db::amelding_submission::{self as submission, Source};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, make_invoiceable, start_nats, test_state, unique_orgnumber};

const KARI: &str = "26829398612";
const OLA: &str = "03048810003";

async fn call(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: &str,
) -> (StatusCode, Vec<u8>) {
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
    let bytes = axum::body::to_bytes(response.into_body(), 4 << 20)
        .await
        .unwrap();
    (code, bytes.to_vec())
}

async fn json(state: &AppState, method: &str, uri: &str, bearer: &str) -> serde_json::Value {
    let (code, body) = call(state, method, uri, bearer, "").await;
    let v = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    assert_eq!(code, StatusCode::OK, "{method} {uri}: {v}");
    v
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// A run for `month`, its a-melding stored, and -- unless `deliver` is
/// false -- taken by Skatteetaten.
async fn run_and_report(
    state: &AppState,
    company: Uuid,
    employees: &[Uuid],
    month: u32,
    deliver: bool,
) -> (Uuid, submission::Submission) {
    let lines: Vec<_> = employees
        .iter()
        .map(|&employee_id| regnmed_db::payroll::PayrollEntry {
            employee_id,
            gross_ore: None,
            holiday_pay_ore: 0,
            holiday_pay_supplement_ore: None,
            from_timesheet: false,
            holiday_pay_exempt: false,
            settle_holiday_pay: false,
        })
        .collect();
    let run = regnmed_db::payroll::run_payroll(
        &state.pool,
        company,
        2026,
        month,
        chrono::NaiveDate::from_ymd_opt(2026, month, 25).unwrap(),
        "I",
        &lines,
        "Test",
    )
    .await
    .unwrap();
    let s = submission::prepare_submission(&state.pool, company, Source::Run(run.id), false, "t")
        .await
        .unwrap();
    if deliver {
        submission::record_receipt(&state.pool, s.id, &Uuid::new_v4().to_string(), "f", "t")
            .await
            .unwrap();
    }
    (run.id, s)
}

#[tokio::test]
async fn each_employee_gets_what_the_ameldinger_reported_about_them() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let orgnumber = std::iter::repeat_with(unique_orgnumber)
        .find(|n| regnmed_core::orgnumber::is_valid(n))
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &orgnumber, "Sammenstilling AS")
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
    let mut persons = Vec::new();
    for role in ["admin", "revisor", "ansatt"] {
        let sub = format!("{role}|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(role), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, role)
            .await
            .unwrap();
        tokens.push(idp.token(&sub, role));
        persons.push((person, sub));
    }
    let (admin, auditor, employee) = (&tokens[0], &tokens[1], &tokens[2]);
    let outsider = idp.token(&format!("outsider|{}", Uuid::new_v4()), "Utenforstående");

    let mut employees = Vec::new();
    for (nin, name, pay) in [
        (KARI, "Kari Utvikler", 4_000_000),
        (OLA, "Ola Lager", 3_000_000),
    ] {
        let (code, created) = call(
            &state,
            "POST",
            &format!("/companies/{company}/employees"),
            admin,
            &serde_json::json!({
                "fodselsnummer": nin, "navn": name, "ansatt_fra": "2026-01-01",
                "manedslonn_ore": pay, "trekk_type": "prosent", "trekk_prosent_bp": 3500,
                "virksomhet_orgnr": "974760673", "yrkeskode": "2512101",
                "stillingsprosent_bp": 10000, "timer_per_uke_hundredeler": 3750,
                "arbeidstidsordning": "ikkeSkift", "ansettelsesform": "fast",
                "siste_lonnsendring": "2026-01-01"
            })
            .to_string(),
        )
        .await;
        let created: serde_json::Value = serde_json::from_slice(&created).unwrap();
        assert_eq!(code, StatusCode::OK, "{created}");
        employees.push(
            created["employee_id"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap(),
        );
    }
    let (kari, ola) = (employees[0], employees[1]);
    // Kari's portal login: the employee self-service and the mail address.
    regnmed_db::payroll::link_employee_person(
        &state.pool,
        company,
        kari,
        persons[2].0,
        persons[0].0,
    )
    .await
    .unwrap();
    let kari_email = format!("{}@test.invalid", persons[2].1.replace('|', "."));

    let receipt = |id: Uuid| {
        let pool = state.pool.clone();
        async move {
            submission::record_receipt(&pool, id, &Uuid::new_v4().to_string(), "f", "t")
                .await
                .unwrap()
        }
    };
    let rejection = |melding: &str| {
        serde_json::json!({"mottak": [{"mottattLeveranse": [
            {"meldingsId": melding, "mottakstatus": "avvist"}
        ]}]})
    };

    // February: a melding WITHOUT a run (F108, the arbeidsforhold alone),
    // taken, then superseded by the run's own melding for the month.
    let feb = chrono::NaiveDate::from_ymd_opt(2026, 2, 1).unwrap();
    let month =
        submission::prepare_submission(&state.pool, company, Source::Month(feb), false, "t")
            .await
            .unwrap();
    receipt(month.id).await;
    let (_, feb_run) = run_and_report(&state, company, &employees, 2, true).await;
    assert_eq!(feb_run.replaces_melding_id, Some(month.melding_id));

    // March: A taken; B replaces A and gets a receipt, then is REJECTED; C
    // replaces A, which still stands, and is taken. Only C stands --
    // counting A and C would double March.
    let (march, a) = run_and_report(&state, company, &employees, 3, true).await;
    let b = submission::prepare_submission(&state.pool, company, Source::Run(march), true, "t")
        .await
        .unwrap();
    receipt(b.id).await;
    // The month's answer, stored on A's submission: one tilbakemelding
    // covers the whole month, so B's verdict need not sit on B.
    submission::record_feedback(&state.pool, a.id, rejection(&b.melding_id), "t")
        .await
        .unwrap();
    let c = submission::prepare_submission(&state.pool, company, Source::Run(march), true, "t")
        .await
        .unwrap();
    assert_eq!(c.replaces_melding_id, Some(a.melding_id.clone()));
    receipt(c.id).await;

    // Ola leaves at the end of March: no more pay, still a statement.
    let (code, ended) = call(
        &state,
        "PUT",
        &format!("/companies/{company}/employees/{ola}/end"),
        admin,
        r#"{"ansatt_til":"2026-03-31","sluttarsak":"arbeidstakerHarSagtOppSelv"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&ended));
    let kari_only = [kari];
    // April: stored, never taken.
    run_and_report(&state, company, &kari_only, 4, false).await;
    // May: taken, then rejected in its own feedback.
    let (_, may) = run_and_report(&state, company, &kari_only, 5, true).await;
    submission::record_feedback(&state.pool, may.id, rejection(&may.melding_id), "t")
        .await
        .unwrap();

    let list_uri = format!("/companies/{company}/payroll/statements?ar=2026");
    let listed = json(&state, "GET", &list_uri, admin).await;
    let rows = listed["sammenstillinger"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{listed}");
    let row = |id: Uuid| {
        rows.iter()
            .find(|r| r["employee_id"] == id.to_string())
            .unwrap()
    };
    // February and March once each: 80 000 kr reported, 28 000 kr withheld
    // -- although the payroll lines for the year sum to four months.
    assert_eq!(row(kari)["trekkpliktig_ore"], 8_000_000, "{listed}");
    assert_eq!(row(kari)["forskuddstrekk_kr"], 28_000);
    assert_eq!(
        row(kari)["maaneder"],
        serde_json::json!(["2026-02", "2026-03"])
    );
    // The one who left still gets theirs.
    assert_eq!(row(ola)["trekkpliktig_ore"], 6_000_000);
    assert_eq!(row(ola)["sluttet"], true);
    assert_eq!(row(kari)["sluttet"], false);
    // The holiday pay basis is not in the a-melding: it is the pay paid.
    assert_eq!(row(kari)["feriepengegrunnlag_ore"], 16_000_000);
    assert_eq!(row(ola)["feriepengegrunnlag_ore"], 6_000_000);
    assert_eq!(row(kari)["fodselsdato"], "1993-02-26");
    // The runs whose pay is in no statement.
    assert_eq!(
        listed["ikke_rapporterte_kjoringer"],
        serde_json::json!(["2026-04-25", "2026-05-25"])
    );
    let text = listed.to_string();
    assert!(!text.contains(KARI) && !text.contains(OLA), "{text}");

    // No PDF carries a fødselsnummer: the birth date and the ansattnummer.
    let pdf_uri = |id: Uuid| format!("/companies/{company}/payroll/statements/2026/{id}");
    let (code, kari_pdf) = call(&state, "GET", &pdf_uri(kari), admin, "").await;
    assert_eq!(code, StatusCode::OK);
    assert!(!contains(&kari_pdf, KARI) && !contains(&kari_pdf, OLA));
    assert!(contains(&kari_pdf, " 26.02.1993"), "the birth date");
    assert!(contains(&kari_pdf, &kari.to_string()), "the ansattnummer");
    assert!(contains(&kari_pdf, "80 000,00 kr"), "the reported pay");
    let (code, ola_pdf) = call(&state, "GET", &pdf_uri(ola), admin, "").await;
    assert_eq!(code, StatusCode::OK);
    assert!(!contains(&ola_pdf, OLA) && !contains(&ola_pdf, KARI));

    // The employee reads their own, and only that.
    let own = json(&state, "GET", &list_uri, employee).await;
    assert_eq!(
        own["sammenstillinger"].as_array().unwrap().len(),
        1,
        "{own}"
    );
    assert_eq!(own["sammenstillinger"][0]["employee_id"], kari.to_string());
    assert_eq!(own["ikke_rapporterte_kjoringer"], serde_json::json!([]));
    let (code, mine) = call(&state, "GET", &pdf_uri(kari), employee, "").await;
    assert_eq!((code, &mine), (StatusCode::OK, &kari_pdf));
    assert_eq!(
        call(&state, "GET", &pdf_uri(ola), employee, "").await.0,
        StatusCode::NOT_FOUND
    );
    // A year with nothing reported has no statement.
    assert_eq!(
        call(
            &state,
            "GET",
            &format!("/companies/{company}/payroll/statements/2025/{kari}"),
            admin,
            ""
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    // No access: 404 everywhere, never 403.
    for (method, uri) in [
        ("GET", list_uri.clone()),
        ("GET", pdf_uri(kari)),
        ("POST", format!("{}/send", pdf_uri(kari))),
    ] {
        assert_eq!(
            call(&state, method, &uri, &outsider, "").await.0,
            StatusCode::NOT_FOUND,
            "{method} {uri}"
        );
    }
    // Reading is not sending.
    json(&state, "GET", &list_uri, auditor).await;
    for who in [auditor, employee] {
        assert_eq!(
            call(&state, "POST", &format!("{}/send", pdf_uri(kari)), who, "")
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }

    // No mail rail: a clear refusal.
    let (code, body) = call(
        &state,
        "POST",
        &format!("{}/send", pdf_uri(kari)),
        admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(contains(&body, "NATS_URL"));

    let Some(nats) = start_nats().await else {
        return;
    };
    let js = regnmed_api::mailq::connect(&nats.url, None, None)
        .await
        .unwrap();
    state.mailq = Some(js.clone());
    // Ola has no portal login: the number goes to no typed-in address.
    let (code, body) = call(&state, "POST", &format!("{}/send", pdf_uri(ola)), admin, "").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        contains(&body, "ikke koblet"),
        "{}",
        String::from_utf8_lossy(&body)
    );

    let sent = json(&state, "POST", &format!("{}/send", pdf_uri(kari)), admin).await;
    assert_eq!(sent["to"], kari_email);

    use base64::Engine as _;
    use futures_util::StreamExt as _;
    let stream = js.get_stream(regnmed_api::mailq::STREAM).await.unwrap();
    let consumer: async_nats::jetstream::consumer::PullConsumer = stream
        .get_or_create_consumer(
            "statement-reader",
            async_nats::jetstream::consumer::pull::Config {
                durable_name: Some("statement-reader".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut messages = consumer.messages().await.unwrap();
    let message = tokio::time::timeout(std::time::Duration::from_secs(5), messages.next())
        .await
        .expect("the statement on the stream")
        .unwrap()
        .unwrap();
    let mail: serde_json::Value = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(mail["to"], kari_email);
    let pdf = base64::engine::general_purpose::STANDARD
        .decode(mail["attachments"][0]["content_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        pdf, kari_pdf,
        "the mailed statement is the downloadable one"
    );
    assert!(
        !mail["text"].as_str().unwrap().contains(KARI)
            && !mail["subject"].as_str().unwrap().contains(KARI),
        "the number travels only inside the PDF"
    );

    let listed = json(&state, "GET", &list_uri, admin).await;
    let rows = listed["sammenstillinger"].as_array().unwrap();
    let kari_row = rows
        .iter()
        .find(|r| r["employee_id"] == kari.to_string())
        .unwrap();
    assert_eq!(kari_row["utsendelser"].as_array().unwrap().len(), 1);
    assert_eq!(kari_row["utsendelser"][0]["to"], kari_email);
    assert_eq!(kari_row["endret_etter_utsendelse"], false);

    // A new company address changes the letterhead, not the figures.
    sqlx::query("update company set address = 'Ny gate 1, 0150 Oslo' where id = $1")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    let listed = json(&state, "GET", &list_uri, admin).await;
    assert!(
        listed["sammenstillinger"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["endret_etter_utsendelse"] == false),
        "{listed}"
    );

    // A melding taken after the send: Skatteetaten wants a new statement.
    run_and_report(&state, company, &kari_only, 6, true).await;
    let listed = json(&state, "GET", &list_uri, admin).await;
    let rows = listed["sammenstillinger"].as_array().unwrap();
    let kari_row = rows
        .iter()
        .find(|r| r["employee_id"] == kari.to_string())
        .unwrap();
    assert_eq!(kari_row["endret_etter_utsendelse"], true, "{listed}");
    assert_eq!(kari_row["trekkpliktig_ore"], 12_000_000);
}
