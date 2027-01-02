//! End-to-end faktura over the web API: issue an invoice (gap-free
//! number, valid KID, automatic ledger + reskontro posting), watch an
//! OCR payment identify it by KID, credit it, and verify the chain.
//! Requires DATABASE_URL (skips otherwise).

use crate::common::{
    TestIdp, give_parties_address, make_invoiceable, test_state, unique_orgnumber,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<String>,
    json: bool,
) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {bearer}"));
    if json {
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

fn record(parts: &[&str]) -> String {
    let line: String = parts.concat();
    assert_eq!(line.len(), 80, "fixture record must be 80 chars: {line}");
    line
}

/// An OCR file paying `amount` (17-digit øre) on `kid` (padded to 25).
fn ocr_file(transmission: &str, kid: &str, amount_17: &str) -> String {
    let kid_field = format!("{kid:>25}");
    [
        record(&[
            "NY000010",
            "00111222",
            transmission,
            "00008080",
            &"0".repeat(49),
        ]),
        record(&[
            "NY090020",
            "000988555",
            "0000001",
            "99991042764",
            &"0".repeat(45),
        ]),
        record(&[
            "NY091030", "0000001", "150226", "00", "20", "0", "00001", "0", amount_17, &kid_field,
            "000000",
        ]),
        record(&[
            "NY090088",
            "00000001",
            "00000003",
            amount_17,
            "150226",
            "150226",
            "150226",
            &"0".repeat(21),
        ]),
        record(&[
            "NY000089",
            "00000001",
            "00000005",
            amount_17,
            "150226",
            &"0".repeat(33),
        ]),
    ]
    .join("\n")
}

#[tokio::test]
async fn invoice_to_payment_to_credit_note_loop() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Faktura AS")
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
        ("1920", "Bankinnskudd"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunde & Co AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");

    // Issue: 2,5 timer à 4 000 kr + 25 % mva = 12 500 kr gross.
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-02-01",
                "due_date": "2026-02-15",
                "lines": [{
                    "description": "Konsulentbistand",
                    "quantity_milli": 2500,
                    "unit_price_ore": 4_000_00,
                    "vat_code": "3",
                }],
            })
            .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {issued}");
    assert_eq!(issued["invoice_no"], 1, "gap-free numbering starts at 1");
    assert_eq!(issued["net_ore"], 10_000_00);
    assert_eq!(issued["vat_ore"], 2_500_00);
    assert_eq!(issued["gross_ore"], 12_500_00);
    let kid = issued["kid"].as_str().unwrap().to_string();
    assert!(regnmed_core::kid::is_valid_mod10(&kid));
    let invoice_id = issued["invoice_id"].as_str().unwrap().to_string();

    // A bad invoice attempt (unknown vat code) must not burn a number.
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-02-02",
                "due_date": "2026-02-16",
                "lines": [{ "description": "X", "unit_price_ore": 100, "vat_code": "99" }],
            })
            .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The ledger posted and the chain holds.
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(report.vouchers_checked, 1);

    // The invoice is open for its full gross.
    let (_, list) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices?open=true"),
        &token,
        None,
        false,
    )
    .await;
    assert_eq!(list["invoices"][0]["remaining_ore"], 12_500_00);
    assert_eq!(list["invoices"][0]["kid"], kid);

    // The portal's invoice page: header, derived status and the stored
    // lines. Due 2026-02-15, so it is overdue by now.
    let (status, detail) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{invoice_id}"),
        &token,
        None,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    assert_eq!(detail["status"], "overdue");
    assert_eq!(detail["net_ore"], 10_000_00);
    assert_eq!(detail["vat_ore"], 2_500_00);
    assert_eq!(detail["lines"][0]["description"], "Konsulentbistand");
    assert_eq!(detail["lines"][0]["quantity_milli"], 2500);
    let (status, _) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{}", Uuid::new_v4()),
        &token,
        None,
        false,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "another id is no invoice of ours"
    );

    // The customer register (the portal's Kunder): the overdue amount uses
    // the invoice list's status, search and sort run in SQL, and one
    // customer can be read on its own.
    let get = |path: String| {
        let state = &state;
        let token = &token;
        async move { request(state, "GET", &path, token, None, false).await }
    };
    let (_, customers) = get(format!(
        "/companies/{company}/parties?kind=kunde&q=co&sort=overdue&desc=true&limit=10"
    ))
    .await;
    assert_eq!(customers["total"], 1, "body: {customers}");
    let customer = &customers["parties"][0];
    assert_eq!(customer["name"], "Kunde & Co AS");
    assert_eq!(customer["overdue_ore"], 12_500_00);
    assert_eq!(customer["saldo_ore"], 12_500_00);
    let customer_id = customer["party_id"].as_str().unwrap().to_string();
    let (status, one) = get(format!("/companies/{company}/parties/{customer_id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(one["party_no"], party_no.as_str());
    assert_eq!(one["overdue_ore"], 12_500_00);
    // A page sorted by something else gets the overdue amount for its own
    // rows; an unpaged listing (the pickers) does not pay for it.
    let (_, by_name) = get(format!(
        "/companies/{company}/parties?kind=kunde&sort=name&limit=10"
    ))
    .await;
    assert_eq!(by_name["parties"][0]["overdue_ore"], 12_500_00);
    let (_, unpaged) = get(format!("/companies/{company}/parties?kind=kunde")).await;
    assert!(
        unpaged["parties"][0]["overdue_ore"].is_null(),
        "body: {unpaged}"
    );
    let (_, theirs) = get(format!(
        "/companies/{company}/invoices?party_no={party_no}&limit=10"
    ))
    .await;
    assert_eq!(theirs["total"], 1);
    let (_, nobodys) = get(format!(
        "/companies/{company}/invoices?party_no=99999&limit=10"
    ))
    .await;
    assert_eq!(nobodys["total"], 0);
    let (status, _) = get(format!("/companies/{company}/parties?sort=bogus&limit=10")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Ny kunde with contact info in one request; a bad account number is
    // refused BEFORE the customer exists, so no half-made customer remains.
    let create = |body: serde_json::Value| {
        let state = &state;
        let token = &token;
        async move {
            request(
                state,
                "POST",
                &format!("/companies/{company}/parties"),
                token,
                Some(body.to_string()),
                true,
            )
            .await
        }
    };
    let (status, _) = create(serde_json::json!({
        "kind": "kunde", "name": "Halvferdig AS", "bank_account": "1234.56.78901"
    }))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, none) = get(format!(
        "/companies/{company}/parties?q=halvferdig&limit=10"
    ))
    .await;
    assert_eq!(none["total"], 0, "the refused customer was never created");
    let (status, made) = create(serde_json::json!({
        "kind": "kunde", "name": "Ny Kunde AS", "email": "post@nykunde.invalid",
        "address": "Gata 1, 0150 Oslo"
    }))
    .await;
    assert_eq!(status, StatusCode::OK, "body: {made}");
    let (_, made) = get(format!(
        "/companies/{company}/parties/{}",
        made["party_id"].as_str().unwrap()
    ))
    .await;
    assert_eq!(made["email"], "post@nykunde.invalid");
    assert_eq!(made["address"], "Gata 1, 0150 Oslo");

    // An OCR payment on the invoice's KID identifies the invoice.
    let transmission = format!("{:07}", rand_7());
    let file = ocr_file(&transmission, &kid, "00000000001250000");
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/ocr/files?account=1920"),
        &token,
        Some(file),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, payments) = request(
        &state,
        "GET",
        &format!("/companies/{company}/ocr/payments"),
        &token,
        None,
        false,
    )
    .await;
    let payment = payments["payments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["kid"] == kid.as_str())
        .expect("payment listed");
    assert_eq!(payment["invoice_no"], 1, "KID resolved to the invoice");

    // Credit note: negates, posts, auto-matches — nothing open afterwards.
    // Sent twice at once, with the invoice counter held from outside so
    // both are under way before either can finish: only one is issued.
    let mut held = state.pool.begin().await.unwrap();
    sqlx::query("select 1 from invoice_counter where company_id = $1 for update")
        .bind(company)
        .execute(&mut *held)
        .await
        .unwrap();
    let uri = format!("/companies/{company}/invoices/{invoice_id}/credit-note");
    let (first, second, ()) = tokio::join!(
        request(&state, "POST", &uri, &token, None, false),
        request(&state, "POST", &uri, &token, None, false),
        async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            held.rollback().await.unwrap();
        },
    );
    let ((status, credit), (refused_status, refused)) = if first.0 == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(status, StatusCode::OK, "body: {credit}");
    assert_eq!(refused_status, StatusCode::BAD_REQUEST, "body: {refused}");
    assert!(
        refused.to_string().contains("allerede kreditert"),
        "{refused}"
    );
    assert_eq!(credit["invoice_no"], 2, "no gap despite the failed attempt");
    assert_eq!(credit["gross_ore"], -12_500_00);

    // Nor can a credited claim be written off: its VAT is already back.
    let refused = regnmed_db::write_off_invoice(
        &state.pool,
        company,
        Uuid::parse_str(&invoice_id).unwrap(),
        chrono::Utc::now().date_naive(),
        regnmed_core::receivable_loss::Ground::OtherwiseClear,
        "Kunden er borte",
        "test",
    )
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("er kreditert"), "{refused}");

    let (_, open) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices?open=true"),
        &token,
        None,
        false,
    )
    .await;
    assert!(
        open["invoices"].as_array().unwrap().is_empty(),
        "invoice and kreditnota settle each other: {open}"
    );

    // The list's filters: status and counts are derived in SQL, newest
    // first once a limit is given, and search matches number or name.
    let list = |query: &'static str| {
        let state = &state;
        let token = &token;
        async move {
            request(
                state,
                "GET",
                &format!("/companies/{company}/invoices?{query}"),
                token,
                None,
                false,
            )
            .await
        }
    };
    let (_, credit_view) = list("status=credit&limit=50").await;
    assert_eq!(credit_view["total"], 2);
    assert_eq!(
        credit_view["invoices"][0]["status"], "credit_note",
        "newest first"
    );
    assert_eq!(credit_view["invoices"][1]["status"], "credited");
    assert_eq!(credit_view["counts"]["credited"], 1);
    assert_eq!(credit_view["counts"]["credit_note"], 1);
    let (_, open_view) = list("status=open&limit=50").await;
    assert_eq!(open_view["total"], 0, "nothing open after the kreditnota");
    let (_, by_number) = list("q=1&limit=50").await;
    assert_eq!(by_number["total"], 1);
    assert_eq!(by_number["invoices"][0]["invoice_no"], 1);
    let (_, by_name) = list("q=kunde%20%26&limit=50").await;
    assert_eq!(by_name["total"], 2, "case-insensitive part of the name");
    let (_, paged) = list("limit=1&offset=1").await;
    assert_eq!(paged["total"], 2);
    assert_eq!(paged["invoices"][0]["invoice_no"], 1);
    let (_, keyset) = list("limit=50&before=2").await;
    assert_eq!(keyset["invoices"].as_array().unwrap().len(), 1);
    assert_eq!(keyset["invoices"][0]["invoice_no"], 1);
    assert_eq!(keyset["total"], 2, "total ignores the page position");
    let (_, nothing) = list("status=open&limit=50").await;
    assert_eq!(
        nothing["counts"]["credited"], 1,
        "an empty page still counts"
    );
    let (_, wildcard) = list("q=%25&limit=50").await;
    assert_eq!(
        wildcard["total"], 0,
        "% in a search is text, not a wildcard"
    );
    let (status, _) = list("status=bogus").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Double-crediting is rejected; the chain still verifies (2 vouchers).
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices/{invoice_id}/credit-note"),
        &token,
        None,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(report.vouchers_checked, 2);
}

