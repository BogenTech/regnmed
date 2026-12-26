//! Support access (docs/auth.md §8): BogenTech staff in one company's
//! accounts, with a reason, for at most a day.
//!
//! What must not break, in order: (1) it opens for no company that has not
//! accepted the terms allowing it, until they bind everyone; (2) it is one
//! company, a day at most, reading without payroll until the customer asked
//! for more; (3) approvals,
//! filings, sick leave and who has access stay the customer's; (4) nothing
//! is done with it unlogged, and vouchers say BogenTech; (5) the customer is
//! told and can end it.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use sqlx::Row;
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use regnmed_api::{AppState, router};
use regnmed_db::support_access as db;

async fn call(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json")
                .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
                .unwrap(),
        )
        .await
        .unwrap();
    let code = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap();
    (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn person(state: &AppState, idp: &TestIdp, name: &str) -> (Uuid, String) {
    let sub = format!("support|{}", Uuid::new_v4());
    let email = format!("{}@test.invalid", sub.replace('|', "."));
    let id = regnmed_db::ensure_person(&state.pool, &sub, Some(name), Some(&email))
        .await
        .unwrap();
    (id, idp.token(&sub, name))
}

struct Fixture {
    state: AppState,
    company: Uuid,
    admin_id: Uuid,
    admin: String,
    staff_id: Uuid,
    staff: String,
}

async fn setup(role: &str) -> Option<Fixture> {
    let idp = TestIdp::new();
    let state = test_state(&idp).await?;
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Støttekunde AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_account(&state.pool, company, "1920", "Bank")
        .await
        .unwrap();
    regnmed_db::ensure_account(&state.pool, company, "6800", "Kontor")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    let (admin_id, admin) = person(&state, &idp, "Kari Kunde").await;
    regnmed_db::ensure_company_member(&state.pool, company, admin_id, "admin")
        .await
        .unwrap();
    let (staff_id, staff) = person(&state, &idp, "Siri Støtte").await;
    let to = (Utc::now() + Duration::days(30)).date_naive();
    regnmed_db::grant_platform_role(&state.pool, staff_id, role, to, "test", None)
        .await
        .unwrap();
    Some(Fixture {
        state,
        company,
        admin_id,
        admin,
        staff_id,
        staff,
    })
}

impl Fixture {
    async fn open(&self) -> Uuid {
        self.accept_terms().await;
        db::open(
            &self.state.pool,
            self.company,
            self.staff_id,
            "Sak 12: banken stemmer ikke",
        )
        .await
        .unwrap()
    }
    /// The customer's admin accepts the terms, as in the portal.
    async fn accept_terms(&self) {
        let (code, body) = call(
            &self.state,
            "POST",
            &self.uri("terms/accept"),
            &self.admin,
            Some(json!({ "versjon": *regnmed_db::terms::VERSION })),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{body}");
    }
    fn uri(&self, rest: &str) -> String {
        format!("/companies/{}/{rest}", self.company)
    }
    async fn staff_get(&self, rest: &str) -> StatusCode {
        call(&self.state, "GET", &self.uri(rest), &self.staff, None)
            .await
            .0
    }
    async fn extend(&self, id: Uuid, body: Value) -> (StatusCode, Value) {
        let uri = format!(
            "/platform/companies/{}/support-access/{id}/extend",
            self.company
        );
        call(&self.state, "POST", &uri, &self.staff, Some(body)).await
    }
    async fn turn_on(&self, id: Uuid, kind: &str) {
        let (code, body) = self
            .extend(
                id,
                json!({ "kind": kind, "customer_contact": "Kari Kunde, telefon",
                        "customer_asked_at": Utc::now() }),
            )
            .await;
        assert_eq!(code, StatusCode::NO_CONTENT, "{body}");
    }
    async fn post_voucher(&self) -> (StatusCode, Value) {
        let body = json!({
            "journal_code": "GL", "date": "2026-03-01", "description": "Bankgebyr",
            "lines": [
                { "account": "6800", "amount_ore": 5000 },
                { "account": "1920", "amount_ore": -5000 },
            ],
        });
        call(
            &self.state,
            "POST",
            &self.uri("vouchers"),
            &self.staff,
            Some(body),
        )
        .await
    }
    async fn notices(&self) -> Vec<(String, String)> {
        sqlx::query(
            "select subject, body from access_notice where company_id = $1 order by created_at, id",
        )
        .bind(self.company)
        .fetch_all(&self.state.pool)
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get("subject"), r.get("body")))
        .collect()
    }
}

