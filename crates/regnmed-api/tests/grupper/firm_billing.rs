//! A firm pays for its clients' subscriptions (#423, docs/abonnement.md §7).
//!
//! What must hold: one invoice a month to the firm with one line per
//! client, no month billed twice, paying gives no access, and a firm
//! letting go never blocks the client on the spot.
//!
//! Requires DATABASE_URL; skips otherwise.

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{Datelike, NaiveDate, Utc};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};
use regnmed_db::subscription_follow_up as opf;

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
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (
        code,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

fn first_of_month(d: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(d.year(), d.month(), 1).unwrap()
}

fn next_first(d: NaiveDate) -> NaiveDate {
    let (y, m) = if d.month() == 12 {
        (d.year() + 1, 1)
    } else {
        (d.year(), d.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap()
}

struct Setup {
    state: AppState,
    idp: TestIdp,
    firm: Uuid,
    firm_admin: String,
}

async fn person(state: &AppState, idp: &TestIdp, name: &str) -> (Uuid, String) {
    let sub = format!("{name}|{}", Uuid::new_v4());
    let id = regnmed_db::ensure_person(&state.pool, &sub, Some(name), None)
        .await
        .unwrap();
    (id, idp.token(&sub, name))
}

async fn setup() -> Option<Setup> {
    let idp = TestIdp::new();
    let state = test_state(&idp).await?;
    let firm = regnmed_db::ensure_firm(
        &state.pool,
        &unique_orgnumber(),
        "Betalende Byrå AS",
        "regnskap",
    )
    .await
    .unwrap();
    let (admin, firm_admin) = person(&state, &idp, "Byråadmin").await;
    regnmed_db::ensure_firm_member(&state.pool, firm, admin, "admin")
        .await
        .unwrap();
    Some(Setup {
        state,
        idp,
        firm,
        firm_admin,
    })
}

/// A client of the firm, with its own admin's token.
async fn client(s: &Setup, name: &str, engaged: bool) -> (Uuid, String) {
    let company = regnmed_db::create_company(&s.state.pool, &unique_orgnumber(), name)
        .await
        .unwrap();
    make_invoiceable(&s.state.pool, company).await;
    let (admin, token) = person(&s.state, &s.idp, "Klientadmin").await;
    regnmed_db::ensure_company_member(&s.state.pool, company, admin, "admin")
        .await
        .unwrap();
    if engaged {
        regnmed_db::ensure_engagement(&s.state.pool, s.firm, company, "regnskap")
            .await
            .unwrap();
    }
    (company, token)
}

async fn open_coverage_to(s: &Setup, company: Uuid) -> Option<NaiveDate> {
    sqlx::query_scalar(
        "select valid_to from abonnement where company_id = $1
         order by valid_from desc, created_at desc limit 1",
    )
    .bind(company)
    .fetch_one(&s.state.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_firm_pays_for_its_clients_on_one_invoice_a_month() {
    let Some(s) = setup().await else {
        return;
    };
    let today = Utc::now().date_naive();
    let first = first_of_month(today);
    let drift = regnmed_db::create_company(&s.state.pool, &unique_orgnumber(), "Regnmed Drift AS")
        .await
        .unwrap();
    make_invoiceable(&s.state.pool, drift).await;

    // A paying client with its own coverage, and one still in its trial.
    let (paying, paying_admin) = client(&s, "Betaler Selv AS", true).await;
    regnmed_db::subscription::open_coverage(
        &s.state.pool,
        paying,
        "standard",
        first,
        None,
        "test",
        "test",
    )
    .await
    .unwrap();
    let (trial, trial_admin) = client(&s, "Prøvetid AS", true).await;
    let (stranger, _) = client(&s, "Ikke Klient AS", false).await;

    let take = |company: Uuid, body: &'static str| {
        let s = &s;
        async move {
            call(
                &s.state,
                "POST",
                &format!("/firms/{}/billing/clients/{company}", s.firm),
                &s.firm_admin,
                body,
            )
            .await
        }
    };

    // No invoice address yet: nothing can be taken over.
    let (code, body) = take(paying, "{}").await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    let (code, body) = call(
        &s.state,
        "PUT",
        &format!("/firms/{}/billing", s.firm),
        &s.firm_admin,
        r#"{"epost":"faktura@byraa.example","adresse":"Byrågata 1, 0150 Oslo"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");

    let (code, body) = take(paying, "{}").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["fra"], today.to_string());
    // A client without a subscription needs a plan from the firm.
    let (code, _) = take(trial, "{}").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, body) = take(trial, r#"{"plan":"standard"}"#).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    // No engagement, no paying: paying is not a way in.
    let (code, body) = take(stranger, r#"{"plan":"standard"}"#).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    // Twice is refused.
    let (code, _) = take(paying, "{}").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // The firm sees both as its own; the client sees who pays.
    let (_, overview) = call(
        &s.state,
        "GET",
        &format!("/firms/{}/billing", s.firm),
        &s.firm_admin,
        "",
    )
    .await;
    let ours = overview["klienter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["betaler"]["vi"] == true)
        .count();
    assert_eq!(ours, 2, "{overview}");
    let (_, status) = call(
        &s.state,
        "GET",
        &format!("/companies/{paying}/subscription"),
        &paying_admin,
        "",
    )
    .await;
    assert_eq!(status["betaler"]["byra"], "Betalende Byrå AS", "{status}");
    assert_eq!(status["status"], "aktiv");
    // While the firm pays, the client does not change plan on its own.
    let other_plan = overview["planer"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["plan"].as_str().unwrap())
        .find(|p| *p != "standard")
        .expect("another plan for sale");
    let (code, body) = call(
        &s.state,
        "POST",
        &format!("/companies/{paying}/subscription/change"),
        &paying_admin,
        &format!(r#"{{"plan":"{other_plan}"}}"#),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("byrået betaler"), "{body}");

    // The month's payer is the one on the 1st: move today's takeover there.
    for company in [paying, trial] {
        sqlx::query("update subscription_payer set valid_from = $2 where company_id = $1")
            .bind(company)
            .bind(first)
            .execute(&s.state.pool)
            .await
            .unwrap();
        sqlx::query(
            "update abonnement set valid_from = $2 where company_id = $1 and valid_to is null",
        )
        .bind(company)
        .bind(first)
        .execute(&s.state.pool)
        .await
        .unwrap();
    }

    // The client's own run leaves it alone...
    let own = regnmed_db::subscription::invoice_month(&s.state.pool, drift, today, Some(paying))
        .await
        .unwrap();
    assert!(
        own.is_empty(),
        "a firm-paid client is not billed itself: {own:?}"
    );
    // ...and the firm gets one invoice with a line per client.
    let firms =
        regnmed_db::firm_billing::invoice_firms_month(&s.state.pool, drift, today, Some(s.firm))
            .await
            .unwrap();
    assert_eq!(firms.len(), 1, "{firms:?}");
    assert_eq!(firms[0].clients, 2, "{firms:?}");
    let invoice_no = firms[0].invoice_no.expect("invoice issued");
    let lines: Vec<String> = sqlx::query_scalar(
        "select l.description from invoice_line l join invoice i on i.id = l.invoice_id
         where i.company_id = $1 and i.invoice_no = $2 order by l.line_no",
    )
    .bind(drift)
    .bind(invoice_no)
    .fetch_all(&s.state.pool)
    .await
    .unwrap();
    assert_eq!(lines.len(), 2);
    assert!(
        lines.iter().any(|l| l.contains("Betaler Selv AS")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains("Prøvetid AS")), "{lines:?}");

    // Idempotent: a second run issues nothing.
    let again =
        regnmed_db::firm_billing::invoice_firms_month(&s.state.pool, drift, today, Some(s.firm))
            .await
            .unwrap();
    assert_eq!(again[0].invoice_no, None);
    assert_eq!(again[0].detail.as_deref(), Some("hoppet over"));

    // It goes to the firm's invoice address.
    let unsent = opf::unsent_invoices(&s.state.pool, drift).await.unwrap();
    let to_firm = unsent
        .iter()
        .find(|u| u.invoice_no == invoice_no)
        .expect("the firm invoice waits to be sent");
    assert_eq!(to_firm.email.as_deref(), Some("faktura@byraa.example"));
    assert_eq!(to_firm.company_id, None);

    // The firm lets go: it pays this month, and the client's coverage ends
    // with it; the client is in its grace period then, never blocked now.
    let (code, body) = call(
        &s.state,
        "POST",
        &format!("/firms/{}/billing/clients/{paying}/end", s.firm),
        &s.firm_admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["til"], next_first(today).to_string());
    assert_eq!(open_coverage_to(&s, paying).await, Some(next_first(today)));
    let status = regnmed_db::subscription::status_for(&s.state.pool, paying)
        .await
        .unwrap();
    assert_eq!(status.slug(), "aktiv");

    // The client takes payment back: it agrees to pay, so coverage goes on.
    let (code, body) = call(
        &s.state,
        "POST",
        &format!("/companies/{trial}/subscription/payer/end"),
        &trial_admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        open_coverage_to(&s, trial).await,
        None,
        "coverage continues"
    );
    // Nobody pays any more, so the client can manage its plan again.
    assert!(
        !regnmed_db::firm_billing::firm_pays(&s.state.pool, trial)
            .await
            .unwrap()
    );
    // Tidy up so later runs of the dev database do not bill it.
    regnmed_db::subscription::close_coverage(&s.state.pool, trial, today)
        .await
        .unwrap();
}

#[tokio::test]
async fn ending_the_engagement_hands_the_subscription_back() {
    let Some(s) = setup().await else {
        return;
    };
    let today = Utc::now().date_naive();
    regnmed_db::firm_billing::set_billing_contact(
        &s.state.pool,
        s.firm,
        &regnmed_db::firm_billing::BillingContact {
            email: Some("faktura@byraa.example".into()),
            address: Some("Byrågata 1".into()),
        },
    )
    .await
    .unwrap();
    let (company, _) = client(&s, "Oppdrag Slutter AS", true).await;
    regnmed_db::firm_billing::take_over(
        &s.state.pool,
        s.firm,
        company,
        Some("standard"),
        today,
        "test",
    )
    .await
    .unwrap();

    let engagement: Uuid = sqlx::query_scalar(
        "select id from engagement where firm_id = $1 and company_id = $2 and valid_to is null",
    )
    .bind(s.firm)
    .bind(company)
    .fetch_one(&s.state.pool)
    .await
    .unwrap();
    regnmed_db::end_engagement(&s.state.pool, engagement, Some(company), None)
        .await
        .unwrap();

    let ended: Option<NaiveDate> =
        sqlx::query_scalar("select valid_to from subscription_payer where company_id = $1")
            .bind(company)
            .fetch_one(&s.state.pool)
            .await
            .unwrap();
    assert_eq!(ended, Some(next_first(today)), "the firm stops paying");
    assert_eq!(open_coverage_to(&s, company).await, Some(next_first(today)));

    // A different firm cannot step in before the first firm's month runs out.
    let other = regnmed_db::ensure_firm(
        &s.state.pool,
        &unique_orgnumber(),
        "Neste Byrå AS",
        "regnskap",
    )
    .await
    .unwrap();
    regnmed_db::ensure_engagement(&s.state.pool, other, company, "regnskap")
        .await
        .unwrap();
    let refused =
        regnmed_db::firm_billing::take_over(&s.state.pool, other, company, None, today, "test")
            .await
            .unwrap_err();
    assert!(
        format!("{refused:#}").contains("Betalende Byrå AS"),
        "{refused:#}"
    );
}

#[tokio::test]
async fn a_card_client_cancels_before_the_firm_takes_over() {
    let Some(s) = setup().await else {
        return;
    };
    let today = Utc::now().date_naive();
    let (company, _) = client(&s, "Kortbetaler AS", true).await;
    sqlx::query(
        "insert into abonnement_stripe
             (company_id, stripe_subscription_id, stripe_price_id, plan, interval, status)
         values ($1, $2, 'price_test', 'standard', 'month', 'active')",
    )
    .bind(company)
    .bind(format!("sub_{}", Uuid::new_v4()))
    .execute(&s.state.pool)
    .await
    .unwrap();
    let refused =
        regnmed_db::firm_billing::take_over(&s.state.pool, s.firm, company, None, today, "test")
            .await
            .unwrap_err();
    assert!(format!("{refused:#}").contains("kort"), "{refused:#}");

    // A downgrade waiting for the 1st: the firm takes over from that day.
    let (pending, _) = client(&s, "Pakkebytte AS", true).await;
    let next = next_first(today);
    regnmed_db::subscription::open_coverage(
        &s.state.pool,
        pending,
        "standard",
        today,
        Some(next),
        "test",
        "test",
    )
    .await
    .unwrap();
    regnmed_db::subscription::open_coverage(
        &s.state.pool,
        pending,
        "basis",
        next,
        None,
        "test",
        "test",
    )
    .await
    .unwrap();
    let refused =
        regnmed_db::firm_billing::take_over(&s.state.pool, s.firm, pending, None, today, "test")
            .await
            .unwrap_err();
    assert!(
        format!("{refused:#}").contains(&next.to_string()),
        "{refused:#}"
    );
    regnmed_db::subscription::close_coverage(&s.state.pool, pending, next)
        .await
        .unwrap();
}