/// A payment recorded by hand on the invoice page: posted and matched in
/// one transaction, part payments allowed, never more than is open — and
/// two people recording the same payment at once settle it only once.
#[tokio::test]
async fn a_payment_recorded_by_hand_settles_the_invoice() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Innbetaling AS")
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
        ("1900", "Kontanter"),
        ("1920", "Bankinnskudd"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunde & Co AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");

    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-02-01",
                "due_date": "2026-02-15",
                "lines": [{
                    "description": "Konsulentbistand",
                    "quantity_milli": 1000,
                    "unit_price_ore": 10_000_00,
                    "vat_code": "3",
                }],
            })
            .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    let invoice_id = issued["invoice_id"].as_str().unwrap().to_string();
    let pay = {
        let (state, token) = (state.clone(), token.clone());
        let uri = format!("/companies/{company}/invoices/{invoice_id}/payments");
        move |body: serde_json::Value| {
            let (state, token, uri) = (state.clone(), token.clone(), uri.clone());
            async move { request(&state, "POST", &uri, &token, Some(body.to_string()), true).await }
        }
    };

    // A part payment in cash.
    let (status, paid) = pay(serde_json::json!({
        "dato": "2026-03-01", "belop_ore": 5_000_00, "konto": "1900"
    }))
    .await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    let (_, detail) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{invoice_id}"),
        &token,
        None,
        false,
    )
    .await;
    assert_eq!(detail["remaining_ore"], 7_500_00);
    assert_eq!(detail["status"], "overdue");
    assert!(detail["voucher_id"].is_string());
    let settlements = detail["settlements"].as_array().unwrap();
    assert_eq!(settlements.len(), 1);
    assert_eq!(settlements[0]["amount_ore"], 5_000_00);
    assert_eq!(settlements[0]["voucher_id"], paid["voucher_id"]);
    assert_eq!(settlements[0]["date"], "2026-03-01");

    // Refusals, each with a message the user can act on.
    for (body, needle) in [
        (
            serde_json::json!({"dato": "2026-03-02", "belop_ore": 10_000_00}),
            "7500,00",
        ),
        (
            serde_json::json!({"dato": "2026-03-02", "belop_ore": 100, "konto": "3000"}),
            "19xx",
        ),
        (
            serde_json::json!({"dato": "2999-01-01", "belop_ore": 100}),
            "fram i tid",
        ),
        (
            serde_json::json!({"dato": "2026-03-02", "belop_ore": 0}),
            "større enn null",
        ),
    ] {
        let (status, error) = pay(body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(error.to_string().contains(needle), "{body}: {error}");
    }

    // Several people record the rest at once: exactly one wins, the
    // others are told nothing is open. (The guarantee is the party lock
    // in register_invoice_payment; this harness does not reliably make
    // the attempts overlap, so the test pins the outcome, not the race.)
    let rest = serde_json::json!({"dato": "2026-03-05", "belop_ore": 7_500_00});
    let attempts = futures_util::future::join_all((0..6).map(|_| {
        let pay = pay.clone();
        let rest = rest.clone();
        tokio::spawn(async move { pay(rest).await.0 })
    }))
    .await;
    let ok = attempts
        .iter()
        .filter(|s| *s.as_ref().unwrap() == StatusCode::OK)
        .count();
    assert_eq!(ok, 1, "{attempts:?}");
    let (_, detail) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{invoice_id}"),
        &token,
        None,
        false,
    )
    .await;
    assert_eq!(detail["status"], "paid");
    assert_eq!(detail["remaining_ore"], 0);
    assert_eq!(detail["settlements"].as_array().unwrap().len(), 2);

    // A payment recorded while the invoice is being credited, queued behind
    // it on the customer's lock: the credit note settles the invoice before
    // it lets go, so the payment finds nothing open.
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-02-01",
                "due_date": "2026-02-15",
                "lines": [{
                    "description": "Konsulentbistand",
                    "quantity_milli": 1000,
                    "unit_price_ore": 1_000_00,
                    "vat_code": "3",
                }],
            })
            .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    let contested = format!(
        "/companies/{company}/invoices/{}",
        issued["invoice_id"].as_str().unwrap()
    );
    let mut held = state.pool.begin().await.unwrap();
    sqlx::query(
        "select pg_advisory_xact_lock(hashtextextended(id::text, 0))
         from party where company_id = $1 and party_no = $2",
    )
    .bind(company)
    .bind(&party_no)
    .execute(&mut *held)
    .await
    .unwrap();
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(400));
    let (credit_uri, pay_uri) = (
        format!("{contested}/credit-note"),
        format!("{contested}/payments"),
    );
    let (credit, payment, ()) = tokio::join!(
        request(&state, "POST", &credit_uri, &token, None, false),
        async {
            pause().await;
            let body = serde_json::json!({"dato": "2026-03-05", "belop_ore": 1_250_00});
            request(
                &state,
                "POST",
                &pay_uri,
                &token,
                Some(body.to_string()),
                true,
            )
            .await
        },
        async {
            pause().await;
            pause().await;
            held.rollback().await.unwrap();
        },
    );
    assert_eq!(credit.0, StatusCode::OK, "{}", credit.1);
    assert_eq!(payment.0, StatusCode::BAD_REQUEST, "{}", payment.1);
    let (_, detail) = request(&state, "GET", &contested, &token, None, false).await;
    assert_eq!(detail["status"], "credited");
    assert_eq!(detail["remaining_ore"], 0);

    // Crediting the paid invoice leaves the customer with money coming,
    // and a refund settles the credit note: first in part, then the rest.
    let send = async |uri: String, body: serde_json::Value| {
        request(&state, "POST", &uri, &token, Some(body.to_string()), true).await
    };
    let invoice_uri = format!("/companies/{company}/invoices/{invoice_id}");
    let refund = |date: &str, ore: i64| serde_json::json!({"dato": date, "belop_ore": ore});
    let (status, error) = send(format!("{invoice_uri}/refunds"), refund("2026-03-06", 100)).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an invoice is not refunded"
    );
    assert!(error.to_string().contains("kreditnotaen"), "{error}");
    let (status, credited) =
        send(format!("{invoice_uri}/credit-note"), serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{credited}");
    let note = format!(
        "/companies/{company}/invoices/{}",
        credited["invoice_id"].as_str().unwrap()
    );
    let (status, error) = send(format!("{note}/payments"), refund("2026-03-06", 100)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "nothing is paid in on it");
    assert!(error.to_string().contains("tilbakebetaling"), "{error}");
    let (status, error) = send(format!("{note}/refunds"), refund("2026-03-06", 12_500_01)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "more than is owed");
    assert!(error.to_string().contains("12500,00"), "{error}");

    let sub = format!("test|{}", Uuid::new_v4());
    let reader = regnmed_db::ensure_person(&state.pool, &sub, Some("Leser"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, reader, "les")
        .await
        .unwrap();
    let reader = idp.token(&sub, "Leser");
    let uri = format!("{note}/refunds");
    let body = refund("2026-03-06", 100).to_string();
    let (status, _) = request(&state, "POST", &uri, &reader, Some(body), true).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a reader pays nothing back");

    let (status, part) = send(format!("{note}/refunds"), refund("2026-03-06", 2_500_00)).await;
    assert_eq!(status, StatusCode::OK, "{part}");
    assert_eq!(part["remaining_ore"], -10_000_00);
    let (status, rest) = send(format!("{note}/refunds"), refund("2026-03-07", 10_000_00)).await;
    assert_eq!(status, StatusCode::OK, "{rest}");
    assert_eq!(rest["remaining_ore"], 0);
    let (_, detail) = request(&state, "GET", &note, &token, None, false).await;
    assert_eq!(detail["remaining_ore"], 0);
    assert_eq!(detail["settlements"][1]["voucher_id"], rest["voucher_id"]);
    let (status, _) = send(format!("{note}/refunds"), refund("2026-03-07", 1)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "nothing left to pay back");
    let money: i64 = sqlx::query_scalar(
        "select sum(e.amount_ore)::bigint from entry e
         join voucher v on v.id = e.voucher_id join account a on a.id = e.account_id
         where v.company_id = $1 and a.number = '1920' and v.voucher_date >= '2026-03-06'",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(money, -12_500_00, "the money left the bank");

    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(report.vouchers_checked, 8);
}

/// Tap på krav (#83) through the API: a reader cannot write a claim off;
/// the bookkeeper can, the invoice then says so with the ground and its
/// paragraph, and a later payment is taken back through its own route.
#[tokio::test]
async fn a_lost_claim_is_written_off_and_recovered_through_the_api() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Tap AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    let mut tokens = Vec::new();
    for role in ["admin", "les"] {
        let sub = format!("test|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(role), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, role)
            .await
            .unwrap();
        tokens.push(idp.token(&sub, role));
    }
    let (admin, reader) = (&tokens[0], &tokens[1]);
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Borte AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        admin,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-02-01",
                "due_date": "2026-02-15",
                "lines": [{"description": "Arbeid", "unit_price_ore": 1_000_00, "vat_code": "3"}],
            })
            .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    let invoice = format!(
        "/companies/{company}/invoices/{}",
        issued["invoice_id"].as_str().unwrap()
    );
    let write_off = serde_json::json!({
        "dato": "2026-06-01", "grunnlag": "collection_failed", "notat": "Inkasso avsluttet uten dekning"
    })
    .to_string();

    let (status, _) = request(
        &state,
        "POST",
        &format!("{invoice}/loss"),
        reader,
        Some(write_off.clone()),
        true,
    )
    .await;
    assert!(
        !status.is_success(),
        "a reader must not write off: {status}"
    );
    let (status, error) = request(
        &state,
        "POST",
        &format!("{invoice}/loss"),
        admin,
        Some(serde_json::json!({"dato": "2026-06-01", "grunnlag": "b", "notat": "x"}).to_string()),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error.to_string().contains("ukjent grunnlag"), "{error}");

    let (status, posted) = request(
        &state,
        "POST",
        &format!("{invoice}/loss"),
        admin,
        Some(write_off),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    let (_, detail) = request(&state, "GET", &invoice, admin, None, false).await;
    assert_eq!(detail["status"], "written_off");
    assert_eq!(detail["remaining_ore"], 0);
    assert_eq!(detail["tapsgrunnlag"].as_array().unwrap().len(), 4);
    let tap = &detail["tap"][0];
    assert_eq!(tap["kind"], "write_off");
    assert_eq!(tap["amount_ore"], 1_250_00);
    assert!(
        tap["ground_description"]
            .as_str()
            .unwrap()
            .contains("bokstav a")
    );

    let (status, recovered) = request(
        &state,
        "POST",
        &format!("{invoice}/loss/recovery"),
        admin,
        Some(serde_json::json!({"dato": "2026-07-01", "belop_ore": 250_00}).to_string()),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{recovered}");
    let (_, detail) = request(&state, "GET", &invoice, admin, None, false).await;
    assert_eq!(detail["tap"][1]["kind"], "recovery");
    regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
}

fn rand_7() -> u32 {
    u32::from_be_bytes(Uuid::new_v4().as_bytes()[..4].try_into().unwrap()) % 10_000_000
}

/// A migrated company continues its old invoice series (#419 F12): the
/// start can be set — and corrected — until the first invoice, which
/// then carries it (KID included), and is refused from then on.
#[tokio::test]
async fn a_migrated_company_continues_its_invoice_series() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let reader_sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let reader = regnmed_db::ensure_person(&state.pool, &reader_sub, Some("Lese Leif"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Flyttet AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "bokforing")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, reader, "les")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunde & Co AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");
    let reader_token = idp.token(&reader_sub, "Lese Leif");
    let uri = format!("/companies/{company}/invoices/series");
    let put = |token: &str, n: i64| {
        let (state, uri, token) = (state.clone(), uri.clone(), token.to_string());
        async move {
            let body = serde_json::json!({ "first_number": n }).to_string();
            request(&state, "PUT", &uri, &token, Some(body), true).await
        }
    };

    let (status, series) = request(&state, "GET", &uri, &reader_token, None, false).await;
    assert_eq!(status, StatusCode::OK, "{series}");
    assert_eq!(series["next_number"], 1);
    assert_eq!(series["started"], false);
    assert!(series["first_number"].is_null());

    let (status, _) = put(&reader_token, 2045).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "reading invoices is not issuing them"
    );
    let (status, refused) = put(&token, 0).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

    // Starting at 1 is the counter at zero, and a typo is corrected freely.
    let (status, series) = put(&token, 1).await;
    assert_eq!(status, StatusCode::OK, "{series}");
    assert_eq!(series["next_number"], 1);
    let (status, _) = put(&token, 2044).await;
    assert_eq!(status, StatusCode::OK);
    let (status, series) = put(&token, 2045).await;
    assert_eq!(status, StatusCode::OK, "{series}");
    assert_eq!(series["next_number"], 2045);
    assert_eq!(series["first_number"], 2045);
    assert_eq!(series["first_number_set_by"], "Kari Bokfører");
    assert!(series["first_number_set_at"].is_string());

    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-02-01",
                "due_date": "2026-02-15",
                "lines": [{
                    "description": "Første faktura i regnmed",
                    "quantity_milli": 1000,
                    "unit_price_ore": 1_000_00,
                    "vat_code": "3",
                }],
            })
            .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    assert_eq!(issued["invoice_no"], 2045);
    assert_eq!(
        issued["kid"],
        regnmed_core::invoice::invoice_kid(2045, Default::default())
            .unwrap()
            .as_str()
    );

    // The series is running: the start cannot move, not even back.
    let (status, refused) = put(&token, 1).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(refused.to_string().contains("allerede i gang"), "{refused}");
    let (_, series) = request(&state, "GET", &uri, &token, None, false).await;
    assert_eq!(series["started"], true);
    assert_eq!(series["next_number"], 2046);
    assert_eq!(series["first_number"], 2045);
}

