//! Platform roles (docs/auth.md §8): the bounded exception, and its
//! fences.
//!
//! What must not break, in order of importance: (1) a platform role
//! reaches NO company ledger — the trust story's "who at the vendor can
//! read the client's books? no one" stays true; (2) every /platform call
//! is logged and the log is readable by the company it concerned;
//! (3) an ordinary company admin is a stranger to /platform; (4)
//! revocation is immediate; (5) support may add memberships but not
//! change them, and never sees customer registers.

use chrono::{Duration, Utc};
use sqlx::Row;

use crate::common::{
    TestIdp, give_parties_address, make_invoiceable, test_state, unique_orgnumber,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn json_call(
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
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap();
    (
        code,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

async fn status(state: &AppState, method: &str, uri: &str, bearer: &str, body: &str) -> StatusCode {
    json_call(state, method, uri, bearer, body).await.0
}

/// A fresh person with an e-mail, so platform grants (which go by
/// address) can find them.
async fn person(state: &AppState, idp: &TestIdp, name: &str) -> (Uuid, String, String) {
    let sub = format!("plattform|{}", Uuid::new_v4());
    let email = format!("{}@test.invalid", sub.replace('|', "."));
    let id = regnmed_db::ensure_person(&state.pool, &sub, Some(name), Some(&email))
        .await
        .unwrap();
    (id, email, idp.token(&sub, name))
}

/// A person holding an active platform role, granted directly in the
/// database (the CLI bootstrap path).
async fn platform_person(state: &AppState, idp: &TestIdp, role: &str) -> (Uuid, String) {
    let (id, _, token) = person(state, idp, role).await;
    let to = (Utc::now() + Duration::days(30)).date_naive();
    regnmed_db::grant_platform_role(&state.pool, id, role, to, "test", None)
        .await
        .unwrap();
    (id, token)
}

async fn setup() -> Option<(AppState, TestIdp, Uuid)> {
    let idp = TestIdp::new();
    let state = test_state(&idp).await?;
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Plattformtest AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    Some((state, idp, company))
}

/// The strongest ordinary role there is remains a complete stranger to
/// /platform — and a platform person without membership remains a
/// complete stranger to every company, ledger first. Both directions of
/// the same fence.
#[tokio::test]
async fn a_company_admin_is_a_stranger_to_the_platform_and_vice_versa() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let sub = format!("admin|{}", Uuid::new_v4());
    let admin_id = regnmed_db::ensure_person(&state.pool, &sub, Some("Admin"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, admin_id, "admin")
        .await
        .unwrap();
    let admin = idp.token(&sub, "Admin");

    for uri in [
        "/platform/companies",
        "/platform/firms",
        "/platform/users",
        "/platform/customers",
        "/platform/members",
    ] {
        assert_eq!(
            status(&state, "GET", uri, &admin, "").await,
            StatusCode::NOT_FOUND,
            "company admin must be a stranger to {uri}"
        );
    }
    let (_, me) = json_call(&state, "GET", "/me", &admin, "").await;
    assert!(me["plattform"].is_null());

    // The other direction is the load-bearing one: a platform systemadmin
    // gets 404 on the company's ledger, master data and administration —
    // the platform path grants NO company access.
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;
    for uri in [
        // Valid query params on purpose: an invalid query would 400 in the
        // extractor before the guard is ever asked (docs/auth.md's trap).
        format!("/companies/{company}/reports/saldobalanse?from=2026-01-01&to=2026-12-31"),
        format!("/companies/{company}/vouchers"),
        format!("/companies/{company}/parties"),
        format!("/companies/{company}/invoices"),
        format!("/companies/{company}/access"),
        format!("/companies/{company}/platform-access"),
    ] {
        assert_eq!(
            status(&state, "GET", &uri, &sysadmin, "").await,
            StatusCode::NOT_FOUND,
            "a platform role must not reach {uri}"
        );
    }
    let (_, me) = json_call(&state, "GET", "/me", &sysadmin, "").await;
    assert_eq!(me["plattform"]["rolle"], "systemadmin");
    assert_eq!(me["companies"].as_array().unwrap().len(), 0);
}

/// Support: master data yes, customer registers and platform-user
/// administration no. New memberships yes, changes to existing ones no.
#[tokio::test]
async fn support_sees_master_data_but_neither_customers_nor_member_admin() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let (_, support) = platform_person(&state, &idp, "support").await;

    assert_eq!(
        status(&state, "GET", "/platform/companies", &support, "").await,
        StatusCode::OK
    );
    assert_eq!(
        status(&state, "GET", "/platform/users", &support, "").await,
        StatusCode::OK
    );
    for (method, uri) in [
        ("GET", "/platform/customers"),
        ("GET", "/platform/members"),
        ("POST", "/platform/members"),
    ] {
        let body = if method == "POST" {
            r#"{"epost":"x@test.invalid","rolle":"support","valid_to":"2030-01-01","notat":"n"}"#
        } else {
            ""
        };
        assert_eq!(
            status(&state, method, uri, &support, body).await,
            StatusCode::FORBIDDEN,
            "{method} {uri} is systemadmin territory"
        );
    }

    // A new membership: allowed, and the target actually gains access.
    let (target, _, target_token) = person(&state, &idp, "Ny Bruker").await;
    let (code, response) = json_call(
        &state,
        "POST",
        &format!("/platform/users/{target}/companies/{company}"),
        &support,
        r#"{"rolle":"les"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    let (_, me) = json_call(&state, "GET", "/me", &target_token, "").await;
    assert_eq!(me["companies"][0]["company_id"], company.to_string());

    // Changing the existing membership: refused for support, allowed for
    // systemadmin — "only System Admins set roles on every user".
    let (code, response) = json_call(
        &state,
        "POST",
        &format!("/platform/users/{target}/companies/{company}"),
        &support,
        r#"{"rolle":"bokforing"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(response["error"].as_str().unwrap().contains("systemadmin"));

    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;
    let (code, _) = json_call(
        &state,
        "POST",
        &format!("/platform/users/{target}/companies/{company}"),
        &sysadmin,
        r#"{"rolle":"bokforing"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    // The company's own history names the platform as the source.
    let kilder: Vec<String> = sqlx::query(
        "select kilde from company_member_change where company_id = $1 and person_id = $2",
    )
    .bind(company)
    .bind(target)
    .fetch_all(&state.pool)
    .await
    .unwrap()
    .iter()
    .map(|r| r.get("kilde"))
    .collect();
    assert!(!kilder.is_empty());
    assert!(kilder.iter().all(|k| k == "plattform"));
}

/// Every /platform call leaves a log row, and the rows that concern a
/// company are readable by that company's admin — and by no lesser role.
#[tokio::test]
async fn platform_access_is_logged_and_visible_to_the_company() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let sub = format!("admin|{}", Uuid::new_v4());
    let admin_id = regnmed_db::ensure_person(&state.pool, &sub, Some("Admin"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, admin_id, "admin")
        .await
        .unwrap();
    let admin = idp.token(&sub, "Admin");
    let les_sub = format!("les|{}", Uuid::new_v4());
    let les_id = regnmed_db::ensure_person(&state.pool, &les_sub, Some("Les"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, les_id, "les")
        .await
        .unwrap();
    let les = idp.token(&les_sub, "Les");

    let (support_id, support) = platform_person(&state, &idp, "support").await;
    let (target, _, _) = person(&state, &idp, "Innsatt").await;
    let (code, _) = json_call(
        &state,
        "POST",
        &format!("/platform/users/{target}/companies/{company}"),
        &support,
        r#"{"rolle":"ansatt"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    let (code, response) = json_call(
        &state,
        "GET",
        &format!("/companies/{company}/platform-access"),
        &admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let access_log = response["innsyn"].as_array().unwrap();
    assert_eq!(
        access_log.len(),
        1,
        "the assignment call must be visible: {response}"
    );
    assert_eq!(access_log[0]["rolle"], "support");
    assert_eq!(access_log[0]["method"], "POST");

    // `les` has membership but not member administration: 403, not 404.
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/platform-access"),
            &les,
            ""
        )
        .await,
        StatusCode::FORBIDDEN
    );

    // Even a refused call is logged: the middleware writes the row
    // before the handler decides, so a probe shows up as an attempt.
    let telle = "select count(*) as n from platform_access_log where person_id = $1";
    let n_before: i64 = sqlx::query(telle)
        .bind(support_id)
        .fetch_one(&state.pool)
        .await
        .unwrap()
        .get("n");
    assert_eq!(
        status(&state, "GET", "/platform/customers", &support, "").await,
        StatusCode::FORBIDDEN
    );
    let n_after: i64 = sqlx::query(telle)
        .bind(support_id)
        .fetch_one(&state.pool)
        .await
        .unwrap()
        .get("n");
    assert_eq!(n_after, n_before + 1, "a refused call still leaves its row");
}

/// Grant through the API, then revoke: the role works, and stops working
/// the moment it is ended — exclusive valid_to, checked per request.
#[tokio::test]
async fn revocation_of_a_platform_role_is_immediate() {
    let Some((state, idp, _company)) = setup().await else {
        return;
    };
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;
    let (_, email, token) = person(&state, &idp, "Ny Support").await;

    let to = (Utc::now() + Duration::days(14)).date_naive();
    let (code, response) = json_call(
        &state,
        "POST",
        "/platform/members",
        &sysadmin,
        &format!(r#"{{"epost":"{email}","rolle":"support","valid_to":"{to}","notat":"sak 42"}}"#),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    let member_id = response["id"].as_str().unwrap().to_string();
    assert_eq!(
        status(&state, "GET", "/platform/companies", &token, "").await,
        StatusCode::OK
    );

    let (code, _) = json_call(
        &state,
        "DELETE",
        &format!("/platform/members/{member_id}"),
        &sysadmin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        status(&state, "GET", "/platform/companies", &token, "").await,
        StatusCode::NOT_FOUND,
        "revocation must take effect on the next request"
    );
}

/// The customer register a systemadmin sees is master data with the
/// owning company named — and nothing else travels with it.
#[tokio::test]
async fn the_customer_register_names_the_company_and_carries_no_ledger() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    // A unique name (no spaces — it goes into the URI raw): the search
    // is capped at 100 rows, and the test database accumulates
    // customers, so a common name falls off the page.
    let name = format!("Kunden-{}", Uuid::new_v4());
    let (party_id, _party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", &name, None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;
    let (code, response) = json_call(
        &state,
        "GET",
        &format!("/platform/customers?sok={name}"),
        &sysadmin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let customers = response["kunder"].as_array().unwrap();
    let customer = customers
        .iter()
        .find(|k| k["party_id"] == party_id.to_string())
        .expect("the seeded customer must be findable");
    assert_eq!(customer["selskap"]["company_id"], company.to_string());
    assert_eq!(customer["selskap"]["navn"], "Plattformtest AS");
    assert!(
        customer.get("saldo_ore").is_none(),
        "master data only — no balances on the platform path"
    );
}

/// The console's numbers: the overview is open to support (the same
/// aggregates the lists already show), while the per-company abonnement
/// list is systemadmin territory like the customer registers. A fresh
/// company with no coverage shows up in its trial — computed by the one
/// status rule, never stored.
#[tokio::test]
async fn the_overview_is_shared_but_subscriptions_are_systemadmin_territory() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    // A stranger probes nothing: 404 on both, like the rest of /platform.
    let (_, _, stranger) = person(&state, &idp, "Fremmed").await;
    for uri in ["/platform/overview", "/platform/subscriptions"] {
        assert_eq!(
            status(&state, "GET", uri, &stranger, "").await,
            StatusCode::NOT_FOUND,
            "{uri} must not exist for a non-platform person"
        );
    }

    let (_, support) = platform_person(&state, &idp, "support").await;
    let (code, response) = json_call(&state, "GET", "/platform/overview", &support, "").await;
    assert_eq!(code, StatusCode::OK, "{response}");
    assert!(response["selskaper"].as_i64().unwrap() >= 1);
    assert!(response["brukere"].as_i64().unwrap() >= 1);
    assert!(
        response["abonnement"].is_object(),
        "the status distribution must be present: {response}"
    );
    assert_eq!(
        status(&state, "GET", "/platform/subscriptions", &support, "").await,
        StatusCode::FORBIDDEN,
        "billing per company is systemadmin territory"
    );

    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;
    let (code, response) = json_call(&state, "GET", "/platform/subscriptions", &sysadmin, "").await;
    assert_eq!(code, StatusCode::OK, "{response}");
    let rad = response["abonnementer"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["company_id"] == company.to_string())
        .expect("the fresh company must be listed")
        .clone();
    // Created moments ago, no coverage row: the trial is running.
    assert_eq!(rad["status"], "prove", "{rad}");
    assert!(rad["plan"].is_null());
    assert!(
        rad.get("saldo_ore").is_none(),
        "billing status only — no balances on the platform path"
    );
}

/// The back office: systemadmin edits master data, memberships and the
/// abonnement relationship on the customer's behalf — support looks but
/// does not touch, the change log names the platform, and the guards
/// that protect a company from its own admins protect it from the
/// platform too.
#[tokio::test]
async fn the_back_office_edits_master_data_and_coverage_but_support_does_not() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let (_, support) = platform_person(&state, &idp, "support").await;
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;

    // Support sees the drill-down (same master data as the lists) but
    // every mutation below is systemadmin territory.
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/platform/companies/{company}"),
            &support,
            ""
        )
        .await,
        StatusCode::OK
    );
    for (method, uri, body) in [
        (
            "PUT",
            format!("/platform/companies/{company}/settings"),
            r#"{"address":"x"}"#,
        ),
        (
            "POST",
            format!("/platform/companies/{company}/subscription"),
            r#"{"plan":"standard","note":"sak"}"#,
        ),
        (
            "POST",
            format!("/platform/companies/{company}/subscription/end"),
            "",
        ),
        (
            "PUT",
            "/platform/settings".to_string(),
            r#"{"ikonstil":"emoji"}"#,
        ),
    ] {
        assert_eq!(
            status(&state, method, &uri, &support, body).await,
            StatusCode::FORBIDDEN,
            "{method} {uri} must be systemadmin territory"
        );
    }

    // Master data edit lands where the company's own admin reads it.
    let (code, _) = json_call(
        &state,
        "PUT",
        &format!("/platform/companies/{company}/settings"),
        &sysadmin,
        r#"{"address":"Plattformgata 1","email":"post@kunde.invalid"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (_, detail) = json_call(
        &state,
        "GET",
        &format!("/platform/companies/{company}"),
        &sysadmin,
        "",
    )
    .await;
    assert_eq!(detail["settings"]["address"], "Plattformgata 1");

    // Coverage by hand: refuses without an active-status check bypass,
    // carries the mandatory note, and ending it flips the status off
    // aktiv again.
    let (code, response) = json_call(
        &state,
        "POST",
        &format!("/platform/companies/{company}/subscription"),
        &sysadmin,
        r#"{"plan":"standard","note":"supportsak 42"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    let (_, detail) = json_call(
        &state,
        "GET",
        &format!("/platform/companies/{company}"),
        &sysadmin,
        "",
    )
    .await;
    assert_eq!(detail["abonnement"]["status"], "aktiv");
    assert!(
        detail["abonnement"]["dekning"][0]["note"]
            .as_str()
            .unwrap()
            .contains("supportsak 42"),
        "the reason must be on the row: {detail}"
    );
    // A second opening while active is refused.
    let (code, _) = json_call(
        &state,
        "POST",
        &format!("/platform/companies/{company}/subscription"),
        &sysadmin,
        r#"{"plan":"standard","note":"dobbelt"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _) = json_call(
        &state,
        "POST",
        &format!("/platform/companies/{company}/subscription/end"),
        &sysadmin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    // The row is closed. The STATUS stays aktiv until the exclusive
    // valid_to passes — coverage opened today ends tomorrow at the
    // earliest ("the shortest truthful coverage is one day"), so
    // asserting on the row rather than the status is the honest check.
    let (_, detail) = json_call(
        &state,
        "GET",
        &format!("/platform/companies/{company}"),
        &sysadmin,
        "",
    )
    .await;
    assert!(
        !detail["abonnement"]["dekning"][0]["valid_to"].is_null(),
        "the open row must be closed: {detail}"
    );
}

/// Membership deactivation from the platform: kilde='plattform' in the
/// company's own log, access gone on the next /me — and the last active
/// admin cannot be deactivated even by the platform (no orphaned
/// companies; the nødprosedyre exists for the opposite problem).
#[tokio::test]
async fn platform_deactivation_is_logged_and_cannot_orphan_a_company() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;

    let admin_sub = format!("admin|{}", Uuid::new_v4());
    let admin_id = regnmed_db::ensure_person(&state.pool, &admin_sub, Some("Eneadmin"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, admin_id, "admin")
        .await
        .unwrap();

    // The only active admin: refused.
    let (code, response) = json_call(
        &state,
        "DELETE",
        &format!("/platform/companies/{company}/members/{admin_id}"),
        &sysadmin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{response}");

    // An ordinary member: deactivated, logged as plattform, access gone.
    let (member_id, _, member_token) = person(&state, &idp, "Medlem").await;
    regnmed_db::ensure_company_member(&state.pool, company, member_id, "les")
        .await
        .unwrap();
    let (code, _) = json_call(
        &state,
        "DELETE",
        &format!("/platform/companies/{company}/members/{member_id}"),
        &sysadmin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (_, me) = json_call(&state, "GET", "/me", &member_token, "").await;
    assert!(
        me["companies"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["company_id"] != company.to_string()),
        "access must be gone: {me}"
    );
    let source: String = sqlx::query(
        "select kilde from company_member_change
         where company_id = $1 and person_id = $2 and endring = 'deaktivert'",
    )
    .bind(company)
    .bind(member_id)
    .fetch_one(&state.pool)
    .await
    .unwrap()
    .get("kilde");
    assert_eq!(source, "plattform");

    // Restore works and is also the platform's doing.
    let (code, _) = json_call(
        &state,
        "POST",
        &format!("/platform/companies/{company}/members/{member_id}/restore"),
        &sysadmin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK);
}

/// The global icon style: validated, systemadmin-set, and served to the
/// whole platform through the unauthenticated /portal-config.
#[tokio::test]
async fn the_icon_style_is_validated_and_served_platform_wide() {
    let Some((state, idp, _company)) = setup().await else {
        return;
    };
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;

    let (code, response) = json_call(
        &state,
        "PUT",
        "/platform/settings",
        &sysadmin,
        r#"{"ikonstil":"comic-sans"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{response}");

    let (code, _) = json_call(
        &state,
        "PUT",
        "/platform/settings",
        &sysadmin,
        r#"{"ikonstil":"kraftig"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    // portal-config is public — no bearer at all.
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/portal-config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap();
    let config: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(config["ikonstil"], "kraftig");

    // Leave the shared dev database on the default so a test run does
    // not restyle everyone's portal.
    let (code, _) = json_call(
        &state,
        "PUT",
        "/platform/settings",
        &sysadmin,
        r#"{"ikonstil":"linje"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    // The agents' web list: a URL is not a domain, and what is saved is
    // normalized. Written back as the defaults, since the list is global
    // and other tests read it.
    let (code, response) = json_call(
        &state,
        "PUT",
        "/platform/settings",
        &sysadmin,
        r#"{"agent_web_domains":["https://evil.example/"]}"#,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{response}");
    let mut defaults: Vec<String> = regnmed_api::web::DEFAULT_DOMAINS
        .iter()
        .map(|d| d.to_string())
        .collect();
    let mut sent = defaults.clone();
    sent[0] = format!("  {}  ", sent[0].to_uppercase());
    sent.push(String::new());
    let (code, response) = json_call(
        &state,
        "PUT",
        "/platform/settings",
        &sysadmin,
        &serde_json::json!({ "agent_web_domains": sent }).to_string(),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    let (_, settings) = json_call(&state, "GET", "/platform/settings", &sysadmin, "").await;
    defaults.sort();
    assert_eq!(settings["agent_web_domains"], serde_json::json!(defaults));
    assert_eq!(
        settings["ikonstil"], "linje",
        "saving one setting keeps the other"
    );
}

/// Packages and prices (migration 0093): systemadmin edits what is sold,
/// support only looks, a company admin is a stranger, and a price can
/// never be dated backwards or edited. The public list shows what applies
/// today and what is announced.
#[tokio::test]
async fn packages_and_prices_are_edited_by_systemadmin_and_served_publicly() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;
    let (_, support) = platform_person(&state, &idp, "support").await;

    // A company admin is a stranger to /platform/plans.
    let sub = format!("admin|{}", Uuid::new_v4());
    let admin_id = regnmed_db::ensure_person(&state.pool, &sub, Some("Admin"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, admin_id, "admin")
        .await
        .unwrap();
    let admin = idp.token(&sub, "Admin");
    assert_eq!(
        status(&state, "GET", "/platform/plans", &admin, "").await,
        StatusCode::NOT_FOUND
    );

    // Support looks but does not change.
    assert_eq!(
        status(&state, "GET", "/platform/plans", &support, "").await,
        StatusCode::OK
    );
    let slug = format!("t{}", &Uuid::new_v4().simple().to_string()[..12]);
    let plan = |listed: bool, kind: &str, available: bool| {
        format!(
            r#"{{"name":"Testpakke","kind":"{kind}","available":{available},"audience":"x","featured":false,"listed":{listed},"voucher_limit":150,"employee_limit":1,"features":["Alle funksjoner"],"sort":900}}"#
        )
    };
    assert_eq!(
        status(
            &state,
            "PUT",
            &format!("/platform/plans/{slug}"),
            &support,
            &plan(false, "plan", true)
        )
        .await,
        StatusCode::FORBIDDEN
    );
    let in_a_year = (Utc::now() + Duration::days(365)).date_naive();
    let price = |from: &str, ore: i64| {
        format!(r#"{{"interval":"month","price_ore":{ore},"valid_from":"{from}","source":"test"}}"#)
    };
    assert_eq!(
        status(
            &state,
            "POST",
            &format!("/platform/plans/{slug}/prices"),
            &support,
            &price(&in_a_year.to_string(), 100)
        )
        .await,
        StatusCode::FORBIDDEN
    );

    // Validation: a plan cannot be «coming», the slug is strict, a price needs a plan.
    for (uri, body) in [
        (
            format!("/platform/plans/{slug}"),
            plan(false, "plan", false),
        ),
        (
            format!("/platform/plans/{slug}"),
            plan(false, "bundle", true),
        ),
        (
            "/platform/plans/Bad_Slug".to_string(),
            plan(false, "plan", true),
        ),
    ] {
        assert_eq!(
            status(&state, "PUT", &uri, &sysadmin, &body).await,
            StatusCode::BAD_REQUEST,
            "{uri} {body}"
        );
    }
    assert_eq!(
        status(
            &state,
            "POST",
            &format!("/platform/plans/{slug}/prices"),
            &sysadmin,
            &price(&in_a_year.to_string(), 100)
        )
        .await,
        StatusCode::BAD_REQUEST,
        "no price for a plan that does not exist"
    );

    // Create it (listed, so the public list shows it) and add prices.
    assert_eq!(
        status(
            &state,
            "PUT",
            &format!("/platform/plans/{slug}"),
            &sysadmin,
            &plan(true, "addon", false)
        )
        .await,
        StatusCode::NO_CONTENT
    );
    let today = Utc::now().date_naive().to_string();
    let prices = format!("/platform/plans/{slug}/prices");
    let (code, why) = json_call(
        &state,
        "POST",
        &prices,
        &sysadmin,
        &price("2020-01-01", 100),
    )
    .await;
    assert_eq!(
        code,
        StatusCode::BAD_REQUEST,
        "no retroactive prices: {why}"
    );
    assert_eq!(
        status(&state, "POST", &prices, &sysadmin, &price(&today, 2900)).await,
        StatusCode::CREATED
    );
    assert_eq!(
        status(&state, "POST", &prices, &sysadmin, &price(&today, 3900)).await,
        StatusCode::BAD_REQUEST,
        "one price per plan, interval and day: a price is never edited"
    );
    assert_eq!(
        status(
            &state,
            "POST",
            &prices,
            &sysadmin,
            &price(&in_a_year.to_string(), 4900)
        )
        .await,
        StatusCode::CREATED
    );
    let no_source =
        format!(r#"{{"interval":"month","price_ore":1,"valid_from":"{in_a_year}","source":" "}}"#);
    assert_eq!(
        status(&state, "POST", &prices, &sysadmin, &no_source).await,
        StatusCode::BAD_REQUEST
    );

    // The public list: no bearer, add-ons apart from plans, today's price and the announced one.
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/pricing")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap();
    let list: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let find = |kind: &str, s: &str| {
        list[kind]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["slug"] == s)
            .cloned()
    };
    let mine = find("addons", &slug).expect("the listed add-on is public");
    assert!(find("plans", &slug).is_none(), "an add-on is not a plan");
    assert_eq!(mine["available"], false, "coming, not for sale");
    assert_eq!(mine["in_force"], true);
    assert_eq!(mine["price_ore_per_month"], 2900);
    assert_eq!(mine["upcoming"]["price_ore_per_month"], 4900);
    assert_eq!(mine["upcoming"]["valid_from"], in_a_year.to_string());
    let basis = find("plans", "basis").expect("basis is listed");
    assert_eq!(
        basis["price_ore_per_month"], 4900,
        "the prisvedtak is untouched"
    );

    // The console shows it with its history; nothing was rewritten.
    let (_, all) = json_call(&state, "GET", "/platform/plans", &sysadmin, "").await;
    let row = all["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["slug"] == slug)
        .unwrap();
    assert_eq!(row["prices"].as_array().unwrap().len(), 2);
    let tampered = sqlx::query("update subscription_plan set name = 'x' where slug = $1")
        .bind(&slug)
        .execute(&state.pool)
        .await;
    assert!(tampered.is_err(), "plan versions are append-only");

    // The kind of a slug is permanent: coverage and prices point at it as one or the other.
    let (code, why) = json_call(
        &state,
        "PUT",
        &format!("/platform/plans/{slug}"),
        &sysadmin,
        &plan(true, "plan", true),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "kind cannot flip: {why}");

    // A price for a plan that companies are on reprices them: it needs an explicit confirmation.
    regnmed_db::subscription::open_coverage(
        &state.pool,
        company,
        &slug,
        Utc::now().date_naive(),
        None,
        "test",
        "test",
    )
    .await
    .unwrap();
    let later = (Utc::now() + Duration::days(400)).date_naive();
    let (code, why) = json_call(
        &state,
        "POST",
        &prices,
        &sysadmin,
        &price(&later.to_string(), 5900),
    )
    .await;
    assert_eq!(
        code,
        StatusCode::BAD_REQUEST,
        "unconfirmed repricing: {why}"
    );
    assert!(
        why["error"].as_str().unwrap().contains("1 selskap"),
        "{why}"
    );
    let (_, all) = json_call(&state, "GET", "/platform/plans", &sysadmin, "").await;
    let row = all["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["slug"] == slug)
        .unwrap();
    assert_eq!(
        row["companies"], 1,
        "the console shows how many companies a price reaches"
    );
    let confirmed = format!(
        r#"{{"interval":"month","price_ore":5900,"valid_from":"{later}","source":"test","confirm_existing":true}}"#
    );
    assert_eq!(
        status(&state, "POST", &prices, &sysadmin, &confirmed).await,
        StatusCode::CREATED
    );

    // Leave the shared dev database as found: unlist the test add-on.
    assert_eq!(
        status(
            &state,
            "PUT",
            &format!("/platform/plans/{slug}"),
            &sysadmin,
            &plan(false, "addon", false)
        )
        .await,
        StatusCode::NO_CONTENT
    );
}

/// Terminating a company the customer does not close themselves (terms
/// §14.4) is systemadmin's, needs a reason, and starts the clock.
#[tokio::test]
async fn systemadmin_terminates_a_company_with_a_reason_and_can_take_it_back() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let (_, _, stranger) = person(&state, &idp, "Fremmed").await;
    let (_, support) = platform_person(&state, &idp, "support").await;
    let (_, admin) = platform_person(&state, &idp, "systemadmin").await;
    let closure = format!("/platform/companies/{company}/closure");
    let close = r#"{"closed":true,"note":"Betaler ikke"}"#;
    for (token, expected) in [
        (&stranger, StatusCode::NOT_FOUND),
        (&support, StatusCode::FORBIDDEN),
    ] {
        assert_eq!(
            status(&state, "GET", "/platform/terminations", token, "").await,
            expected
        );
        assert_eq!(
            status(&state, "POST", &closure, token, close).await,
            expected
        );
    }
    // Blocked for not paying, and nobody has closed it.
    sqlx::query("update company set created_at = now() - interval '120 days' where id = $1")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    let listed = async |group: &str| {
        let (code, body) = json_call(&state, "GET", "/platform/terminations", &admin, "").await;
        assert_eq!(code, StatusCode::OK, "{body}");
        body[group]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["company_id"] == company.to_string())
            .cloned()
    };
    assert!(listed("blocked").await.is_some());
    assert!(listed("closed").await.is_none());

    let empty = r#"{"closed":true,"note":" "}"#;
    assert_eq!(
        status(&state, "POST", &closure, &admin, empty).await,
        StatusCode::BAD_REQUEST
    );
    // Receiving EHF is turned off for them, and the closing waits for it.
    regnmed_db::peppol_receive::record_decision(&state.pool, company, true, "test", None)
        .await
        .unwrap();
    assert_eq!(
        status(&state, "POST", &closure, &admin, close).await,
        StatusCode::BAD_REQUEST
    );
    let receiver = regnmed_db::peppol_receive::receiver_state(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(receiver.wanted, Some(false));
    let (code, body) = json_call(&state, "POST", &closure, &admin, close).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(listed("blocked").await.is_none());
    assert!(listed("closed").await.unwrap()["deletes_on"].is_string());

    let open = r#"{"closed":false,"note":"Har betalt"}"#;
    assert_eq!(
        status(&state, "POST", &closure, &admin, open).await,
        StatusCode::OK
    );
    assert!(listed("closed").await.is_none());
}

/// A platform role never widens its holder's own access. Each path that
/// could hand a person access — new membership in a company or a firm,
/// role change, restore, platform role — refuses the caller as target,
/// leaves no row behind, and the ledger stays a 404.
#[tokio::test]
async fn a_platform_role_cannot_grant_its_holder_access() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let firm = regnmed_db::ensure_firm(&state.pool, &unique_orgnumber(), "Byrå AS", "regnskap")
        .await
        .unwrap();

    async fn refused(state: &AppState, uri: &str, token: &str, body: &str) {
        let (code, response) = json_call(state, "POST", uri, token, body).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{uri}: {response}");
        assert!(
            response["error"].as_str().unwrap().contains("deg selv"),
            "{uri} must be refused for the right reason: {response}"
        );
    }

    for role in ["support", "systemadmin"] {
        let (id, token) = platform_person(&state, &idp, role).await;
        refused(
            &state,
            &format!("/platform/users/{id}/companies/{company}"),
            &token,
            r#"{"rolle":"admin"}"#,
        )
        .await;
        refused(
            &state,
            &format!("/platform/users/{id}/firms/{firm}"),
            &token,
            r#"{"rolle":"ansatt"}"#,
        )
        .await;
        let rows: i64 = sqlx::query_scalar(
            "select (select count(*) from company_member where person_id = $1)
                  + (select count(*) from firm_member where person_id = $1)
                  + (select count(*) from company_member_change where person_id = $1)
                  + (select count(*) from firm_member_change where person_id = $1)",
        )
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
        assert_eq!(rows, 0, "a refused {role} must leave no membership");
        assert_eq!(
            status(
                &state,
                "GET",
                &format!("/companies/{company}/vouchers"),
                &token,
                ""
            )
            .await,
            StatusCode::NOT_FOUND
        );
    }

    // Systemadmin may change and restore memberships — but not their own.
    let sub = format!("plattform|{}", Uuid::new_v4());
    let email = format!("{}@test.invalid", sub.replace('|', "."));
    let id = regnmed_db::ensure_person(&state.pool, &sub, Some("Sys"), Some(&email))
        .await
        .unwrap();
    let token = idp.token(&sub, "Sys");
    let to = (Utc::now() + Duration::days(30)).date_naive();
    regnmed_db::grant_platform_role(&state.pool, id, "systemadmin", to, "test", None)
        .await
        .unwrap();
    let (admin_id, _, _) = person(&state, &idp, "Admin").await;
    regnmed_db::ensure_company_member(&state.pool, company, admin_id, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, id, "ansatt")
        .await
        .unwrap();
    refused(
        &state,
        &format!("/platform/users/{id}/companies/{company}"),
        &token,
        r#"{"rolle":"admin"}"#,
    )
    .await;
    // Dropping one's own access is fine; taking it back is not.
    assert_eq!(
        status(
            &state,
            "DELETE",
            &format!("/platform/companies/{company}/members/{id}"),
            &token,
            ""
        )
        .await,
        StatusCode::OK
    );
    refused(
        &state,
        &format!("/platform/companies/{company}/members/{id}/restore"),
        &token,
        "",
    )
    .await;

    // Nor can a systemadmin prolong their own time-limited role.
    let later = (Utc::now() + Duration::days(3650)).date_naive();
    refused(
        &state,
        "/platform/members",
        &token,
        &format!(r#"{{"epost":"{email}","rolle":"systemadmin","valid_to":"{later}","notat":"n"}}"#),
    )
    .await;
}

/// Nor a colleague's: an ordinary membership has no reason and no expiry, so
/// staff get in by support access or an invitation. Everyone else can be
/// assigned, and the customer's own log says the platform did it.
#[tokio::test]
async fn the_platform_assigns_customers_never_its_own_staff_and_logs_it() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let firm = regnmed_db::ensure_firm(&state.pool, &unique_orgnumber(), "Byrå AS", "regnskap")
        .await
        .unwrap();
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;
    let (colleague, _) = platform_person(&state, &idp, "support").await;
    // A former member with a platform role cannot be restored either.
    regnmed_db::ensure_company_member(&state.pool, company, colleague, "les")
        .await
        .unwrap();
    sqlx::query("update company_member set active = false where person_id = $1")
        .bind(colleague)
        .execute(&state.pool)
        .await
        .unwrap();
    for (uri, body) in [
        (
            format!("/platform/users/{colleague}/companies/{company}"),
            r#"{"rolle":"les"}"#,
        ),
        (
            format!("/platform/users/{colleague}/firms/{firm}"),
            r#"{"rolle":"ansatt"}"#,
        ),
        (
            format!("/platform/companies/{company}/members/{colleague}/restore"),
            "",
        ),
    ] {
        let (code, response) = json_call(&state, "POST", &uri, &sysadmin, body).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{uri}: {response}");
        assert!(
            response["error"]
                .as_str()
                .unwrap()
                .contains("plattformrolle"),
            "{uri}: {response}"
        );
    }

    let (customer, _, _) = person(&state, &idp, "Nora Ny").await;
    for (uri, body) in [
        (
            format!("/platform/users/{customer}/companies/{company}"),
            r#"{"rolle":"les"}"#,
        ),
        (
            format!("/platform/users/{customer}/firms/{firm}"),
            r#"{"rolle":"ansatt"}"#,
        ),
    ] {
        let (code, response) = json_call(&state, "POST", &uri, &sysadmin, body).await;
        assert_eq!(code, StatusCode::OK, "{uri}: {response}");
    }
    let logged: Vec<Uuid> = sqlx::query_scalar(
        "select person_id from company_member_change where company_id = $1 and kilde = 'plattform'
         union all
         select person_id from firm_member_change where firm_id = $2 and kilde = 'plattform'",
    )
    .bind(company)
    .bind(firm)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(logged, [customer; 2], "one each, none for what was refused");
}

/// Assigning a lower role to the only admin would leave nobody who can
/// administer the company or firm. Repairing one that has none still works.
#[tokio::test]
async fn an_assignment_cannot_demote_the_last_admin() {
    let Some((state, idp, company)) = setup().await else {
        return;
    };
    let firm = regnmed_db::ensure_firm(&state.pool, &unique_orgnumber(), "Byrå AS", "regnskap")
        .await
        .unwrap();
    let (_, sysadmin) = platform_person(&state, &idp, "systemadmin").await;
    let (first, _, _) = person(&state, &idp, "Første").await;
    let (second, _, _) = person(&state, &idp, "Andre").await;
    for (place, lower) in [
        (format!("companies/{company}"), "les"),
        (format!("firms/{firm}"), "ansatt"),
    ] {
        let assign = |who: Uuid, role: &str| {
            let (state, sysadmin) = (&state, &sysadmin);
            let uri = format!("/platform/users/{who}/{place}");
            let body = format!(r#"{{"rolle":"{role}"}}"#);
            async move { json_call(state, "POST", &uri, sysadmin, &body).await }
        };
        // Nobody there yet: a lower role is fine, and so is making an admin.
        assert_eq!(assign(first, lower).await.0, StatusCode::OK, "{place}");
        assert_eq!(assign(first, "admin").await.0, StatusCode::OK, "{place}");
        let (code, body) = assign(first, lower).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{place}: {body}");
        assert_eq!(assign(second, "admin").await.0, StatusCode::OK, "{place}");
        assert_eq!(assign(first, lower).await.0, StatusCode::OK, "{place}");
    }
}
