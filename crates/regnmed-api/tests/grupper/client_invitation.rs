//! A firm invites its own clients (#419 F1): the firm starts it, only
//! the person behind the invited address can finish it, and nothing
//! exists before they do. Requires DATABASE_URL (skips otherwise).
//!
//! Guard-measurement note (docs/auth.md): the 404 assertions send VALID
//! bodies and real ids, so the status can only come from the guard.

use crate::common::{TestIdp, test_state};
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

/// A fresh orgnr that passes MOD11 — the invite route validates it.
fn unique_orgnumber() -> String {
    loop {
        let candidate = crate::common::unique_orgnumber();
        if regnmed_core::orgnumber::is_valid(&candidate) {
            return candidate;
        }
    }
}

/// The e-mail the TestIdp bakes into a token for this sub.
fn email_for(sub: &str) -> String {
    format!("{}@test.invalid", sub.replace('|', "."))
}

/// Enhetsregisteret that knows every orgnr as an ordinary AS.
async fn start_brreg() -> String {
    use axum::routing::get;
    let app = axum::Router::new().route(
        "/enheter/{orgnumber}",
        get(
            |axum::extract::Path(orgnumber): axum::extract::Path<String>| async move {
                axum::Json(serde_json::json!({
                    "organisasjonsnummer": orgnumber,
                    "navn": format!("KLIENT {orgnumber} AS"),
                    "organisasjonsform": {"kode": "AS", "beskrivelse": "Aksjeselskap"},
                    "registrertIMvaregisteret": false,
                    "konkurs": false
                }))
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

struct Person {
    id: Uuid,
    token: String,
    email: String,
}

async fn person(state: &AppState, idp: &TestIdp, name: &str) -> Person {
    let sub = format!("test|{}", Uuid::new_v4());
    let email = email_for(&sub);
    let id = regnmed_db::ensure_person(&state.pool, &sub, Some(name), Some(&email))
        .await
        .unwrap();
    Person {
        id,
        token: idp.token(&sub, name),
        email,
    }
}

async fn engaged(state: &AppState, firm_id: Uuid, orgnumber: &str) -> bool {
    sqlx::query_scalar(
        "select exists (select 1 from engagement e join company c on c.id = e.company_id
                        where e.firm_id = $1 and c.orgnr = $2 and e.valid_to is null)",
    )
    .bind(firm_id)
    .bind(orgnumber)
    .fetch_one(&state.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_firm_invites_a_client_and_only_the_client_can_say_yes() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let brreg = start_brreg().await;
    unsafe {
        std::env::set_var("BRREG_API_URL", &brreg);
    }

    let accountant = person(&state, &idp, "Regnskapsfører Rita").await;
    let firm_id = regnmed_db::create_verified_firm(
        &state.pool,
        &unique_orgnumber(),
        "KLIENTBYRÅ AS",
        "regnskap",
        "test",
        accountant.id,
    )
    .await
    .unwrap();
    let client = person(&state, &idp, "Daglig Leder Dag").await;
    let stranger = person(&state, &idp, "Fremmed Frank").await;
    let invitations = format!("/firms/{firm_id}/client-invitations");

    // Only the firm's admin invites, only members see the list.
    let orgnumber = unique_orgnumber();
    let body = serde_json::json!({
        "orgnr": orgnumber, "epost": client.email, "role": "lonn", "melding": "Hei!",
    });
    let (status, _) = request(
        &state,
        "POST",
        &invitations,
        &stranger.token,
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a stranger cannot invite");
    let (status, _) = request(&state, "GET", &invitations, &stranger.token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a stranger cannot list");

    let long = serde_json::json!({ "orgnr": orgnumber, "epost": client.email, "melding": "x".repeat(501) });
    let (status, _) = request(&state, "POST", &invitations, &accountant.token, Some(long)).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the message is capped server-side"
    );
    // A firm cannot invite itself into governing the client (#419).
    for role in ["admin", "ansatt", "kundens-egen-rolle"] {
        let wide = serde_json::json!({ "orgnr": orgnumber, "epost": client.email, "role": role });
        let (status, body) =
            request(&state, "POST", &invitations, &accountant.token, Some(wide)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{role}: {body}");
    }

    let (status, invited) = request(
        &state,
        "POST",
        &invitations,
        &accountant.token,
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{invited}");
    let invitation_id = invited["invitasjon_id"].as_str().unwrap().to_string();
    assert_eq!(invited["navn"], format!("KLIENT {orgnumber} AS"));

    let (status, _) = request(&state, "POST", &invitations, &accountant.token, Some(body)).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "one open invitation per client"
    );

    // Nothing exists until the client answers — the firm reaches nothing.
    let companies: i64 = sqlx::query_scalar("select count(*) from company where orgnr = $1")
        .bind(&orgnumber)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(companies, 0, "inviting creates no company");

    // The invitation shows to its addressee and nobody else.
    let (_, me) = request(&state, "GET", "/me", &client.token, None).await;
    let incoming = me["klientinvitasjoner"].as_array().unwrap();
    assert_eq!(incoming.len(), 1, "{me}");
    assert_eq!(incoming[0]["byra"], "KLIENTBYRÅ AS");
    assert_eq!(incoming[0]["melding"], "Hei!");
    assert_eq!(
        incoming[0]["role"], "lonn",
        "the client sees the scope first"
    );
    assert_eq!(incoming[0]["selskap_finnes"], false);
    let (_, me) = request(&state, "GET", "/me", &stranger.token, None).await;
    assert!(me["klientinvitasjoner"].as_array().unwrap().is_empty());

    let accept = format!("/client-invitations/{invitation_id}/accept");
    let (status, _) = request(&state, "POST", &accept, &stranger.token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "only the addressee accepts");
    let (status, _) = request(&state, "POST", &accept, &accountant.token, None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the firm cannot accept for the client"
    );

    // The client accepts: the company is theirs, the firm gets an oppdrag.
    let (status, accepted) = request(&state, "POST", &accept, &client.token, None).await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["nytt_selskap"], true);
    let company_id: Uuid = accepted["company_id"].as_str().unwrap().parse().unwrap();
    let role: String = sqlx::query_scalar(
        "select role from company_member where company_id = $1 and person_id = $2",
    )
    .bind(company_id)
    .bind(client.id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        role, "admin",
        "the client, not the firm, administers the company"
    );
    let scope: String = sqlx::query_scalar("select role from engagement where company_id = $1")
        .bind(company_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(scope, "lonn", "the oppdrag covers what was offered");
    let firm_members_in_company: i64 = sqlx::query_scalar(
        "select count(*) from company_member where company_id = $1 and person_id = $2",
    )
    .bind(company_id)
    .bind(accountant.id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        firm_members_in_company, 0,
        "the firm reaches it through the oppdrag only"
    );
    assert!(engaged(&state, firm_id, &orgnumber).await);

    let (status, _) = request(&state, "POST", &accept, &client.token, None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an invitation is answered once"
    );
    let (_, listed) = request(&state, "GET", &invitations, &accountant.token, None).await;
    let row = listed["invitasjoner"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == invitation_id.as_str())
        .unwrap();
    assert_eq!(row["status"], "accepted");
    let (status, _) = request(
        &state,
        "POST",
        &invitations,
        &accountant.token,
        Some(serde_json::json!({ "orgnr": orgnumber, "epost": client.email })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "no invitation while the oppdrag is open"
    );

    // A company already in regnmed: an invitation to someone who is not
    // its admin cannot hand it over.
    let existing_orgnumber = unique_orgnumber();
    let existing = regnmed_db::create_company(&state.pool, &existing_orgnumber, "FINS FRA FØR AS")
        .await
        .unwrap();
    let owner = person(&state, &idp, "Eier Eva").await;
    regnmed_db::ensure_company_member(&state.pool, existing, owner.id, "admin")
        .await
        .unwrap();
    let (_, wrong) = request(
        &state,
        "POST",
        &invitations,
        &accountant.token,
        Some(serde_json::json!({ "orgnr": existing_orgnumber, "epost": stranger.email })),
    )
    .await;
    let wrong_id = wrong["invitasjon_id"].as_str().unwrap();
    let (status, refused) = request(
        &state,
        "POST",
        &format!("/client-invitations/{wrong_id}/accept"),
        &stranger.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(!engaged(&state, firm_id, &existing_orgnumber).await);
    let (status, _) = request(
        &state,
        "POST",
        &format!("{invitations}/{wrong_id}/revoke"),
        &accountant.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Its admin can.
    let (_, right) = request(
        &state,
        "POST",
        &invitations,
        &accountant.token,
        Some(serde_json::json!({ "orgnr": existing_orgnumber, "epost": owner.email })),
    )
    .await;
    let right_id = right["invitasjon_id"].as_str().unwrap();
    let (status, accepted) = request(
        &state,
        "POST",
        &format!("/client-invitations/{right_id}/accept"),
        &owner.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["nytt_selskap"], false);
    assert!(engaged(&state, firm_id, &existing_orgnumber).await);

    // Declining leaves nothing behind.
    let declined_orgnumber = unique_orgnumber();
    let (_, invited) = request(
        &state,
        "POST",
        &invitations,
        &accountant.token,
        Some(serde_json::json!({ "orgnr": declined_orgnumber, "epost": client.email })),
    )
    .await;
    let declined_id = invited["invitasjon_id"]
        .as_str()
        .expect(&invited.to_string());
    let (status, _) = request(
        &state,
        "POST",
        &format!("/client-invitations/{declined_id}/decline"),
        &client.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let companies: i64 = sqlx::query_scalar("select count(*) from company where orgnr = $1")
        .bind(&declined_orgnumber)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(companies, 0);
    let (_, listed) = request(&state, "GET", &invitations, &accountant.token, None).await;
    let row = listed["invitasjoner"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == declined_id)
        .unwrap();
    assert_eq!(row["status"], "declined");
}
