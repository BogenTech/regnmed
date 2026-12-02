//! Frister fetched from Skatteetaten (docs/frister.md, migration 0118):
//! the company's upcoming and overdue deadlines, as Skatteetaten has them.
//!
//! Each fetch is recorded BEFORE the calls and its outcome after, so the
//! terms' §7.1 register shows every request. The answers are stored
//! verbatim and read when shown.

use anyhow::{Result, bail, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use regnmed_gov::contractor_payments::CallRefused;
use regnmed_gov::deadlines::{Deadline, Deadlines, parse};
use serde_json::Value;
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub struct Rail {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: regnmed_gov::deadlines::DeadlinesClient,
}

impl Rail {
    /// None without MASKINPORTEN_CLIENT_ID: the rail is off, not broken.
    pub fn from_env() -> Result<Option<Self>> {
        if std::env::var("MASKINPORTEN_CLIENT_ID").is_err() {
            return Ok(None);
        }
        let mut config = regnmed_gov::maskinporten::MaskinportenConfig::from_env()?;
        config.scopes = regnmed_gov::deadlines::SCOPES.into();
        Ok(Some(Self {
            tokens: regnmed_gov::maskinporten::TokenProvider::new(config),
            client: regnmed_gov::deadlines::DeadlinesClient::from_env(),
        }))
    }
}

/// What regnmed holds: the newest successful fetch, and the newest
/// attempt when that one failed after it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub fetched_at: Option<DateTime<Utc>>,
    pub upcoming: Vec<Deadline>,
    pub overdue: Vec<Deadline>,
    /// Sources Skatteetaten could not answer for in that fetch.
    pub failed_sources: Vec<String>,
    /// A failure newer than the newest success: when, and why.
    pub last_failure: Option<(DateTime<Utc>, String)>,
}

/// Fetches both lists and stores them. Called by the portal and by the
/// daily job; the terms are checked here so neither can skip them.
pub async fn fetch(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    by: &str,
    acting: crate::altinn_agent::Acting,
) -> Result<View> {
    ensure!(
        crate::terms::may_file(&crate::terms::acceptances(pool, company_id).await?),
        "selskapet har ikke godtatt gjeldende kundevilkår for kall mot myndighetene, så \
         fristene hentes ikke. En administrator godtar dem under Administrasjon → \
         Firmaopplysninger."
    );
    let (orgnumber, today): (String, NaiveDate) =
        sqlx::query_as("select orgnr, current_date from company where id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await?;
    let fetch_id = Uuid::now_v7();
    sqlx::query("insert into deadline_fetch (id, company_id, requested_by) values ($1, $2, $3)")
        .bind(fetch_id)
        .bind(company_id)
        .bind(by)
        .execute(pool)
        .await?;
    let route =
        crate::altinn_agent::route(pool, company_id, acting, "deadline_fetch", fetch_id).await?;
    let tokens = rail.tokens.via(&route);
    let answers = async {
        let upcoming = rail.client.upcoming(&tokens, &orgnumber, today).await?;
        let overdue = rail.client.overdue(&tokens, &orgnumber).await?;
        anyhow::Ok((upcoming, overdue))
    }
    .await;
    let (upcoming, overdue) = match answers {
        Ok(answers) => answers,
        Err(e) => {
            // Skatteetaten's own words when it refused; the error chain otherwise.
            let detail = match e.downcast_ref::<CallRefused>() {
                Some(r) => r.to_string(),
                None => format!("{e:#}"),
            };
            record(pool, fetch_id, None, Some(&detail)).await?;
            bail!("Skatteetaten ga ikke fristene: {detail}");
        }
    };
    if let Err(e) = parse(&upcoming, &orgnumber).and(parse(&overdue, &orgnumber)) {
        record(pool, fetch_id, Some((&upcoming, &overdue)), Some(&e)).await?;
        bail!("svaret fra Skatteetaten kunne ikke leses: {e}");
    }
    record(pool, fetch_id, Some((&upcoming, &overdue)), None).await?;
    view(pool, company_id).await
}

/// The outcome row. With `detail` it is a failure, keeping any answers as
/// evidence; without, a success.
async fn record(
    pool: &PgPool,
    fetch_id: Uuid,
    answers: Option<(&Value, &Value)>,
    detail: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "insert into deadline_fetch_outcome (fetch_id, ok, upcoming, overdue, detail)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(fetch_id)
    .bind(detail.is_none())
    .bind(answers.map(|a| a.0))
    .bind(answers.map(|a| a.1))
    .bind(detail)
    .execute(pool)
    .await?;
    Ok(())
}

/// The newest successful fetch, read, and a newer failure if any.
pub async fn view(pool: &PgPool, company_id: Uuid) -> Result<View> {
    // The newest of each kind; a failure counts only when it is newer.
    let rows = sqlx::query(
        "(select o.ok, o.upcoming, o.overdue, o.detail, o.created_at
          from deadline_fetch_outcome o join deadline_fetch f on f.id = o.fetch_id
          where f.company_id = $1 and o.ok order by o.created_at desc limit 1)
         union all
         (select o.ok, o.upcoming, o.overdue, o.detail, o.created_at
          from deadline_fetch_outcome o join deadline_fetch f on f.id = o.fetch_id
          where f.company_id = $1 and not o.ok order by o.created_at desc limit 1)
         order by ok desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    let mut view = View::default();
    for r in rows {
        let at: DateTime<Utc> = r.get("created_at");
        if !r.get::<bool, _>("ok") {
            if view.fetched_at.is_none_or(|ok| at > ok) {
                view.last_failure = Some((at, r.get("detail")));
            }
            continue;
        }
        let read = |column: &str| -> Deadlines {
            // Stored only once it was read, so it reads again.
            parse(&r.get::<Value, _>(column), &orgnumber).unwrap_or_default()
        };
        let (upcoming, overdue) = (read("upcoming"), read("overdue"));
        view.fetched_at = Some(at);
        view.upcoming = upcoming.items;
        view.overdue = overdue.items;
        view.failed_sources = upcoming.failed_sources;
        for s in overdue.failed_sources {
            if !view.failed_sources.contains(&s) {
                view.failed_sources.push(s);
            }
        }
    }
    Ok(view)
}
