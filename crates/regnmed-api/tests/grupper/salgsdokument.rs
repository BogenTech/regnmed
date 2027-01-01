//! Tilbud → ordre → faktura end to end: gap-free series per kind, the
//! one-way status trapp, lossless conversion with chain links, the
//! ordinary atomic invoice path at the end, and the guards (edit after
//! akseptert, double ordre, double faktura). Requires DATABASE_URL
//! (skips otherwise).

use crate::common::{
    TestIdp, give_parties_address, make_invoiceable, test_state, unique_orgnumber,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn send(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<String>,
) -> (StatusCode, Vec<u8>) {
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
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, bytes.to_vec())
}

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<String>,
) -> (StatusCode, serde_json::Value) {
    let (status, bytes) = send(state, method, uri, bearer, body).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[tokio::test]
async fn quote_order_invoice_chain() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Tilbud & Co AS")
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
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kjøper AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");

    // Tilbud 1: utkast, editable.
    let (status, quote) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "lines": [{ "description": "Prosjektering", "unit_price_ore": 50_000_00, "vat_code": "3" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {quote}");
    assert_eq!(quote["doc_no"], 1, "own gap-free series");
    let quote_id = quote["id"].as_str().unwrap().to_string();

    // Edit while utkast: negotiated down with a 10 % discount (#94), so
    // the list price stays 50 000 and the line is 45 000 -- and every
    // step below (ordre, faktura) has to carry the discount to get there.
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/quotes/{quote_id}"),
        &token,
        Some(
            serde_json::json!({
                "lines": [{ "description": "Prosjektering", "unit_price_ore": 50_000_00, "rabatt_bp": 1_000, "vat_code": "3" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The editor reads the lines back as they now stand; another
    // company's id is a 404, like every other read.
    let (status, read) = request(
        &state,
        "GET",
        &format!("/companies/{company}/quotes/{quote_id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["lines"].as_array().unwrap().len(), 1);
    assert_eq!(read["lines"][0]["unit_price_ore"], 50_000_00);
    assert_eq!(read["lines"][0]["rabatt_bp"], 1_000);
    assert_eq!(read["lines"][0]["quantity_milli"], 1000);
    assert_eq!(read["lines"][0]["description"], "Prosjektering");
    let (status, _) = request(
        &state,
        "GET",
        &format!("/companies/{company}/quotes/{}", Uuid::new_v4()),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Tilbud PDF renders with the current state.
    let (status, pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/quotes/{quote_id}/pdf"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf.starts_with(b"%PDF-1.4"));
    assert!(find(&pdf, b"TILBUD").is_some());
    assert!(find(&pdf, b"Tilbudsnr").is_some());
    assert!(
        find(&pdf, b"45 000,00").is_some(),
        "the discounted line on the PDF"
    );
    assert!(find(&pdf, b"Rabatt").is_some(), "and the discount itself");
    assert!(find(&pdf, b"KID").is_none(), "a tilbud is not payable");
    assert!(find(&pdf, b"BETALINGSINFORMASJON").is_none());

    // utkast → sendt → akseptert; avslått/backwards is rejected after.
    for s in ["sendt", "akseptert"] {
        let (status, body) = request(
            &state,
            "POST",
            &format!("/companies/{company}/quotes/{quote_id}/status"),
            &token,
            Some(serde_json::json!({ "status": s }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "→ {s}: {body}");
    }
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes/{quote_id}/status"),
        &token,
        Some(serde_json::json!({ "status": "avslatt" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "trappen er enveis");

    // Editing an accepted tilbud is rejected.
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/quotes/{quote_id}"),
        &token,
        Some(
            serde_json::json!({
                "lines": [{ "description": "X", "unit_price_ore": 1, "vat_code": "3" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Akseptert tilbud → ordre (lines copied); a second ordre from the
    // same tilbud is rejected.
    let (status, order) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes/{quote_id}/order"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {order}");
    assert_eq!(order["doc_no"], 1, "ordre series starts at 1");
    let order_id = order["order_id"].as_str().unwrap().to_string();
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes/{quote_id}/order"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "one ordre per tilbud");

    // Ordrebekreftelse PDF.
    let (status, order_pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/orders/{order_id}/pdf"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(find(&order_pdf, b"ORDREBEKREFTELSE").is_some());

    // Ordre → faktura through the ordinary path; chain + PDF verified;
    // links carried; second conversion rejected.
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/orders/{order_id}/invoice"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {issued}");
    assert_eq!(issued["invoice_no"], 1);
    assert_eq!(
        issued["gross_ore"], 56_250_00,
        "50 000 − 10 % + 25 % mva: the discount travelled tilbud → ordre → faktura"
    );
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(report.vouchers_checked, 1);
    assert_eq!(
        regnmed_db::verify_attachments(&state.pool, company)
            .await
            .unwrap(),
        1,
        "the invoice got its stored PDF"
    );
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/orders/{order_id}/invoice"),
        &token,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "nothing is left to invoice"
    );

    // The listing carries the whole chain: T-1 → O-1 → faktura 1.
    let (_, orders) = request(
        &state,
        "GET",
        &format!("/companies/{company}/orders"),
        &token,
        None,
    )
    .await;
    let row = &orders["documents"][0];
    assert_eq!(row["status"], "fakturert");
    assert_eq!(row["tilbud_no"], 1);
    assert_eq!(row["invoices"][0]["invoice_no"], 1);

    // Avslått path: a rejected tilbud is history, not a hole — the next
    // tilbud takes number 3.
    let (_, rejected) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "lines": [{ "description": "Noe annet", "unit_price_ore": 1_000_00 }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(rejected["doc_no"], 2);
    let rejected_id = rejected["id"].as_str().unwrap();
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes/{rejected_id}/status"),
        &token,
        Some(serde_json::json!({ "status": "avslatt" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes/{rejected_id}/order"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "avslått blir aldri ordre");
    let (_, third) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "lines": [
                    { "description": "Tredje", "unit_price_ore": 103, "rabatt_bp": 1_000 },
                    { "description": "Fjerde", "unit_price_ore": 5, "rabatt_bp": 1_000 },
                ],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(third["doc_no"], 3, "rejected tilbud is history, not a hole");
    // The list is summed in SQL and has to round like core: 93 + 4 øre.
    // Truncating gives 96, rounding quantity × price × 0,9 gives 98.
    let (_, quotes) = request(
        &state,
        "GET",
        &format!("/companies/{company}/quotes"),
        &token,
        None,
    )
    .await;
    let row = quotes["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == third["id"])
        .unwrap();
    assert_eq!(row["netto_ore"], 97, "rounded like the document");

    // A direct ordre (no tilbud) also works.
    let (status, direct) = request(
        &state,
        "POST",
        &format!("/companies/{company}/orders"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "lines": [{ "description": "Hasteordre", "unit_price_ore": 2_000_00, "vat_code": "3" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {direct}");
    assert_eq!(direct["doc_no"], 2, "ordre series continues");
}

/// An ordre is invoiced as it is delivered: each invoice takes its part,
/// never more than what is left, and the ordre closes with the last one.
#[tokio::test]
async fn an_order_is_invoiced_in_parts_as_it_is_delivered() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Delvis AS")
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
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kjøper AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");
    let orders = format!("/companies/{company}/orders");

    let (status, order) = request(
        &state,
        "POST",
        &orders,
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "lines": [
                    { "description": "Stol", "quantity_milli": 10_000, "unit_price_ore": 1_000_00, "vat_code": "3" },
                    { "description": "Montering", "unit_price_ore": 4_000_00, "vat_code": "3" },
                    { "description": "Fratrekk", "quantity_milli": -2_000, "unit_price_ore": 100_00, "vat_code": "3" },
                ],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{order}");
    let id = order["id"].as_str().unwrap().to_string();
    let invoice = async |body: serde_json::Value| {
        request(
            &state,
            "POST",
            &format!("{orders}/{id}/invoice"),
            &token,
            Some(body.to_string()),
        )
        .await
    };
    let part = |line_no: i32, quantity: i64| serde_json::json!({ "line_no": line_no, "quantity_milli": quantity });

    // Four chairs, with one of the two deductions.
    let (status, first) =
        invoice(serde_json::json!({ "lines": [part(1, 4_000), part(3, -1_000)] })).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["gross_ore"], 4_875_00, "(4 × 1 000 − 100) + 25 %");

    for (body, why) in [
        (
            serde_json::json!({ "lines": [part(1, 6_001)] }),
            "more than what is left",
        ),
        (
            serde_json::json!({ "lines": [part(1, -1_000)] }),
            "the wrong sign",
        ),
        (
            serde_json::json!({ "lines": [part(3, -1_001)] }),
            "more of a deduction than what is left",
        ),
        (
            serde_json::json!({ "lines": [part(3, i64::MIN)] }),
            "a quantity whose size does not fit",
        ),
        (
            serde_json::json!({ "lines": [part(1, 1_000), part(1, 1_000)] }),
            "the same line twice",
        ),
        (
            serde_json::json!({ "lines": [part(9, 1_000)] }),
            "a line that is not there",
        ),
        (serde_json::json!({ "lines": [] }), "no lines"),
    ] {
        let (status, body) = invoice(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why}: {body}");
    }
    let (status, _) = invoice(serde_json::json!({ "linjer": [part(1, 1_000)] })).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a misspelt field never means all of it"
    );

    let row = async || {
        let (_, list) = request(&state, "GET", &orders, &token, None).await;
        list["documents"][0].clone()
    };
    let numbers = |row: &serde_json::Value| -> Vec<i64> {
        let invoices = row["invoices"].as_array().unwrap();
        invoices
            .iter()
            .map(|i| i["invoice_no"].as_i64().unwrap())
            .collect()
    };
    let open = row().await;
    assert_eq!(open["status"], "bekreftet", "the rest is still to come");
    assert_eq!(numbers(&open), [1]);
    let (_, read) = request(
        &state,
        "GET",
        &format!("/companies/{company}/quotes/{id}"),
        &token,
        None,
    )
    .await;
    let invoiced: Vec<_> = read["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["line_no"].as_i64().unwrap(),
                l["invoiced_milli"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(invoiced, [(1, 4_000), (2, 0), (3, -1_000)]);

    // No lines named: everything that is left, and nothing more.
    let (status, last) = invoice(serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{last}");
    assert_eq!(
        last["gross_ore"], 12_375_00,
        "(6 × 1 000 + 4 000 − 100) + 25 %"
    );
    let done = row().await;
    assert_eq!(done["status"], "fakturert");
    assert_eq!(numbers(&done), [1, 2]);
    let (status, _) = invoice(serde_json::json!({ "lines": [part(1, 1_000)] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "nothing is left");

    // An ordre whose rest never comes: closed, and then nothing more.
    let (status, short) = request(
        &state,
        "POST",
        &orders,
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "lines": [{ "description": "Bord", "quantity_milli": 3_000, "unit_price_ore": 1_000_00, "vat_code": "3" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{short}");
    let short = format!("{orders}/{}", short["id"].as_str().unwrap());
    let send = async |path: String, body: serde_json::Value| {
        request(&state, "POST", &path, &token, Some(body.to_string())).await
    };
    let (status, body) = send(
        format!("{short}/invoice"),
        serde_json::json!({ "lines": [part(1, 1_000)] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let other = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Annet AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, other, person, "admin")
        .await
        .unwrap();
    let through_other = short.replace(&company.to_string(), &other.to_string());
    for (path, why) in [
        (format!("{through_other}/close"), "another company's ordre"),
        (format!("{orders}/{id}/close"), "all of it is invoiced"),
    ] {
        let (status, body) = send(path, serde_json::json!({})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why}: {body}");
    }

    let (status, body) = send(format!("{short}/close"), serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, list) = request(&state, "GET", &orders, &token, None).await;
    let closed = list["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| short.ends_with(o["id"].as_str().unwrap()))
        .unwrap();
    assert_eq!(closed["status"], "lukket");
    assert_eq!(numbers(closed), [3], "its invoice is still there");
    for path in [format!("{short}/invoice"), format!("{short}/close")] {
        let (status, body) = send(path, serde_json::json!({})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    // A credited invoice gives its quantity back to the ordre.
    let credit = async |invoice: &serde_json::Value| {
        let invoice = invoice["invoice_id"].as_str().unwrap();
        send(
            format!("/companies/{company}/invoices/{invoice}/credit-note"),
            serde_json::json!({}),
        )
        .await
    };
    let (status, body) = credit(&first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reopened = row().await;
    assert_eq!(reopened["status"], "bekreftet");
    assert_eq!(
        numbers(&reopened),
        [1, 2],
        "the credited one is still there"
    );
    assert_eq!(reopened["invoices"][0]["credited"], true);
    assert_eq!(reopened["invoices"][1]["credited"], false);
    let (status, body) = invoice(serde_json::json!({ "lines": [part(1, 4_001)] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "only what was credited");
    assert!(body.to_string().contains("gjenstår"), "{body}");
    let (status, again) = invoice(serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["gross_ore"], 4_875_00, "what the first one took");
    assert_eq!(row().await["status"], "fakturert");

    // The credit note meets the invoice that finishes the ordre: it waits,
    // and the ordre does not end up fakturert with something left on it.
    let order_id = Uuid::parse_str(&id).unwrap();
    let set_status = "update salgsdokument set status = $2 where id = $1";
    sqlx::query(set_status)
        .bind(order_id)
        .bind("bekreftet")
        .execute(&state.pool)
        .await
        .unwrap();
    let mut finishing = state.pool.begin().await.unwrap();
    sqlx::query(set_status)
        .bind(order_id)
        .bind("fakturert")
        .execute(&mut *finishing)
        .await
        .unwrap();
    let ((status, body), ()) = tokio::join!(credit(&again), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        finishing.commit().await.unwrap();
    });
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(row().await["status"], "bekreftet");

    // A closed ordre stays closed.
    let (status, body) =
        credit(&serde_json::json!({ "invoice_id": closed["invoices"][0]["id"] })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, list) = request(&state, "GET", &orders, &token, None).await;
    let closed = list["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| short.ends_with(o["id"].as_str().unwrap()))
        .unwrap();
    assert_eq!(closed["status"], "lukket");
    assert_eq!(closed["invoices"][0]["credited"], true);
}

/// "Deres referanse" (#221) through the API, end to end: where it comes
/// from on each path, and the guards the review of #226 asked for.
#[tokio::test]
async fn the_buyers_reference_travels_with_every_path() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Referanse AS")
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
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (customer_id, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kommunen", None, None)
            .await
            .unwrap();
    let (supplier_id, _) = regnmed_db::create_party(
        &state.pool,
        company,
        "leverandor",
        "Leverandør AS",
        None,
        None,
    )
    .await
    .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");
    let c = format!("/companies/{company}");
    let line = serde_json::json!([{ "description": "Tjeneste", "unit_price_ore": 1_000_00, "vat_code": "3" }]);
    let today = chrono::Utc::now().date_naive();
    let invoice = |body: serde_json::Value| {
        let (state, token, c) = (state.clone(), token.clone(), c.clone());
        async move {
            let (status, issued) = request(
                &state,
                "POST",
                &format!("{c}/invoices"),
                &token,
                Some(body.to_string()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{issued}");
            issued["invoice_id"].as_str().unwrap().to_string()
        }
    };
    let reference_of = |invoice_id: String| {
        let (state, token, c) = (state.clone(), token.clone(), c.clone());
        async move {
            let (status, detail) = request(
                &state,
                "GET",
                &format!("{c}/invoices/{invoice_id}"),
                &token,
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{detail}");
            detail["buyer_reference"].clone()
        }
    };
    let base = |reference: Option<&str>| {
        let mut body = serde_json::json!({
            "party_no": party_no, "invoice_date": today, "due_date": today, "lines": line,
        });
        if let Some(r) = reference {
            body["buyer_reference"] = r.into();
        }
        body
    };

    // Issued before the customer has a standing reference: none.
    let early = invoice(base(None)).await;
    assert_eq!(reference_of(early.clone()).await, serde_json::Value::Null);

    // The standing reference is set through the contact endpoint.
    let (status, body) = request(
        &state,
        "PUT",
        &format!("{c}/parties/{customer_id}/contact"),
        &token,
        Some(serde_json::json!({ "buyer_reference": "Innkjøp" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(reference_of(invoice(base(None)).await).await, "Innkjøp");
    assert_eq!(
        reference_of(invoice(base(Some("PO-1"))).await).await,
        "PO-1"
    );

    // A credit note takes the ORIGINAL's reference, even when that was
    // none -- not the customer's standing one it never carried.
    let (status, credit) = request(
        &state,
        "POST",
        &format!("{c}/invoices/{early}/credit-note"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{credit}");
    assert_eq!(
        reference_of(credit["invoice_id"].as_str().unwrap().to_string()).await,
        serde_json::Value::Null
    );

    // Too long is refused, not cut.
    let (status, _) = request(
        &state,
        "POST",
        &format!("{c}/invoices"),
        &token,
        Some(base(Some(&"x".repeat(71))).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A supplier has no "Deres referanse", and the refusal leaves the
    // whole contact update unapplied -- the account number included.
    let (status, _) = request(
        &state,
        "PUT",
        &format!("{c}/parties/{supplier_id}/contact"),
        &token,
        Some(
            serde_json::json!({ "bank_account": "60750595270", "buyer_reference": "x" })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let account: Option<String> =
        sqlx::query_scalar("select bank_account from party where id = $1")
            .bind(supplier_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(account, None, "ingen halv oppdatering");

    // Tilbud → ordre → faktura carries the tilbud's own reference.
    let (status, quote) = request(
        &state,
        "POST",
        &format!("{c}/quotes"),
        &token,
        Some(serde_json::json!({ "party_no": party_no, "lines": line, "buyer_reference": "Kontrakt 7" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{quote}");
    let quote_id = quote["id"].as_str().unwrap().to_string();
    for s in ["sendt", "akseptert"] {
        let (status, body) = request(
            &state,
            "POST",
            &format!("{c}/quotes/{quote_id}/status"),
            &token,
            Some(serde_json::json!({ "status": s }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (_, order) = request(
        &state,
        "POST",
        &format!("{c}/quotes/{quote_id}/order"),
        &token,
        None,
    )
    .await;
    let order_id = order["order_id"].as_str().unwrap().to_string();
    let (status, issued) = request(
        &state,
        "POST",
        &format!("{c}/orders/{order_id}/invoice"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    assert_eq!(
        reference_of(issued["invoice_id"].as_str().unwrap().to_string()).await,
        "Kontrakt 7"
    );

    // A recurring template carries its own, per contract.
    let (status, created) = request(
        &state,
        "POST",
        &format!("{c}/invoice-templates"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no, "intervall": "manedlig", "neste_dato": today,
                "lines": line, "buyer_reference": "Avtale 3",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let template_id = created["template_id"].as_str().unwrap().to_string();
    let (status, generated) = request(
        &state,
        "POST",
        &format!("{c}/invoice-templates/{template_id}/generate"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{generated}");
    let generated_invoice: Uuid = sqlx::query_scalar(
        "select invoice_id from invoice_template_run
         where template_id = $1 and invoice_id is not null",
    )
    .bind(Uuid::parse_str(&template_id).unwrap())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        reference_of(generated_invoice.to_string()).await,
        "Avtale 3"
    );
}
