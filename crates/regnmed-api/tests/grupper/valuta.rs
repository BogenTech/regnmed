//! Flervaluta end to end: dated kurser (manual + validation), an EUR
//! invoice posted in NOK with hash-covered valutainformasjon (format
//! v4), realized agio posted in the same transaction as the valuta
//! match, urealisert kursregulering with its reversal, the posting
//! sanity bound against unit mistakes, and SAF-T currency fields.
//! Requires DATABASE_URL (skips otherwise).

use crate::common::{
    TestIdp, give_parties_address, make_invoiceable, test_state, unique_orgnumber,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};
use regnmed_core::Ore;
use regnmed_core::currency::Currency;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<String>,
) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {bearer}"));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let response = router(state.clone())
        .oneshot(builder.body(Body::from(body.unwrap_or_default())).unwrap())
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

async fn balance(state: &AppState, company: Uuid, account: &str) -> i64 {
    sqlx::query_scalar(
        "select coalesce(sum(e.amount_ore), 0)::bigint
         from entry e join account a on a.id = e.account_id
         where a.company_id = $1 and a.number = $2",
    )
    .bind(company)
    .bind(account)
    .fetch_one(&state.pool)
    .await
    .unwrap()
}

fn entry(account: &str, amount: i64, currency: Option<Currency>) -> EntryDraft {
    EntryDraft {
        account_number: account.into(),
        amount: Ore(amount),
        vat_code: None,
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency,
    }
}