/// #90: an advance registered on the customer is suggested on the
/// customer card and taken back by the invoice, which then asks only for
/// the rest; a reader can do neither.
#[tokio::test]
async fn an_advance_is_registered_and_taken_back_by_the_invoice() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Forskudd AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    let mut tokens = Vec::new();
    for role in ["admin", "les"] {
        let sub = format!("test|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(role), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, role)
            .await
            .unwrap();
        tokens.push(idp.token(&sub, role));
    }
    let (admin, reader) = (&tokens[0], &tokens[1]);
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (party_id, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Byggherre AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;

    let advance = format!("/companies/{company}/parties/{party_id}/advances");
    let body =
        serde_json::json!({"dato": "2026-02-01", "belop_ore": 2_000_00, "notat": "Depositum"})
            .to_string();
    let (status, _) = request(&state, "POST", &advance, reader, Some(body.clone()), true).await;
    assert!(!status.is_success(), "a reader must not register: {status}");
    let (status, posted) = request(&state, "POST", &advance, admin, Some(body), true).await;
    assert_eq!(status, StatusCode::OK, "{posted}");

    let party = format!("/companies/{company}/parties/{party_id}");
    let (_, card) = request(&state, "GET", &party, reader, None, false).await;
    assert_eq!(card["forskudd_ore"], 2_000_00);

    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        admin,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-03-01",
                "due_date": "2026-03-15",
                "forskudd_ore": 2_000_00,
                "lines": [{"description": "Arbeid", "unit_price_ore": 4_000_00, "vat_code": "3"}],
            })
            .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    let (_, detail) = request(
        &state,
        "GET",
        &format!(
            "/companies/{company}/invoices/{}",
            issued["invoice_id"].as_str().unwrap()
        ),
        reader,
        None,
        false,
    )
    .await;
    assert_eq!(detail["forskudd_ore"], 2_000_00);
    assert_eq!(detail["remaining_ore"], 3_000_00, "{detail}");
    let (_, card) = request(&state, "GET", &party, reader, None, false).await;
    assert_eq!(card["forskudd_ore"], 0);
}

