//! The full marketplace loop over the web API: a company admin finds a
//! verified firm in the directory and requests an oppdrag; the
//! accountant sees and accepts it; access flows through the engagement
//! immediately; the company later ends the oppdrag and access is gone —
//! with permission and duplicate checks along the way.
//! Requires DATABASE_URL (skips otherwise).

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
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
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn directory_request_accept_work_end() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };

    // Owner (company admin), accountant (member of a verified firm), and
    // the firm itself — created via the verified path so it is listed.
    let owner_sub = format!("test|{}", Uuid::new_v4());
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let owner = regnmed_db::ensure_person(&state.pool, &owner_sub, Some("Eva Eier"), None)
        .await
        .unwrap();
    let accountant =
        regnmed_db::ensure_person(&state.pool, &accountant_sub, Some("Kari Bokfører"), None)
            .await
            .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Oppdragsklient AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, owner, "admin")
        .await
        .unwrap();
    let firm_name = format!("Direktoratet Regnskap {} AS", &unique_orgnumber()[..4]);
    let firm_id = regnmed_db::create_verified_firm(
        &state.pool,
        &unique_orgnumber(),
        &firm_name,
        "regnskap",
        "test-verifisering",
        accountant,
    )
    .await
    .unwrap();

    let owner_token = idp.token(&owner_sub, "Eva Eier");
    let accountant_token = idp.token(&accountant_sub, "Kari Bokfører");

    // The directory lists the verified firm.
    let (status, directory) = request(
        &state,
        "GET",
        "/directory/firms?kind=regnskap",
        &owner_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        directory["firms"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == firm_name.as_str()),
        "verified firm is listed"
    );

    // The accountant (not company admin) cannot request on the company's
    // behalf; the owner can.
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/engagement-requests"),
        &accountant_token,
        Some(serde_json::json!({ "firm_id": firm_id })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no access at all → 404");

    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/engagement-requests"),
        &owner_token,
        Some(serde_json::json!({ "firm_id": firm_id, "message": "Trenger hjelp fra nyttår" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Duplicate pending request is rejected, in words the owner can read.
    let (status, body) = request(
        &state,
        "POST",
        &format!("/companies/{company}/engagement-requests"),
        &owner_token,
        Some(serde_json::json!({ "firm_id": firm_id })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("allerede en ventende forespørsel"),
        "body: {body}"
    );

    // The accountant sees the request; an outsider does not.
    let (status, requests) = request(
        &state,
        "GET",
        &format!("/firms/{firm_id}/requests"),
        &accountant_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let pending = requests["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["status"] == "pending" && r["company"] == "Oppdragsklient AS")
        .expect("pending request visible")
        .clone();
    assert_eq!(pending["message"], "Trenger hjelp fra nyttår");

    let (status, _) = request(
        &state,
        "GET",
        &format!("/firms/{firm_id}/requests"),
        &owner_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "non-member sees nothing");

    // Accept → engagement opens → the accountant can reach the company.
    let (status, _) = request(
        &state,
        "POST",
        &format!(
            "/firms/{firm_id}/requests/{}/decision",
            pending["request_id"].as_str().unwrap()
        ),
        &accountant_token,
        Some(serde_json::json!({ "accept": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, me) = request(&state, "GET", "/me", &accountant_token, None).await;
    assert_eq!(status, StatusCode::OK);
    let client = me["companies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Oppdragsklient AS")
        .expect("engagement grants access");
    assert_eq!(client["access"], "bokforing");
    assert_eq!(client["via"], firm_name.as_str());

    // The firm's client list shows the oppdrag; the company's view too.
    let (_, clients) = request(
        &state,
        "GET",
        &format!("/firms/{firm_id}/clients"),
        &accountant_token,
        None,
    )
    .await;
    let engagement_id = clients["clients"][0]["engagement_id"]
        .as_str()
        .unwrap()
        .to_string();

    // The company ends the oppdrag; the accountant's access is gone.
    let (status, body) = request(
        &state,
        "POST",
        &format!("/companies/{company}/engagements/{engagement_id}/end"),
        &owner_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let (_, me_after) = request(&state, "GET", "/me", &accountant_token, None).await;
    assert!(
        !me_after["companies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "Oppdragsklient AS"),
        "ended engagement revokes access immediately"
    );
}

/// A request the company sent is visible to it, and it can take it back
/// before the firm answers — after which the firm can no longer accept
/// it, and the company may ask again.
#[tokio::test]
async fn the_company_sees_and_withdraws_its_request() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let owner_sub = format!("test|{}", Uuid::new_v4());
    let reader_sub = format!("test|{}", Uuid::new_v4());
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let owner = regnmed_db::ensure_person(&state.pool, &owner_sub, Some("Eva Eier"), None)
        .await
        .unwrap();
    let reader = regnmed_db::ensure_person(&state.pool, &reader_sub, Some("Lise Leser"), None)
        .await
        .unwrap();
    let accountant =
        regnmed_db::ensure_person(&state.pool, &accountant_sub, Some("Kari Bokfører"), None)
            .await
            .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Angreklient AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, owner, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, reader, "les")
        .await
        .unwrap();
    let firm_id = regnmed_db::create_verified_firm(
        &state.pool,
        &unique_orgnumber(),
        "Angrebyrå AS",
        "regnskap",
        "test-verifisering",
        accountant,
    )
    .await
    .unwrap();
    let owner_token = idp.token(&owner_sub, "Eva Eier");
    let reader_token = idp.token(&reader_sub, "Lise Leser");
    let accountant_token = idp.token(&accountant_sub, "Kari Bokfører");
    let requests_uri = format!("/companies/{company}/engagement-requests");

    let (status, sent) = request(
        &state,
        "POST",
        &requests_uri,
        &owner_token,
        Some(serde_json::json!({ "firm_id": firm_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let request_id = sent["request_id"].as_str().unwrap().to_string();

    // Anyone who may read the company's engagements sees the request.
    let (status, list) = request(&state, "GET", &requests_uri, &reader_token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["requests"][0]["request_id"], request_id.as_str());
    assert_eq!(list["requests"][0]["status"], "pending");
    assert_eq!(list["requests"][0]["firm"], "Angrebyrå AS");

    // Withdrawing is the admin's; a reader is refused.
    let withdraw_uri = format!("{requests_uri}/{request_id}/withdraw");
    let (status, _) = request(&state, "POST", &withdraw_uri, &reader_token, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = request(&state, "POST", &withdraw_uri, &owner_token, None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let (_, list) = request(&state, "GET", &requests_uri, &owner_token, None).await;
    assert_eq!(list["requests"][0]["status"], "withdrawn");

    // Once withdrawn, it can be neither withdrawn again nor accepted.
    let (status, body) = request(&state, "POST", &withdraw_uri, &owner_token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("ikke lenger ventende")
    );
    let (status, _) = request(
        &state,
        "POST",
        &format!("/firms/{firm_id}/requests/{request_id}/decision"),
        &accountant_token,
        Some(serde_json::json!({ "accept": true })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, engagements) = request(
        &state,
        "GET",
        &format!("/companies/{company}/engagements"),
        &owner_token,
        None,
    )
    .await;
    assert_eq!(engagements["engagements"].as_array().unwrap().len(), 0);

    // The company may ask again.
    let (status, _) = request(
        &state,
        "POST",
        &requests_uri,
        &owner_token,
        Some(serde_json::json!({ "firm_id": firm_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

/// A firm that keeps its own books in regnmed and takes itself on as a
/// client: its admin reaches the company both directly and through the
/// oppdrag. `/me` must list the company ONCE — the portal keys its
/// company list on the id, and a duplicate blanked the start page.
#[tokio::test]
async fn me_lists_a_company_once_when_reached_two_ways() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Eier"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Eget byrå AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    let firm_id = regnmed_db::create_verified_firm(
        &state.pool,
        &unique_orgnumber(),
        "Eget byrå Regnskap AS",
        "regnskap",
        "test-verifisering",
        person,
    )
    .await
    .unwrap();
    regnmed_db::ensure_engagement(&state.pool, firm_id, company, "regnskap")
        .await
        .unwrap();

    let (status, me) = request(&state, "GET", "/me", &idp.token(&sub, "Kari Eier"), None).await;
    assert_eq!(status, StatusCode::OK);
    let rows: Vec<_> = me["companies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["company_id"] == company.to_string())
        .collect();
    assert_eq!(rows.len(), 1, "one entry per company: {rows:?}");
    // The strongest route is the one shown; the rights are the union.
    assert_eq!(rows[0]["access"], "admin");
    assert_eq!(rows[0]["via"], "direkte");
    let rights = rows[0]["rettigheter"].as_array().unwrap();
    assert!(rights.iter().any(|r| r == "MEDLEM_ADMIN"));
}

/// POST a raw body (a bank CSV, an inbox document).
async fn post_raw(
    state: &AppState,
    uri: &str,
    bearer: &str,
    content_type: &str,
    body: &'static [u8],
) -> (StatusCode, serde_json::Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", content_type)
                .body(Body::from(body))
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

/// The firm's work queue (#419 F17): per active client, what waits —
/// counted from the client's own facts — and nothing for a client the
/// member has no access to yet, nor for an ended engagement, nor for
/// someone outside the firm.
#[tokio::test]
async fn the_work_queue_shows_what_waits_in_each_client() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let stranger_sub = format!("test|{}", Uuid::new_v4());
    let accountant = regnmed_db::ensure_person(pool, &accountant_sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    regnmed_db::ensure_person(pool, &stranger_sub, Some("Frank Fremmed"), None)
        .await
        .unwrap();
    let firm = regnmed_db::ensure_firm(pool, &unique_orgnumber(), "Kø & Co AS", "regnskap")
        .await
        .unwrap();
    regnmed_db::ensure_firm_member(pool, firm, accountant, "ansatt")
        .await
        .unwrap();
    let client = |name: &'static str| async move {
        let company = regnmed_db::create_company(pool, &unique_orgnumber(), name)
            .await
            .unwrap();
        make_invoiceable(pool, company).await;
        regnmed_db::ensure_engagement(pool, firm, company, "regnskap")
            .await
            .unwrap();
        company
    };
    let busy = client("Travel AS").await;
    let quiet = client("Rolig AS").await;
    let future = client("Neste Måned AS").await;
    let ended = client("Sluttet AS").await;
    sqlx::query("update engagement set valid_from = current_date + 30 where company_id = $1")
        .bind(future)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "update engagement set valid_from = current_date - 60, valid_to = current_date
         where company_id = $1",
    )
    .bind(ended)
    .execute(pool)
    .await
    .unwrap();
    let token = idp.token(&accountant_sub, "Kari Bokfører");

    // In the busy client: a document in the inbox, two bank lines, and an
    // invoice past its due date with nothing paid.
    regnmed_db::ensure_journal(pool, busy, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("1920", "Bankinnskudd"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(pool, busy, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(pool, busy, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(pool, busy, "kunde", "Treg Betaler AS", None, None)
            .await
            .unwrap();
    crate::common::give_parties_address(pool, busy).await;
    let (status, body) = post_raw(
        &state,
        &format!("/companies/{busy}/inbox?filename=kvittering.pdf"),
        &token,
        "application/pdf",
        b"%PDF-1.4\n%%EOF\n",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = post_raw(
        &state,
        &format!("/companies/{busy}/bank/statements?account=1920"),
        &token,
        "text/csv",
        "Dato;Forklaring;Ut fra konto;Inn på konto\n\
         02.01.2026;Gebyr;45,00;\n\
         03.01.2026;Ukjent innbetaling;;300,00\n"
            .as_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = request(
        &state,
        "POST",
        &format!("/companies/{busy}/invoices"),
        &token,
        Some(serde_json::json!({
            "party_no": party_no,
            "invoice_date": "2026-01-01",
            "due_date": "2026-01-15",
            "lines": [{
                "description": "Rådgivning",
                "quantity_milli": 1000,
                "unit_price_ore": 1_000_00,
                "vat_code": "3",
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Two bank consents; the first to run out is the one that counts. The
    // quiet client has a consent but no longer the add-on that uses it.
    for (company, number, days) in [(busy, "1920", 90), (busy, "1500", 5), (quiet, "1920", 5)] {
        let account = regnmed_db::ensure_account(pool, company, number, "Konto")
            .await
            .unwrap();
        sqlx::query(
            "insert into bank_connection (id, company_id, account_id, provider, bank_name, bban,
                                          session_id, external_account_id, valid_until, created_by)
             values ($1, $2, $3, 'test', 'Testbank', '12345678903', 's', 'a',
                     now() + make_interval(days => $4), 'test')",
        )
        .bind(Uuid::new_v4())
        .bind(company)
        .bind(account)
        .bind(days)
        .execute(pool)
        .await
        .unwrap();
    }
    regnmed_db::bank_feed::grant_addon(pool, busy, "bank", "test", "test")
        .await
        .unwrap();

    let uri = format!("/firms/{firm}/clients/work");
    let (status, work) = request(&state, "GET", &uri, &token, None).await;
    assert_eq!(status, StatusCode::OK, "{work}");
    let rows = work["clients"].as_array().unwrap();
    let row = |company: Uuid| {
        rows.iter()
            .find(|r| r["company_id"] == company.to_string())
            .cloned()
    };
    assert!(
        row(ended).is_none(),
        "an ended engagement is not work: {work}"
    );

    let b = row(busy).unwrap();
    assert_eq!(b["access"], true);
    assert_eq!(b["inbox_waiting"], 1, "{b}");
    assert_eq!(b["bank_unmatched"], 2, "{b}");
    let in_five_days = (chrono::Utc::now() + chrono::Duration::days(5)).date_naive();
    assert_eq!(b["bank_consent_until"], in_five_days.to_string(), "{b}");
    assert_eq!(b["overdue_count"], 1, "{b}");
    assert_eq!(b["overdue_ore"], 1_250_00, "{b}");
    assert!(
        b["next_deadline"]["date"].is_string(),
        "VAT-registered: {b}"
    );

    let q = row(quiet).unwrap();
    assert_eq!(q["inbox_waiting"], 0);
    assert_eq!(q["bank_unmatched"], 0);
    assert!(q["bank_consent_until"].is_null(), "no add-on: {q}");
    assert_eq!(q["overdue_count"], 0);

    // Membership of the firm alone opens nothing: before the engagement
    // starts, every figure is null, not a reassuring zero.
    let f = row(future).unwrap();
    assert_eq!(f["access"], false, "{f}");
    for key in [
        "inbox_waiting",
        "bank_unmatched",
        "bank_consent_until",
        "overdue_count",
        "overdue_ore",
        "next_deadline",
    ] {
        assert!(f[key].is_null(), "{key}: {f}");
    }

    let (status, _) = request(
        &state,
        "GET",
        &uri,
        &idp.token(&stranger_sub, "Frank Fremmed"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// The company decides what an oppdrag covers (#419): a «bare lønn»
/// oppdrag gives the firm the payroll and reading, not the books; the
/// governing roles and an audit's scope cannot be chosen; and widening
/// the scope replaces the engagement so the history keeps both.
#[tokio::test]
async fn the_company_chooses_what_an_engagement_covers() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let owner_sub = format!("test|{}", Uuid::new_v4());
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let owner = regnmed_db::ensure_person(pool, &owner_sub, Some("Eva Eier"), None)
        .await
        .unwrap();
    let accountant = regnmed_db::ensure_person(pool, &accountant_sub, Some("Lars Lønn"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(pool, &unique_orgnumber(), "Bare Lønn AS")
        .await
        .unwrap();
    make_invoiceable(pool, company).await;
    regnmed_db::ensure_company_member(pool, company, owner, "admin")
        .await
        .unwrap();
    let firm = regnmed_db::create_verified_firm(
        pool,
        &unique_orgnumber(),
        "Lønnsbyrået AS",
        "regnskap",
        "test-verifisering",
        accountant,
    )
    .await
    .unwrap();
    let auditor_firm = regnmed_db::create_verified_firm(
        pool,
        &unique_orgnumber(),
        "Revisjonen AS",
        "revisjon",
        "test-verifisering",
        accountant,
    )
    .await
    .unwrap();
    let owner_token = idp.token(&owner_sub, "Eva Eier");
    let token = idp.token(&accountant_sub, "Lars Lønn");
    let ask = |firm_id: Uuid, role: &'static str| {
        let state = state.clone();
        let owner_token = owner_token.clone();
        async move {
            request(
                &state,
                "POST",
                &format!("/companies/{company}/engagement-requests"),
                &owner_token,
                Some(serde_json::json!({ "firm_id": firm_id, "role": role })),
            )
            .await
        }
    };

    // Not a governing role, not a name the company does not have, and no
    // choice at all for an audit.
    for (firm_id, role) in [
        (firm, "admin"),
        (firm, "ansatt"),
        (firm, "sjef"),
        (auditor_firm, "lonn"),
    ] {
        let (status, body) = ask(firm_id, role).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{role}: {body}");
    }

    let (status, body) = ask(firm, "lonn").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, requests) = request(
        &state,
        "GET",
        &format!("/firms/{firm}/requests"),
        &token,
        None,
    )
    .await;
    let pending = &requests["requests"][0];
    assert_eq!(
        pending["role"], "lonn",
        "the firm sees the scope before it answers"
    );
    let (status, body) = request(
        &state,
        "POST",
        &format!(
            "/firms/{firm}/requests/{}/decision",
            pending["request_id"].as_str().unwrap()
        ),
        &token,
        Some(serde_json::json!({ "accept": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The payroll is theirs; the books are not.
    let (status, _) = request(
        &state,
        "GET",
        &format!("/companies/{company}/employees"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rights = |me: &serde_json::Value| -> Vec<String> {
        me["companies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["company_id"] == company.to_string())
            .map(|c| {
                c["rettigheter"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r.as_str().unwrap().to_string())
                    .collect()
            })
            .unwrap_or_default()
    };
    let (_, me) = request(&state, "GET", "/me", &token, None).await;
    let held = rights(&me);
    assert!(held.contains(&"LONN_KJOR".into()), "{held:?}");
    assert!(!held.contains(&"BILAG_BOKFOR".into()), "{held:?}");
    let series = |state: AppState, token: String| async move {
        request(
            &state,
            "PUT",
            &format!("/companies/{company}/invoices/series"),
            &token,
            Some(serde_json::json!({ "first_number": 500 })),
        )
        .await
    };
    let (status, body) = series(state.clone(), token.clone()).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "lønn does not invoice: {body}"
    );

    // Widening it: the old engagement ends, a new one carries the scope,
    // and the books open at once.
    let (_, engagements) = request(
        &state,
        "GET",
        &format!("/companies/{company}/engagements"),
        &owner_token,
        None,
    )
    .await;
    let old = engagements["engagements"][0]["engagement_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(engagements["engagements"][0]["role"], "lonn");
    let widen = |role: &'static str| {
        let state = state.clone();
        let owner_token = owner_token.clone();
        let old = old.clone();
        async move {
            request(
                &state,
                "PUT",
                &format!("/companies/{company}/engagements/{old}/role"),
                &owner_token,
                Some(serde_json::json!({ "role": role })),
            )
            .await
        }
    };
    let (status, body) = widen("admin").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = widen("bokforing").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = widen("les").await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the old one is ended: {body}"
    );

    let (status, body) = series(state.clone(), token.clone()).await;
    assert_eq!(status, StatusCode::OK, "bokføring invoices: {body}");
    let (_, engagements) = request(
        &state,
        "GET",
        &format!("/companies/{company}/engagements"),
        &owner_token,
        None,
    )
    .await;
    let rows = engagements["engagements"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let active: Vec<_> = rows.iter().filter(|e| e["valid_to"].is_null()).collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["role"], "bokforing");
    let ended = rows
        .iter()
        .find(|e| e["engagement_id"] == old.as_str())
        .unwrap();
    assert_eq!(ended["role"], "lonn", "the history keeps what was");
    assert!(!ended["valid_to"].is_null());

    // Asking for what it already has is refused, in words.
    let current = active[0]["engagement_id"].as_str().unwrap();
    let (status, body) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/engagements/{current}/role"),
        &owner_token,
        Some(serde_json::json!({ "role": "bokforing" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}
