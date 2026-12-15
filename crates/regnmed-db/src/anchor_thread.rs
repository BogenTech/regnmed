//! Threads anchored on a document (#96, docs/meldinger.md §10, migration
//! 0139): «hva er dette bilaget?» asked next to the bilag.
//!
//! A thread is a company's, tied to one anchor (an inbox document, a
//! voucher, an invoice or an expense). WHO may read it is the API's
//! business -- whoever may read the anchor; this module only stores and
//! counts. Messages are insert-only; only the read marks move.

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// The anchors a thread can hang on, and the table each one lives in.
pub fn anchor_table(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "inbox" => "inbox_document",
        "voucher" => "voucher",
        "invoice" => "invoice",
        "expense" => "expense",
        _ => return None,
    })
}

/// Whether the anchor exists in this company.
pub async fn anchor_exists(pool: &PgPool, company: Uuid, kind: &str, anchor: Uuid) -> Result<bool> {
    let Some(table) = anchor_table(kind) else {
        return Ok(false);
    };
    // `table` comes from the fixed list above, never from the caller.
    let sql = format!("select exists (select 1 from {table} where id = $1 and company_id = $2)");
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(anchor)
        .bind(company)
        .fetch_one(pool)
        .await?)
}

#[derive(Debug, sqlx::FromRow)]
pub struct ThreadMessage {
    pub id: Uuid,
    pub author_person_id: Uuid,
    pub author_name: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

/// The whole thread, oldest first.
// shortcut: no paging, a thread on one bilag is a handful of messages;
// page like the chat (cursor on created_at, id) if threads grow long.
pub async fn thread(
    pool: &PgPool,
    company: Uuid,
    kind: &str,
    anchor: Uuid,
) -> Result<Vec<ThreadMessage>> {
    Ok(sqlx::query_as(
        "select id, author_person_id, author_name, body, created_at from anchor_message
         where company_id = $1 and anchor_kind = $2 and anchor_id = $3
         order by created_at, id",
    )
    .bind(company)
    .bind(kind)
    .bind(anchor)
    .fetch_all(pool)
    .await?)
}

/// Says something in the thread. The author has read what they answered.
pub async fn post(
    pool: &PgPool,
    company: Uuid,
    kind: &str,
    anchor: Uuid,
    author: Uuid,
    author_name: &str,
    body: &str,
) -> Result<Uuid> {
    let body = body.trim();
    ensure!(!body.is_empty(), "meldingen er tom");
    ensure!(
        body.chars().count() <= 8000,
        "meldingen er for lang (høyst 8000 tegn)"
    );
    let id = Uuid::now_v7();
    let mut tx = pool.begin().await?;
    let at: DateTime<Utc> = sqlx::query_scalar(
        "insert into anchor_message (id, company_id, anchor_kind, anchor_id, author_person_id, author_name, body)
         values ($1, $2, $3, $4, $5, $6, $7) returning created_at",
    )
    .bind(id)
    .bind(company)
    .bind(kind)
    .bind(anchor)
    .bind(author)
    .bind(author_name)
    .bind(body)
    .fetch_one(&mut *tx)
    .await?;
    mark_read_in(&mut tx, author, company, kind, anchor, at).await?;
    tx.commit().await?;
    Ok(id)
}

/// Moves the person's read mark forward, never back.
pub async fn mark_read(
    pool: &PgPool,
    person: Uuid,
    company: Uuid,
    kind: &str,
    anchor: Uuid,
    until: DateTime<Utc>,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    mark_read_in(&mut tx, person, company, kind, anchor, until).await?;
    tx.commit().await?;
    Ok(())
}

async fn mark_read_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    person: Uuid,
    company: Uuid,
    kind: &str,
    anchor: Uuid,
    until: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "insert into anchor_read (person_id, company_id, anchor_kind, anchor_id, read_until)
         values ($1, $2, $3, $4, $5)
         on conflict (person_id, company_id, anchor_kind, anchor_id)
         do update set read_until = greatest(anchor_read.read_until, excluded.read_until)",
    )
    .bind(person)
    .bind(company)
    .bind(kind)
    .bind(anchor)
    .bind(until)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The count shown on each anchor in a list.
#[derive(Debug, sqlx::FromRow)]
pub struct ThreadSummary {
    pub anchor_id: Uuid,
    pub messages: i64,
    /// Said by others since the caller last read the thread.
    pub unread: i64,
    pub last_at: DateTime<Utc>,
}