/// Terms §4.4 opens for support access from its date. Before that, only for
/// a company that has accepted the new text -- the earlier one said nobody
/// here gets in.
#[tokio::test]
async fn support_access_opens_when_the_company_accepts_the_terms() {
    let Some(f) = setup("systemadmin").await else {
        return;
    };
    let uri = format!("/platform/companies/{}/support-access", f.company);
    let reason = || Some(json!({ "reason": "Hjelp" }));
    // An earlier version, the one that promised nobody gets in.
    let (_, earlier, _) = regnmed_db::terms::versions()
        .into_iter()
        .find(|(date, _, _)| *date < regnmed_db::terms::SUPPORT_ACCESS_SINCE)
        .unwrap();
    regnmed_db::terms::accept(&f.state.pool, f.company, f.admin_id, earlier, "Kari Kunde")
        .await
        .unwrap();
    // Once the date has passed it binds everyone and this half is history;
    // `support_access_waits_for_terms_that_allow_it` pins the date itself.
    if Utc::now().date_naive().to_string().as_str() < regnmed_db::terms::SUPPORT_ACCESS_SINCE {
        let (code, list) = call(&f.state, "GET", &uri, &f.staff, None).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(list["allowed"], false);
        let (code, body) = call(&f.state, "POST", &uri, &f.staff, reason()).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"].as_str().unwrap().contains("kundevilkår"),
            "{body}"
        );
        assert!(f.notices().await.is_empty());
        assert_eq!(f.staff_get("vouchers").await, StatusCode::NOT_FOUND);
    }
    f.accept_terms().await;
    let (_, list) = call(&f.state, "GET", &uri, &f.staff, None).await;
    assert_eq!(list["allowed"], true);
    let (code, body) = call(&f.state, "POST", &uri, &f.staff, reason()).await;
    assert!(code.is_success(), "{code} {body}");
    assert_eq!(f.staff_get("vouchers").await, StatusCode::OK);
    assert_eq!(f.notices().await.len(), 1);
}

/// Opening needs a platform role and a reason, and gives reading in that one
/// company without payroll. A second one at the same time is refused.
#[tokio::test]
async fn it_starts_with_reading_one_company_without_payroll() {
    let Some(f) = setup("support").await else {
        return;
    };
    let other = regnmed_db::create_company(&f.state.pool, &unique_orgnumber(), "Annen kunde AS")
        .await
        .unwrap();
    f.accept_terms().await;
    let open = |person, reason| db::open(&f.state.pool, f.company, person, reason);
    assert!(
        open(f.staff_id, "  ").await.is_err(),
        "a reason is required"
    );
    let outsider = regnmed_db::ensure_person(
        &f.state.pool,
        &format!("support|{}", Uuid::new_v4()),
        Some("Utenfor"),
        None,
    )
    .await
    .unwrap();
    assert!(open(outsider, "Hjelp").await.is_err(), "no platform role");
    assert!(open(f.admin_id, "Hjelp").await.is_err(), "the customer");

    f.open().await;
    assert!(open(f.staff_id, "Igjen").await.is_err(), "one at a time");
    for rest in ["vouchers", "parties", "invoices", "settings"] {
        assert_eq!(f.staff_get(rest).await, StatusCode::OK, "{rest}");
    }
    // The access is there, the right is not.
    for rest in ["employees", "payroll", "access", "support-access"] {
        assert_eq!(f.staff_get(rest).await, StatusCode::FORBIDDEN, "{rest}");
    }
    assert_eq!(f.post_voucher().await.0, StatusCode::FORBIDDEN);
    let (code, _) = call(
        &f.state,
        "GET",
        &format!("/companies/{other}/vouchers"),
        &f.staff,
        None,
    )
    .await;
    assert_eq!(code, StatusCode::NOT_FOUND, "only the one company");
    let elsewhere: i64 =
        sqlx::query_scalar("select count(*) from support_access_log where path like $1")
            .bind(format!("/companies/{other}/%"))
            .fetch_one(&f.state.pool)
            .await
            .unwrap();
    assert_eq!(elsewhere, 0, "nor is it this company's business");

    // No membership came of it, and `/me` keeps it apart from those.
    let (_, me) = call(&f.state, "GET", "/me", &f.staff, None).await;
    assert_eq!(me["companies"], json!([]));
    assert_eq!(me["support_access"][0]["company_id"], json!(f.company));
    let slugs = me["support_access"][0]["rettigheter"].as_array().unwrap();
    assert!(slugs.contains(&json!("BILAG_LES")) && !slugs.contains(&json!("LONN_LES")));
}