/// #94: a line discount is part of the agreed price. It is stored on the
/// line, shown on the PDF and the EHF, posted as the net amount only, and
/// a credit note gives back exactly what the invoice charged. The
/// customer's standing discount is kept on the card for the editor.
#[tokio::test]
async fn a_line_discount_is_shown_posted_net_and_mirrored_by_the_credit_note() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Rabatt AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("admin"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    let admin = &idp.token(&sub, "admin");
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let buyer_orgnumber = unique_orgnumber();
    let (party_id, party_no) = regnmed_db::create_party(
        &state.pool,
        company,
        "kunde",
        "Storkunde AS",
        Some(&buyer_orgnumber),
        None,
    )
    .await
    .unwrap();
    give_parties_address(&state.pool, company).await;

    // The standing discount: kept on the card, refused outside 0–100 %.
    let contact = format!("/companies/{company}/parties/{party_id}/contact");
    for (bp, expected) in [(10_001, StatusCode::BAD_REQUEST), (1_500, StatusCode::OK)] {
        let body = serde_json::json!({"standard_rabatt_bp": bp}).to_string();
        let (status, reply) = request(&state, "PUT", &contact, admin, Some(body), true).await;
        assert_eq!(status, expected, "{bp}: {reply}");
    }
    let party = format!("/companies/{company}/parties/{party_id}");
    let (_, card) = request(&state, "GET", &party, admin, None, false).await;
    assert_eq!(card["standard_rabatt_bp"], 1_500, "{card}");

    let invoices = format!("/companies/{company}/invoices");
    let invoice = |discount_bp: i64| {
        serde_json::json!({
            "party_no": party_no,
            "invoice_date": "2026-03-01",
            "due_date": "2026-03-15",
            "lines": [
                // 2 × 4 000 = 8 000, 12,5 % off = 7 000, mva 1 750.
                {"description": "Arbeid", "quantity_milli": 2_000, "unit_price_ore": 4_000_00,
                 "rabatt_bp": discount_bp, "vat_code": "3"},
                {"description": "Frakt", "unit_price_ore": 500_00, "vat_code": "3"},
            ],
        })
        .to_string()
    };
    let (status, refused) = request(
        &state,
        "POST",
        &invoices,
        admin,
        Some(invoice(10_001)),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (status, issued) =
        request(&state, "POST", &invoices, admin, Some(invoice(1_250)), true).await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    assert_eq!(issued["gross_ore"], 9_375_00, "(7 000 + 500) × 1,25");
    let invoice_id = issued["invoice_id"].as_str().unwrap();

    let (_, detail) = request(
        &state,
        "GET",
        &format!("{invoices}/{invoice_id}"),
        admin,
        None,
        false,
    )
    .await;
    assert_eq!(detail["lines"][0]["rabatt_bp"], 1_250, "{detail}");
    assert_eq!(
        detail["lines"][0]["unit_price_ore"], 4_000_00,
        "list price kept"
    );
    assert_eq!(detail["lines"][0]["net_ore"], 7_000_00);
    assert_eq!(detail["lines"][1]["rabatt_bp"], 0);
    assert_eq!(detail["remaining_ore"], 9_375_00);

    // Revenue is posted net: the discount is never a cost line of its own.
    let revenue: i64 = sqlx::query_scalar(
        "select coalesce(sum(e.amount_ore), 0)::bigint from entry e
         join account a on a.id = e.account_id
         join invoice i on i.voucher_id = e.voucher_id
         where i.id = $1 and a.number = '3000'",
    )
    .bind(Uuid::parse_str(invoice_id).unwrap())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(revenue, -7_500_00);

    let pdf = raw(&state, &format!("{invoices}/{invoice_id}/pdf"), admin).await;
    assert!(contains(&pdf, b"Rabatt"), "the PDF shows the discount");
    assert!(contains(&pdf, b"12,50 %"));
    let ehf = String::from_utf8(raw(&state, &format!("{invoices}/{invoice_id}/ehf"), admin).await)
        .unwrap();
    assert!(
        ehf.contains("<cbc:Amount currencyID=\"NOK\">1000.00</cbc:Amount>"),
        "the EHF carries the line allowance: {ehf}"
    );

    // The credit note copies the discount, so it gives back 9 375, not
    // the undiscounted 11 125.
    let (status, credit) = request(
        &state,
        "POST",
        &format!("{invoices}/{invoice_id}/credit-note"),
        admin,
        None,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{credit}");
    assert_eq!(credit["gross_ore"], -9_375_00, "{credit}");
}

async fn raw(state: &AppState, uri: &str, bearer: &str) -> Vec<u8> {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}
