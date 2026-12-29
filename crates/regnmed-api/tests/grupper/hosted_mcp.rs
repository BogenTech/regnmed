//! The hosted MCP server (docs/agent.md «Koble til agenten din»): who gets
//! in, what a person's own agent may do, and what it may not. Requires
//! DATABASE_URL (skips otherwise).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::access::{Right, require};
use regnmed_api::auth::Verifier;
use regnmed_api::{AppState, router};

use crate::common::{AUDIENCE, ISSUER, TestIdp, make_invoiceable, test_state, unique_orgnumber};

const RESOURCE: &str = "https://api.test.invalid/mcp";
const CLIENT: &str = "https://claude.example/oauth/client.json";
const VERSION: &str = "2026-07-28";

async fn hosted_state(idp: &TestIdp) -> Option<AppState> {
    let mut state = test_state(idp).await?;
    state.verifier = Arc::new(
        Verifier::from_jwks(ISSUER, Some(AUDIENCE.into()), idp.jwks.clone())
            .with_mcp(Some(RESOURCE.into()))
            .unwrap(),
    );
    Some(state)
}

struct Answer {
    status: StatusCode,
    challenge: Option<String>,
    body: Value,
}

async fn send(state: &AppState, request: Request<Body>) -> Answer {
    let response = router(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let challenge = response
        .headers()
        .get("www-authenticate")
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    Answer {
        status,
        challenge,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

fn list_request(token: Option<&str>, origin: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("content-type", "application/json")
        .header("mcp-protocol-version", VERSION)
        .header("mcp-method", "tools/list");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": {
        "io.modelcontextprotocol/protocolVersion": VERSION,
        "io.modelcontextprotocol/clientCapabilities": {},
    }}});
    request.body(Body::from(body.to_string())).unwrap()
}

