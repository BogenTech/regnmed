//! Payments to self-employed people (#363, docs/selvstendig.md): the
//! report is read from the supplier ledger as invoiced excluding VAT net
//! of credit notes, only suppliers the customer marked are in it, the
//! file carries the fødselsnummer while the preview does not, and the
//! delivery is stored before it is sent and never filed twice.
//!
//! Requires DATABASE_URL — skips politely otherwise.

use crate::common::{TestIdp, start_nats, test_state, unique_orgnumber};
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
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

fn valid_orgnumber() -> String {
    std::iter::repeat_with(unique_orgnumber)
        .find(|n| regnmed_core::orgnumber::is_valid(n))
        .unwrap()
}

fn line(account: &str, ore: i64, party_no: Option<&str>) -> EntryDraft {
    EntryDraft {
        account_number: account.into(),
        amount: Ore(ore),
        vat_code: None,
        description: None,
        party_no: party_no.map(str::to_string),
        department: None,
        project: None,
        currency: None,
    }
}

async fn post(state: &AppState, company: Uuid, date: (i32, u32, u32), entries: Vec<EntryDraft>) {
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: NaiveDate::from_ymd_opt(date.0, date.1, date.2).unwrap(),
        description: "Bilag".into(),
        reverses: None,
        entries,
    };
    regnmed_db::post_voucher(&state.pool, company, &draft, "test")
        .await
        .unwrap();
}

/// The tail of the feedback document link the mock's dialog carries.
const FEEDBACK: &str = "forsendelser/01a23231-c4df-762c-9008-f58ebf42602b/\
                        dokumenter/01a23231-c55b-7395-bd51-216fae820b41";

/// The feedback XML the mock serves: the rejection Skatteetaten sent in
/// TT02 for BENA27118, as it came.
const FEEDBACK_XML: &str =
    include_str!("../../../../docs/selvstendig/avvist-tilbakemelding-eksempel.xml");

/// The same document with two warned records added that TT02 did not
/// give us: a Tenor fødselsnummer, and the same number with a broken
/// check digit. Neither may come back out of regnmed as a number.
fn feedback_xml() -> String {
    let warned = |id: &str, name: &str| {
        format!(
            "<oppgave><oppgavenoekkel>{id}</oppgavenoekkel><oppgaveeier><identifikator>{id}\
             </identifikator><navn>{name}</navn></oppgaveeier><avvik><avvikskode>MAGNET-000001\
             </avvikskode><avvikstekst>Varsel</avvikstekst><veiledning>Sjekk</veiledning>\
             <alvorlighetsgrad>varsel</alvorlighetsgrad><verdiavvik>{id}</verdiavvik></avvik></oppgave>"
        )
    };
    let added = format!(
        "<oppgaverMedVarsel>{}{}</oppgaverMedVarsel>",
        warned("26829398612", "TENOR PERSON"),
        warned("26829398613", "FEIL KONTROLLSIFFER"),
    );
    FEEDBACK_XML.replace("<oppgaverMedVarsel/>", &added)
}

/// (idempotencyKey, body) per POST, and how many to refuse first.
type Calls = Arc<Mutex<Vec<(String, String)>>>;

