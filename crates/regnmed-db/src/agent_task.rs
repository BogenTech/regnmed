//! Oppgaver til en agent (docs/agent.md, #103).
//!
//! An agent that holds a role (#101) and has tools (#102) still needs to
//! be TOLD what to do, in a way the owner can point at afterwards. That
//! is this: an immutable order plus an insert-only trail of what came
//! back.
//!
//! The status is COMPUTED from the newest event, never stored — the same
//! rule as abonnement status and every balance in this system. No event
//! means `ny`.

use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// Terminal statuses: the trigger in migration 0064 refuses a further
/// event, so an answer cannot be quietly withdrawn.
pub const AVSLUTTET: [&str; 2] = ["utfort", "avvist"];

#[derive(Debug, Clone)]
pub struct Task {
    pub id: Uuid,
    pub integration_id: Option<Uuid>,
    /// The agent the task is addressed to; None = any agent with access.
    pub agent: Option<String>,
    pub message: String,
    pub deadline: Option<NaiveDate>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    /// Newest event's status, or "ny" when nothing has happened.
    pub status: String,
    pub last_note: Option<String>,
    pub last_by: Option<String>,
    pub last_timestamp: Option<DateTime<Utc>>,
    /// The message as it was written in Meldinger, when the task came
    /// from a conversation: `message` is then the order the agent got,
    /// wrapped with context. None for a task given over the API.
    pub chat_text: Option<String>,
}

/// Records an order. The content is immutable once given (0064): an
/// amended task is a NEW task, or nobody can see afterwards what the
/// agent was actually asked to do.
pub async fn create_task(
    pool: &PgPool,
    company_id: Uuid,
    integration_id: Option<Uuid>,
    message: &str,
    deadline: Option<NaiveDate>,
    created_by: &str,
    created_by_person: Option<Uuid>,
) -> Result<Uuid> {
    let message = message.trim();
    ensure!(!message.is_empty(), "oppgaven trenger en melding");
    if let Some(id) = integration_id {
        // A task addressed to an integration that has no access to this
        // company would sit unanswerable forever.
        let has_access: bool = sqlx::query_scalar(
            "select exists (
                 select 1 from integration_grant
                 where integration_id = $1 and company_id = $2
                   and valid_from <= current_date
                   and (valid_to is null or valid_to > current_date))",
        )
        .bind(id)
        .bind(company_id)
        .fetch_one(pool)
        .await?;
        ensure!(
            has_access,
            "integrasjonen har ingen aktiv tilgang til selskapet"
        );
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into agent_oppgave
             (id, company_id, integration_id, melding, frist, opprettet_av,
              created_by_person)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(company_id)
    .bind(integration_id)
    .bind(message)
    .bind(deadline)
    .bind(created_by)
    .bind(created_by_person)
    .execute(pool)
    .await?;
    Ok(id)
}