/// One tool call: whether it failed, and what it said.
async fn call(state: &AppState, token: &str, tool: &str, arguments: Value) -> (bool, String) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
    "name": tool, "arguments": arguments, "_meta": {
        "io.modelcontextprotocol/protocolVersion": VERSION,
        "io.modelcontextprotocol/clientCapabilities": {},
    }}});
    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("mcp-protocol-version", VERSION)
        .header("mcp-method", "tools/call")
        .header("mcp-name", tool)
        .body(Body::from(body.to_string()))
        .unwrap();
    let answer = send(state, request).await;
    assert_eq!(answer.status, StatusCode::OK, "{tool}: {}", answer.body);
    let result = &answer.body["result"];
    (
        result["isError"] == true,
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// The ordinary API, as the portal calls it.
async fn api(state: &AppState, method: &str, uri: &str, token: &str, body: Value) -> Answer {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    send(state, request).await
}

struct Setup {
    state: AppState,
    idp: TestIdp,
    sub: String,
    owner: Uuid,
    company: Uuid,
}

impl Setup {
    /// Kari runs her company alone, and is its administrator.
    async fn new() -> Option<Self> {
        let idp = TestIdp::new();
        let state = hosted_state(&idp).await?;
        let sub = format!("test|{}", Uuid::new_v4());
        let owner = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Eier"), None)
            .await
            .unwrap();
        let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Agenten AS")
            .await
            .unwrap();
        make_invoiceable(&state.pool, company).await;
        regnmed_db::ensure_company_member(&state.pool, company, owner, "admin")
            .await
            .unwrap();
        regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
            .await
            .unwrap();
        for (number, name) in [("6300", "Leie"), ("1920", "Bank")] {
            regnmed_db::ensure_account(&state.pool, company, number, name)
                .await
                .unwrap();
        }
        Some(Self {
            state,
            idp,
            sub,
            owner,
            company,
        })
    }

    /// The token the person's program got for `/mcp`.
    fn agent(&self) -> String {
        self.idp
            .token_for(&self.sub, "Kari Eier", RESOURCE, Some(CLIENT))
    }

    /// The token the person's own browser holds.
    fn portal(&self) -> String {
        self.idp.token(&self.sub, "Kari Eier")
    }

    async fn agent_person(&self) -> Uuid {
        sqlx::query_scalar(
            "select person_id from integration
             where acts_for_person_id = $1 and oauth_client_id = $2",
        )
        .bind(self.owner)
        .bind(CLIENT)
        .fetch_one(&self.state.pool)
        .await
        .unwrap()
    }

    fn voucher(&self) -> Value {
        json!({"selskap": self.company, "journal_code": "GL", "date": "2026-07-10",
            "description": "Leie juli", "lines": [
                {"account": "6300", "amount_ore": 500_00},
                {"account": "1920", "amount_ore": -500_00}]})
    }
}

#[tokio::test]
async fn only_a_token_issued_for_mcp_gets_in() {
    let Some(s) = Setup::new().await else { return };

    let refused = send(&s.state, list_request(None, None)).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    let challenge = refused.challenge.expect("a client must learn where to go");
    let pointer = "https://api.test.invalid/.well-known/oauth-protected-resource/mcp";
    assert!(
        challenge.contains(&format!("resource_metadata=\"{pointer}\"")),
        "{challenge}"
    );
    assert!(!challenge.contains("error="), "{challenge}");

    // The portal's own token is for the API, not for this server.
    let refused = send(&s.state, list_request(Some(&s.portal()), None)).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert!(refused.challenge.unwrap().contains("invalid_token"));

    // And the other way: what an agent holds opens nothing but /mcp. This
    // is what keeps it under its ceiling.
    let me = api(&s.state, "GET", "/me", &s.agent(), Value::Null).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);

    let listed = send(&s.state, list_request(Some(&s.agent()), None)).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    let own = send(
        &s.state,
        list_request(Some(&s.agent()), Some("https://api.test.invalid")),
    )
    .await;
    assert_eq!(own.status, StatusCode::OK);
    let page = send(
        &s.state,
        list_request(Some(&s.agent()), Some("https://evil.example")),
    )
    .await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_metadata_says_where_to_sign_in_and_the_door_can_be_absent() {
    let Some(s) = Setup::new().await else { return };
    let get = |uri: &str| {
        Request::builder()
            .uri(uri.to_string())
            .body(Body::empty())
            .unwrap()
    };
    for path in [
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-protected-resource",
    ] {
        let answer = send(&s.state, get(path)).await;
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.body["resource"], RESOURCE);
        assert_eq!(answer.body["authorization_servers"], json!([ISSUER]));
    }
    let answer = send(&s.state, get("/mcp")).await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);

    // An installation without MCP_RESOURCE_URL has no such server.
    let without = test_state(&s.idp).await.unwrap();
    let answer = send(&without, list_request(Some(&s.agent()), None)).await;
    assert_ne!(answer.status, StatusCode::OK);
    let answer = send(&without, get("/.well-known/oauth-protected-resource/mcp")).await;
    assert!(answer.body.get("resource").is_none());

    // The two audiences must be required and different, or the token an agent
    // holds would work as the person's own.
    let with = |audience: Option<&str>, resource: &str| {
        Verifier::from_jwks(ISSUER, audience.map(Into::into), s.idp.jwks.clone())
            .with_mcp(Some(resource.into()))
            .is_ok()
    };
    assert!(with(Some(AUDIENCE), RESOURCE));
    assert!(!with(None, RESOURCE));
    assert!(!with(Some(RESOURCE), RESOURCE));
    assert!(!with(Some(AUDIENCE), "https://api.test.invalid/other"));
}