async fn mock_skatteetaten(refuse_first: usize) -> (String, Calls) {
    use axum::extract::{Path, State};
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    let calls: Calls = Arc::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new()
        .route(
            "/token",
            post(|| async { axum::Json(json!({"access_token": "t", "expires_in": 120})) }),
        )
        .route(
            "/v1/{year}",
            post(
                move |State(c): State<Calls>, Path(_): Path<String>, h: HeaderMap, body: String| async move {
                    let key = h["idempotencyKey"].to_str().unwrap().to_string();
                    let n = {
                        let mut c = c.lock().unwrap();
                        c.push((key, body));
                        c.len()
                    };
                    if n <= refuse_first {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            axum::Json(json!({"kode": "GLD_017", "melding": "Uspesifisert systemfeil"})),
                        );
                    }
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "dialogId": format!("d-{n}"),
                            "forsendelseId": format!("f-{n}"),
                            "oppgavegiversLeveranseReferanse": "r",
                            "antallOppgaver": 2
                        })),
                    )
                },
            ),
        )
        .route(
            "/dp/enduser/dialogs/{id}",
            get(|Path(id): Path<String>| async move {
                let f = id.replace("d-", "f-");
                // Acceptance on purpose, so the copies further down see a
                // filing that counts; the document it links to is the
                // rejection, which is all the deviations endpoint reads.
                axum::Json(json!({"transmissions": [
                    {"id": f, "type": "Submission"},
                    {"id": "a-1", "type": "Acceptance", "relatedTransmissionId": f,
                     "content": {"title": {"value": [{"languageCode": "nb", "value": "Godkjent"}]}},
                     // As Dialogporten gives it: a link into Skatteetaten's web.
                     "attachments": [{
                         "displayName": [{"languageCode": "nb", "value": "tilbakemelding.xml"}],
                         "urls": [{"url": format!("https://skatt-test.sits.no/web/x/dialoger/{id}/{FEEDBACK}")}]
                     }]}
                ]}))
            }),
        )
        .route(
            "/v1/{year}/forsendelser/{f}/dokumenter/{d}",
            get(|Path((year, f, d)): Path<(String, String, String)>, h: HeaderMap| async move {
                assert_eq!(h["authorization"], "Bearer t");
                assert_eq!(
                    format!("forsendelser/{f}/dokumenter/{d}"),
                    FEEDBACK,
                    "the ids come from the stored link"
                );
                assert_eq!(year, "2026");
                ([("content-type", "application/xml")], feedback_xml())
            }),
        )
        .with_state(calls.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, calls)
}