#[tokio::test]
async fn valuta_invoice_agio_and_regulation() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Valuta Ansvarlig"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Eksport AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
        ("1920", "Bank"),
        ("8060", "Valutagevinst"),
        ("8160", "Valutatap"),
        ("1508", "Urealisert kursregulering"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Sveits Kunde AG", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Valuta Ansvarlig");
    let base = format!("/companies/{company}");

    // Rates: manual registration with kilde; garbage rejected.
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/currency/rates"),
        &token,
        Some(
            serde_json::json!({ "valuta": "CHF", "dato": "2026-07-01", "kurs": "11,50" })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/currency/rates"),
        &token,
        Some(
            serde_json::json!({ "valuta": "CHF", "dato": "2026-07-01", "kurs": "abc" }).to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, rates) = request(
        &state,
        "GET",
        &format!("{base}/currency/rates"),
        &token,
        None,
    )
    .await;
    let chf = rates["rates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["valuta"] == "CHF")
        .expect("CHF in the rate list");
    // The table is GLOBAL and append-only; this test's own inserts are
    // idempotent (on conflict do nothing), so the newest CHF rate is
    // deterministic across re-runs: the 2026-12-31 year-end rate once
    // the full test has run at least once, else 2026-07-01.
    assert!(chf["kurs"] == "11.500000" || chf["kurs"] == "12.000000");

    // EUR invoice: 100 EUR à kurs 11,50 → 1 150 kr posted, document in
    // cent, valutainformasjon on the entries and inside the v4 hash.
    let (status, issued) = request(
        &state,
        "POST",
        &format!("{base}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no, "invoice_date": "2026-07-02", "due_date": "2026-07-16",
                "valuta": "CHF",
                "lines": [{ "description": "Konsulentbistand", "unit_price_ore": 100_00,
                            "vat_code": "52" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {issued}");
    assert_eq!(issued["gross_ore"], 100_00, "dokumentbeløp i cent");
    assert_eq!(issued["gross_nok_ore"], 1_150_00, "bokført i NOK");
    let invoice_id = issued["invoice_id"].as_str().unwrap().to_string();
    let receivable: (Uuid, Option<String>, Option<i64>, Option<i64>) = sqlx::query_as(
        "select e.id, e.valuta, e.valutabelop_cent, e.kurs_micro
         from invoice i join entry e on e.id = i.receivable_entry_id where i.id = $1",
    )
    .bind(Uuid::parse_str(&invoice_id).unwrap())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(receivable.1.as_deref(), Some("CHF"));
    assert_eq!(receivable.2, Some(100_00));
    assert_eq!(receivable.3, Some(11_500_000));
    assert_eq!(balance(&state, company, "1500").await, 1_150_00);

    // Unit mistakes are refused at posting (kurs off by ten).
    let bad = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: chrono::NaiveDate::from_ymd_opt(2026, 7, 3).unwrap(),
        description: "Feil enheter".into(),
        reverses: None,
        entries: vec![
            entry(
                "1920",
                1_150_00,
                Some(Currency {
                    code: "CHF".into(),
                    amount_cent: 100_00,
                    rate_micro: 115_000_000,
                }),
            ),
            entry("3000", -1_150_00, None),
        ],
    };
    let result = regnmed_db::post_voucher(&state.pool, company, &bad, "test").await;
    assert!(
        result.is_err() && format!("{:#}", result.unwrap_err()).contains("enhetene"),
        "kurs off by 10 must be refused"
    );

    // Payment: 100 EUR at 11,60 → 1 160 kr into the bank.
    let payment = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: chrono::NaiveDate::from_ymd_opt(2026, 7, 10).unwrap(),
        description: "Innbetaling EUR".into(),
        reverses: None,
        entries: vec![
            entry(
                "1920",
                1_160_00,
                Some(Currency {
                    code: "CHF".into(),
                    amount_cent: 100_00,
                    rate_micro: 11_600_000,
                }),
            ),
            EntryDraft {
                party_no: Some(party_no.clone()),
                ..entry(
                    "1500",
                    -1_160_00,
                    Some(Currency {
                        code: "CHF".into(),
                        amount_cent: -100_00,
                        rate_micro: 11_600_000,
                    }),
                )
            },
        ],
    };
    let posted = regnmed_db::post_voucher(&state.pool, company, &payment, "test")
        .await
        .unwrap();
    let payment_entry: Uuid =
        sqlx::query_scalar("select id from entry where voucher_id = $1 and party_id is not null")
            .bind(posted.id)
            .fetch_one(&state.pool)
            .await
            .unwrap();

    // Valuta match: agio posts in the SAME transaction; both sides
    // close to exactly zero and the gevinst lands on 8060.
    let (status, matched) = request(
        &state,
        "POST",
        &format!("{base}/reskontro/matches"),
        &token,
        Some(
            serde_json::json!({
                "entry_a": receivable.0, "entry_b": payment_entry, "valuta_cent": 100_00,
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {matched}");
    assert_eq!(matched["agio_ore"], 1_000, "10 kr gevinst");
    assert_eq!(balance(&state, company, "8060").await, -1_000);
    assert_eq!(
        balance(&state, company, "1500").await,
        0,
        "reskontro i null"
    );
    let open_items: i64 = sqlx::query_scalar(
        "select count(*) from entry e
         join voucher v on v.id = e.voucher_id
         where v.company_id = $1 and e.party_id is not null
           and e.amount_ore <> coalesce((select sum(m.amount_ore) from reskontro_match m
                                         where m.entry_a = e.id), 0)
                             + coalesce((select sum(-m.amount_ore) from reskontro_match m
                                         where m.entry_b = e.id), 0)",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(open_items, 0, "every reskontro item fully closed");

    // Both rows of the settlement are named as such, and neither can be
    // undone on its own: the agio voucher would be left behind.
    let party_id: Uuid = sqlx::query_scalar("select party_id from entry where id = $1")
        .bind(payment_entry)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    let (_, history) = request(
        &state,
        "GET",
        &format!("{base}/parties/{party_id}/matches"),
        &token,
        None,
    )
    .await;
    let rows = history["matches"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "settlement + agio transfer: {history}");
    for m in rows {
        assert_eq!(m["currency_settlement"], true, "{m}");
        let (status, body) = request(
            &state,
            "DELETE",
            &format!(
                "{base}/reskontro/matches/{}",
                m["match_id"].as_str().unwrap()
            ),
            &token,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.to_string().contains("valutaoppgjør"), "{body}");
    }

    // Open 200 EUR invoice + year-end kurs 12,00 → urealisert +100 kr,
    // posted with its reversal the day after in one transaction.
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no, "invoice_date": "2026-07-02", "due_date": "2026-08-01",
                "valuta": "CHF",
                "lines": [{ "description": "Lisens", "unit_price_ore": 200_00, "vat_code": "52" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/currency/rates"),
        &token,
        Some(
            serde_json::json!({ "valuta": "CHF", "dato": "2026-12-31", "kurs": "12.00" })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, revaluation) = request(
        &state,
        "POST",
        &format!("{base}/currency/regulate"),
        &token,
        Some(serde_json::json!({ "dato": "2026-12-31", "balansekonto": "1508" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {revaluation}");
    assert_eq!(revaluation["diff_ore"], 100_00, "200 EUR × (12,00 − 11,50)");
    assert!(revaluation["voucher"].is_string() && revaluation["reversal"].is_string());
    assert_eq!(
        balance(&state, company, "1508").await,
        0,
        "reversalen nuller"
    );
    let reversal_links: i64 = sqlx::query_scalar(
        "select count(*) from voucher where company_id = $1 and reverses_voucher_id is not null",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(reversal_links, 1);

    // The chain (v4) verifies over the lot.
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(
        report.vouchers_checked, 6,
        "faktura, betaling, agio, faktura 2, regulering, reversal"
    );

    // SAF-T carries the currency fields per spec.
    let input = regnmed_db::saft::load_saft_input(
        &state.pool,
        company,
        chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        chrono::NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
        "Valuta",
        "Ansvarlig",
    )
    .await
    .unwrap();
    let xml = regnmed_core::saft::render(&input).unwrap();
    assert!(xml.contains("<CurrencyCode>CHF</CurrencyCode>"));
    assert!(xml.contains("<CurrencyAmount>100.00</CurrencyAmount>"));
    assert!(xml.contains("<ExchangeRate>11.500000</ExchangeRate>"));
    // XSD validation when xmllint is available (CI has it).
    let dir = std::env::temp_dir().join(format!("saft-valuta-{company}"));
    std::fs::create_dir_all(&dir).unwrap();
    let xml_path = dir.join("audit.xml");
    std::fs::write(&xml_path, &xml).unwrap();
    let xsd = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/saft/Norwegian_SAF-T_Financial_Schema_v_1.30.xsd"
    );
    match std::process::Command::new("xmllint")
        .args(["--noout", "--schema", xsd])
        .arg(&xml_path)
        .output()
    {
        Ok(output) => assert!(
            output.status.success(),
            "XSD validation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
    }
}

/// Paying a currency invoice from the invoice itself: the preview says
/// what the posting then does, the difference is booked on the payment
/// date, and full, partial and credited invoices all end at zero in both
/// NOK and the currency. The agio accounts are not in the chart here:
/// the first settlement must add them.
#[tokio::test]
async fn a_currency_invoice_is_paid_from_the_invoice() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Valuta Betaler"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Oppgjør AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [("1500", "Kundefordringer"), ("3000", "Salgsinntekt")] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Zürich AG", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Valuta Betaler");
    let base = format!("/companies/{company}");
    // The same row the other test registers: the table is global.
    let rate = serde_json::json!({ "valuta": "CHF", "dato": "2026-07-01", "kurs": "11,50" });
    let uri = format!("{base}/currency/rates");
    let (status, _) = request(&state, "POST", &uri, &token, Some(rate.to_string())).await;
    assert_eq!(status, StatusCode::OK);

    let issue = async || {
        let body = serde_json::json!({
            "party_no": party_no, "invoice_date": "2026-07-02", "due_date": "2026-07-16",
            "valuta": "CHF",
            "lines": [{ "description": "Rådgivning", "unit_price_ore": 100_00, "vat_code": "52" }],
        });
        let uri = format!("{base}/invoices");
        let (status, issued) = request(&state, "POST", &uri, &token, Some(body.to_string())).await;
        assert_eq!(status, StatusCode::OK, "{issued}");
        format!("{uri}/{}", issued["invoice_id"].as_str().unwrap())
    };
    let pay = async |invoice: &str, query: &str, nok: i64, cent: Option<i64>| {
        let body = serde_json::json!({
            "dato": "2026-07-10", "belop_ore": nok, "valuta_cent": cent,
        });
        let uri = format!("{invoice}/payments{query}");
        request(&state, "POST", &uri, &token, Some(body.to_string())).await
    };
    let detail = async |invoice: &str| request(&state, "GET", invoice, &token, None).await.1;
    let vouchers = async || -> i64 {
        sqlx::query_scalar("select count(*) from voucher where company_id = $1")
            .bind(company)
            .fetch_one(&state.pool)
            .await
            .unwrap()
    };

    // Full payment at a gain. The preview books nothing.
    let full = issue().await;
    let before = vouchers().await;
    let (status, preview) = pay(&full, "?preview=true", 1_160_00, Some(100_00)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["agio_ore"], 10_00);
    assert_eq!(preview["remaining_ore"], 0);
    assert_eq!(preview["remaining_valuta_cent"], 0);
    assert!(preview["voucher"].is_null(), "{preview}");
    assert_eq!(vouchers().await, before, "a preview posts nothing");
    assert_eq!(detail(&full).await["remaining_valuta_cent"], 100_00);

    // Refused: no currency amount, and more currency than is open.
    let (status, error) = pay(&full, "", 1_160_00, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error.to_string().contains("CHF"), "{error}");
    let (status, error) = pay(&full, "", 1_160_00, Some(100_01)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error.to_string().contains("100,00 CHF"), "{error}");

    let (status, paid) = pay(&full, "", 1_160_00, Some(100_00)).await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    assert_eq!(paid["agio_ore"], preview["agio_ore"]);
    let after = detail(&full).await;
    assert_eq!(after["status"], "paid");
    assert_eq!(after["remaining_ore"], 0);
    assert_eq!(after["remaining_valuta_cent"], 0);
    assert_eq!(balance(&state, company, "1920").await, 1_160_00);
    assert_eq!(balance(&state, company, "8060").await, -10_00);
    assert_eq!(balance(&state, company, "1500").await, 0);
    let (agio_date, text): (chrono::NaiveDate, String) = sqlx::query_as(
        "select v.voucher_date, v.description from voucher v
         join entry e on e.voucher_id = v.id join account a on a.id = e.account_id
         where v.company_id = $1 and a.number = '8060'",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(agio_date.to_string(), "2026-07-10", "dated as the payment");
    assert!(
        text.contains(paid["voucher"].as_str().unwrap()),
        "names the payment it explains: {text}"
    );
    let (status, _) = pay(&full, "", 1_00, Some(1)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "nothing left to pay");

    // Three part payments whose shares do not divide evenly, at a loss.
    // 33,33 of 100 CHF is 383,295 kr: the rounding must not leave an øre.
    let parts = issue().await;
    let (status, first) = pay(&parts, "", 380_00, Some(33_33)).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["agio_ore"], -3_30);
    let after = detail(&parts).await;
    assert_ne!(after["status"], "paid");
    assert_eq!(after["remaining_ore"], 1_150_00 - 383_30);
    assert_eq!(after["remaining_valuta_cent"], 66_67);
    for cent in [33_33, 33_34] {
        let (status, body) = pay(&parts, "", 380_00, Some(cent)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let after = detail(&parts).await;
    assert_eq!(after["status"], "paid");
    assert_eq!(after["remaining_ore"], 0);
    assert_eq!(after["remaining_valuta_cent"], 0);
    assert_eq!(balance(&state, company, "8160").await, 10_00);
    assert_eq!(balance(&state, company, "1500").await, 0);

    // A credit note closes the invoice in both, with no agio.
    let credited = issue().await;
    let uri = format!("{credited}/credit-note");
    let (status, _) = request(&state, "POST", &uri, &token, Some("{}".into())).await;
    assert_eq!(status, StatusCode::OK);
    let after = detail(&credited).await;
    assert_eq!(after["status"], "credited");
    assert_eq!(after["remaining_ore"], 0);
    assert_eq!(after["remaining_valuta_cent"], 0);
    assert_eq!(balance(&state, company, "8060").await, -10_00);

    // Crediting the invoice paid at a gain and paying 100 CHF back for less
    // than the 1 150 kr it is booked at is a gain too, and closes the note.
    let uri = format!("{full}/credit-note");
    let (status, note) = request(&state, "POST", &uri, &token, Some("{}".into())).await;
    assert_eq!(status, StatusCode::OK, "{note}");
    let note = format!("{base}/invoices/{}", note["invoice_id"].as_str().unwrap());
    let uri = format!("{note}/refunds");
    let body = serde_json::json!({
        "dato": "2026-07-11", "belop_ore": 1_120_00, "valuta_cent": 100_00,
    });
    let (status, refund) = request(&state, "POST", &uri, &token, Some(body.to_string())).await;
    assert_eq!(status, StatusCode::OK, "{refund}");
    assert_eq!(refund["agio_ore"], 30_00);
    assert_eq!(refund["remaining_ore"], 0);
    assert_eq!(refund["remaining_valuta_cent"], 0);
    assert_eq!(detail(&note).await["remaining_valuta_cent"], 0);
    assert_eq!(balance(&state, company, "8060").await, -40_00);
    assert_eq!(balance(&state, company, "1500").await, 0);

    // Every party entry is closed, payments and transfers included.
    let open: i64 = sqlx::query_scalar(
        "select count(*) from subledger_entry_open o join voucher v on v.id = o.voucher_id
         where v.company_id = $1 and o.remaining_ore <> 0",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(open, 0);
    regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();

    // A match made in NOK alone leaves the currency open; settling the
    // currency on top of it would book agio that never happened.
    let mixed = issue().await;
    let nok_payment = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: chrono::NaiveDate::from_ymd_opt(2026, 7, 10).unwrap(),
        description: "Innbetaling uten valuta".into(),
        reverses: None,
        entries: vec![
            entry("1920", 1_000_00, None),
            EntryDraft {
                party_no: Some(party_no.clone()),
                ..entry("1500", -1_000_00, None)
            },
        ],
    };
    let posted = regnmed_db::post_voucher(&state.pool, company, &nok_payment, "test")
        .await
        .unwrap();
    let (receivable, payment): (Uuid, Uuid) = sqlx::query_as(
        "select (select receivable_entry_id from invoice where id = $1),
                (select id from entry where voucher_id = $2 and party_id is not null)",
    )
    .bind(Uuid::parse_str(mixed.rsplit('/').next().unwrap()).unwrap())
    .bind(posted.id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    regnmed_db::match_items(&state.pool, company, receivable, payment, 1_000_00, "test")
        .await
        .unwrap();
    let (status, error) = pay(&mixed, "", 1_150_00, Some(100_00)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error.to_string().contains("løs opp"), "{error}");
}

/// A payment in a low-value currency derives its rate from two amounts,
/// and six decimals cannot carry it: 130 000 kr for 3 000 000 JPY must
/// not be taken for a unit mistake.
#[tokio::test]
async fn a_large_payment_in_a_small_currency_is_not_a_unit_mistake() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Yen AS")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for number in ["1920", "3000"] {
        regnmed_db::ensure_account(&state.pool, company, number, number)
            .await
            .unwrap();
    }
    let draft = |rate_micro| VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: chrono::NaiveDate::from_ymd_opt(2026, 7, 3).unwrap(),
        description: "JPY".into(),
        reverses: None,
        entries: vec![
            // 0,0433335 kr per JPY: at 0,043333 that is 1,49 kr off.
            entry(
                "1920",
                130_000_49,
                Some(Currency {
                    code: "JPY".into(),
                    amount_cent: 3_000_000_00,
                    rate_micro,
                }),
            ),
            entry("3000", -130_000_49, None),
        ],
    };
    assert!(
        regnmed_db::post_voucher(&state.pool, company, &draft(43_333), "test")
            .await
            .is_ok()
    );
    assert!(
        regnmed_db::post_voucher(&state.pool, company, &draft(433_330), "test")
            .await
            .is_err()
    );
}