/// Changes and payroll each need to say who at the customer asked, and when.
/// The voucher says BogenTech. What is the customer's own stays closed.
#[tokio::test]
async fn changes_and_payroll_come_on_the_customers_word_and_are_marked() {
    let Some(f) = setup("support").await else {
        return;
    };
    let id = f.open().await;
    for body in [
        json!({ "kind": "changes", "customer_contact": " ", "customer_asked_at": Utc::now() }),
        json!({ "kind": "changes", "customer_contact": "Kari",
                "customer_asked_at": Utc::now() + Duration::hours(1) }),
        json!({ "kind": "admin", "customer_contact": "Kari", "customer_asked_at": Utc::now() }),
    ] {
        assert_eq!(
            f.extend(id, body.clone()).await.0,
            StatusCode::BAD_REQUEST,
            "{body}"
        );
    }
    let (_, body) = f
        .extend(
            id,
            json!({ "kind": "changes", "customer_contact": " ", "customer_asked_at": Utc::now() }),
        )
        .await;
    assert!(body["error"].as_str().unwrap().contains("hvem"), "{body}");
    assert_eq!(f.post_voucher().await.0, StatusCode::FORBIDDEN);

    f.turn_on(id, "changes").await;
    let (code, posted) = f.post_voucher().await;
    assert_eq!(code, StatusCode::OK, "{posted}");
    let created_by: String =
        sqlx::query_scalar("select created_by from voucher where company_id = $1")
            .bind(f.company)
            .fetch_one(&f.state.pool)
            .await
            .unwrap();
    assert_eq!(created_by, "BogenTech støtte (Siri Støtte)");
    assert_eq!(f.staff_get("employees").await, StatusCode::FORBIDDEN);

    f.turn_on(id, "payroll").await;
    assert_eq!(f.staff_get("employees").await, StatusCode::OK);
    // Still the customer's own, with everything turned on.
    for rest in ["access", "support-access"] {
        assert_eq!(f.staff_get(rest).await, StatusCode::FORBIDDEN, "{rest}");
    }
    let (code, body) = call(
        &f.state,
        "POST",
        &f.uri("invitations"),
        &f.staff,
        Some(json!({ "epost": "ny@test.invalid", "rolle": "les" })),
    )
    .await;
    assert_eq!(code, StatusCode::FORBIDDEN, "{body}");

    // Filing goes by an ordinary bookkeeping right here; the caller decides.
    let (code, body) = call(
        &f.state,
        "POST",
        &f.uri("reports/selvstendig/submissions?year=2025"),
        &f.staff,
        None,
    )
    .await;
    assert_eq!(code, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("myndighetene"),
        "{body}"
    );

    let notices = f.notices().await;
    assert_eq!(notices.len(), 3, "opened, changes, payroll");
    assert!(notices[0].1.contains("Sak 12: banken stemmer ikke"));
    assert!(notices[1].1.contains("Kari Kunde, telefon"));
}