/// It works in the person's name and on the person's own hours, and the
/// trail still tells the two apart.
#[tokio::test]
async fn an_agent_reads_and_posts_as_itself_for_its_person() {
    let Some(s) = Setup::new().await else { return };
    let (failed, me) = call(&s.state, &s.agent(), "selskaper", json!({})).await;
    assert!(!failed, "{me}");
    let me: Value = serde_json::from_str(&me).unwrap();
    assert_eq!(me["person_id"], json!(s.owner));
    assert_eq!(me["companies"][0]["company_id"], json!(s.company));

    let (failed, posted) = call(&s.state, &s.agent(), "bilag_for", s.voucher()).await;
    assert!(!failed, "{posted}");
    let by: String = sqlx::query_scalar("select created_by from voucher where company_id = $1")
        .bind(s.company)
        .fetch_one(&s.state.pool)
        .await
        .unwrap();
    assert_eq!(by, "Kari Eier via claude.example");

    regnmed_db::create_dimension(&s.state.pool, s.company, "prosjekt", "P1", "Prosjekt", None)
        .await
        .unwrap();
    let hours = json!({"selskap": s.company, "dato": "2026-07-10", "minutter": 60,
        "prosjekt": "P1", "fakturerbar": false});
    let (failed, text) = call(&s.state, &s.agent(), "timer_registrer", hours).await;
    assert!(!failed, "{text}");
    let whose: Uuid = sqlx::query_scalar("select person_id from time_entry where company_id = $1")
        .bind(s.company)
        .fetch_one(&s.state.pool)
        .await
        .unwrap();
    assert_eq!(whose, s.owner);

    // The administrator sees it. The usage row is written off the request
    // path, so it may take a moment.
    let uri = format!("/companies/{}/integrations", s.company);
    let mut agents = Value::Null;
    for _ in 0..50 {
        let answer = api(&s.state, "GET", &uri, &s.portal(), Value::Null).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        agents = answer.body["personal_agents"].clone();
        if agents["agents"].as_array().is_some_and(|a| !a.is_empty()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(agents["allowed"], true);
    assert_eq!(agents["url"], RESOURCE);
    assert_eq!(agents["agents"][0]["name"], "Kari Eier via claude.example");
}

/// Kari is an administrator. Her agent is not, and it approves nothing.
#[tokio::test]
async fn an_agent_has_neither_admin_rights_nor_approvals() {
    let Some(s) = Setup::new().await else { return };
    let (_, me) = call(&s.state, &s.agent(), "selskaper", json!({})).await;
    let me: Value = serde_json::from_str(&me).unwrap();
    let rights = me["companies"][0]["rettigheter"].to_string();
    assert!(rights.contains("BILAG_BOKFOR"), "{rights}");
    for (right, slug) in [
        (Right::MemberAdmin, "MEDLEM_ADMIN"),
        (Right::IntegrationAdmin, "INTEGRASJON_ADMIN"),
        (Right::PaymentApprove, "BETALING_GODKJENN"),
        (Right::ExpenseApprove, "UTLEGG_GODKJENN"),
        (Right::ApprovalPerform, "ATTESTERING_UTFOR"),
    ] {
        assert_eq!(right.slug(), slug);
        assert!(!rights.contains(&format!("\"{slug}\"")), "{slug}");
        let person = s.agent_person().await;
        assert!(
            require(&s.state, person, s.company, right).await.is_err(),
            "{slug}"
        );
        assert!(
            require(&s.state, s.owner, s.company, right).await.is_ok(),
            "{slug}"
        );
    }
    // The same through a tool.
    let arguments = json!({"selskap": s.company});
    let (failed, text) = call(&s.state, &s.agent(), "utlegg_mottakere", arguments).await;
    assert!(failed && text.contains("403"), "{text}");
}

/// Kari and her agent are one pair of eyes, not two.
#[tokio::test]
async fn a_person_cannot_approve_what_their_own_agent_did() {
    let Some(s) = Setup::new().await else { return };
    let pool = &s.state.pool;
    regnmed_db::set_policy(pool, s.company, true, None, None, Some(true), "Kari Eier")
        .await
        .unwrap();

    // Without a document there is nothing to attest, so it is refused.
    let (failed, text) = call(&s.state, &s.agent(), "bilag_for", s.voucher()).await;
    assert!(failed && text.contains("attesterer"), "{text}");

    let (document, _) = regnmed_db::upload_inbox_document(
        pool,
        s.company,
        "leie.pdf",
        "application/pdf",
        b"leie",
        "Kari Eier",
        None,
        false,
    )
    .await
    .unwrap();
    let mut post = s.voucher();
    post["dokument"] = json!(document);
    let (failed, text) = call(&s.state, &s.agent(), "bilag_bokfor", post.clone()).await;
    assert!(failed && text.contains("attester"), "{text}");
    regnmed_db::attester_inbox_document(
        pool,
        s.company,
        document,
        true,
        None,
        s.owner,
        "Kari Eier",
    )
    .await
    .unwrap();
    let (failed, text) = call(&s.state, &s.agent(), "bilag_bokfor", post.clone()).await;
    assert!(failed, "Kari vouched, so Kari's agent cannot post: {text}");

    // Another person can.
    let other = regnmed_db::ensure_person(
        pool,
        &format!("test|{}", Uuid::new_v4()),
        Some("Ola Styreleder"),
        None,
    )
    .await
    .unwrap();
    regnmed_db::ensure_company_member(pool, s.company, other, "admin")
        .await
        .unwrap();
    regnmed_db::attester_inbox_document(
        pool,
        s.company,
        document,
        true,
        None,
        other,
        "Ola Styreleder",
    )
    .await
    .unwrap();
    let (failed, text) = call(&s.state, &s.agent(), "bilag_bokfor", post).await;
    assert!(!failed, "{text}");

    // The same for money out: what the agent put together, Kari cannot
    // approve alone.
    let agent = s.agent_person().await;
    for (creator, approver, allowed) in [(agent, s.owner, false), (agent, other, true)] {
        let run = Uuid::now_v7();
        sqlx::query(
            "insert into payment_run (id, company_id, debitor_konto, execution_date,
                                      created_by, created_by_person)
             values ($1, $2, '86011117947', '2026-07-20', 'test', $3)",
        )
        .bind(run)
        .bind(s.company)
        .bind(creator)
        .execute(pool)
        .await
        .unwrap();
        let answer = regnmed_db::approve_run(pool, s.company, run, "test", approver).await;
        let refused_as_own = matches!(&answer, Err(e) if own_work(e));
        assert_eq!(refused_as_own, !allowed, "{answer:?}");
    }

    // A claim the agent entered for a colleague.
    for (approver, allowed) in [(s.owner, false), (other, true)] {
        let claimant = regnmed_db::ensure_person(
            pool,
            &format!("test|{}", Uuid::new_v4()),
            Some("Anne Ansatt"),
            None,
        )
        .await
        .unwrap();
        let claim = Uuid::now_v7();
        sqlx::query(
            "insert into expense (id, company_id, person_id, registered_by_person, kind, dato,
                                  beskrivelse, belop_ore, receipt_filename, receipt_content_type,
                                  receipt_content, receipt_sha256, created_by)
             values ($1, $2, $3, $4, 'utlegg', '2026-07-10', 'Taxi', 10000, 'k.pdf',
                     'application/pdf', 'x', sha256('x'), 'test')",
        )
        .bind(claim)
        .bind(s.company)
        .bind(claimant)
        .bind(agent)
        .execute(pool)
        .await
        .unwrap();
        let answer = regnmed_db::approve_expense(
            pool,
            s.company,
            claim,
            "6300",
            None,
            &[],
            "2710",
            "2910",
            "test",
            approver,
        )
        .await;
        let refused_as_own = matches!(&answer, Err(e) if own_work(e));
        assert_eq!(refused_as_own, !allowed);
    }

    // A garnishment order the agent registered.
    use regnmed_db::garnishment::{Author, attest, upload_letter};
    let letter = upload_letter(
        pool,
        s.company,
        "brev.pdf",
        "application/pdf",
        b"%PDF-1.4",
        "test",
    )
    .await
    .unwrap();
    let (employee, order) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "insert into employee (id, company_id, fodselsnummer, navn, ansatt_fra, trekk_prosent_bp,
                               manedslonn_ore, created_by)
         values ($1, $2, '01817012345', 'Anne Ansatt', '2026-01-01', 3000, 5000000, 'test')",
    )
    .bind(employee)
    .bind(s.company)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into garnishment (id, company_id, employee_id, kind, created_by)
         values ($1, $2, $3, 'ovrige', 'test')",
    )
    .bind(order)
    .bind(s.company)
    .bind(employee)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into garnishment_version (id, garnishment_id, version, amount_ore, valid_from,
                                          letter_id, needs_attestation, created_by_person,
                                          created_by)
         values ($1, $2, 1, 100000, '2026-07-01', $3, true, $4, 'test')",
    )
    .bind(Uuid::now_v7())
    .bind(order)
    .bind(letter)
    .bind(agent)
    .execute(pool)
    .await
    .unwrap();
    for (approver, allowed) in [(s.owner, false), (other, true)] {
        let by = Author {
            person_id: approver,
            name: "test",
        };
        let answer = attest(pool, s.company, order, 1, true, None, &by).await;
        assert_eq!(answer.is_ok(), allowed, "{answer:?}");
    }
}

