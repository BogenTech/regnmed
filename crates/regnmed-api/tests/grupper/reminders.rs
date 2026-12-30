//! Betalingsoppfølging over the web API: an overdue invoice surfaces
//! with its age bucket, a fee-free reminder writes no voucher, a
//! demand with fee + interest posts one (chain verifies), the legal
//! guardrails reject bad skritt, and the history is immutable.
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

#[tokio::test]
async fn reminder_ladder_with_legal_guardrails() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Purring AS")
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
        ("3950", "Annen driftsrelatert inntekt"),
        ("8050", "Annen renteinntekt"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Sen Betaler AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");
    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .unwrap();

    // 10 000 kr + mva, long overdue (satsdekning fra 2025-01-01).
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-01-10",
                "due_date": "2026-01-24",
                "lines": [{
                    "description": "Konsulentbistand",
                    "unit_price_ore": 10_000_00,
                    "vat_code": "3",
                }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {issued}");
    let invoice_id = issued["invoice_id"].as_str().unwrap().to_string();
    // A recently overdue invoice for the young end of aldersfordelingen.
    let (status, fresh) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": (today - chrono::Days::new(20)).to_string(),
                "due_date": (today - chrono::Days::new(5)).to_string(),
                "lines": [{ "description": "Småjobb", "unit_price_ore": 1_000_00 }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {fresh}");

    // Forfallsovervåking: both surface, each in its bucket, sums match.
    let (status, overdue) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/overdue"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {overdue}");
    let rows = overdue["invoices"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let old_row = rows.iter().find(|r| r["invoice_no"] == 1).unwrap();
    let fresh_row = rows.iter().find(|r| r["invoice_no"] == 2).unwrap();
    assert_eq!(old_row["bucket"], "30+", "{old_row}");
    assert_eq!(fresh_row["bucket"], "1-14", "{fresh_row}");
    assert_eq!(overdue["buckets"]["30+"], 12_500_00);
    assert_eq!(overdue["buckets"]["1-14"], 1_000_00);

    let reminders_uri = format!("/companies/{company}/invoices/{invoice_id}/reminders");

    // Fee-free reminder: registered, but nothing posted.
    let deadline = (today + chrono::Days::new(14)).to_string();
    let (status, paminnelse) = request(
        &state,
        "POST",
        &reminders_uri,
        &token,
        Some(serde_json::json!({ "steg": "paminnelse", "frist_date": deadline }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {paminnelse}");
    assert_eq!(paminnelse["voucher"], serde_json::Value::Null);
    assert_eq!(paminnelse["gebyr_ore"], 0);
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(
        report.vouchers_checked, 2,
        "no krav voucher for a påminnelse"
    );

    // Preview a demand with fee + interest: computed, rendered, not written.
    let (status, preview) = request(
        &state,
        "POST",
        &format!("{reminders_uri}?preview=true"),
        &token,
        Some(
            serde_json::json!({
                "steg": "purring",
                "frist_date": deadline,
                "gebyr_ore": 3800,
                "med_rente": true,
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {preview}");
    assert_eq!(preview["maks_gebyr_ore"], 3800, "purregebyr_maks 2026");
    assert!(preview["rente_ore"].as_i64().unwrap() > 0);
    let document = preview["document"].as_str().unwrap();
    assert!(document.starts_with("PURRING\n"));
    assert!(document.contains("forsinkelsesrenteloven"));
    let (_, history) = request(&state, "GET", &reminders_uri, &token, None).await;
    assert_eq!(
        history["reminders"].as_array().unwrap().len(),
        1,
        "preview wrote nothing"
    );

    // Gebyr over maksimalsatsen is rejected.
    let (status, over) = request(
        &state,
        "POST",
        &reminders_uri,
        &token,
        Some(
            serde_json::json!({ "steg": "purring", "frist_date": deadline, "gebyr_ore": 3900 })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {over}");

    // The real demand: fee + interest become one posted voucher.
    let (status, demand) = request(
        &state,
        "POST",
        &reminders_uri,
        &token,
        Some(
            serde_json::json!({
                "steg": "purring",
                "frist_date": deadline,
                "gebyr_ore": 3800,
                "med_rente": true,
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {demand}");
    assert!(
        demand["voucher"].as_str().is_some(),
        "krav posted: {demand}"
    );
    let interest_ore = demand["rente_ore"].as_i64().unwrap();
    assert!(interest_ore > 0);
    assert_eq!(
        demand["total_ore"].as_i64().unwrap(),
        12_500_00 + 3800 + interest_ore
    );
    assert_eq!(demand["kid"], issued["kid"], "KID follows the invoice");
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(report.vouchers_checked, 3, "chain verifies with the krav");

    // The claim is an open post on the same customer's reskontro; the
    // invoice's own remaining is untouched.
    let (_, overdue) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/overdue"),
        &token,
        None,
    )
    .await;
    let old_row = overdue["invoices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["invoice_no"] == 1)
        .unwrap()
        .clone();
    assert_eq!(old_row["remaining_ore"], 12_500_00);
    assert_eq!(old_row["last_steg"], "purring");

    // The dunning ladder is one-way: a reminder after a demand is refused.
    let (status, back) = request(
        &state,
        "POST",
        &reminders_uri,
        &token,
        Some(serde_json::json!({ "steg": "paminnelse", "frist_date": deadline }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {back}");

    // A collection notice with under 14 days' deadline is rejected …
    let (status, short) = request(
        &state,
        "POST",
        &reminders_uri,
        &token,
        Some(
            serde_json::json!({
                "steg": "inkassovarsel",
                "frist_date": (today + chrono::Days::new(13)).to_string(),
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {short}");
    // … and carries the statutory text when the deadline is lawful.
    let (status, varsel) = request(
        &state,
        "POST",
        &reminders_uri,
        &token,
        Some(
            serde_json::json!({
                "steg": "inkassovarsel",
                "frist_date": (today + chrono::Days::new(14)).to_string(),
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {varsel}");
    assert!(
        varsel["document"]
            .as_str()
            .unwrap()
            .contains("inkassoloven §9")
    );

    // History: three skritt, oldest first, stored document downloadable.
    let (_, history) = request(&state, "GET", &reminders_uri, &token, None).await;
    let reminders = history["reminders"].as_array().unwrap();
    assert_eq!(reminders.len(), 3);
    assert_eq!(reminders[0]["steg"], "paminnelse");
    assert_eq!(reminders[1]["steg"], "purring");
    assert_eq!(reminders[2]["steg"], "inkassovarsel");
    let reminder_id = reminders[1]["reminder_id"].as_str().unwrap();
    let (status, _) = request(
        &state,
        "GET",
        &format!("{reminders_uri}/{reminder_id}?format=tekst"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The history is evidence: UPDATE is rejected by the trigger.
    let tampering = sqlx::query("update invoice_reminder set gebyr_ore = 0 where id = $1")
        .bind(Uuid::parse_str(reminder_id).unwrap())
        .execute(&state.pool)
        .await;
    assert!(tampering.is_err(), "invoice_reminder must be append-only");
}

/// A company straight from onboarding demands payment twice with interest:
/// the accounts are added, each day bears interest once, and the second
/// letter carries what the first one claimed until it is paid.
#[tokio::test]
async fn interest_is_claimed_once_per_day_and_earlier_claims_follow_along() {
    use regnmed_core::reminders::late_payment_interest;
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari"), None)
        .await
        .unwrap();
    let company = regnmed_db::onboard_company(
        &state.pool,
        &unique_orgnumber(),
        "Nystartet AS",
        person,
        &regnmed_db::RegistryFacts::default(),
    )
    .await
    .unwrap()
    .company_id;
    make_invoiceable(&state.pool, company).await;
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Sen Betaler AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari");
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no, "invoice_date": "2026-01-10", "due_date": "2026-01-24",
                "lines": [{ "description": "Arbeid", "unit_price_ore": 10_000_00, "vat_code": "3" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    let invoice_id = issued["invoice_id"].as_str().unwrap();
    let uri = format!("/companies/{company}/invoices/{invoice_id}/reminders");
    let demand = |step: &'static str, sent: &'static str, deadline: &'static str, fee: i64| {
        let (state, uri, token) = (&state, &uri, &token);
        async move {
            let body = serde_json::json!({
                "steg": step, "sent_date": sent, "frist_date": deadline,
                "gebyr_ore": fee, "med_rente": true,
            });
            let (status, made) = request(state, "POST", uri, token, Some(body.to_string())).await;
            assert_eq!(status, StatusCode::OK, "{step}: {made}");
            made
        }
    };
    let date = |m, d| chrono::NaiveDate::from_ymd_opt(2026, m, d).unwrap();
    let rates = regnmed_db::load_rates(&state.pool).await.unwrap();
    let interest = |from, to| {
        late_payment_interest(12_500_00, from, to, &rates)
            .unwrap()
            .sum_ore
    };

    let first = demand("purring", "2026-02-10", "2026-02-24", 3800).await;
    let first_interest = interest(date(1, 24), date(2, 10));
    assert_eq!(first["rente_ore"], first_interest);
    assert_eq!(first["tidligere_krevd_ore"], 0);

    let second = demand("inkassovarsel", "2026-02-25", "2026-03-11", 0).await;
    let second_interest = interest(date(2, 10), date(2, 25));
    assert_eq!(second["rente_ore"], second_interest);
    assert_eq!(second["tidligere_krevd_ore"], 3800 + first_interest);
    let total = 12_500_00 + 3800 + first_interest + second_interest;
    assert_eq!(second["total_ore"], total);
    let document = second["document"].as_str().unwrap();
    let kr = format!("{},{:02} kr", total / 100, total % 100);
    assert!(document.contains(&kr), "{kr} in {document}");
    let booked: i64 = sqlx::query_scalar(
        "select -sum(e.amount_ore)::bigint from entry e join account a on a.id = e.account_id
         where a.company_id = $1 and a.number = '8050'",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(booked, first_interest + second_interest);

    // The customer pays what the first letter claimed on top: it is gone
    // from the next letter.
    let paid = 3800 + first_interest;
    let draft = |amount: i64| regnmed_core::voucher::EntryDraft {
        account_number: if amount > 0 { "1920" } else { "1500" }.into(),
        amount: regnmed_core::Ore(amount),
        vat_code: None,
        description: None,
        party_no: (amount < 0).then(|| party_no.clone()),
        department: None,
        project: None,
        currency: None,
    };
    let payment = regnmed_db::post_voucher(
        &state.pool,
        company,
        &regnmed_core::voucher::VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: date(2, 26),
            description: "Innbetaling".into(),
            reverses: None,
            entries: vec![draft(paid), draft(-paid)],
        },
        "Kari",
    )
    .await
    .unwrap();
    let entry = |voucher: Uuid| {
        sqlx::query_scalar::<_, Uuid>(
            "select id from entry where voucher_id = $1 and party_id is not null",
        )
        .bind(voucher)
        .fetch_one(&state.pool)
    };
    let claim: Uuid = sqlx::query_scalar("select voucher_id from invoice_reminder where id = $1")
        .bind(Uuid::parse_str(first["reminder_id"].as_str().unwrap()).unwrap())
        .fetch_one(&state.pool)
        .await
        .unwrap();
    let (claim, payment) = (
        entry(claim).await.unwrap(),
        entry(payment.id).await.unwrap(),
    );
    regnmed_db::match_items(&state.pool, company, claim, payment, paid, "Kari")
        .await
        .unwrap();
    let third = demand("inkassovarsel", "2026-03-12", "2026-03-26", 0).await;
    assert_eq!(third["tidligere_krevd_ore"], second_interest);
}

/// Paid late: a part payment bears interest to its own day, the rest to
/// its day, and days a reminder already claimed are left out. An invoice
/// that is open, credited or paid in time bears none.
#[tokio::test]
async fn interest_can_be_claimed_after_a_late_payment() {
    use regnmed_core::reminders::late_payment_interest;
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari"), None)
        .await
        .unwrap();
    let company = regnmed_db::onboard_company(
        &state.pool,
        &unique_orgnumber(),
        "Rentekrav AS",
        person,
        &regnmed_db::RegistryFacts::default(),
    )
    .await
    .unwrap()
    .company_id;
    make_invoiceable(&state.pool, company).await;
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Sen Betaler AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari");
    let post = |path: String, body: serde_json::Value| {
        let (state, token) = (&state, &token);
        async move {
            let uri = format!("/companies/{company}/invoices{path}");
            request(state, "POST", &uri, token, Some(body.to_string())).await
        }
    };
    let mut invoices = Vec::new();
    for _ in 0..3 {
        let (status, issued) = post(
            String::new(),
            serde_json::json!({
                "party_no": party_no, "invoice_date": "2026-01-10", "due_date": "2026-01-24",
                "lines": [{ "description": "Arbeid", "unit_price_ore": 10_000_00, "vat_code": "3" }],
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{issued}");
        invoices.push(issued["invoice_id"].as_str().unwrap().to_string());
    }
    let (late, credited, in_time) = (&invoices[0], &invoices[1], &invoices[2]);
    let pay = |invoice: &str, paid: &str, amount: i64| {
        post(
            format!("/{invoice}/payments"),
            serde_json::json!({ "dato": paid, "belop_ore": amount }),
        )
    };
    let claim = |invoice: &str, sent: &str| {
        post(
            format!("/{invoice}/reminders"),
            serde_json::json!({ "steg": "rentekrav", "sent_date": sent, "frist_date": "2026-04-01" }),
        )
    };
    let date = |m, d| chrono::NaiveDate::from_ymd_opt(2026, m, d).unwrap();
    let rates = regnmed_db::load_rates(&state.pool).await.unwrap();
    let interest = |amount, from, to| {
        late_payment_interest(amount, from, to, &rates)
            .unwrap()
            .sum_ore
    };

    let (status, answer) = pay(late, "2026-02-10", 5_000_00).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = claim(late, "2026-02-20").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "still open: {answer}");
    let (status, demand) = post(
        format!("/{late}/reminders"),
        serde_json::json!({
            "steg": "purring", "sent_date": "2026-02-20", "frist_date": "2026-03-06",
            "med_rente": true,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{demand}");
    let demanded =
        interest(5_000_00, date(1, 24), date(2, 10)) + interest(7_500_00, date(1, 24), date(2, 20));
    assert_eq!(demand["rente_ore"], demanded);

    let paid_late = || async {
        let uri = format!("/companies/{company}/invoices/paid-late");
        let (status, list) = request(&state, "GET", &uri, &token, None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        list
    };
    assert_eq!(paid_late().await["invoices"], serde_json::json!([]), "open");
    let (status, answer) = pay(late, "2026-03-05", 7_500_00).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let listed = paid_late().await;
    let (status, made) = claim(late, "2026-03-10").await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let rest = interest(7_500_00, date(2, 20), date(3, 5));
    assert_eq!(made["rente_ore"], rest);
    // The list showed the same amount before the claim, and is empty after.
    assert_eq!(listed["rente_ore"], rest, "{listed}");
    assert_eq!(listed["invoices"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["invoices"][0]["invoice_id"], late.as_str());
    assert_eq!(listed["invoices"][0]["paid_date"], "2026-03-05");
    assert_eq!(listed["invoices"][0]["days_late"], 40);
    assert_eq!(paid_late().await["invoices"], serde_json::json!([]));
    assert_eq!(made["tidligere_krevd_ore"], demanded);
    assert_eq!(made["total_ore"], demanded + rest);
    assert!(made["voucher"].is_string(), "{made}");
    assert_eq!(
        regnmed_db::verify_chain(&state.pool, company)
            .await
            .unwrap()
            .vouchers_checked,
        7
    );
    // Asked again: the same open claims, and no new interest.
    let (status, again) = claim(late, "2026-03-20").await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["rente_ore"], 0);
    assert_eq!(again["total_ore"], demanded + rest);

    let (status, answer) = post(format!("/{credited}/credit-note"), serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = pay(in_time, "2026-01-24", 12_500_00).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    for invoice in [credited, in_time] {
        let (status, answer) = claim(invoice, "2026-03-10").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert!(
            answer["error"].as_str().unwrap().contains("etter forfall"),
            "{answer}"
        );
    }
    assert_eq!(paid_late().await["invoices"], serde_json::json!([]));

    // Paid late before the rate register starts: listed without an amount.
    let (status, old) = post(
        String::new(),
        serde_json::json!({
            "party_no": party_no, "invoice_date": "2024-01-10", "due_date": "2024-01-24",
            "lines": [{ "description": "Arbeid", "unit_price_ore": 10_000_00, "vat_code": "3" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{old}");
    let old = old["invoice_id"].as_str().unwrap();
    let (status, answer) = pay(old, "2024-02-10", 12_500_00).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let listed = paid_late().await;
    assert_eq!(listed["rente_ore"], 0);
    assert_eq!(listed["invoices"][0]["invoice_id"], old);
    assert!(listed["invoices"][0]["rente_ore"].is_null(), "{listed}");
}