/// The mail that tells the person who gave a task that the agent asked
/// a question, or None when there is nobody to tell: a task with no
/// recorded person (given before 0092), a person with no address or no
/// access to the company any more, or a
/// task that started in a chat conversation -- there the question is
/// already in the conversation, with its unread badge, and a mail per
/// question would be noise.
pub async fn question_email(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    question: &str,
    portal_base: Option<&str>,
) -> Result<Option<crate::EmailPayload>> {
    let row = sqlx::query(
        "select p.id as person_id, p.email, o.melding, i.navn as agent, c.name as company
         from agent_oppgave o
         join person p on p.id = o.created_by_person
         join company c on c.id = o.company_id
         left join integration i on i.id = o.integration_id
         where o.id = $1 and o.company_id = $2
           and not exists (select 1 from chat_message m where m.task_id = o.id)",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    // The mail carries the task and the question -- company data -- so
    // someone who has since lost access to the company is not told.
    // shortcut: any access counts, not INTEGRASJON_LES specifically (the
    // role-to-right table lives in regnmed-api); upgrade if a narrow role
    // ever gives tasks.
    if crate::company_roles(pool, row.get("person_id"), company_id)
        .await?
        .is_empty()
    {
        return Ok(None);
    }
    let Some(to) = row
        .get::<Option<String>, _>("email")
        .filter(|e| !e.trim().is_empty())
    else {
        return Ok(None);
    };
    let agent: String = row
        .get::<Option<String>, _>("agent")
        .unwrap_or_else(|| "Agenten".into());
    let company: String = row.get("company");
    let task: String = row.get("melding");
    let mut text = format!(
        "{agent} har et spørsmål om en oppgave i {company}, og venter på svar \
         før den gjør noe mer.\n\nOppgaven:\n{task}\n\nSpørsmålet:\n{}\n\n",
        question.trim()
    );
    match portal_base {
        Some(base) => text.push_str(&format!(
            "Oppgaven og spørsmålet står under Administrasjon → Oppdrag og integrasjoner:\n\
             {}/#/c/{company_id}/admin/oppdrag\n",
            base.trim_end_matches('/')
        )),
        None => text.push_str(
            "Oppgaven og spørsmålet står under Administrasjon → Oppdrag og integrasjoner i regnmed.\n",
        ),
    }
    Ok(Some(crate::EmailPayload {
        to,
        subject: format!("{agent} har et spørsmål — {company}"),
        text,
        reply_to: None,
        attachment: None,
        invoice_id: None,
        reminder_id: None,
        invitation_id: None,
    }))
}

const SELECT: &str = "select o.id, o.integration_id, i.navn as agent, o.melding, o.frist,
                             o.opprettet_av, o.created_at,
                             h.status, h.notat as siste_notat, h.av as siste_av,
                             h.created_at as siste_tidspunkt,
                             (select m.body from chat_message m where m.task_id = o.id
                              order by m.created_at, m.id limit 1) as chat_text
                      from agent_oppgave o
                      left join integration i on i.id = o.integration_id
                      left join lateral (
                          select status, notat, av, created_at
                          from agent_oppgave_hendelse e
                          where e.oppgave_id = o.id
                          order by e.created_at desc, e.id desc limit 1
                      ) h on true";

fn from_row(r: &sqlx::postgres::PgRow) -> Task {
    Task {
        id: r.get("id"),
        integration_id: r.get("integration_id"),
        agent: r.get("agent"),
        message: r.get("melding"),
        deadline: r.get("frist"),
        created_by: r.get("opprettet_av"),
        created_at: r.get("created_at"),
        status: r
            .get::<Option<String>, _>("status")
            .unwrap_or_else(|| "ny".to_string()),
        last_note: r.get("siste_notat"),
        last_by: r.get("siste_av"),
        last_timestamp: r.get("siste_tidspunkt"),
        chat_text: r.get("chat_text"),
    }
}

/// The company's tasks, newest first.
///
/// `for_integration` narrows to what ONE agent should work on: tasks
/// addressed to it, plus the unaddressed ones. An agent must not see
/// another agent's orders — it would act on them.
pub async fn list_oppgaver(
    pool: &PgPool,
    company_id: Uuid,
    for_integration: Option<Uuid>,
    only_open: bool,
) -> Result<Vec<Task>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SELECT} where o.company_id = $1
           and ($2::uuid is null or o.integration_id is null or o.integration_id = $2)
           and (not $3 or coalesce(h.status, 'ny') not in ('utfort', 'avvist'))
         order by o.created_at desc limit 200"
    )))
    .bind(company_id)
    .bind(for_integration)
    .bind(only_open)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(from_row).collect())
}

pub async fn fetch_task(pool: &PgPool, company_id: Uuid, id: Uuid) -> Result<Option<Task>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SELECT} where o.company_id = $1 and o.id = $2"
    )))
    .bind(company_id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.as_ref().map(from_row))
}

#[derive(Debug, Clone)]
pub struct Hendelse {
    pub status: String,
    pub note: Option<String>,
    pub by: String,
    pub created_at: DateTime<Utc>,
}

