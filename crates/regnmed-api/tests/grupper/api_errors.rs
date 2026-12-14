//! A refusal is the user's to read; a fault is ours (#63). Before this, a
//! dead database under a write answered 400 with raw sqlx text, so
//! monitoring that counts 5xx saw nothing.

use anyhow::Context;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use regnmed_api::auth::ApiError;

async fn answer(e: anyhow::Error) -> (StatusCode, String) {
    let response = ApiError::domain(e).into_response();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    (status, body["error"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn a_refusal_reaches_the_user_with_its_whole_reason() {
    let e = anyhow::anyhow!("kontoen finnes ikke").context("bokføringen feilet");
    assert_eq!(
        answer(e).await,
        (
            StatusCode::BAD_REQUEST,
            "bokføringen feilet: kontoen finnes ikke".into()
        )
    );
}

#[tokio::test]
async fn a_dead_database_is_our_fault_and_tells_nothing() {
    // Nothing listens on port 1; the pool is lazy, so the first query fails.
    let pool = sqlx::postgres::PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let ours = (
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal error".to_string(),
    );
    let id = uuid::Uuid::now_v7();
    let e = regnmed_db::list_accounts(&pool, id).await.err().unwrap();
    assert_eq!(answer(e).await, ours);
    // Words put on top of the fault do not turn it into a refusal.
    let e = regnmed_db::list_accounts(&pool, id)
        .await
        .context("timene kunne ikke lagres")
        .err()
        .unwrap();
    assert_eq!(answer(e).await, ours);
    // Nor does the document store's path and host reach the client.
    let e = anyhow::anyhow!("object store GET /bucket/key: unavailable")
        .context(regnmed_db::StoreFault)
        .context("attachment 1");
    assert_eq!(answer(e).await, ours);
}

#[tokio::test]
async fn a_rule_in_the_database_is_a_refusal_but_a_surprise_is_not() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set — skipping");
        return;
    };
    let pool = regnmed_db::connect(&url).await.unwrap();
    let run = async |sql: &'static str| -> anyhow::Error {
        sqlx::query(sql).execute(&pool).await.unwrap_err().into()
    };
    let rule = "do $$ begin raise exception 'perioden er låst'; end $$";
    let taken = "do $$ begin raise unique_violation using message = 'secret_index'; end $$";

    // A trigger's own words, without sqlx's «error returned from database».
    assert_eq!(
        answer(run(rule).await).await,
        (StatusCode::BAD_REQUEST, "perioden er låst".into())
    );
    assert_eq!(
        answer(run(rule).await.context("bokføringen feilet")).await,
        (
            StatusCode::BAD_REQUEST,
            "bokføringen feilet: perioden er låst".into()
        )
    );
    // A constraint the code foresaw answers in the code's words alone.
    assert_eq!(
        answer(run(taken).await.context("nummeret er i bruk")).await,
        (StatusCode::BAD_REQUEST, "nummeret er i bruk".into())
    );
    // A value only the database refused is the user's to fix, without the
    // constraint's name.
    let invalid = "do $$ begin raise check_violation using message = 'secret_check'; end $$";
    assert_eq!(
        answer(run(invalid).await).await,
        (
            StatusCode::BAD_REQUEST,
            "en av verdiene er ikke gyldig — se over feltene og prøv igjen".into()
        )
    );
    // A duplicate it did not foresee is a bug of ours.
    assert_eq!(
        answer(run(taken).await).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    // An id that leads nowhere is not found, not a server fault.
    let missing = sqlx::query("select 1 where false")
        .fetch_one(&pool)
        .await
        .unwrap_err();
    assert_eq!(answer(missing.into()).await.0, StatusCode::NOT_FOUND);
}

/// A handler that writes the mapping itself brings the fault back, and
/// nothing else would notice.
#[test]
fn no_handler_maps_a_domain_error_by_hand() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut by_hand = Vec::new();
    for file in std::fs::read_dir(src).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // Renders a borrowed core error that has never seen the database.
        if name == "share_register.rs" || path.is_dir() {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.contains("BadRequest(e.to_string())")
                || line.contains("BadRequest(format!(\"{e:#}\"))")
            {
                by_hand.push(format!("{name}:{}", n + 1));
            }
        }
    }
    assert!(
        by_hand.is_empty(),
        "use ApiError::domain instead: {by_hand:?}"
    );
}