/// Where a person must attest what a machine posts, no endpoint that posts
/// without a document lets a machine through.
#[tokio::test]
async fn a_machine_posts_nowhere_without_a_document_to_attest() {
    let Some(s) = Setup::new().await else { return };
    let pool = &s.state.pool;
    regnmed_db::set_policy(pool, s.company, true, None, None, Some(true), "Kari Eier")
        .await
        .unwrap();
    let machine = format!("kasse-{}", Uuid::new_v4());
    regnmed_db::grant_integration(
        pool,
        s.company,
        &machine,
        "Kassen",
        None,
        "bokforing",
        "Kari Eier",
    )
    .await
    .unwrap();
    let token = s.idp.token(&machine, "");
    let settlement = json!({"dato": "2026-07-10", "z_nummer": "1", "salg": [], "betaling": []});
    let accrual = json!({"beskrivelse": "x", "resultatkonto": "6300", "balansekonto": "1920",
        "total_ore": 100, "fra_ar": 2026, "fra_maned": 1, "til_ar": 2026, "til_maned": 2});
    let closing = json!({"ar": 2025, "skattekostnad_ore": 0});
    let id = Uuid::now_v7();
    for (path, body) in [
        ("kassaoppgjor".to_string(), settlement.clone()),
        ("periodiseringer".to_string(), accrual),
        (format!("periodiseringer/{id}/kjor"), Value::Null),
        ("arsavslutning".to_string(), closing),
        (format!("vouchers/{id}/reverse"), json!({})),
    ] {
        let uri = format!("/companies/{}/{path}", s.company);
        let answer = api(&s.state, "POST", &uri, &token, body).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{path}");
        let why = answer.body["error"].as_str().unwrap_or_default();
        assert!(why.contains("et menneske attesterer"), "{path}: {why}");
    }
    let request = Request::builder()
        .method("POST")
        .uri(format!(
            "/companies/{}/kassaoppgjor/rapport?filename=z.pdf",
            s.company
        ))
        .header("authorization", format!("Bearer {token}"))
        .header("x-dagsoppgjor", settlement.to_string())
        .body(Body::from("z"))
        .unwrap();
    let answer = send(&s.state, request).await;
    let why = answer.body["error"].as_str().unwrap_or_default();
    assert!(why.contains("et menneske attesterer"), "{why}");
}

