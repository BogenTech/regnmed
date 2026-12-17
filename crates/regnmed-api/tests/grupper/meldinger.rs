//! Meldinger (docs/meldinger.md): who reaches whom across a company and
//! its byrå, the byrå's chosen contact, a receipt sent to the company's
//! agent becoming its order and its question coming back, and reach
//! ending with the engagement. Requires DATABASE_URL (skips otherwise).

use crate::common::{TestIdp, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn call(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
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
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

struct Person {
    id: Uuid,
    token: String,
}

async fn person(state: &AppState, idp: &TestIdp, name: &str) -> Person {
    let sub = format!("test|{}", Uuid::new_v4());
    let id = regnmed_db::ensure_person(&state.pool, &sub, Some(name), None)
        .await
        .unwrap();
    Person {
        id,
        token: idp.token(&sub, name),
    }
}

/// Names in my contact list, with how each is reached.
async fn contacts(state: &AppState, who: &Person) -> Vec<(String, String)> {
    let (status, body) = call(state, "GET", "/chat/contacts", &who.token, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut out: Vec<(String, String)> = body["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap().to_string(),
                c["links"][0]["via"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    out.sort();
    out
}

#[tokio::test]
async fn people_reach_their_colleagues_their_byra_and_their_own_agents() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let tag = Uuid::new_v4().simple().to_string()[..6].to_string();
    let n = |s: &str| format!("{s} {tag}");

    // ---- A company, its byrå, and a stranger company with its own agent ----
    let company = regnmed_db::create_company(pool, &unique_orgnumber(), "Praten AS")
        .await
        .unwrap();
    let (anne, eva) = (
        person(&state, &idp, &n("Anne")).await,
        person(&state, &idp, &n("Eva")).await,
    );
    regnmed_db::ensure_company_member(pool, company, anne.id, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(pool, company, eva.id, "ansatt")
        .await
        .unwrap();
    let firm_orgnr = unique_orgnumber();
    let firm = regnmed_db::ensure_firm(pool, &firm_orgnr, "Byrået AS", "regnskap")
        .await
        .unwrap();
    let (bjorn, kari) = (
        person(&state, &idp, &n("Bjørn")).await,
        person(&state, &idp, &n("Kari")).await,
    );
    regnmed_db::ensure_firm_member(pool, firm, bjorn.id, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_firm_member(pool, firm, kari.id, "ansatt")
        .await
        .unwrap();
    regnmed_db::ensure_engagement(pool, firm, company, "regnskap")
        .await
        .unwrap();
    let engagement: Uuid =
        sqlx::query_scalar("select id from engagement where firm_id = $1 and company_id = $2")
            .bind(firm)
            .bind(company)
            .fetch_one(pool)
            .await
            .unwrap();

    let agent_client = format!("bokforer-{}", Uuid::new_v4());
    let agent_token = idp.token(&agent_client, "");
    let (status, granted) = call(
        &state,
        "POST",
        &format!("/companies/{company}/integrations"),
        &anne.token,
        Some(json!({"client_id": agent_client, "navn": n("Bokføreren"), "access": "bokforing"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{granted}");

    let other = regnmed_db::create_company(pool, &unique_orgnumber(), "Fremmed AS")
        .await
        .unwrap();
    let ola = person(&state, &idp, &n("Ola")).await;
    regnmed_db::ensure_company_member(pool, other, ola.id, "admin")
        .await
        .unwrap();
    let (status, _) = call(
        &state,
        "POST",
        &format!("/companies/{other}/integrations"),
        &ola.token,
        Some(json!({"client_id": format!("annen-{}", Uuid::new_v4()), "navn": n("Fremmedagent"), "access": "les"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // ---- Who reaches whom ----
    // The client: colleagues, its OWN agent, and the byrå's admin until
    // the byrå picks a contact. Not the byrå's other people, not the
    // stranger's agent.
    assert_eq!(
        contacts(&state, &eva).await,
        vec![
            (n("Anne"), "colleague".into()),
            (n("Bjørn"), "accountant".into()),
            (n("Bokføreren"), "agent".into()),
        ]
    );
    // The byrå: its colleagues, and everyone in the client, agent included.
    assert_eq!(
        contacts(&state, &kari).await,
        vec![
            (n("Anne"), "client".into()),
            (n("Bjørn"), "firm_colleague".into()),
            (n("Bokføreren"), "agent".into()),
            (n("Eva"), "client".into()),
        ]
    );

    // ---- The byrå picks Kari as the client's contact ----
    let (status, refused) = call(
        &state,
        "PUT",
        &format!("/firms/{firm}/engagements/{engagement}/contacts"),
        &kari.token,
        Some(json!({"person_ids": [kari.id]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "only the byrå's admin chooses: {refused}"
    );
    let (status, _) = call(
        &state,
        "PUT",
        &format!("/firms/{firm}/engagements/{engagement}/contacts"),
        &bjorn.token,
        Some(json!({"person_ids": [ola.id]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a contact must be in the byrå"
    );
    let (status, _) = call(
        &state,
        "PUT",
        &format!("/firms/{firm}/engagements/{engagement}/contacts"),
        &bjorn.token,
        Some(json!({"person_ids": [kari.id]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reached = contacts(&state, &eva).await;
    assert!(
        reached.contains(&(n("Kari"), "accountant".into())),
        "{reached:?}"
    );
    assert!(
        !reached.iter().any(|(name, _)| *name == n("Bjørn")),
        "{reached:?}"
    );
    // A chosen contact who leaves the byrå counts as none chosen: the
    // admins step in rather than leaving the client with nobody.
    let set_active = |active: bool| {
        sqlx::query("update firm_member set active = $3 where firm_id = $1 and person_id = $2")
            .bind(firm)
            .bind(kari.id)
            .bind(active)
            .execute(pool)
    };
    set_active(false).await.unwrap();
    let reached = contacts(&state, &eva).await;
    assert!(
        reached.contains(&(n("Bjørn"), "accountant".into())),
        "{reached:?}"
    );
    set_active(true).await.unwrap();

    // ---- The stranger cannot open a conversation with the client ----
    let (status, _) = call(
        &state,
        "POST",
        "/chat/conversations",
        &ola.token,
        Some(json!({"person_id": eva.id})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- The client sends a receipt to her company's agent ----
    let (_, eva_contacts) = call(&state, "GET", "/chat/contacts", &eva.token, None).await;
    let agent = eva_contacts["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["agent"] == true)
        .unwrap()
        .clone();
    let (status, opened) = call(
        &state,
        "POST",
        "/chat/conversations",
        &eva.token,
        Some(json!({"person_id": agent["person_id"], "company_id": company})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let with_agent = opened["conversation_id"].as_str().unwrap().to_string();
    // The task card's «Skriv til …» opens this same conversation, from the
    // agent's person id on its grant.
    let (_, grants) = call(
        &state,
        "GET",
        &format!("/companies/{company}/integrations"),
        &anne.token,
        None,
    )
    .await;
    assert_eq!(
        grants["integrasjoner"][0]["person_id"], agent["person_id"],
        "{grants}"
    );

    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/companies/{company}/inbox?filename=kvittering.jpg"
                ))
                .header("authorization", format!("Bearer {}", eva.token))
                .header("content-type", "image/jpeg")
                .body(Body::from(format!("jpeg {}", Uuid::new_v4())))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let document = serde_json::from_slice::<Value>(&bytes).unwrap()["document_id"].clone();

    let (status, posted) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{with_agent}/messages"),
        &eva.token,
        // The same file twice (the inbox links a copy already there) is
        // one attachment and one mention in the order.
        Some(json!({"text": "Kan du bokføre denne for meg?", "documents": [document, document]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    let task_id = posted["task_id"]
        .as_str()
        .expect("a message to an agent is an order")
        .to_string();
    let (_, task) = call(
        &state,
        "GET",
        &format!("/companies/{company}/agent/oppgaver/{task_id}"),
        &anne.token,
        None,
    )
    .await;
    assert_eq!(task["oppgave"]["opprettet_av"], n("Eva"), "{task}");
    let order = task["oppgave"]["melding"].as_str().unwrap();
    assert!(order.contains("Kan du bokføre denne for meg?"), "{order}");
    assert_eq!(
        order.matches(document.as_str().unwrap()).count(),
        1,
        "{order}"
    );

    // The agent's question comes back into the same conversation.
    let (status, answered) = call(
        &state,
        "POST",
        &format!("/companies/{company}/agent/oppgaver/{task_id}/svar"),
        &agent_token,
        Some(json!({"status": "sporsmal", "notat": "Bevertning eller kontorrekvisita?"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let (_, thread) = call(
        &state,
        "GET",
        &format!("/chat/conversations/{with_agent}"),
        &eva.token,
        None,
    )
    .await;
    let last = thread["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["author"], n("Bokføreren"), "{thread}");
    assert_eq!(
        thread["messages"][0]["documents"][0]["filename"],
        "kvittering.jpg"
    );
    assert_eq!(
        thread["messages"][0]["documents"].as_array().unwrap().len(),
        1,
        "{thread}"
    );
    assert_eq!(thread["attach_to"], json!([company]));
    let (_, unread) = call(&state, "GET", "/chat/unread", &eva.token, None).await;
    assert_eq!(unread["unread"], 1, "{unread}");
    // The bell: the agent's question is a message from the agent, pointing
    // at the conversation -- for Eva, and for nobody else.
    let (_, bell) = call(&state, "GET", "/notifications", &eva.token, None).await;
    assert_eq!(bell["varsler"].as_array().unwrap().len(), 1, "{bell}");
    assert_eq!(bell["varsler"][0]["type"], "melding");
    assert_eq!(bell["varsler"][0]["conversation_id"], with_agent.as_str());
    assert_eq!(bell["varsler"][0]["fra"], n("Bokføreren"));
    assert_eq!(
        bell["varsler"][0]["tekst"],
        "Bevertning eller kontorrekvisita?"
    );
    let (_, bell) = call(&state, "GET", "/notifications", &anne.token, None).await;
    assert_eq!(bell["varsler"], json!([]), "someone else's conversation");
    // The task list shows what Eva wrote, not the wrapped order.
    let (_, tasks) = call(
        &state,
        "GET",
        &format!("/companies/{company}/agent/oppgaver"),
        &anne.token,
        None,
    )
    .await;
    assert_eq!(
        tasks["oppgaver"][0]["fra_melding"], "Kan du bokføre denne for meg?",
        "{tasks}"
    );

    // Her reply continues the SAME task.
    let (_, posted) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{with_agent}/messages"),
        &eva.token,
        Some(json!({"text": "Kontorrekvisita"})),
    )
    .await;
    assert_eq!(posted["task_id"], task_id.as_str(), "{posted}");
    let (_, unread) = call(&state, "GET", "/chat/unread", &eva.token, None).await;
    assert_eq!(unread["unread"], 0, "writing marks the conversation read");
    let (_, bell) = call(&state, "GET", "/notifications", &eva.token, None).await;
    assert_eq!(
        bell["varsler"],
        json!([]),
        "a read conversation rings no bell"
    );

    // ---- «Ny samtale»: the agent starts fresh ----
    // The agent asks again, and Eva starts over instead of answering. Every
    // order carries the recent conversation, and an agent trusts its own
    // earlier answers -- so a wrong one kept coming back (prod, 2026-11-19).
    let (status, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/agent/oppgaver/{task_id}/svar"),
        &agent_token,
        Some(json!({"status": "sporsmal", "notat": "Hvilken konto?"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, restarted) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{with_agent}/restart"),
        &eva.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{restarted}");
    let (_, thread) = call(
        &state,
        "GET",
        &format!("/chat/conversations/{with_agent}"),
        &eva.token,
        None,
    )
    .await;
    assert_eq!(thread["ny_start"].as_array().unwrap().len(), 1, "{thread}");
    assert!(
        thread["messages"].as_array().unwrap().len() >= 4,
        "nothing is deleted: {thread}"
    );
    let order_text = |task: &str| {
        let state = state.clone();
        let token = anne.token.clone();
        let url = format!("/companies/{company}/agent/oppgaver/{task}");
        async move {
            let (_, task) = call(&state, "GET", &url, &token, None).await;
            task["oppgave"]["melding"].as_str().unwrap().to_string()
        }
    };
    let (_, posted) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{with_agent}/messages"),
        &eva.token,
        Some(json!({"text": "Hva er saldoen på 1920?"})),
    )
    .await;
    let fresh = posted["task_id"].as_str().unwrap().to_string();
    assert_ne!(fresh, task_id, "the open question is not continued");
    let order = order_text(&fresh).await;
    assert!(!order.contains("Kontorrekvisita"), "{order}");
    assert!(!order.contains("Tidligere i samtalen"), "{order}");
    // What is said after the restart is the new conversation.
    call(
        &state,
        "POST",
        &format!("/companies/{company}/agent/oppgaver/{fresh}/svar"),
        &agent_token,
        Some(json!({"status": "utfort", "notat": "Saldoen er 1 117,75 kr."})),
    )
    .await;
    let (_, posted) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{with_agent}/messages"),
        &eva.token,
        Some(json!({"text": "Og 1950?"})),
    )
    .await;
    let order = order_text(posted["task_id"].as_str().unwrap()).await;
    assert!(order.contains("Saldoen er 1 117,75 kr."), "{order}");
    assert!(!order.contains("Kontorrekvisita"), "{order}");

    // ---- Client and byrå contact talk; the newest conversation is on top ----
    let (_, opened) = call(
        &state,
        "POST",
        "/chat/conversations",
        &eva.token,
        Some(json!({"person_id": kari.id})),
    )
    .await;
    let with_kari = opened["conversation_id"].as_str().unwrap().to_string();
    // Opening again is the same conversation, from either side.
    let (_, again) = call(
        &state,
        "POST",
        "/chat/conversations",
        &kari.token,
        Some(json!({"person_id": eva.id})),
    )
    .await;
    assert_eq!(again["conversation_id"], with_kari.as_str());
    // Starting over only means something to an agent.
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{with_kari}/restart"),
        &eva.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{with_kari}/messages"),
        &eva.token,
        Some(json!({"text": "Hei Kari, når er mva-fristen?"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = call(&state, "GET", "/chat/conversations", &eva.token, None).await;
    assert_eq!(
        list["conversations"][0]["conversation_id"],
        with_kari.as_str(),
        "{list}"
    );
    assert_eq!(
        list["conversations"][1]["conversation_id"],
        with_agent.as_str(),
        "{list}"
    );
    let (_, list) = call(&state, "GET", "/chat/conversations", &kari.token, None).await;
    assert_eq!(list["conversations"][0]["unread"], 1, "{list}");
    // «Marker alle som lest» empties the bell without opening anything.
    let (_, bell) = call(&state, "GET", "/notifications", &kari.token, None).await;
    assert_eq!(bell["varsler"][0]["uleste"], 1, "{bell}");
    let (status, _) = call(&state, "POST", "/chat/read-all", &kari.token, None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, bell) = call(&state, "GET", "/notifications", &kari.token, None).await;
    assert_eq!(bell["varsler"], json!([]), "{bell}");

    // An outsider cannot read it, even knowing the id.
    let (status, _) = call(
        &state,
        "GET",
        &format!("/chat/conversations/{with_kari}"),
        &ola.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- The engagement ends: so does the conversation, both ways ----
    sqlx::query("update engagement set valid_to = current_date where id = $1")
        .bind(engagement)
        .execute(pool)
        .await
        .unwrap();
    let (status, _) = call(
        &state,
        "GET",
        &format!("/chat/conversations/{with_kari}"),
        &kari.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = call(&state, "GET", "/chat/conversations", &eva.token, None).await;
    assert_eq!(list["conversations"].as_array().unwrap().len(), 1, "{list}");
}

/// A message to an agent that cannot run is ANSWERED, not left waiting:
/// an agent regnmed hosts but cannot start writes why into its task, and
/// that note reaches the conversation. One that regnmed does not host at
/// all (no model, no secret -- the customer's own MCP agent looks the
/// same) is never told it is broken; the thread says up front that it
/// answers only where it runs.
#[tokio::test]
async fn an_agent_that_cannot_run_says_so_in_the_conversation() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let key = state.sealing_key.clone().expect("the test state seals");
    let owner = person(&state, &idp, "Ola Eier").await;
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Stille AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, owner.id, "admin")
        .await
        .unwrap();
    let integration = regnmed_db::grant_integration(
        &state.pool,
        company,
        &format!("agent-{}", Uuid::new_v4()),
        "Agent Test",
        None,
        "bokforing",
        "Ola Eier",
    )
    .await
    .unwrap();

    let (_, found) = call(&state, "GET", "/chat/contacts", &owner.token, None).await;
    let agent = found["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["agent"] == true)
        .unwrap()
        .clone();
    let (_, opened) = call(
        &state,
        "POST",
        "/chat/conversations",
        &owner.token,
        Some(json!({"person_id": agent["person_id"], "company_id": company})),
    )
    .await;
    let conversation = opened["conversation_id"].as_str().unwrap().to_string();
    let thread_uri = format!("/chat/conversations/{conversation}");

    // Not hosted here: the thread says so, and the worker stays out.
    let (_, thread) = call(&state, "GET", &thread_uri, &owner.token, None).await;
    assert_eq!(thread["runs_here"], false, "{thread}");
    let (_, posted) = call(
        &state,
        "POST",
        &format!("{thread_uri}/messages"),
        &owner.token,
        Some(json!({"text": "Kan du lage et utlegg?"})),
    )
    .await;
    let task: Uuid = posted["task_id"].as_str().unwrap().parse().unwrap();
    let run = |task| {
        let state = state.clone();
        let key = key.clone();
        async move {
            regnmed_agent::run_task(&state.pool, &key, company, task, "unused", "unused", None)
                .await
        }
    };
    assert!(
        run(task)
            .await
            .unwrap_err()
            .is::<regnmed_agent::NotRunHere>(),
        "not ours to answer"
    );
    assert!(
        regnmed_db::agent_task::history(&state.pool, company, task)
            .await
            .unwrap()
            .is_empty(),
        "an agent run elsewhere must not be told it is broken"
    );

    // Hosted (its secret is stored) but no model: it answers in the task,
    // and the answer is a message in the same conversation.
    regnmed_db::agentllm::sett_klienthemmelighet(&state.pool, &key, company, integration, "s3cret")
        .await
        .unwrap();
    let (_, thread) = call(&state, "GET", &thread_uri, &owner.token, None).await;
    assert_eq!(thread["runs_here"], true, "{thread}");
    let outcome = run(task).await.unwrap();
    assert_eq!(outcome.status(), "sporsmal", "a question: a reply retries");
    assert!(outcome.note().contains("språkmodell"), "{}", outcome.note());

    let (_, thread) = call(&state, "GET", &thread_uri, &owner.token, None).await;
    let last = thread["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["author"], "Agent Test", "{thread}");
    assert!(
        last["text"].as_str().unwrap().contains("Brukere og roller")
            && last["text"].as_str().unwrap().contains("Gi modell"),
        "{thread}"
    );
}

/// The conversation with an agent is the whole history with it: a task
/// given from the Oppdrag card shows up in Meldinger with its question and
/// answer, without anything being copied (docs/meldinger.md). Found in
/// prod on 2026-11-18, where three tasks with RegnmedAgent left Meldinger
/// saying «Ingen samtaler ennå». And no thread is sent whole: it pages.
#[tokio::test]
async fn an_agents_task_history_is_its_conversation_and_long_threads_page() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let owner = person(&state, &idp, "Kari Eier").await;
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Historikk AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, owner.id, "admin")
        .await
        .unwrap();
    let agent = regnmed_db::grant_integration(
        &state.pool,
        company,
        &format!("agent-{}", Uuid::new_v4()),
        "Historieagent",
        None,
        "bokforing",
        "Kari Eier",
    )
    .await
    .unwrap();
    // Given from the card: no chat message, only the task trail.
    let task = regnmed_db::agent_task::create_task(
        &state.pool,
        company,
        Some(agent),
        "Sett timesats 1700 kr på prosjekt 10001.",
        None,
        "Kari Eier",
        Some(owner.id),
    )
    .await
    .unwrap();
    for (status, note, by) in [
        ("pagar", None, "Historieagent"),
        ("sporsmal", Some("Fra hvilken dato?"), "Historieagent"),
        ("pagar", Some("2027-01-01"), "Kari Eier"),
        ("utfort", Some("Satt fra 2027-01-01."), "Historieagent"),
    ] {
        regnmed_db::agent_task::answer(&state.pool, company, task, status, note, by, None)
            .await
            .unwrap();
    }

    // The conversation exists where the person looks for it.
    let (status, list) = call(&state, "GET", "/chat/conversations", &owner.token, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let row = list["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["with"]["name"] == "Historieagent")
        .unwrap_or_else(|| panic!("no conversation with the agent: {list}"))
        .clone();
    assert_eq!(row["last_text"], "Satt fra 2027-01-01.");
    assert_eq!(row["last_from_me"], false);
    let conv = row["conversation_id"].as_str().unwrap().to_string();

    let (status, thread) = call(
        &state,
        "GET",
        &format!("/chat/conversations/{conv}"),
        &owner.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{thread}");
    let me = thread["me"].as_str().unwrap().to_string();
    let lines: Vec<(String, bool)> = thread["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["text"].as_str().unwrap().to_string(),
                m["author_id"] == me.as_str(),
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            ("Sett timesats 1700 kr på prosjekt 10001.".into(), true),
            ("Fra hvilken dato?".into(), false),
            ("2027-01-01".into(), true),
            ("Satt fra 2027-01-01.".into(), false),
        ],
        "the order, the question, the answer and the result, in order"
    );
    assert_eq!(thread["messages"][0]["task_status"], "utfort");
    assert_eq!(thread["older"], false);

    // Paging: the newest page, then back from its first message.
    let (_, page) = call(
        &state,
        "GET",
        &format!("/chat/conversations/{conv}?limit=3"),
        &owner.token,
        None,
    )
    .await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 3);
    assert_eq!(page["older"], true, "{page}");
    assert_eq!(page["messages"][0]["text"], "Fra hvilken dato?");
    let first = &page["messages"][0];
    let (_, back) = call(
        &state,
        "GET",
        &format!(
            "/chat/conversations/{conv}?limit=3&before={}&before_id={}",
            urlencoding(first["created_at"].as_str().unwrap()),
            first["message_id"].as_str().unwrap()
        ),
        &owner.token,
        None,
    )
    .await;
    let back_texts: Vec<&str> = back["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert_eq!(back_texts, vec!["Sett timesats 1700 kr på prosjekt 10001."]);
    assert_eq!(back["older"], false);
}

fn urlencoding(s: &str) -> String {
    s.replace('+', "%2B").replace(':', "%3A")
}

/// Groups (#250): one company per group, members only from the people
/// who work on it AND the creator's own reach, `@Agent` as an order, and
/// leaving, archiving and losing the company all closing the door.
#[tokio::test]
async fn a_group_lives_in_one_company_and_follows_its_reach() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let tag = Uuid::new_v4().simple().to_string()[..6].to_string();
    let n = |s: &str| format!("{s} {tag}");

    let company = regnmed_db::create_company(pool, &unique_orgnumber(), "Gruppen AS")
        .await
        .unwrap();
    let (anne, eva) = (
        person(&state, &idp, &n("Anne")).await,
        person(&state, &idp, &n("Eva")).await,
    );
    regnmed_db::ensure_company_member(pool, company, anne.id, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(pool, company, eva.id, "ansatt")
        .await
        .unwrap();
    let firm = regnmed_db::ensure_firm(pool, &unique_orgnumber(), "Byrået AS", "regnskap")
        .await
        .unwrap();
    let (bjorn, kari) = (
        person(&state, &idp, &n("Bjørn")).await,
        person(&state, &idp, &n("Kari")).await,
    );
    regnmed_db::ensure_firm_member(pool, firm, bjorn.id, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_firm_member(pool, firm, kari.id, "ansatt")
        .await
        .unwrap();
    regnmed_db::ensure_engagement(pool, firm, company, "regnskap")
        .await
        .unwrap();
    let agent_client = format!("gruppeagent-{}", Uuid::new_v4());
    let agent_token = idp.token(&agent_client, "");
    let (status, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/integrations"),
        &anne.token,
        Some(json!({"client_id": agent_client, "navn": n("Bokføreren"), "access": "bokforing"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let agent: Uuid = sqlx::query_scalar("select i.person_id from integration i join person p on p.id = i.person_id where p.oidc_sub = $1")
        .bind(&agent_client)
        .fetch_one(pool)
        .await
        .unwrap();
    let other = regnmed_db::create_company(pool, &unique_orgnumber(), "Fremmed AS")
        .await
        .unwrap();
    let ola = person(&state, &idp, &n("Ola")).await;
    regnmed_db::ensure_company_member(pool, other, ola.id, "admin")
        .await
        .unwrap();

    let create = |who: &str, people: Vec<Uuid>| {
        let token = who.to_string();
        let state = state.clone();
        async move {
            call(
                &state,
                "POST",
                "/chat/groups",
                &token,
                Some(json!({"company_id": company, "name": "Årsoppgjøret", "person_ids": people})),
            )
            .await
        }
    };

    // ---- Who may be in it ----
    let (status, _) = create(&eva.token, vec![anne.id]).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "two people is a direct conversation"
    );
    let (status, _) = create(&eva.token, vec![anne.id, ola.id]).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a stranger does not work on the company"
    );
    // Kari works on the company through the byrå, but the client reaches
    // only the byrå's admin until it picks a contact: not Eva's to add.
    let (status, _) = create(&eva.token, vec![anne.id, kari.id]).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "not in the creator's reach"
    );
    let (status, _) = create(&ola.token, vec![anne.id, eva.id]).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a company one does not work on"
    );
    let (status, made) = create(&eva.token, vec![anne.id, bjorn.id, agent]).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let group = made["conversation_id"].as_str().unwrap().to_string();
    let get = |token: &str| {
        let (token, uri, state) = (
            token.to_string(),
            format!("/chat/groups/{group}"),
            state.clone(),
        );
        async move { call(&state, "GET", &uri, &token, None).await }
    };
    let (status, _) = get(&kari.token).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not a member");
    let (status, _) = call(
        &state,
        "GET",
        &format!("/chat/conversations/{group}"),
        &eva.token,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a group is not a direct conversation"
    );

    // ---- Talking, and ordering the agent by name ----
    let say = |token: String, text: &str| {
        let body = json!({ "text": text });
        let uri = format!("/chat/groups/{group}/messages");
        let state = state.clone();
        async move { call(&state, "POST", &uri, &token, Some(body)).await }
    };
    let (status, posted) = say(eva.token.clone(), "Hei alle sammen").await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    assert_eq!(posted["task_id"], Value::Null, "talking is not an order");
    let (_, unread) = call(&state, "GET", "/chat/unread", &anne.token, None).await;
    assert_eq!(unread["unread"], 1, "{unread}");
    let (_, bell) = call(&state, "GET", "/notifications", &anne.token, None).await;
    assert_eq!(bell["varsler"][0]["type"], "gruppe", "{bell}");
    assert_eq!(bell["varsler"][0]["fra"], "Årsoppgjøret");

    let (status, posted) = say(
        bjorn.token.clone(),
        &format!("@{} kan du stemme av bankkontoen?", n("bokføreren")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    let task_id = posted["task_id"]
        .as_str()
        .expect("@Agent is an order")
        .to_string();
    let (_, task) = call(
        &state,
        "GET",
        &format!("/companies/{company}/agent/oppgaver/{task_id}"),
        &anne.token,
        None,
    )
    .await;
    let order = task["oppgave"]["melding"].as_str().unwrap();
    assert!(order.contains("gruppen «Årsoppgjøret»"), "{order}");
    assert!(
        order.contains("Hei alle sammen"),
        "the group so far: {order}"
    );
    let (status, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/agent/oppgaver/{task_id}/svar"),
        &agent_token,
        Some(json!({"status": "utfort", "notat": "Avstemt, ingen avvik."})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, thread) = get(&eva.token).await;
    let last = thread["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(
        last["author"],
        n("Bokføreren"),
        "the answer lands in the group: {thread}"
    );
    assert_eq!(last["text"], "Avstemt, ingen avvik.");
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/messages"),
        &agent_token,
        Some(json!({"text": "hei"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an agent speaks through its tasks"
    );

    // ---- Adding, leaving ----
    let (status, added) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/members"),
        &bjorn.token,
        Some(json!({"person_ids": [kari.id]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "Bjørn reaches his colleague: {added}"
    );
    assert_eq!(added["added"], json!([kari.id]));
    let (status, thread) = get(&kari.token).await;
    assert_eq!(status, StatusCode::OK, "{thread}");
    let (_, unread) = call(&state, "GET", "/chat/unread", &kari.token, None).await;
    assert_eq!(unread["unread"], 0, "joining now: what was said is read");

    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/leave"),
        &anne.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = get(&anne.token).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "she left");
    let (_, mine) = call(&state, "GET", "/chat/groups", &anne.token, None).await;
    assert_eq!(mine["groups"], json!([]), "{mine}");
    let (_, thread) = get(&eva.token).await;
    let names: Vec<&str> = thread["group"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert!(!names.contains(&n("Anne").as_str()), "{names:?}");

    // An order still open when the group is archived: its answer stays in
    // the task, the archive takes no new messages.
    let (_, late) = say(
        eva.token.clone(),
        &format!("@{} én ting til", n("Bokføreren")),
    )
    .await;
    let late_task = late["task_id"].as_str().unwrap().to_string();

    // ---- Archiving: the creator or the company's admin, nobody else ----
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/archive"),
        &bjorn.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/archive"),
        &eva.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = say(eva.token.clone(), "en til").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "archived");
    let (status, thread) = get(&eva.token).await;
    assert_eq!(status, StatusCode::OK, "an archive stays readable");
    assert_eq!(thread["group"]["archived"], true);
    let (status, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/agent/oppgaver/{late_task}/svar"),
        &agent_token,
        Some(json!({"status": "utfort", "notat": "Gjort etter arkivering."})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, after) = get(&eva.token).await;
    assert_eq!(
        after["messages"].as_array().unwrap().last().unwrap()["text"],
        format!("@{} én ting til", n("Bokføreren")),
        "nothing new in an archive: {after}"
    );

    // ---- The byrå's engagement ends: so does its people's group ----
    sqlx::query(
        "update engagement set valid_to = current_date where firm_id = $1 and company_id = $2",
    )
    .bind(firm)
    .bind(company)
    .execute(pool)
    .await
    .unwrap();
    let (status, _) = get(&bjorn.token).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "no longer works on the company"
    );
    let (_, mine) = call(&state, "GET", "/chat/groups", &bjorn.token, None).await;
    assert_eq!(mine["groups"], json!([]), "{mine}");
    let (_, thread) = get(&eva.token).await;
    let names: Vec<&str> = thread["group"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert!(!names.contains(&n("Bjørn").as_str()), "{names:?}");
    let (_, mine) = call(&state, "GET", "/chat/groups", &eva.token, None).await;
    assert_eq!(
        mine["groups"][0]["members"],
        names.len(),
        "the list counts who the group shows: {mine}"
    );

    // The trail: who joined and left, and the archive, insert-only.
    let kinds: Vec<String> = sqlx::query_scalar(
        "select kind from chat_group_change where conversation_id = $1::uuid order by created_at, id",
    )
    .bind(&group)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(
        kinds,
        [
            "added", "added", "added", "added", "added", "left", "archived"
        ]
    );
}

/// «Start møte» (docs/meldinger.md §12): the Glugg link reaches the
/// people in the conversation, and never an agent -- not in the thread
/// it reads, and not in the order a mention gives it, which is what goes
/// to the customer's LLM provider. The link's fragment is the meeting key.
#[tokio::test]
async fn a_meeting_link_reaches_people_and_never_an_agent() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let tag = Uuid::new_v4().simple().to_string()[..6].to_string();
    let n = |s: &str| format!("{s} {tag}");

    let company = regnmed_db::create_company(pool, &unique_orgnumber(), "Møtet AS")
        .await
        .unwrap();
    let (anne, eva) = (
        person(&state, &idp, &n("Anne")).await,
        person(&state, &idp, &n("Eva")).await,
    );
    regnmed_db::ensure_company_member(pool, company, anne.id, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(pool, company, eva.id, "ansatt")
        .await
        .unwrap();
    let agent_client = format!("moteagent-{}", Uuid::new_v4());
    let agent_token = idp.token(&agent_client, "");
    let (status, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/integrations"),
        &anne.token,
        Some(json!({"client_id": agent_client, "navn": n("Assistenten"), "access": "bokforing"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let agent: Uuid = sqlx::query_scalar("select i.person_id from integration i join person p on p.id = i.person_id where p.oidc_sub = $1")
        .bind(&agent_client)
        .fetch_one(pool)
        .await
        .unwrap();

    let (_, config) = call(&state, "GET", "/portal-config", &anne.token, None).await;
    assert_eq!(config["moter"], true, "{config}");

    // ---- One to one: the link is made here, on the configured host ----
    let (_, opened) = call(
        &state,
        "POST",
        "/chat/conversations",
        &anne.token,
        Some(json!({"person_id": eva.id})),
    )
    .await;
    let direct = opened["conversation_id"].as_str().unwrap().to_string();
    let (status, started) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{direct}/meeting"),
        &anne.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let url = started["meeting_url"].as_str().unwrap().to_string();
    let key = url
        .strip_prefix("https://meet.example/#")
        .expect("on the configured host");
    assert_eq!(key.len(), 22, "128 bits, base64url without padding");
    assert!(
        key.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    let (_, thread) = call(
        &state,
        "GET",
        &format!("/chat/conversations/{direct}"),
        &eva.token,
        None,
    )
    .await;
    let last = thread["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["meeting_url"], url.as_str(), "{last}");
    assert_eq!(last["text"], "Startet et møte.");
    assert!(!last["text"].as_str().unwrap().contains('#'));
    let (_, unread) = call(&state, "GET", "/chat/unread", &eva.token, None).await;
    assert_eq!(unread["unread"], 1, "a meeting rings like a message");

    // An agent does not join calls.
    let (_, opened) = call(
        &state,
        "POST",
        "/chat/conversations",
        &anne.token,
        Some(json!({"person_id": agent, "company_id": company})),
    )
    .await;
    let with_agent = opened["conversation_id"].as_str().unwrap().to_string();
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/conversations/{with_agent}/meeting"),
        &anne.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // ---- A group with an agent in it ----
    let (status, made) = call(
        &state,
        "POST",
        "/chat/groups",
        &anne.token,
        Some(json!({"company_id": company, "name": "Styret", "person_ids": [eva.id, agent]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let group = made["conversation_id"].as_str().unwrap().to_string();
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/meeting"),
        &agent_token,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an agent starts no meeting"
    );
    let (status, started) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/meeting"),
        &eva.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let url = started["meeting_url"].as_str().unwrap().to_string();
    let key = url.rsplit('#').next().unwrap().to_string();

    let (_, seen) = call(
        &state,
        "GET",
        &format!("/chat/groups/{group}"),
        &anne.token,
        None,
    )
    .await;
    let last = seen["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["meeting_url"], url.as_str(), "{last}");
    let (status, seen) = call(
        &state,
        "GET",
        &format!("/chat/groups/{group}"),
        &agent_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    let last = seen["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["text"], "Startet et møte.");
    assert_eq!(
        last["meeting_url"],
        Value::Null,
        "the agent never sees the key"
    );

    // The order a mention gives carries the conversation, not the key.
    let (status, posted) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/messages"),
        &anne.token,
        Some(json!({"text": format!("@{} oppsummer møtet", n("Assistenten"))})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    let task_id = posted["task_id"].as_str().expect("an order").to_string();
    let order: String = sqlx::query_scalar("select melding from agent_oppgave where id = $1")
        .bind(Uuid::parse_str(&task_id).unwrap())
        .fetch_one(pool)
        .await
        .unwrap();
    assert!(order.contains("Startet et møte."), "{order}");
    assert!(
        !order.contains(&key),
        "the meeting key reached an agent: {order}"
    );

    // ---- Closed and unconfigured ----
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/archive"),
        &anne.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &state,
        "POST",
        &format!("/chat/groups/{group}/meeting"),
        &eva.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "archived");

    let mut off = state.clone();
    off.glugg_url = None;
    let (status, body) = call(
        &off,
        "POST",
        &format!("/chat/conversations/{direct}/meeting"),
        &anne.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (_, config) = call(&off, "GET", "/portal-config", &anne.token, None).await;
    assert_eq!(config["moter"], false);
}

/// The byrå's side (docs/meldinger.md §13): one queue over the client
/// conversations its people are in, where a client waits until anyone in
/// the byrå answers; and the byrå's own groups, which no client can be in
/// or see.
#[tokio::test]
async fn a_byra_sees_who_is_waiting_and_talks_in_its_own_room() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let pool = &state.pool;
    let tag = Uuid::new_v4().simple().to_string()[..6].to_string();
    let n = |s: &str| format!("{s} {tag}");

    let company = regnmed_db::create_company(pool, &unique_orgnumber(), "Klienten AS")
        .await
        .unwrap();
    let eva = person(&state, &idp, &n("Eva")).await;
    regnmed_db::ensure_company_member(pool, company, eva.id, "admin")
        .await
        .unwrap();
    let firm = regnmed_db::ensure_firm(pool, &unique_orgnumber(), "Køen Regnskap AS", "regnskap")
        .await
        .unwrap();
    let (bjorn, kari, per) = (
        person(&state, &idp, &n("Bjørn")).await,
        person(&state, &idp, &n("Kari")).await,
        person(&state, &idp, &n("Per")).await,
    );
    regnmed_db::ensure_firm_member(pool, firm, bjorn.id, "admin")
        .await
        .unwrap();
    for p in [&kari, &per] {
        regnmed_db::ensure_firm_member(pool, firm, p.id, "ansatt")
            .await
            .unwrap();
    }
    regnmed_db::ensure_engagement(pool, firm, company, "regnskap")
        .await
        .unwrap();
    let other_firm = regnmed_db::ensure_firm(pool, &unique_orgnumber(), "Andre AS", "regnskap")
        .await
        .unwrap();
    let ola = person(&state, &idp, &n("Ola")).await;
    regnmed_db::ensure_firm_member(pool, other_firm, ola.id, "admin")
        .await
        .unwrap();

    let queue = |who: &Person| {
        let (token, state) = (who.token.clone(), state.clone());
        async move {
            let (status, body) = call(
                &state,
                "GET",
                &format!("/firms/{firm}/chat/queue"),
                &token,
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["queue"].as_array().unwrap().clone()
        }
    };
    let say = |who: &Person, path: String, text: &str| {
        let (token, state, body) = (who.token.clone(), state.clone(), json!({ "text": text }));
        async move {
            let (status, posted) = call(
                &state,
                "POST",
                &format!("{path}/messages"),
                &token,
                Some(body),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{posted}");
        }
    };

    // ---- A client writes to the byrå: it waits until the byrå answers ----
    let (_, opened) = call(
        &state,
        "POST",
        "/chat/conversations",
        &eva.token,
        Some(json!({"person_id": bjorn.id})),
    )
    .await;
    let direct = format!(
        "/chat/conversations/{}",
        opened["conversation_id"].as_str().unwrap()
    );
    assert!(queue(&bjorn).await.is_empty(), "nobody is waiting yet");
    say(&eva, direct.clone(), "Når kommer årsoppgjøret?").await;
    let q = queue(&bjorn).await;
    assert_eq!(q.len(), 1, "{q:?}");
    assert_eq!(q[0]["name"], n("Eva"));
    assert_eq!(q[0]["company"], "Klienten AS");
    assert_eq!(q[0]["group"], false);
    assert_eq!(q[0]["waiting"], 1);
    assert_eq!(q[0]["last_text"], "Når kommer årsoppgjøret?");
    assert!(
        queue(&kari).await.is_empty(),
        "a colleague's direct conversation stays theirs"
    );
    let (status, _) = call(
        &state,
        "GET",
        &format!("/firms/{firm}/chat/queue"),
        &ola.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not this byrå's member");
    let (status, _) = call(
        &state,
        "GET",
        &format!("/firms/{firm}/chat/queue"),
        &eva.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a client has no byrå queue");

    say(&bjorn, direct.clone(), "Neste uke.").await;
    assert!(queue(&bjorn).await.is_empty(), "answered");
    say(&eva, direct.clone(), "Takk!").await;
    say(&eva, direct.clone(), "En ting til.").await;
    let q = queue(&bjorn).await;
    assert_eq!(q[0]["waiting"], 2, "counted from the byrå's last answer");
    assert_eq!(q[0]["last_text"], "En ting til.");

    // ---- A client group: any colleague's answer is the byrå's ----
    let (status, made) = call(
        &state,
        "POST",
        "/chat/groups",
        &bjorn.token,
        Some(
            json!({"company_id": company, "name": "Årsoppgjøret", "person_ids": [eva.id, kari.id]}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let group = format!("/chat/groups/{}", made["conversation_id"].as_str().unwrap());
    say(
        &eva,
        group.clone(),
        &format!("@{} kan du se på bilaget?", n("Kari")),
    )
    .await;
    let in_queue = |q: &[Value]| q.iter().find(|i| i["group"] == true).cloned();
    let kari_sees = in_queue(&queue(&kari).await).expect("the group waits for Kari");
    assert_eq!(kari_sees["mentioned"], true, "{kari_sees}");
    assert_eq!(kari_sees["name"], "Årsoppgjøret");
    assert_eq!(kari_sees["company"], "Klienten AS");
    let bjorn_sees = in_queue(&queue(&bjorn).await).expect("and for Bjørn");
    assert_eq!(bjorn_sees["mentioned"], false);
    say(&kari, group.clone(), "Ser på det nå.").await;
    assert!(
        in_queue(&queue(&bjorn).await).is_none(),
        "Kari answered for the byrå"
    );

    // Another byrå on the same company (a revisor) is not the client.
    regnmed_db::ensure_engagement(pool, other_firm, company, "revisjon")
        .await
        .unwrap();
    let (status, added) = call(
        &state,
        "POST",
        &format!("{group}/members"),
        &eva.token,
        Some(json!({"person_ids": [ola.id]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{added}");
    say(&ola, group.clone(), "Fikk dere bilagene?").await;
    assert!(
        in_queue(&queue(&bjorn).await).is_none(),
        "a revisor speaking is not the client waiting"
    );
    say(&eva, group.clone(), "Ja, alle.").await;
    let waits = in_queue(&queue(&bjorn).await).expect("the client spoke");
    assert_eq!(
        waits["waiting"], 1,
        "only the client's own message: {waits}"
    );

    // ---- The byrå's own room ----
    let create = |who: &Person, body: Value| {
        let (token, state) = (who.token.clone(), state.clone());
        async move { call(&state, "POST", "/chat/groups", &token, Some(body)).await }
    };
    let (status, _) = create(
        &bjorn,
        json!({"firm_id": firm, "name": "Internt", "person_ids": [kari.id, eva.id]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a client is never in it");
    let (status, _) = create(
        &bjorn,
        json!({"company_id": company, "firm_id": firm, "name": "Begge", "person_ids": [kari.id, per.id]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "one company or one byrå");
    let (status, _) = create(
        &eva,
        json!({"firm_id": firm, "name": "Inn", "person_ids": [bjorn.id, kari.id]}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "not the client's byrå to talk in"
    );
    let (status, made) = create(
        &kari,
        json!({"firm_id": firm, "name": "Internt", "person_ids": [bjorn.id, per.id]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let room_id = made["conversation_id"].as_str().unwrap().to_string();
    let room = format!("/chat/groups/{room_id}");
    say(&per, room.clone(), "Hvem tar Klienten AS i år?").await;
    let (status, seen) = call(&state, "GET", &room, &bjorn.token, None).await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    assert_eq!(seen["group"]["firm"], "Køen Regnskap AS");
    assert_eq!(seen["group"]["company_id"], Value::Null);
    assert_eq!(seen["attach_to"], json!([]), "no innboks in a byrå's room");
    let (status, _) = call(&state, "GET", &room, &eva.token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a client never sees it");
    let (_, listed) = call(&state, "GET", "/chat/groups", &bjorn.token, None).await;
    let row = listed["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["conversation_id"] == room_id.as_str())
        .expect("listed")
        .clone();
    assert_eq!(row["firm"], "Køen Regnskap AS");
    assert!(
        queue(&bjorn)
            .await
            .iter()
            .all(|i| i["conversation_id"] != room_id.as_str()),
        "the byrå's own talk is nobody waiting"
    );
    let (status, _) = call(
        &state,
        "POST",
        &format!("{room}/members"),
        &kari.token,
        Some(json!({"person_ids": [eva.id]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "nor added later");

    // Archiving: the creator or the byrå's admin, not any member.
    let (status, _) = call(&state, "POST", &format!("{room}/archive"), &per.token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &state,
        "POST",
        &format!("{room}/archive"),
        &bjorn.token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the byrå's admin");
}

/// The e-mail digest (docs/meldinger.md §14) is on until the person turns
/// it off, and it is theirs alone: the newest choice wins.
#[tokio::test]
async fn the_email_digest_is_each_persons_own_choice() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let tag = Uuid::new_v4().simple().to_string()[..6].to_string();
    let eva = person(&state, &idp, &format!("Eva {tag}")).await;
    let kari = person(&state, &idp, &format!("Kari {tag}")).await;
    let get = |who: &Person| {
        let (token, state) = (who.token.clone(), state.clone());
        async move {
            let (status, body) = call(&state, "GET", "/chat/settings", &token, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["email_digest"].clone()
        }
    };
    assert_eq!(get(&eva).await, true, "on until turned off");
    let (status, body) = call(
        &state,
        "PUT",
        "/chat/settings",
        &eva.token,
        Some(json!({"email_digest": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["email_digest"], false);
    assert_eq!(get(&eva).await, false);
    assert_eq!(get(&kari).await, true, "Eva's choice is hers alone");
    call(
        &state,
        "PUT",
        "/chat/settings",
        &eva.token,
        Some(json!({"email_digest": true})),
    )
    .await;
    assert_eq!(get(&eva).await, true, "the newest choice wins");
}