pub async fn history(pool: &PgPool, company_id: Uuid, id: Uuid) -> Result<Vec<Hendelse>> {
    let rows = sqlx::query(
        "select e.status, e.notat, e.av, e.created_at
         from agent_oppgave_hendelse e
         join agent_oppgave o on o.id = e.oppgave_id
         where o.company_id = $1 and o.id = $2
         order by e.created_at, e.id",
    )
    .bind(company_id)
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Hendelse {
            status: r.get("status"),
            note: r.get("notat"),
            by: r.get("av"),
            created_at: r.get("created_at"),
        })
        .collect())
}

/// Appends an event. Terminality and "a note is required unless the
/// status is pagar/utfort" are both enforced in the database (0064); the
/// error that comes back says what to do.
///
/// A task that came from a conversation gets its answer posted back into
/// it (`chat::mirror_task_answer`); the returned announcement is that
/// message, for the caller to ring. `speaker` is the integration giving
/// the answer, `None` for a human: only the agent itself speaks in the
/// conversation.
pub async fn answer(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    status: &str,
    note: Option<&str>,
    by: &str,
    speaker: Option<Uuid>,
) -> Result<Option<crate::chat::Announcement>> {
    ensure!(
        matches!(status, "pagar" | "sporsmal" | "utfort" | "avvist"),
        "ukjent status «{status}» — bruk pagar, sporsmal, utfort eller avvist"
    );
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    ensure!(
        matches!(status, "pagar" | "utfort") || note.is_some(),
        "«{status}» krever en begrunnelse"
    );
    let finnes: bool = sqlx::query_scalar(
        "select exists (select 1 from agent_oppgave where id = $1 and company_id = $2)",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    ensure!(finnes, "ingen slik oppgave");
    sqlx::query(
        "insert into agent_oppgave_hendelse (id, oppgave_id, status, notat, av)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(task_id)
    .bind(status)
    .bind(note)
    .bind(by)
    .execute(pool)
    .await?;
    // The answer is recorded; failing to echo it into the room must not
    // turn a recorded answer into an error the agent then retries.
    let Some(speaker) = speaker else {
        return Ok(None);
    };
    match crate::chat::mirror_task_answer(pool, task_id, status, note, speaker).await {
        Ok(posted) => Ok(posted),
        Err(error) => {
            eprintln!("could not post the answer to {task_id} into the chat: {error:#}");
            Ok(None)
        }
    }
}

/// How long a claim is honoured before another worker may take over.
///
/// It has to outlast the slowest honest run: twelve turns against a slow
/// provider, each with tool calls. Too short and two workers post the
/// same voucher; too long and a crashed worker's task sits idle. Fifteen
/// minutes is comfortably past the worker's own deadline, so a task is
/// only ever re-claimed after the first attempt is genuinely gone.
pub const CLAIM_TTL_MINUTES: i64 = 15;

/// Takes the lease on a task, or returns false if somebody else holds a
/// live one (docs/agent.md §8.7).
///
/// ONE statement, so no two workers can both conclude they won: the
/// insert either creates the row or collides, and the `do update` only
/// fires for a claim old enough to be considered abandoned. `returning`
/// is empty when the conflicting row was still fresh.
pub async fn claim_task(pool: &PgPool, task_id: Uuid, worker: &str) -> Result<bool> {
    let tatt: Option<Uuid> = sqlx::query_scalar(
        "insert into agent_task_claim (oppgave_id, worker)
         values ($1, $2)
         on conflict (oppgave_id) do update
            set worker = excluded.worker, claimed_at = now()
          where agent_task_claim.claimed_at < now() - ($3 || ' minutes')::interval
         returning oppgave_id",
    )
    .bind(task_id)
    .bind(worker)
    .bind(CLAIM_TTL_MINUTES.to_string())
    .fetch_optional(pool)
    .await?;
    Ok(tatt.is_some())
}

/// Releases the lease. Called whatever the outcome — the trail of what
/// happened lives in the hendelser, not here.
pub async fn release_task(pool: &PgPool, task_id: Uuid) -> Result<()> {
    sqlx::query("delete from agent_task_claim where oppgave_id = $1")
        .bind(task_id)
        .execute(pool)
        .await?;
    Ok(())
}