/// Refused because the approver is the author, and not for another reason.
fn own_work(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("fire øyne")
}

#[tokio::test]
async fn another_company_does_not_exist_for_the_agent() {
    let Some(s) = Setup::new().await else { return };
    let strangers = regnmed_db::create_company(&s.state.pool, &unique_orgnumber(), "Andres AS")
        .await
        .unwrap();
    for (tool, arguments) in [
        ("bilag_liste", json!({"selskap": strangers})),
        ("innboks", json!({"selskap": strangers})),
        // A path out of the tool's own endpoint is a company nobody has.
        ("bilag_liste", json!({"selskap": "x/../../me?"})),
    ] {
        let (failed, text) = call(&s.state, &s.agent(), tool, arguments).await;
        assert!(failed, "{tool}: {text}");
        assert!(
            text.contains("404") || text.contains("400"),
            "{tool}: {text}"
        );
    }
    let (failed, text) = call(
        &s.state,
        &s.agent(),
        "bilag_liste",
        json!({"selskap": strangers}),
    )
    .await;
    assert!(failed && text.contains("404"), "{text}");

    // Nor does that company, or its export, learn who asked. The refused
    // calls are logged off the request path, so wait for them.
    let agent = s.agent_person().await;
    let count = |sql: &'static str| {
        sqlx::query_scalar::<_, i64>(sql)
            .bind(agent)
            .bind(strangers)
            .fetch_one(&s.state.pool)
    };
    call(
        &s.state,
        &s.agent(),
        "bilag_for",
        json!({"selskap": strangers, "journal_code": "GL", "date": "2026-07-10",
            "description": "x", "lines": []}),
    )
    .await;
    let logged = "select count(*) from integration_call c join integration i
        on i.id = c.integration_id where i.person_id = $1 and c.path like '%' || $2::uuid || '%'";
    for _ in 0..50 {
        if count(logged).await.unwrap() > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(count(logged).await.unwrap(), 1);
    let named = "select (select count(*) from integration_call c join integration i
        on i.id = c.integration_id where i.person_id = $1 and c.company_id = $2)
        + (select count(*) from integration_usage u join integration i
        on i.id = u.integration_id where i.person_id = $1 and u.company_id = $2)";
    assert_eq!(count(named).await.unwrap(), 0);

    // The agent loses a company in the same moment as the person.
    let own = json!({"selskap": s.company});
    assert!(
        !call(&s.state, &s.agent(), "bilag_liste", own.clone())
            .await
            .0
    );
    sqlx::query("update company_member set active = false where company_id = $1")
        .bind(s.company)
        .execute(&s.state.pool)
        .await
        .unwrap();
    let (failed, text) = call(&s.state, &s.agent(), "bilag_liste", own).await;
    assert!(failed && text.contains("404"), "{text}");
}

