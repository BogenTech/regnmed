//! End-to-end reskontro over the web API: flag a reskontro account,
//! create a customer, post an invoice + partial payment against the
//! party (hash v2), match them, verify the chain still holds, and check
//! the enforcement rules. Requires DATABASE_URL (skips otherwise).

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::NaiveDate;
use regnmed_core::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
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
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

fn entry(account: &str, ore: i64, party_no: Option<&str>) -> EntryDraft {
    EntryDraft {
        account_number: account.into(),
        amount: Ore(ore),
        vat_code: None,
        description: None,
        party_no: party_no.map(str::to_owned),
        department: None,
        project: None,
        currency: None,
    }
}

fn voucher(date: NaiveDate, description: &str, entries: Vec<EntryDraft>) -> VoucherDraft {
    VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: date,
        description: description.into(),
        reverses: None,
        entries,
    }
}

fn date(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

#[tokio::test]
async fn full_reskontro_flow_with_hash_v2() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Reskontro AS")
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
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let token = idp.token(&sub, "Kari Bokfører");

    // Flag 1500 as kunde-reskontro and create a customer over the API.
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/accounts/1500/reskontro"),
        &token,
        Some(serde_json::json!({ "kind": "kunde" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, created) = request(
        &state,
        "POST",
        &format!("/companies/{company}/parties"),
        &token,
        Some(serde_json::json!({ "kind": "kunde", "name": "Kunde & Co AS", "orgnr": "911111111" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {created}");
    assert_eq!(
        created["party_no"], "10000",
        "auto-numbering starts at 10000"
    );
    let party_id = created["party_id"].as_str().unwrap().to_string();

    // A party is required on the reskontro account...
    let missing = regnmed_db::post_voucher(
        &state.pool,
        company,
        &voucher(
            date(1, 10),
            "Faktura uten kunde",
            vec![
                entry("1500", 12_500_00, None),
                entry("3000", -12_500_00, None),
            ],
        ),
        "test",
    )
    .await
    .expect_err("reskontro account without party must fail");
    assert!(
        missing.to_string().contains("requires a party"),
        "got: {missing}"
    );

    // ...and rejected on ordinary accounts.
    let misplaced = regnmed_db::post_voucher(
        &state.pool,
        company,
        &voucher(
            date(1, 10),
            "Feilplassert kunde",
            vec![
                entry("1920", 100_00, Some("10000")),
                entry("3000", -100_00, None),
            ],
        ),
        "test",
    )
    .await
    .expect_err("party on non-reskontro account must fail");
    assert!(
        misplaced.to_string().contains("not a reskontro"),
        "got: {misplaced}"
    );

    // Invoice (12 500 kr on the customer) and a partial payment (10 000).
    regnmed_db::post_voucher(
        &state.pool,
        company,
        &voucher(
            date(1, 10),
            "Faktura 1001",
            vec![
                entry("1500", 12_500_00, Some("10000")),
                entry("3000", -12_500_00, None),
            ],
        ),
        "test",
    )
    .await
    .unwrap();
    regnmed_db::post_voucher(
        &state.pool,
        company,
        &voucher(
            date(1, 25),
            "Innbetaling",
            vec![
                entry("1920", 10_000_00, None),
                entry("1500", -10_000_00, Some("10000")),
            ],
        ),
        "test",
    )
    .await
    .unwrap();

    // The chain (mixed v2 vouchers) verifies from genesis.
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(report.vouchers_checked, 2);

    // Spesifikasjon: the customer owes 2 500 kr.
    let (status, parties) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties?kind=kunde"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parties["parties"][0]["saldo_ore"], 2_500_00);

    // Åpne poster: both items open; match payment against invoice.
    let (_, items) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties/{party_id}/items?open=true"),
        &token,
        None,
    )
    .await;
    let items = items["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2);
    let invoice = items.iter().find(|i| i["amount_ore"] == 12_500_00).unwrap();
    let payment = items
        .iter()
        .find(|i| i["amount_ore"] == -10_000_00)
        .unwrap();

    // Before matching, the workbench lists the party (open on both
    // sides) and ties the reskontro to the hovedbok on 1500.
    let (status, overview) = request(
        &state,
        "GET",
        &format!("/companies/{company}/reskontro/overview"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert_eq!(overview["to_match_total"], 1);
    assert_eq!(overview["to_match"][0]["party_id"], party_id.as_str());
    let k1500 = overview["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["account"] == "1500")
        .unwrap()
        .clone();
    assert_eq!(k1500["ledger_ore"], k1500["subledger_ore"], "{k1500}");
    assert_eq!(k1500["reskontro_kind"], "kunde");

    let (status, matched) = request(
        &state,
        "POST",
        &format!("/companies/{company}/reskontro/matches"),
        &token,
        Some(serde_json::json!({
            "entry_a": invoice["entry_id"],
            "entry_b": payment["entry_id"],
            "amount_ore": 10_000_00,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {matched}");

    // The history names the match, and undoing it reopens both sides.
    let (_, history) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties/{party_id}/matches"),
        &token,
        None,
    )
    .await;
    assert_eq!(history["matches"].as_array().unwrap().len(), 1, "{history}");
    assert_eq!(history["matches"][0]["amount_ore"], 10_000_00);
    assert_eq!(history["matches"][0]["currency_settlement"], false);
    let match_id = history["matches"][0]["match_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = request(
        &state,
        "DELETE",
        &format!("/companies/{company}/reskontro/matches/{match_id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, overview) = request(
        &state,
        "GET",
        &format!("/companies/{company}/reskontro/overview"),
        &token,
        None,
    )
    .await;
    assert_eq!(overview["to_match_total"], 1, "open on both sides again");
    let (status, matched) = request(
        &state,
        "POST",
        &format!("/companies/{company}/reskontro/matches"),
        &token,
        Some(serde_json::json!({
            "entry_a": invoice["entry_id"],
            "entry_b": payment["entry_id"],
            "amount_ore": 10_000_00,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {matched}");

    // Matches on one party take turns: with the party's lock held from
    // outside, a match waits instead of reading a remainder another
    // match is about to consume.
    let party_uuid = Uuid::parse_str(&party_id).unwrap();
    let mut held = state.pool.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(party_uuid)
        .execute(&mut *held)
        .await
        .unwrap();
    let waiting = {
        let state = state.clone();
        let uri = format!("/companies/{company}/reskontro/matches");
        let token = token.clone();
        let body = serde_json::json!({
            "entry_a": invoice["entry_id"],
            "entry_b": payment["entry_id"],
            "amount_ore": 5_000_00,
        });
        tokio::spawn(async move { request(&state, "POST", &uri, &token, Some(body)).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !waiting.is_finished(),
        "the match must wait for the party lock"
    );
    held.rollback().await.unwrap();
    let (status, _) = waiting.await.unwrap();
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "only 2 500 kr was left to match"
    );

    // Over-matching the remainder is rejected, in words a user reads.
    let (status, refused) = request(
        &state,
        "POST",
        &format!("/companies/{company}/reskontro/matches"),
        &token,
        Some(serde_json::json!({
            "entry_a": invoice["entry_id"],
            "entry_b": payment["entry_id"],
            "amount_ore": 5_000_00,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(refused.to_string().contains("åpent"), "{refused}");

    // Only the invoice rest (2 500 kr) is still open.
    let (_, open) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties/{party_id}/items?open=true"),
        &token,
        None,
    )
    .await;
    let open = open["items"].as_array().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["remaining_ore"], 2_500_00);

    // SAF-T now carries the customer and tags the invoice line.
    let input = regnmed_db::load_saft_input(
        &state.pool,
        company,
        date(1, 1),
        NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
        "Kari",
        "Bokfører",
    )
    .await
    .unwrap();
    assert_eq!(input.customers.len(), 1);
    assert_eq!(input.customers[0].party_no, "10000");
    assert_eq!(input.customers[0].closing_ore, 2_500_00);
    let xml = regnmed_core::saft::render(&input).unwrap();
    assert!(xml.contains("<CustomerID>10000</CustomerID>"));
}

/// The supplier side of the same machinery. It is worth its own test
/// because the DIRECTION inverts: the supplier's invoice is the credit
/// entry and the payment is the debit one, so `entry_a` (the positive
/// remainder the matcher requires) is the PAYMENT here — the mirror
/// image of the customer flow above.
#[tokio::test]
async fn supplier_subledger_matches_payment_against_invoice() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Leif Leverandør"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Innkjøp AS")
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
        ("2400", "Leverandørgjeld"),
        ("1920", "Bankinnskudd"),
        ("4300", "Varekjøp"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let token = idp.token(&sub, "Leif Leverandør");

    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/accounts/2400/reskontro"),
        &token,
        Some(serde_json::json!({ "kind": "leverandor" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, created) = request(
        &state,
        "POST",
        &format!("/companies/{company}/parties"),
        &token,
        Some(serde_json::json!({ "kind": "leverandor", "name": "Grossisten AS" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {created}");
    assert_eq!(
        created["party_no"], "50000",
        "supplier numbering starts at 50000"
    );
    let party_id = created["party_id"].as_str().unwrap().to_string();

    // A customer may not be posted on a supplier account: the kinds must
    // match, not merely be present.
    let (_, customer) = request(
        &state,
        "POST",
        &format!("/companies/{company}/parties"),
        &token,
        Some(serde_json::json!({ "kind": "kunde", "name": "Kunde AS" })),
    )
    .await;
    let wrong_kind = regnmed_db::post_voucher(
        &state.pool,
        company,
        &voucher(
            date(3, 1),
            "Kunde på leverandørkonto",
            vec![
                entry("4300", 1_000_00, None),
                entry(
                    "2400",
                    -1_000_00,
                    Some(customer["party_no"].as_str().unwrap()),
                ),
            ],
        ),
        "test",
    )
    .await
    .expect_err("a kunde on a leverandor account must fail");
    assert!(
        wrong_kind.to_string().contains("kunde") || wrong_kind.to_string().contains("leverandor"),
        "got: {wrong_kind}"
    );

    // Supplier invoice (credit) and a partial payment (debit).
    regnmed_db::post_voucher(
        &state.pool,
        company,
        &voucher(
            date(3, 1),
            "Varekjøp mars",
            vec![
                entry("4300", 8_000_00, None),
                entry("2400", -8_000_00, Some("50000")),
            ],
        ),
        "test",
    )
    .await
    .unwrap();
    regnmed_db::post_voucher(
        &state.pool,
        company,
        &voucher(
            date(3, 20),
            "Delbetaling",
            vec![
                entry("2400", 3_000_00, Some("50000")),
                entry("1920", -3_000_00, None),
            ],
        ),
        "test",
    )
    .await
    .unwrap();

    // Ledger sign: the company OWES 5 000, so the saldo is negative.
    let (status, parties) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties?kind=leverandor"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let parties = parties["parties"].as_array().unwrap();
    assert_eq!(parties.len(), 1, "the kunde must not be listed here");
    assert_eq!(parties[0]["saldo_ore"], -5_000_00);

    // Match: the PAYMENT carries the positive remainder, so it is
    // entry_a — inverted from the customer case.
    let (_, items) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties/{party_id}/items?open=true"),
        &token,
        None,
    )
    .await;
    let items = items["items"].as_array().unwrap().clone();
    let payment = items.iter().find(|i| i["amount_ore"] == 3_000_00).unwrap();
    let invoice = items.iter().find(|i| i["amount_ore"] == -8_000_00).unwrap();

    let (status, matched) = request(
        &state,
        "POST",
        &format!("/companies/{company}/reskontro/matches"),
        &token,
        Some(serde_json::json!({
            "entry_a": payment["entry_id"],
            "entry_b": invoice["entry_id"],
            "amount_ore": 3_000_00,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {matched}");

    let (_, open) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties/{party_id}/items?open=true"),
        &token,
        None,
    )
    .await;
    let open = open["items"].as_array().unwrap();
    assert_eq!(open.len(), 1, "only the invoice rest stays open");
    assert_eq!(open[0]["remaining_ore"], -5_000_00);

    // The statutory leverandørspesifikasjon sees the same 5 000.
    let (status, spec) = request(
        &state,
        "GET",
        &format!(
            "/companies/{company}/reports/leverandorspesifikasjon?from=2026-01-01&to=2026-12-31"
        ),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {spec}");
    let blocks = spec["parties"].as_array().unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0]["party_no"], "50000");
    assert_eq!(blocks[0]["utgaende_ore"], -5_000_00);

    // SAF-T carries the supplier and tags the line.
    let input = regnmed_db::load_saft_input(
        &state.pool,
        company,
        date(1, 1),
        NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
        "Leif",
        "Leverandør",
    )
    .await
    .unwrap();
    assert_eq!(input.suppliers.len(), 1);
    assert_eq!(input.suppliers[0].closing_ore, -5_000_00);
    let xml = regnmed_core::saft::render(&input).unwrap();
    assert!(xml.contains("<SupplierID>50000</SupplierID>"));
}

/// #91: an invoice paid a few øre short (or over) is closed in one step,
/// and the rest is posted to a result account — up to the company's
/// limit, never past an attestation policy, and never undone by
/// deleting the match.
#[tokio::test]
async fn a_match_with_a_small_difference_closes_both_items() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Avvik AS")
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
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let token = idp.token(&sub, "Kari Bokfører");
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/accounts/1500/reskontro"),
        &token,
        Some(serde_json::json!({ "kind": "kunde" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, created) = request(
        &state,
        "POST",
        &format!("/companies/{company}/parties"),
        &token,
        Some(serde_json::json!({ "kind": "kunde", "name": "Øreavvik AS" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let party_id = created["party_id"].as_str().unwrap().to_string();
    let party_no = created["party_no"].as_str().unwrap().to_string();

    // Posts an invoice and a payment, returns their entry ids.
    let pair = |invoice: i64, paid: i64, day: u32| {
        let state = state.clone();
        let party_no = party_no.clone();
        async move {
            let mut ids = Vec::new();
            for (text, amount, contra) in
                [("Faktura", invoice, "3000"), ("Innbetaling", -paid, "1920")]
            {
                let posted = regnmed_db::post_voucher(
                    &state.pool,
                    company,
                    &voucher(
                        date(2, day),
                        text,
                        vec![
                            entry("1500", amount, Some(&party_no)),
                            entry(contra, -amount, None),
                        ],
                    ),
                    "test",
                )
                .await
                .unwrap();
                let id: Uuid = sqlx::query_scalar(
                    "select id from entry where voucher_id = $1 and party_id is not null",
                )
                .bind(posted.id)
                .fetch_one(&state.pool)
                .await
                .unwrap();
                ids.push(id);
            }
            (ids[0], ids[1])
        }
    };
    let close = |a: Uuid, b: Uuid, account: &str| {
        let state = state.clone();
        let token = token.clone();
        let body = serde_json::json!({ "entry_a": a, "entry_b": b, "difference_account": account });
        async move {
            request(
                &state,
                "POST",
                &format!("/companies/{company}/reskontro/matches"),
                &token,
                Some(body),
            )
            .await
        }
    };
    let open_items = || {
        let state = state.clone();
        let token = token.clone();
        let party_id = party_id.clone();
        async move {
            let (_, items) = request(
                &state,
                "GET",
                &format!("/companies/{company}/parties/{party_id}/items?open=true"),
                &token,
                None,
            )
            .await;
            items["items"].as_array().unwrap().len()
        }
    };

    // Paid 2 øre short: both close, 2 øre lands on 7700 — an account the
    // company did not have yet, taken from the standard catalog.
    let (invoice, payment) = pair(1_000_00, 999_98, 1).await;
    let (status, body) = close(invoice, payment, "7700").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["difference_ore"], 2, "{body}");
    assert_eq!(open_items().await, 0);
    let on_7700: i64 = sqlx::query_scalar(
        "select coalesce(sum(e.amount_ore), 0)::bigint from entry e
         join account a on a.id = e.account_id
         where a.company_id = $1 and a.number = '7700'",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(on_7700, 2, "the shortfall is a cost");

    // Paid 3 øre too much: the credit rest goes to income.
    let (invoice, payment) = pair(500_00, 500_03, 2).await;
    let (status, body) = close(invoice, payment, "3000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["difference_ore"], -3, "{body}");
    assert_eq!(open_items().await, 0);

    // The history marks both settlements, and neither can be undone by
    // deleting the match — the voucher stands against it.
    let (_, history) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties/{party_id}/matches"),
        &token,
        None,
    )
    .await;
    let matches = history["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 4, "{history}");
    assert!(
        matches.iter().all(|m| m["difference_settlement"] == true),
        "{history}"
    );
    let match_id = matches[0]["match_id"].as_str().unwrap();
    let (status, body) = request(
        &state,
        "DELETE",
        &format!("/companies/{company}/reskontro/matches/{match_id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // Over the limit (default 100 kr): refused, nothing changes.
    let (invoice, payment) = pair(1_000_00, 800_00, 3).await;
    let (status, body) = close(invoice, payment, "7700").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.to_string().contains("over selskapets grense"),
        "{body}"
    );
    assert_eq!(open_items().await, 2);
    // A balance-sheet account is not where a difference goes.
    let (invoice2, payment2) = pair(100_00, 99_99, 4).await;
    let (status, _) = close(invoice2, payment2, "1920").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Nor one the company does not have and the catalog cannot name.
    let (status, body) = close(invoice2, payment2, "7999").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.to_string().contains("finnes ikke i kontoplanen"),
        "{body}"
    );

    // A currency item's difference is agio: refused here, pointed at the
    // currency settlement instead.
    let mut eur = entry("1500", 1_150_00, Some(&party_no));
    eur.currency = Some(regnmed_core::currency::Currency {
        code: "EUR".into(),
        amount_cent: 100_00,
        rate_micro: 11_500_000,
    });
    let posted = regnmed_db::post_voucher(
        &state.pool,
        company,
        &voucher(
            date(2, 6),
            "Faktura i EUR",
            vec![eur, entry("3000", -1_150_00, None)],
        ),
        "test",
    )
    .await
    .unwrap();
    let eur_entry: Uuid =
        sqlx::query_scalar("select id from entry where voucher_id = $1 and party_id is not null")
            .bind(posted.id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let (status, body) = close(eur_entry, payment2, "7700").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("valutaoppgjør"), "{body}");

    // An active attestation policy without a limit covers this voucher
    // too: a difference is no side door past it.
    regnmed_db::set_policy(&state.pool, company, true, None, None, None, "test")
        .await
        .unwrap();
    let (status, body) = close(invoice2, payment2, "7700").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("attestering"), "{body}");
    regnmed_db::set_policy(&state.pool, company, false, None, None, None, "test")
        .await
        .unwrap();

    // Limit 0 turns it off; an exact match still goes through the same
    // call because there is no difference to post.
    let (status, body) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/settings"),
        &token,
        Some(serde_json::json!({ "match_difference_limit_ore": 0 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = close(invoice2, payment2, "7700").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("slått av"), "{body}");
    let (exact_a, exact_b) = pair(250_00, 250_00, 5).await;
    let (status, body) = close(exact_a, exact_b, "7700").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["difference_ore"], 0);
    assert!(body["voucher_id"].is_null());

    let (status, body) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/settings"),
        &token,
        Some(serde_json::json!({ "match_difference_limit_ore": -1 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // Nor past 1 000 kr: that would be a write-off with no ceiling.
    let (status, body) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/settings"),
        &token,
        Some(serde_json::json!({ "match_difference_limit_ore": 100_001 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // The chain still verifies with the difference vouchers in it.
    regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
}
