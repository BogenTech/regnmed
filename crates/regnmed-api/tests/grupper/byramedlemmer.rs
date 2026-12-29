//! Byrå membership (#78): invitation → redemption at login → client
//! access through the engagements; role and deactivation guarded by the
//! last-admin rule; everything admin-only; registration first come,
//! first served. Requires DATABASE_URL (skips otherwise).
//!
//! Guard-measurement note (docs/auth.md): the 404-for-non-admin
//! assertions send VALID bodies, so axum's extractors succeed and the
//! status can only come from the guard itself. The bogus-id decision
//! check pins the difference: the same request answers 400 (handler,
//! unknown id) for an admin and 404 (guard) for an ansatt.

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

/// The e-mail the TestIdp bakes into a token for this sub — invitations
/// must be addressed to it for redemption to find them.
fn email_for(sub: &str) -> String {
    format!("{}@test.invalid", sub.replace('|', "."))
}

#[tokio::test]
async fn byra_members_are_invited_never_coregistered() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };

    // Founder registers the firm (db level — the API route in front of
    // this is Finanstilsynet-gated and covered in marketplace.rs).
    let founder_sub = format!("test|{}", Uuid::new_v4());
    let founder_token = idp.token(&founder_sub, "Grunnlegger Gro");
    let founder = regnmed_db::ensure_person(
        &state.pool,
        &founder_sub,
        Some("Grunnlegger Gro"),
        Some(&email_for(&founder_sub)),
    )
    .await
    .unwrap();
    let firm_orgnumber = unique_orgnumber();
    let firm_id = regnmed_db::create_verified_firm(
        &state.pool,
        &firm_orgnumber,
        "BYRÅTEST AS",
        "regnskap",
        "test",
        founder,
    )
    .await
    .unwrap();

    // First come, first served: a second person registering the same
    // orgnr is refused, not silently made co-admin.
    let other =
        regnmed_db::ensure_person(&state.pool, &format!("test|{}", Uuid::new_v4()), None, None)
            .await
            .unwrap();
    let error = regnmed_db::create_verified_firm(
        &state.pool,
        &firm_orgnumber,
        "BYRÅTEST AS",
        "regnskap",
        "test",
        other,
    )
    .await
    .unwrap_err();
    assert!(
        error.to_string().contains("allerede registrert"),
        "refusal names the reason: {error}"
    );
    let members: i64 = sqlx::query_scalar("select count(*) from firm_member where firm_id = $1")
        .bind(firm_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(members, 1, "the stranger did not become a member");

    // The founder's arrival is on the record.
    let source: String = sqlx::query_scalar(
        "select kilde from firm_member_change where firm_id = $1 and person_id = $2",
    )
    .bind(firm_id)
    .bind(founder)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(source, "registrering");

    // A client company with an open engagement — what membership reaches.
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Klientselskap AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    let klientadmin =
        regnmed_db::ensure_person(&state.pool, &format!("test|{}", Uuid::new_v4()), None, None)
            .await
            .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, klientadmin, "admin")
        .await
        .unwrap();
    let request_id = regnmed_db::request_engagement(
        &state.pool,
        company,
        firm_id,
        "bokforing",
        None,
        klientadmin,
    )
    .await
    .unwrap();
    regnmed_db::decide_request(&state.pool, firm_id, request_id, founder, true)
        .await
        .unwrap();

    // The admin invites an ansatt; the invitation stands although no
    // mail rail is configured in tests.
    let employee_sub = format!("test|{}", Uuid::new_v4());
    let employee_email = email_for(&employee_sub);
    let (status, response) = request(
        &state,
        "POST",
        &format!("/firms/{firm_id}/invitations"),
        &founder_token,
        Some(serde_json::json!({ "epost": employee_email, "rolle": "ansatt" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {response}");
    assert_eq!(
        response["epost_sendt"], false,
        "no NATS in tests — said honestly"
    );
    let (status, _) = request(
        &state,
        "POST",
        &format!("/firms/{firm_id}/invitations"),
        &founder_token,
        Some(serde_json::json!({ "epost": employee_email, "rolle": "ansatt" })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "one open invitation per address"
    );

    // The invitee logs in: /me redeems the invitation and the client
    // portfolio is already in the same response.
    let employee_token = idp.token(&employee_sub, "Ansatt Anne");
    let (status, me) = request(&state, "GET", "/me", &employee_token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["nye_tilganger"], 1, "body: {me}");
    let client = me["companies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["company_id"] == company.to_string())
        .expect("firm membership reaches the client");
    assert_eq!(client["access"], "bokforing");
    assert_eq!(client["via"], "BYRÅTEST AS");
    let (_, mine) = request(&state, "GET", "/firms/mine", &employee_token, None).await;
    assert_eq!(mine["firms"][0]["role"], "ansatt");

    // Everything administrative is 404 for an ansatt — valid bodies, so
    // the status is the guard's, not an extractor's.
    let (status, _) = request(
        &state,
        "POST",
        &format!("/firms/{firm_id}/invitations"),
        &employee_token,
        Some(serde_json::json!({ "epost": "x@y.no", "rolle": "ansatt" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "ansatt cannot invite");
    let (status, _) = request(
        &state,
        "GET",
        &format!("/firms/{firm_id}/access"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "ansatt cannot list members");

    // Engagement decisions are admin-only now that the roles differ:
    // same bogus id, two different answers — 400 is the handler seeing
    // an unknown id, 404 is the guard never letting the ansatt through.
    let bogus = Uuid::new_v4();
    let (status, _) = request(
        &state,
        "POST",
        &format!("/firms/{firm_id}/requests/{bogus}/decision"),
        &founder_token,
        Some(serde_json::json!({ "accept": true })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "admin reaches the handler");
    let (status, _) = request(
        &state,
        "POST",
        &format!("/firms/{firm_id}/requests/{bogus}/decision"),
        &employee_token,
        Some(serde_json::json!({ "accept": true })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "ansatt never reaches it");

    // The last admin can neither demote nor deactivate themselves.
    let (status, response) = request(
        &state,
        "PUT",
        &format!("/firms/{firm_id}/access/{founder}"),
        &founder_token,
        Some(serde_json::json!({ "rolle": "ansatt" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {response}");
    assert!(
        response["error"]
            .as_str()
            .unwrap()
            .contains("uten administrator")
    );
    let (status, _) = request(
        &state,
        "DELETE",
        &format!("/firms/{firm_id}/access/{founder}"),
        &founder_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "last admin stays");

    // Promote the ansatt, and the founder may step down; the change
    // trail carries every step.
    let employee_person: Uuid = sqlx::query_scalar(
        "select person_id from firm_member fm join person p on p.id = fm.person_id
         where fm.firm_id = $1 and p.oidc_sub = $2",
    )
    .bind(firm_id)
    .bind(&employee_sub)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/firms/{firm_id}/access/{employee_person}"),
        &founder_token,
        Some(serde_json::json!({ "rolle": "admin" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &state,
        "DELETE",
        &format!("/firms/{firm_id}/access/{founder}"),
        &founder_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "another admin exists now");
    let (status, history) = request(
        &state,
        "GET",
        &format!("/firms/{firm_id}/access/history"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let changes: Vec<&str> = history["endringer"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["endring"].as_str().unwrap())
        .collect();
    for forventet in ["lagt_til", "rolle_endret", "deaktivert"] {
        assert!(
            changes.contains(&forventet),
            "missing {forventet}: {changes:?}"
        );
    }

    // A revoked invitation grants nothing at login.
    let tredje_sub = format!("test|{}", Uuid::new_v4());
    let (status, response) = request(
        &state,
        "POST",
        &format!("/firms/{firm_id}/invitations"),
        &employee_token,
        Some(serde_json::json!({ "epost": email_for(&tredje_sub), "rolle": "ansatt" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {response}");
    let invitation_id = response["invitasjon_id"].as_str().unwrap().to_string();
    let (status, _) = request(
        &state,
        "DELETE",
        &format!("/firms/{firm_id}/invitations/{invitation_id}"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tredje_token = idp.token(&tredje_sub, "Tredje Truls");
    let (_, me) = request(&state, "GET", "/me", &tredje_token, None).await;
    assert_eq!(me["nye_tilganger"], 0);
    let (_, mine) = request(&state, "GET", "/firms/mine", &tredje_token, None).await;
    assert_eq!(mine["firms"].as_array().unwrap().len(), 0);
}

/// An ansatt can be limited to chosen clients (migration 0160): the others
/// are strangers' companies everywhere — `/me`, the books, the firm's own
/// lists, and the client's list of who has access — and work again when an
/// admin widens the choice.
#[tokio::test]
async fn an_ansatt_can_be_limited_to_chosen_clients() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let login = |name: &str| {
        let sub = format!("test|{}", Uuid::new_v4());
        (idp.token(&sub, name), sub)
    };
    let (admin_token, admin_sub) = login("Admin Ada");
    let admin = regnmed_db::ensure_person(pool, &admin_sub, None, Some(&email_for(&admin_sub)))
        .await
        .unwrap();
    let firm = regnmed_db::ensure_firm(pool, &unique_orgnumber(), "UTVALG AS", "regnskap")
        .await
        .unwrap();
    regnmed_db::ensure_firm_member(pool, firm, admin, "admin")
        .await
        .unwrap();
    let client = async |name: &str| {
        let id = regnmed_db::create_company(pool, &unique_orgnumber(), name)
            .await
            .unwrap();
        regnmed_db::ensure_engagement(pool, firm, id, "regnskap")
            .await
            .unwrap();
        id
    };
    let (a, b) = (client("KLIENT A").await, client("KLIENT B").await);
    let stranger = regnmed_db::create_company(pool, &unique_orgnumber(), "FREMMED")
        .await
        .unwrap();

    let invitations = format!("/firms/{firm}/invitations");
    let (ansatt_token, ansatt_sub) = login("Ansatt Atle");
    let invite = |clients: serde_json::Value, role: &str| serde_json::json!({ "epost": email_for(&ansatt_sub), "rolle": role, "klienter": clients });
    // A company that is not a client, and a limited admin, are refused.
    for body in [
        invite(serde_json::json!([a, stranger]), "ansatt"),
        invite(serde_json::json!([a]), "admin"),
    ] {
        let (status, body) = request(&state, "POST", &invitations, &admin_token, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    // Invited to A only: limited from the first login, not from the moment
    // an admin remembers to narrow it.
    let body = invite(serde_json::json!([a]), "ansatt");
    let (status, body) = request(&state, "POST", &invitations, &admin_token, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids = |v: &serde_json::Value, list: &str| -> Vec<String> {
        let mut out: Vec<String> = v[list]
            .as_array()
            .unwrap_or_else(|| panic!("no {list} in {v}"))
            .iter()
            .map(|c| c["company_id"].as_str().unwrap().to_string())
            .collect();
        out.sort();
        out
    };
    let sorted = |ids: &[Uuid]| {
        let mut out: Vec<String> = ids.iter().map(Uuid::to_string).collect();
        out.sort();
        out
    };
    // Everything the ansatt can ask, against the clients it should show.
    let reaches = async |expected: &[Uuid]| {
        let (_, me) = request(&state, "GET", "/me", &ansatt_token, None).await;
        assert_eq!(ids(&me, "companies"), sorted(expected), "/me");
        for (path, list) in [
            ("clients", "clients"),
            ("clients/work", "clients"),
            ("billing", "klienter"),
        ] {
            let uri = format!("/firms/{firm}/{path}");
            let (status, body) = request(&state, "GET", &uri, &ansatt_token, None).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
            assert_eq!(ids(&body, list), sorted(expected), "{uri}");
        }
        for company in [a, b] {
            let uri = format!("/companies/{company}/accounts");
            let (status, _) = request(&state, "GET", &uri, &ansatt_token, None).await;
            let open = expected.contains(&company);
            let want = if open {
                StatusCode::OK
            } else {
                StatusCode::NOT_FOUND
            };
            assert_eq!(status, want, "{uri}");
            // The client's own list of who has access agrees.
            let listed = regnmed_db::members::list_members(pool, company)
                .await
                .unwrap()
                .iter()
                .any(|m| m.name == "Ansatt Atle");
            assert_eq!(listed, open, "member list of {company}");
        }
    };
    reaches(&[a]).await;

    // A client that comes later is not reached until somebody adds it, and
    // the admin reaches all three.
    let c = client("KLIENT C").await;
    reaches(&[a]).await;
    let (_, me) = request(&state, "GET", "/me", &admin_token, None).await;
    assert_eq!(ids(&me, "companies"), sorted(&[a, b, c]));

    let ansatt: Uuid = sqlx::query_scalar("select id from person where oidc_sub = $1")
        .bind(&ansatt_sub)
        .fetch_one(pool)
        .await
        .unwrap();
    // Only a member who works with a client can be the one it writes to.
    let engagement = |company: Uuid| {
        sqlx::query_scalar::<_, Uuid>("select id from engagement where company_id = $1")
            .bind(company)
            .fetch_one(pool)
    };
    for (company, want) in [(a, StatusCode::OK), (b, StatusCode::BAD_REQUEST)] {
        let e = engagement(company).await.unwrap();
        let (status, body) = request(
            &state,
            "PUT",
            &format!("/firms/{firm}/engagements/{e}/contacts"),
            &admin_token,
            Some(serde_json::json!({ "person_ids": [ansatt] })),
        )
        .await;
        assert_eq!(status, want, "{body}");
    }
    // The people a client of A can write to: the chosen contact, until the
    // contact no longer works with A. Then the byrå's admins again.
    let customer = regnmed_db::ensure_person(pool, &login("Kunde Kari").1, None, None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(pool, a, customer, "admin")
        .await
        .unwrap();
    let accountants = async || -> Vec<Uuid> {
        regnmed_db::chat::contacts(pool, customer)
            .await
            .unwrap()
            .iter()
            .filter(|c| c.links.iter().any(|l| l.via == "accountant"))
            .map(|c| c.person_id)
            .collect()
    };
    assert_eq!(accountants().await, [ansatt]);

    let uri = format!("/firms/{firm}/access/{ansatt}/clients");
    let set = async |token: &str, body: serde_json::Value| {
        request(&state, "PUT", &uri, token, Some(body)).await.0
    };
    let only_b = serde_json::json!({ "alle_klienter": false, "klienter": [b] });
    assert_eq!(
        set(&ansatt_token, only_b.clone()).await,
        StatusCode::NOT_FOUND,
        "an ansatt cannot widen their own access"
    );
    assert_eq!(set(&admin_token, only_b).await, StatusCode::OK);
    reaches(&[b]).await;
    assert_eq!(accountants().await, [admin]);
    let works_on_a = regnmed_db::chat::works_on(pool, a).await.unwrap();
    assert!(!works_on_a.contains(&ansatt), "out of A's chat groups");

    let both = serde_json::json!({ "alle_klienter": true, "klienter": [a] });
    assert_eq!(set(&admin_token, both).await, StatusCode::BAD_REQUEST);
    let foreign = serde_json::json!({ "alle_klienter": false, "klienter": [stranger] });
    assert_eq!(set(&admin_token, foreign).await, StatusCode::BAD_REQUEST);
    let all = serde_json::json!({ "alle_klienter": true });
    assert_eq!(set(&admin_token, all).await, StatusCode::OK);
    reaches(&[a, b, c]).await;

    let (_, history) = request(
        &state,
        "GET",
        &format!("/firms/{firm}/access/history"),
        &admin_token,
        None,
    )
    .await;
    let trail: Vec<_> = history["endringer"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["endring"] == "klienter_endret")
        .map(|e| (e["fra_klienter"].clone(), e["til_klienter"].clone()))
        .collect();
    let null = serde_json::Value::Null;
    assert_eq!(
        trail,
        [
            (serde_json::json!(["KLIENT B"]), null.clone()),
            (
                serde_json::json!(["KLIENT A"]),
                serde_json::json!(["KLIENT B"])
            ),
            (null, serde_json::json!(["KLIENT A"])),
        ],
        "newest first"
    );
}