#[tokio::test]
async fn an_administrator_can_turn_personal_agents_off() {
    let Some(s) = Setup::new().await else { return };
    let own = json!({"selskap": s.company});
    assert!(
        !call(&s.state, &s.agent(), "bilag_liste", own.clone())
            .await
            .0
    );

    let sub = format!("test|{}", Uuid::new_v4());
    let bookkeeper = regnmed_db::ensure_person(&s.state.pool, &sub, Some("Bo Fører"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&s.state.pool, s.company, bookkeeper, "bokforing")
        .await
        .unwrap();
    let uri = format!("/companies/{}/integrations/personal-agents", s.company);
    let off = json!({"allowed": false});
    let bo = s.idp.token(&sub, "Bo Fører");
    let answer = api(&s.state, "PUT", &uri, &bo, off.clone()).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.body);

    let answer = api(&s.state, "PUT", &uri, &s.portal(), off).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let (failed, text) = call(&s.state, &s.agent(), "bilag_liste", own.clone()).await;
    assert!(failed && text.contains("404"), "{text}");
    let (_, me) = call(&s.state, &s.agent(), "selskaper", json!({})).await;
    assert!(!me.contains(&s.company.to_string()), "{me}");
    // The person is not affected.
    let vouchers = format!("/companies/{}/vouchers", s.company);
    let answer = api(&s.state, "GET", &vouchers, &s.portal(), Value::Null).await;
    assert_eq!(answer.status, StatusCode::OK);

    let answer = api(&s.state, "PUT", &uri, &s.portal(), json!({"allowed": true})).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert!(!call(&s.state, &s.agent(), "bilag_liste", own).await.0);
}

/// Who an agent is follows from its owner's token and from nothing else.
#[tokio::test]
async fn an_agent_cannot_be_reached_or_granted_directly() {
    let Some(s) = Setup::new().await else { return };
    call(&s.state, &s.agent(), "selskaper", json!({})).await;
    let subject = format!("agent:{}:{CLIENT}", s.owner);
    let direct = s.idp.token(&subject, "x");
    let answer = api(&s.state, "GET", "/me", &direct, Value::Null).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.body);

    // A token that names no program cannot be held to one.
    let nameless = s.idp.token_for(&s.sub, "Kari Eier", RESOURCE, None);
    let (failed, text) = call(&s.state, &nameless, "selskaper", json!({})).await;
    assert!(failed && text.contains("401"), "{text}");

    let granted = regnmed_db::grant_integration(
        &s.state.pool,
        s.company,
        &subject,
        "Forsøk",
        None,
        "admin",
        "Kari Eier",
    )
    .await;
    assert!(granted.is_err());

    // A registered integration signing in here is still only itself.
    let machine = format!("nettbutikk-{}", Uuid::new_v4());
    regnmed_db::grant_integration(
        &s.state.pool,
        s.company,
        &machine,
        "Nettbutikken",
        None,
        "les",
        "Kari Eier",
    )
    .await
    .unwrap();
    let token = s.idp.token_for(&machine, "", RESOURCE, Some(&machine));
    let (failed, _) = call(
        &s.state,
        &token,
        "bilag_liste",
        json!({"selskap": s.company}),
    )
    .await;
    assert!(!failed);
    let (failed, text) = call(&s.state, &token, "bilag_for", s.voucher()).await;
    assert!(failed && text.contains("403"), "{text}");
}

/// The server runs on our machine, so a path from outside must never be
/// opened there.
#[tokio::test]
async fn a_hosted_tool_cannot_read_a_file_on_the_server() {
    let Some(s) = Setup::new().await else { return };
    let secret = std::env::temp_dir().join(format!("regnmed-{}.txt", Uuid::new_v4()));
    std::fs::write(&secret, "HEMMELIG").unwrap();
    for tool in ["bilag_last_opp", "utlegg_registrer", "bank_importer"] {
        let arguments = json!({"selskap": s.company, "fil": secret.to_str().unwrap()});
        let (failed, text) = call(&s.state, &s.agent(), tool, arguments).await;
        assert!(failed && text.contains("finnes ikke her"), "{tool}: {text}");
    }
    let stored: i64 =
        sqlx::query_scalar("select count(*) from inbox_document where company_id = $1")
            .bind(s.company)
            .fetch_one(&s.state.pool)
            .await
            .unwrap();
    assert_eq!(stored, 0);
    std::fs::remove_file(secret).unwrap();
}