#[tokio::test]
async fn the_report_comes_from_the_supplier_ledger_and_is_filed_once() {
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Kontor"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &valid_orgnumber(), "Oppdrag AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    let token = idp.token(&sub, "Kari Kontor");
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1920", "Bank"),
        ("2400", "Leverandørgjeld"),
        ("2090", "Kredittkort"),
        ("2710", "Inngående mva"),
        ("4000", "Innkjøp"),
        ("8060", "Valutagevinst (agio)"),
        ("2050", "Annen egenkapital"),
        ("2410", "Leverandørgjeld, migrert"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "2400", Some("leverandor"))
        .await
        .unwrap();
    let supplier = |name: &'static str, orgnumber: Option<String>| {
        let pool = state.pool.clone();
        async move {
            regnmed_db::create_party(
                &pool,
                company,
                "leverandor",
                name,
                orgnumber.as_deref(),
                None,
            )
            .await
            .unwrap()
        }
    };
    let (snekker, snekker_no) = supplier("Ola Snekker", None).await;
    let maler_org = valid_orgnumber();
    let (maler, maler_no) = supplier("Maler Hansen ENK", Some(maler_org.clone())).await;
    let (byggvare, byggvare_no) = supplier("Byggvare AS", Some(valid_orgnumber())).await;
    let (_, rorlegger_no) = supplier("Rørlegger Rask", None).await;

    // Snekker: 10 000 + 25 % VAT, paid, then a credit note for 2 000 + VAT.
    post(
        &state,
        company,
        (2026, 3, 1),
        vec![
            line("4000", 1_000_000, None),
            line("2710", 250_000, None),
            line("2400", -1_250_000, Some(&snekker_no)),
        ],
    )
    .await;
    post(
        &state,
        company,
        (2026, 3, 20),
        vec![
            line("2400", 1_250_000, Some(&snekker_no)),
            line("1920", -1_250_000, None),
        ],
    )
    .await;
    post(
        &state,
        company,
        (2026, 4, 2),
        vec![
            line("2400", 250_000, Some(&snekker_no)),
            line("4000", -200_000, None),
            line("2710", -50_000, None),
        ],
    )
    .await;
    // Paid by company credit card and an agio gain on the supplier: both
    // debit the supplier without crediting a cost, so neither is a credit
    // note (seen to fail when only 19xx counted as payment).
    post(
        &state,
        company,
        (2026, 4, 3),
        vec![
            line("2400", 100_000, Some(&snekker_no)),
            line("2090", -100_000, None),
        ],
    )
    .await;
    post(
        &state,
        company,
        (2026, 4, 4),
        vec![
            line("2400", 1_000, Some(&snekker_no)),
            line("8060", -1_000, None),
        ],
    )
    .await;
    // Maler, outside the VAT register: 4 000,50 this year, more last year.
    post(
        &state,
        company,
        (2026, 6, 1),
        vec![
            line("4000", 400_050, None),
            line("2400", -400_050, Some(&maler_no)),
        ],
    )
    .await;
    post(
        &state,
        company,
        (2025, 12, 31),
        vec![
            line("4000", 900_000, None),
            line("2400", -900_000, Some(&maler_no)),
        ],
    )
    .await;
    // An AS, judged not self-employed; and a supplier nobody has judged.
    post(
        &state,
        company,
        (2026, 7, 1),
        vec![
            line("4000", 3_000_000, None),
            line("2400", -3_000_000, Some(&byggvare_no)),
        ],
    )
    .await;
    post(
        &state,
        company,
        (2026, 8, 1),
        vec![
            line("4000", 100_000, None),
            line("2400", -100_000, Some(&rorlegger_no)),
        ],
    )
    .await;

    let base = format!("/companies/{company}");
    // Migrated in March: last December's open invoice from the carpenter
    // comes in through the open-items import against 2050. History, not
    // an invoice of 2026, so it stays out of the report.
    let rows = regnmed_core::migration_csv::parse_open_items(
        "Navn;Fakturanr;Fakturadato;Restbeløp\nOla Snekker;L-9;15.12.2025;40 000,00\n",
    )
    .unwrap();
    regnmed_db::migration::import_open_items(
        &state.pool,
        company,
        regnmed_core::migration_csv::PartyKind::Supplier,
        "2410",
        "2050",
        NaiveDate::from_ymd_opt(2026, 3, 15).unwrap(),
        &rows,
        "test",
    )
    .await
    .unwrap();

    let plain = state.clone();
    let assess = |party: Uuid, body: serde_json::Value| {
        let (state, token, base) = (plain.clone(), token.clone(), base.clone());
        async move {
            call(
                &state,
                &token,
                "POST",
                &format!("{base}/parties/{party}/self-employed"),
                Some(body),
            )
            .await
        }
    };
    // A fødselsnummer is refused for a supplier with an orgnr, and a bad
    // one is refused outright.
    let (status, body) = assess(
        maler,
        json!({"selvstendig": true, "fodselsnummer": "26829398612"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = assess(
        snekker,
        json!({"selvstendig": true, "fodselsnummer": "26829398613"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        assess(maler, json!({"selvstendig": true})).await.0,
        StatusCode::OK
    );
    assert_eq!(
        assess(byggvare, json!({"selvstendig": false})).await.0,
        StatusCode::OK
    );
    // Marked yes with no identifier: the report says so and is not delivered.
    assert_eq!(
        assess(snekker, json!({"selvstendig": true})).await.0,
        StatusCode::OK
    );
    let report = format!("{base}/reports/selvstendig?year=2026");
    let (_, body) = call(&state, &token, "GET", &report, None).await;
    assert_eq!(body["leverbar"], false, "{body}");
    assert!(
        body["hindringer"][0]
            .as_str()
            .unwrap()
            .contains("Ola Snekker")
    );
    let (status, _) = call(&state, &token, "GET", &format!("{report}&format=fil"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = assess(
        snekker,
        json!({"selvstendig": true, "fodselsnummer": "26829398612"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["historikk"].as_array().unwrap().len(), 2);
    assert!(
        !body.to_string().contains("26829398612"),
        "the number is never shown"
    );
    // Saving yes again without retyping the number keeps it.
    let (status, body) = assess(snekker, json!({"selvstendig": true})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["gjeldende"]["har_fodselsnummer"], true, "{body}");
    assert_eq!(body["gjeldende"]["d_nummer"], false, "{body}");
    // A D-nummer is named as one; then back to the fødselsnummer the
    // rest of the test files with.
    let (_, body) = assess(
        snekker,
        json!({"selvstendig": true, "fodselsnummer": "41019010110"}),
    )
    .await;
    assert_eq!(body["gjeldende"]["d_nummer"], true, "{body}");
    assert_eq!(body["gjeldende"]["fodselsdato"], "1990-01-01", "{body}");
    let (status, body) = assess(
        snekker,
        json!({"selvstendig": true, "fodselsnummer": "26829398612"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["gjeldende"]["d_nummer"], false, "{body}");

    let (status, body) = call(&state, &token, "GET", &report, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["leverbar"], true, "{body}");
    let got: Vec<(String, i64)> = body["mottakere"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["navn"].as_str().unwrap().into(),
                m["rapporteres_kr"].as_i64().unwrap(),
            )
        })
        .collect();
    // 10 000 − 2 000 excl. VAT; payment not counted. 4 000,50 rounds up.
    assert_eq!(
        got,
        vec![
            ("Maler Hansen ENK".into(), 4_001),
            ("Ola Snekker".into(), 8_000)
        ]
    );
    assert_eq!(body["sum_kr"], 12_001);
    assert_eq!(body["ikke_vurdert"][0]["navn"], "Rørlegger Rask");
    assert!(!body.to_string().contains("26829398612"));
    assert_eq!(body["mottakere"][1]["fodselsdato"], "1993-02-26");
    assert_eq!(body["mottakere"][1]["d_nummer"], false);

    // The file to file by hand carries the number.
    let (_, file) = call(&state, &token, "GET", &format!("{report}&format=fil"), None).await;
    let doc: serde_json::Value = serde_json::from_str(file["dokument"].as_str().unwrap()).unwrap();
    assert_eq!(
        doc["leveranse"]["oppgave"][1]["oppgaveeier"]["foedselsnummer"],
        "26829398612"
    );
    assert_eq!(
        doc["leveranse"]["oppgave"][0]["oppgaveeier"]["organisasjonsnummer"],
        maler_org
    );
    assert_eq!(
        doc["leveranse"]["oppgaveoppsummering"]["sumBetaltBeloep"],
        12_001
    );

    // Submission: no rail, then the terms, then a refused attempt that is
    // retried with the same key and body.
    let submissions = format!("{base}/reports/selvstendig/submissions?year=2026");
    let (status, body) = call(&state, &token, "POST", &submissions, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("ikke satt opp"),
        "{body}"
    );

    let (mock, calls) = mock_skatteetaten(1).await;
    state.contractor_payments = Some(Arc::new(regnmed_db::contractor_payments::Rail {
        tokens: regnmed_gov::maskinporten::TokenProvider::new(
            regnmed_gov::maskinporten::MaskinportenConfig {
                token_endpoint: format!("{mock}/token"),
                audience: "https://test.maskinporten.no/".into(),
                client_id: "regnmed-test".into(),
                encoding_key: idp.encoding_key.clone(),
                kid: None,
                scopes: regnmed_gov::contractor_payments::SCOPES.into(),
            },
        ),
        client: regnmed_gov::contractor_payments::ContractorPaymentsClient::new(
            format!("{mock}/v1"),
            format!("{mock}/dp"),
        ),
    }));
    let (status, body) = call(&state, &token, "POST", &submissions, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("kundevilkårene"),
        "{body}"
    );
    assert!(calls.lock().unwrap().is_empty());
    let (status, _) = call(
        &state,
        &token,
        "POST",
        &format!("{base}/terms/accept"),
        Some(json!({ "versjon": *regnmed_api::terms::VERSION })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = call(&state, &token, "POST", &submissions, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Skatteetaten's Feil as words, not as the JSON it came in.
    let error = body["error"].as_str().unwrap();
    assert!(
        error.contains("(HTTP 500): Uspesifisert systemfeil (GLD_017)"),
        "{body}"
    );
    assert!(!error.contains("\"kode\""), "{body}");
    // An attempt without a receipt is not delivered: no copies of it.
    let (_, list) = call(&state, &token, "GET", &submissions, None).await;
    let attempt = list["innsendinger"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(list["innsendinger"][0]["status"], "ikke_levert", "{list}");
    assert_eq!(
        list["innsendinger"][0]["siste_feil"], "Uspesifisert systemfeil (GLD_017)",
        "{list}"
    );
    let (status, body) = call(
        &state,
        &token,
        "GET",
        &format!("{base}/reports/selvstendig/submissions/{attempt}/copies"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().unwrap().contains("levert"), "{body}");
    // A download before the retry is no attempt: the retry still sends
    // the stored delivery with its key.
    let (status, _) = call(&state, &token, "GET", &format!("{report}&format=fil"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(&state, &token, "POST", &submissions, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "levert");
    {
        let c = calls.lock().unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], c[1], "a retry is the same key and the same body");
        let sent: serde_json::Value = serde_json::from_str(&c[0].1).unwrap();
        assert_eq!(
            sent["leveranse"]["oppgavegiversLeveranseReferanse"],
            body["id"]
        );
    }

    // The same again is refused: nothing to correct, nothing sent.
    let (status, body) = call(&state, &token, "POST", &submissions, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("allerede levert"),
        "{body}"
    );
    assert_eq!(calls.lock().unwrap().len(), 2);

    // A correction: the painter turns out to have an office. Their record
    // is withdrawn with 0, the carpenter's stands.
    assert_eq!(
        assess(maler, json!({"selvstendig": false})).await.0,
        StatusCode::OK
    );
    let (_, body) = call(&state, &token, "GET", &report, None).await;
    assert_eq!(body["trekkes_tilbake"], json!(["Maler Hansen ENK"]));
    let (status, body) = call(&state, &token, "POST", &submissions, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (key, sent) = calls.lock().unwrap()[2].clone();
    assert_ne!(
        key,
        calls.lock().unwrap()[0].0,
        "a new delivery has a new key"
    );
    let sent: serde_json::Value = serde_json::from_str(&sent).unwrap();
    let records = sent["leveranse"]["oppgave"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1]["oppgaveeier"]["organisasjonsnummer"], maler_org);
    assert_eq!(records[1]["betaltBeloep"], 0);
    let corrected = body.clone();

    // Delivered as it stands: the withdrawn record stays at 0 in the set,
    // so nothing new is offered and nothing is sent again.
    let (_, page) = call(&state, &token, "GET", &report, None).await;
    assert_eq!(page["trekkes_tilbake"], json!([]), "{page}");
    let (status, again) = call(&state, &token, "POST", &submissions, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{again}");
    assert!(again["error"].as_str().unwrap().contains("allerede levert"));
    assert_eq!(calls.lock().unwrap().len(), 3);
    let body = corrected;

    // Skatteetaten's answer, from the receipt's Dialogporten dialog.
    let id = body["id"].as_str().unwrap();
    let (status, _) = call(
        &state,
        &token,
        "POST",
        &format!("{base}/reports/selvstendig/submissions/{id}/outcome"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = call(&state, &token, "GET", &submissions, None).await;
    let list = body["innsendinger"].as_array().unwrap();
    // The downloads are stored too, to make their recipients' copies
    // from; neither stopped the same set from being sent.
    let statuses: Vec<&str> = list.iter().map(|s| s["status"].as_str().unwrap()).collect();
    assert_eq!(
        statuses,
        ["godkjent", "lastet_ned", "levert", "lastet_ned"],
        "{body}"
    );

    // Skatteetaten's feedback document, through regnmed and the filing's
    // system user — never the web link Dialogporten gave. Behind the
    // report's read right: an outsider learns nothing.
    let doc = format!("{base}/reports/selvstendig/submissions/{id}/documents");
    let (status, bytes) = raw(&state, &token, &format!("{doc}/0")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, feedback_xml().as_bytes());
    assert_eq!(
        raw(&state, &token, &format!("{doc}/1")).await.0,
        StatusCode::NOT_FOUND
    );
    let outsider = format!("test|{}", Uuid::new_v4());
    regnmed_db::ensure_person(&state.pool, &outsider, Some("Utenforstående"), None)
        .await
        .unwrap();
    let outsider = idp.token(&outsider, "Utenforstående");
    assert_eq!(
        raw(&state, &outsider, &format!("{doc}/0")).await.0,
        StatusCode::NOT_FOUND
    );

    // Why it was rejected, read from that XML for the portal to show.
    let why = format!("{base}/reports/selvstendig/submissions/{id}/deviations");
    let (status, body) = call(&state, &token, "GET", &why, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "avvist");
    assert_eq!(body["leveranse"][0]["kode"], "MAGNET-000043");
    assert_eq!(body["avviste"][0]["navn"], "UIDENTIFISERT TEST ENK");
    assert_eq!(body["avviste"][0]["orgnr"], "319999906");
    assert_eq!(body["avviste"][0]["fodselsdato"], json!(null));
    assert_eq!(body["avviste"][0]["avvik"][0]["kode"], "MAGNET-000018");
    // A personal number goes out as a birth date, and one whose check
    // digit is wrong is still not an orgnr. Neither number is anywhere.
    assert_eq!(body["varsler"][0]["orgnr"], json!(null));
    assert_eq!(body["varsler"][0]["fodselsdato"], "1993-02-26");
    assert_eq!(body["varsler"][0]["d_nummer"], false);
    assert_eq!(body["varsler"][1]["orgnr"], json!(null));
    assert_eq!(body["varsler"][1]["navn"], "FEIL KONTROLLSIFFER");
    assert!(!body.to_string().contains("2682939861"), "{body}");
    assert_eq!(
        call(&state, &outsider, "GET", &why, None).await.0,
        StatusCode::NOT_FOUND
    );

    // The correction's copies: the painter's record is a withdrawal.
    let (status, copies) = call(
        &state,
        &token,
        "GET",
        &format!("{base}/reports/selvstendig/submissions/{id}/copies"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{copies}");
    assert_eq!(copies["kopier"][1]["navn"], "Maler Hansen ENK");
    assert_eq!(copies["kopier"][1]["rapportert_kr"], 0);
    assert_eq!(copies["kopier"][1]["trukket_tilbake"], true);

    // The terms' register lists every delivery.
    let (_, body) = call(
        &state,
        &token,
        "GET",
        &format!("{base}/authority-calls"),
        None,
    )
    .await;
    let n = body
        .as_array()
        .or(body["kall"].as_array())
        .unwrap()
        .iter()
        .filter(|c| c.to_string().contains("betalinger-selvstendig"))
        .count();
    assert_eq!(n, 2, "{body}");
}

/// GET returning the raw body, for the PDFs.
async fn raw(state: &AppState, token: &str, uri: &str) -> (StatusCode, Vec<u8>) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, bytes.to_vec())
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// § 7-14 (3), #364: each recipient's copy carries exactly the amount the
/// stored delivery reported for them, a fødselsnummer appears only in that
/// person's own copy, the copies sit behind the report's rights, and
/// sending one puts it on the mail rail and in the send log.
#[tokio::test]
async fn each_recipient_gets_a_copy_of_what_was_reported_about_them() {
    const NIN: &str = "26829398612";
    let idp = TestIdp::new();
    let Some(mut state) = test_state(&idp).await else {
        return;
    };
    let pool = state.pool.clone();
    let person = |name: &'static str| {
        let pool = pool.clone();
        async move {
            let sub = format!("test|{}", Uuid::new_v4());
            let id = regnmed_db::ensure_person(&pool, &sub, Some(name), None)
                .await
                .unwrap();
            (id, sub)
        }
    };
    let (admin, admin_sub) = person("Kari Kontor").await;
    let (reader, reader_sub) = person("Lise Leser").await;
    let (_, outsider_sub) = person("Utenforstående").await;
    let company = regnmed_db::create_company(&pool, &valid_orgnumber(), "Oppdrag AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&pool, company, admin, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&pool, company, reader, "les")
        .await
        .unwrap();
    let token = idp.token(&admin_sub, "Kari Kontor");
    let reader_token = idp.token(&reader_sub, "Lise Leser");
    let outsider_token = idp.token(&outsider_sub, "Utenforstående");
    regnmed_db::ensure_journal(&pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("2400", "Leverandørgjeld"),
        ("2710", "Inngående mva"),
        ("4000", "Innkjøp"),
    ] {
        regnmed_db::ensure_account(&pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&pool, company, "2400", Some("leverandor"))
        .await
        .unwrap();
    let maler_org = valid_orgnumber();
    // A supplier registered earlier with the painter's orgnr, never judged
    // self-employed: the copy goes to the judged one (seen to fail when
    // picked by party number).
    let (decoy, _) = regnmed_db::create_party(
        &pool,
        company,
        "leverandor",
        "Hansen Maling AS",
        Some(&maler_org),
        None,
    )
    .await
    .unwrap();
    regnmed_db::update_party_contact(
        &pool,
        company,
        decoy,
        None,
        Some("decoy@example.test"),
        None,
    )
    .await
    .unwrap();
    let (maler, maler_no) = regnmed_db::create_party(
        &pool,
        company,
        "leverandor",
        "Maler Hansen ENK",
        Some(&maler_org),
        None,
    )
    .await
    .unwrap();
    let (snekker, snekker_no) =
        regnmed_db::create_party(&pool, company, "leverandor", "Ola Snekker", None, None)
            .await
            .unwrap();
    regnmed_db::update_party_contact(
        &pool,
        company,
        snekker,
        None,
        Some("snekker@example.test"),
        None,
    )
    .await
    .unwrap();
    let invoice = |no: String, ore: i64, vat: i64| {
        vec![
            line("4000", ore, None),
            line("2710", vat, None),
            line("2400", -ore - vat, Some(&no)),
        ]
        .into_iter()
        .filter(|e| e.amount != Ore(0))
        .collect::<Vec<_>>()
    };
    post(
        &state,
        company,
        (2026, 3, 1),
        invoice(snekker_no.clone(), 1_000_000, 250_000),
    )
    .await;
    post(&state, company, (2026, 5, 1), invoice(maler_no, 400_050, 0)).await;

    let base = format!("/companies/{company}");
    for (party, body) in [
        (maler, json!({"selvstendig": true})),
        (snekker, json!({"selvstendig": true, "fodselsnummer": NIN})),
    ] {
        let (status, body) = call(
            &state,
            &token,
            "POST",
            &format!("{base}/parties/{party}/self-employed"),
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    // Filed by hand: the downloaded file is what the copies are made of.
    let report = format!("{base}/reports/selvstendig?year=2026");
    let (status, file) = call(&state, &token, "GET", &format!("{report}&format=fil"), None).await;
    assert_eq!(status, StatusCode::OK, "{file}");
    let (_, list) = call(
        &state,
        &token,
        "GET",
        &format!("{base}/reports/selvstendig/submissions?year=2026"),
        None,
    )
    .await;
    assert_eq!(list["innsendinger"][0]["status"], "lastet_ned", "{list}");
    let sid = list["innsendinger"][0]["id"].as_str().unwrap().to_string();
    let doc: serde_json::Value = serde_json::from_str(file["dokument"].as_str().unwrap()).unwrap();
    assert_eq!(doc["leveranse"]["oppgavegiversLeveranseReferanse"], sid);

    // The ledger moves on after the file went: the copy keeps what was
    // reported (seen to fail when the copy read the report of today).
    post(
        &state,
        company,
        (2026, 9, 1),
        invoice(snekker_no, 100_000, 0),
    )
    .await;
    let (_, now) = call(&state, &token, "GET", &report, None).await;
    assert_eq!(now["mottakere"][1]["rapporteres_kr"], 11_000, "{now}");
    // The company's later rename does not reach the payer on a copy of
    // what was reported.
    sqlx::query("update company set name = 'Nytt Navn AS' where id = $1")
        .bind(company)
        .execute(&pool)
        .await
        .unwrap();

    let copies_uri = format!("{base}/reports/selvstendig/submissions/{sid}/copies");
    let (status, copies) = call(&state, &token, "GET", &copies_uri, None).await;
    assert_eq!(status, StatusCode::OK, "{copies}");
    let got: Vec<(String, i64)> = copies["kopier"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["navn"].as_str().unwrap().into(),
                c["rapportert_kr"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("Maler Hansen ENK".into(), 4_001),
            ("Ola Snekker".into(), 10_000)
        ]
    );
    assert_eq!(copies["kopier"][1]["party_id"], snekker.to_string());
    assert_eq!(copies["kopier"][1]["epost"], "snekker@example.test");
    assert_eq!(copies["kopier"][1]["fodselsdato"], "1993-02-26");
    assert_eq!(copies["kopier"][0]["party_id"], maler.to_string());
    assert!(copies["kopier"][0]["epost"].is_null());
    assert!(!copies.to_string().contains(NIN), "{copies}");

    // The number is in the carpenter's own copy and in nobody else's.
    let (status, own) = raw(&state, &token, &format!("{copies_uri}/1")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(own.starts_with(b"%PDF"));
    assert!(contains(&own, NIN) && contains(&own, "10 000 kr"));
    let (status, other) = raw(&state, &token, &format!("{copies_uri}/0")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(contains(&other, &maler_org) && contains(&other, "4 001 kr"));
    assert!(contains(&other, "Oppdrag AS") && !contains(&other, "Nytt Navn AS"));
    assert!(
        !contains(&other, NIN),
        "the number leaked into another's copy"
    );
    assert_eq!(
        raw(&state, &token, &format!("{copies_uri}/2")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        raw(
            &state,
            &token,
            &format!(
                "{base}/reports/selvstendig/submissions/{}/copies/0",
                Uuid::now_v7()
            )
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Rights: the report's. An outsider learns nothing, a reader reads.
    assert_eq!(
        call(&state, &outsider_token, "GET", &copies_uri, None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        raw(&state, &outsider_token, &format!("{copies_uri}/1"))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &state,
            &outsider_token,
            "POST",
            &format!("{copies_uri}/1/send"),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&state, &reader_token, "GET", &copies_uri, None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        raw(&state, &reader_token, &format!("{copies_uri}/1"))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &state,
            &reader_token,
            "POST",
            &format!("{copies_uri}/1/send"),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // No mail rail: a clear refusal, nothing logged.
    let (status, body) = call(
        &state,
        &token,
        "POST",
        &format!("{copies_uri}/1/send"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("NATS_URL"),
        "{body}"
    );

    let Some(nats) = start_nats().await else {
        return;
    };
    let js = regnmed_api::mailq::connect(&nats.url, None, None)
        .await
        .unwrap();
    state.mailq = Some(js.clone());
    // No address on the painter: refused, naming what to do.
    let (status, body) = call(
        &state,
        &token,
        "POST",
        &format!("{copies_uri}/0/send"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("e-postadresse"),
        "{body}"
    );

    let (status, sent) = call(
        &state,
        &token,
        "POST",
        &format!("{copies_uri}/1/send"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    assert_eq!(sent["to"], "snekker@example.test");

    use base64::Engine as _;
    use futures_util::StreamExt as _;
    let stream = js.get_stream(regnmed_api::mailq::STREAM).await.unwrap();
    let consumer: async_nats::jetstream::consumer::PullConsumer = stream
        .get_or_create_consumer(
            "kopi-reader",
            async_nats::jetstream::consumer::pull::Config {
                durable_name: Some("kopi-reader".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut messages = consumer.messages().await.unwrap();
    let message = tokio::time::timeout(std::time::Duration::from_secs(5), messages.next())
        .await
        .expect("the copy on the stream")
        .unwrap()
        .unwrap();
    let mail: serde_json::Value = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(mail["to"], "snekker@example.test");
    assert!(
        mail["text"].as_str().unwrap().contains("Skatteetaten"),
        "{mail}"
    );
    let pdf = base64::engine::general_purpose::STANDARD
        .decode(mail["attachments"][0]["content_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(pdf, own, "the mailed copy is the downloadable one");
    assert!(
        !mail["text"].as_str().unwrap().contains(NIN)
            && !mail["subject"].as_str().unwrap().contains(NIN),
        "the number travels only inside the copy"
    );

    let (_, copies) = call(&state, &token, "GET", &copies_uri, None).await;
    let log = copies["kopier"][1]["utsendelser"].as_array().unwrap();
    assert_eq!(log.len(), 1, "{copies}");
    assert_eq!(log[0]["to"], "snekker@example.test");
    assert_eq!(log[0]["sent_by"], "Kari Kontor");
    assert_eq!(copies["kopier"][0]["utsendelser"], json!([]));
}