/// Expiry, the customer ending it and a revoked platform role each stop the
/// very next request.
#[tokio::test]
async fn it_stops_by_itself_by_the_customer_and_with_the_platform_role() {
    let Some(f) = setup("support").await else {
        return;
    };
    // Expired: the row is insert-only, so it is written as already old.
    sqlx::query(
        "insert into support_access (id, company_id, person_id, reason, created_at, expires_at)
         values ($1, $2, $3, 'gammel', now() - interval '25 hours', now() - interval '1 hour')",
    )
    .bind(Uuid::now_v7())
    .bind(f.company)
    .bind(f.staff_id)
    .execute(&f.state.pool)
    .await
    .unwrap();
    assert_eq!(f.staff_get("vouchers").await, StatusCode::NOT_FOUND);
    let too_long = sqlx::query(
        "insert into support_access (id, company_id, person_id, reason, expires_at)
         values ($1, $2, $3, 'lang', now() + interval '25 hours')",
    )
    .bind(Uuid::now_v7())
    .bind(f.company)
    .bind(f.staff_id)
    .execute(&f.state.pool)
    .await;
    assert!(too_long.is_err(), "never more than a day");

    let id = f.open().await;
    assert_eq!(f.staff_get("vouchers").await, StatusCode::OK);
    // The customer sees who is in, what they did, and ends it.
    let (_, me) = call(&f.state, "GET", "/me", &f.admin, None).await;
    assert_eq!(me["companies"][0]["support"][0]["person"], "Siri Støtte");
    let (code, list) = call(&f.state, "GET", &f.uri("support-access"), &f.admin, None).await;
    assert_eq!(code, StatusCode::OK);
    let entry = &list["entries"][0];
    assert_eq!(entry["active"], true);
    assert_eq!(entry["requests"][0]["path"], json!(f.uri("vouchers")));
    let end = f.uri(&format!("support-access/{id}/end"));
    let (code, _) = call(&f.state, "POST", &end, &f.admin, None).await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(f.staff_get("vouchers").await, StatusCode::NOT_FOUND);
    let (_, me) = call(&f.state, "GET", "/me", &f.admin, None).await;
    assert!(me["companies"][0]["support"].is_null());

    f.open().await;
    assert_eq!(f.staff_get("vouchers").await, StatusCode::OK);
    let role = regnmed_db::list_platform_members(&f.state.pool)
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.person_id == f.staff_id)
        .unwrap();
    regnmed_db::end_platform_member(&f.state.pool, role.id)
        .await
        .unwrap();
    assert_eq!(f.staff_get("vouchers").await, StatusCode::NOT_FOUND);
    // The role back again does not bring the old access back.
    let to = (Utc::now() + Duration::days(30)).date_naive();
    regnmed_db::grant_platform_role(&f.state.pool, f.staff_id, "support", to, "test", None)
        .await
        .unwrap();
    assert_eq!(f.staff_get("vouchers").await, StatusCode::NOT_FOUND);
}

/// No log row, no answer: the request is refused before the guard sees it.
#[tokio::test]
async fn a_request_that_cannot_be_logged_is_refused() {
    let Some(mut f) = setup("support").await else {
        return;
    };
    f.open().await;
    assert_eq!(f.staff_get("vouchers").await, StatusCode::OK);
    // The same database, but every connection sees a log that takes no rows.
    f.state.pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query(
                    "create temp table support_access_log
                         (id uuid check (false), support_access_id uuid, method text, path text)",
                )
                .execute(conn)
                .await?;
                Ok(())
            })
        })
        .connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    assert_eq!(
        f.staff_get("vouchers").await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    // Others are not held up by it.
    let (code, _) = call(&f.state, "GET", &f.uri("vouchers"), &f.admin, None).await;
    assert_eq!(code, StatusCode::OK);
}
