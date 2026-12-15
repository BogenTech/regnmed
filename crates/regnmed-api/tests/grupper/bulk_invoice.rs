//! Bulk invoicing (#95): a run is planned without issuing anything,
//! issuing gives each customer an ordinary invoice, a customer that
//! failed is billed when the run is issued again, and nobody is ever
//! invoiced twice by one run — not by a repeat, not by two calls at once.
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
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn a_run_bills_each_customer_once() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Forening")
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
    let mut customers = Vec::new();
    for name in ["Medlem En", "Medlem To"] {
        let (_, no) = regnmed_db::create_party(&state.pool, company, "kunde", name, None, None)
            .await
            .unwrap();
        customers.push(no);
    }
    give_parties_address(&state.pool, company).await;
    // The third has no address yet, so §5-1-2 stops its invoice.
    let (_, third) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Medlem Tre", None, None)
            .await
            .unwrap();
    customers.push(third.clone());
    let token = idp.token(&sub, "Kari Bokfører");
    let runs = format!("/companies/{company}/bulk-invoices");
    let plan = |party_nos: serde_json::Value, price: i64| {
        serde_json::json!({
            "party_nos": party_nos,
            "invoice_date": "2026-03-01",
            "due_date": "2026-03-31",
            "tekst": "Kontingent for 2026.",
            "lines": [{"description": "Medlemskontingent 2026", "unit_price_ore": price,
                       "vat_code": "3"}],
        })
    };

    // Refused plans store nothing.
    let (status, body) = request(
        &state,
        "POST",
        &runs,
        &token,
        Some(plan(serde_json::json!(["99999"]), 50_000)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().unwrap().contains("99999"), "{body}");
    let (status, body) = request(
        &state,
        "POST",
        &runs,
        &token,
        Some(plan(serde_json::json!(customers), -50_000)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (_, listed) = request(&state, "GET", &runs, &token, None).await;
    assert_eq!(listed["runs"].as_array().unwrap().len(), 0, "{listed}");

    // Planning shows who gets what and issues nothing.
    let mut with_repeat = customers.clone();
    with_repeat.push(customers[0].clone());
    let (status, run) = request(
        &state,
        "POST",
        &runs,
        &token,
        Some(plan(serde_json::json!(with_repeat), 50_000)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["gross_ore"], 62_500, "500 kr + 25 % mva: {run}");
    let recipients = run["recipients"].as_array().unwrap();
    assert_eq!(
        recipients.len(),
        3,
        "a repeated customer is billed once: {run}"
    );
    assert!(recipients.iter().all(|r| r["invoice_no"].is_null()));
    assert_eq!(recipients[2]["has_address"], false, "{run}");
    let invoices = |company| {
        sqlx::query_scalar::<_, i64>("select count(*) from invoice where company_id = $1")
            .bind(company)
            .fetch_one(&state.pool)
    };
    assert_eq!(invoices(company).await.unwrap(), 0);

    // Issuing bills the two that can be billed and says why not the third.
    let issue = format!("{runs}/{}/issue", run["run_id"].as_str().unwrap());
    let (status, issued) = request(&state, "POST", &issue, &token, None).await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    assert_eq!(
        (issued["issued"].as_i64(), issued["failed"].as_i64()),
        (Some(2), Some(1)),
        "{issued}"
    );
    let recipients = issued["recipients"].as_array().unwrap();
    assert_ne!(recipients[0]["invoice_no"], recipients[1]["invoice_no"]);
    assert!(recipients[2]["invoice_no"].is_null());
    assert!(
        recipients[2]["error"]
            .as_str()
            .unwrap()
            .contains("mangler adresse"),
        "{issued}"
    );
    let text: String = sqlx::query_scalar("select document_text from invoice where id = $1")
        .bind(Uuid::parse_str(recipients[0]["invoice_id"].as_str().unwrap()).unwrap())
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(text, "Kontingent for 2026.");

    // Fixed, and issued again: only the third is billed.
    give_parties_address(&state.pool, company).await;
    let (_, again) = request(&state, "POST", &issue, &token, None).await;
    assert_eq!(
        (again["issued"].as_i64(), again["failed"].as_i64()),
        (Some(1), Some(0)),
        "{again}"
    );
    assert_eq!(
        again["recipients"][0]["invoice_no"],
        recipients[0]["invoice_no"]
    );
    assert!(again["recipients"][2]["error"].is_null(), "{again}");
    let (_, idle) = request(&state, "POST", &issue, &token, None).await;
    assert_eq!(idle["issued"], 0, "{idle}");
    assert_eq!(invoices(company).await.unwrap(), 3);

    // The database refuses a second invoice for one customer in one run.
    let run_id = Uuid::parse_str(run["run_id"].as_str().unwrap()).unwrap();
    let duplicate = sqlx::query(
        "insert into bulk_invoice_run_item (id, run_id, party_id, invoice_id)
         select $1, run_id, party_id, invoice_id from bulk_invoice_run_item
         where run_id = $2 and invoice_id is not null limit 1",
    )
    .bind(Uuid::now_v7())
    .bind(run_id)
    .execute(&state.pool)
    .await;
    assert!(duplicate.is_err(), "the partial unique index holds");

    // Two issue calls at once still bill each customer once.
    let (_, second) = request(
        &state,
        "POST",
        &runs,
        &token,
        Some(plan(serde_json::json!(customers), 10_000)),
    )
    .await;
    let issue = format!("{runs}/{}/issue", second["run_id"].as_str().unwrap());
    let (a, b) = tokio::join!(
        request(&state, "POST", &issue, &token, None),
        request(&state, "POST", &issue, &token, None),
    );
    assert_eq!(
        a.1["issued"].as_i64().unwrap() + b.1["issued"].as_i64().unwrap(),
        3,
        "{} {}",
        a.1,
        b.1
    );
    assert_eq!(invoices(company).await.unwrap(), 6);
    // ... and leave no failed attempt behind.
    assert_eq!(
        a.1["failed"].as_i64().unwrap() + b.1["failed"].as_i64().unwrap(),
        0,
        "{} {}",
        a.1,
        b.1
    );

    let (_, listed) = request(&state, "GET", &runs, &token, None).await;
    assert_eq!(listed["runs"][0]["invoiced"], 3, "{listed}");
    assert_eq!(listed["runs"][1]["recipients"], 3, "{listed}");
}