/// Every thread of one kind in the company. `own_expenses_of` limits
/// expense threads to that person's own claims (UTLEGG_LES_EGNE alone).
pub async fn summaries(
    pool: &PgPool,
    company: Uuid,
    kind: &str,
    me: Uuid,
    own_expenses_of: Option<Uuid>,
) -> Result<Vec<ThreadSummary>> {
    Ok(sqlx::query_as(
        "select m.anchor_id, count(*) as messages,
                count(*) filter (where m.author_person_id <> $3
                                   and (r.read_until is null or m.created_at > r.read_until)) as unread,
                max(m.created_at) as last_at
         from anchor_message m
         left join anchor_read r on r.person_id = $3 and r.company_id = m.company_id
              and r.anchor_kind = m.anchor_kind and r.anchor_id = m.anchor_id
         where m.company_id = $1 and m.anchor_kind = $2
           and ($4::uuid is null or exists (
                 select 1 from expense e where e.id = m.anchor_id
                    and (e.person_id = $4 or e.registered_by_person = $4)))
         group by m.anchor_id",
    )
    .bind(company)
    .bind(kind)
    .bind(me)
    .bind(own_expenses_of)
    .fetch_all(pool)
    .await?)
}

/// The threads a person takes part in -- has written in, or whose
/// expense it is -- per (company, kind, anchor).
const MINE: &str = "
    select m.company_id, m.anchor_kind, m.anchor_id from anchor_message m
    where m.author_person_id = $1
    union
    select e.company_id, m.anchor_kind, m.anchor_id from expense e
    join anchor_message m on m.company_id = e.company_id
         and m.anchor_kind = 'expense' and m.anchor_id = e.id
    where e.person_id = $1
    union
    select e.company_id, m.anchor_kind, m.anchor_id from expense e
    join anchor_message m on m.company_id = e.company_id
         and m.anchor_kind = 'expense' and m.anchor_id = e.id
    where e.registered_by_person = $1";

/// A thread with news for the person, for the bell.
#[derive(Debug, sqlx::FromRow)]
pub struct Waiting {
    pub company_id: Uuid,
    pub company_name: String,
    pub anchor_kind: String,
    pub anchor_id: Uuid,
    pub unread: i64,
    pub last_author: String,
    pub last_body: String,
    pub last_at: DateTime<Utc>,
}

/// The threads the person takes part in that have something unread.
/// Access is the caller's to check: a thread in a company the person has
/// left still shows up here.
pub async fn waiting(pool: &PgPool, me: Uuid) -> Result<Vec<Waiting>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "with mine as ({MINE})
         select t.company_id, c.name as company_name, t.anchor_kind, t.anchor_id,
                u.unread, l.author_name as last_author, l.body as last_body, l.created_at as last_at
         from mine t
         join company c on c.id = t.company_id
         left join anchor_read r on r.person_id = $1 and r.company_id = t.company_id
              and r.anchor_kind = t.anchor_kind and r.anchor_id = t.anchor_id
         cross join lateral (
             select count(*) as unread from anchor_message m
             where m.company_id = t.company_id and m.anchor_kind = t.anchor_kind
               and m.anchor_id = t.anchor_id and m.author_person_id <> $1
               and (r.read_until is null or m.created_at > r.read_until)
         ) u
         cross join lateral (
             select author_name, body, created_at from anchor_message m
             where m.company_id = t.company_id and m.anchor_kind = t.anchor_kind
               and m.anchor_id = t.anchor_id
             order by created_at desc, id desc limit 1
         ) l
         where u.unread > 0
         order by l.created_at desc"
    )))
    .bind(me)
    .fetch_all(pool)
    .await?)
}

/// The bell's «Marker alle som lest» for the threads the person takes
/// part in.
pub async fn mark_all_read(pool: &PgPool, me: Uuid) -> Result<()> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "insert into anchor_read (person_id, company_id, anchor_kind, anchor_id, read_until)
         select $1, company_id, anchor_kind, anchor_id, clock_timestamp() from ({MINE}) t
         on conflict (person_id, company_id, anchor_kind, anchor_id)
         do update set read_until = greatest(anchor_read.read_until, excluded.read_until)"
    )))
    .bind(me)
    .execute(pool)
    .await?;
    Ok(())
}
