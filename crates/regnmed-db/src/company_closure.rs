//! Closing a company (docs/personvern.md §5, #72, migration 0134).
//!
//! A closed company takes nothing new into its books. Reading, export and
//! the governance of the company work as before, exactly as when the
//! subscription is blocked. It can be opened again until its data is deleted
//! (`company_deletion`).

use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgPool, Row};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ClosureRow {
    pub closed: bool,
    pub note: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

/// Something outside the company's books that would go on after closing:
/// money charged, or documents sent to an inbox nobody empties. The user
/// stops it where it was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    Subscription,
    EhfReceiver,
}

impl Blocker {
    pub fn slug(self) -> &'static str {
        match self {
            Blocker::Subscription => "subscription",
            Blocker::EhfReceiver => "ehf_receiver",
        }
    }
    /// What the user must do first.
    pub fn description(self) -> &'static str {
        match self {
            Blocker::Subscription => {
                "Si opp abonnementet. Kortet trekkes ellers videre etter at selskapet er avsluttet."
            }
            Blocker::EhfReceiver => {
                "Slå av EHF-mottak. Leverandørene sender ellers fakturaer til en innboks ingen følger med på."
            }
        }
    }
}

pub async fn closed<'e>(db: impl sqlx::PgExecutor<'e>, company_id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("select company_closed($1)")
        .bind(company_id)
        .fetch_one(db)
        .await?)
}

/// Which of these companies are closed, and when each is deleted: None while
/// a paid period still runs.
pub async fn closed_among(pool: &PgPool, ids: &[Uuid]) -> Result<HashMap<Uuid, Option<NaiveDate>>> {
    let rows: Vec<(Uuid, Option<NaiveDate>)> = sqlx::query_as(
        "select company_id, deletes_on from company_termination where company_id = any($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Newest first.
pub async fn history(pool: &PgPool, company_id: Uuid) -> Result<Vec<ClosureRow>> {
    Ok(sqlx::query(
        "select closed, note, created_by, created_at from company_closure
         where company_id = $1 order by created_at desc, id desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| ClosureRow {
        closed: r.get("closed"),
        note: r.get("note"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
    })
    .collect())
}

pub async fn blockers<'e>(db: impl sqlx::PgExecutor<'e>, company_id: Uuid) -> Result<Vec<Blocker>> {
    let r = sqlx::query(
        "select exists(select 1 from abonnement_stripe
                        where company_id = $1 and canceled_at is null and cancel_at is null)
                    as subscription,
                coalesce((select is_receiver from peppol_sender where company_id = $1), false)
                 or coalesce((select receive from peppol_receiver_change where company_id = $1
                               order by created_at desc, id desc limit 1), false)
                    as ehf_receiver",
    )
    .bind(company_id)
    .fetch_one(db)
    .await?;
    Ok([
        (Blocker::Subscription, r.get::<bool, _>("subscription")),
        (Blocker::EhfReceiver, r.get("ehf_receiver")),
    ]
    .into_iter()
    .filter_map(|(b, there)| there.then_some(b))
    .collect())
}

/// Closes the company. In the same transaction the inbound mail address is
/// revoked and coverage that is invoiced by the month (by us, or through a
/// firm) ends at the turn of the month, so nobody is billed for a closed
/// company. Coverage paid by card ends when Stripe says the paid period has.
/// Bank connections end too; their provider and session are returned, for
/// the caller to tell the bank.
pub async fn close(
    pool: &PgPool,
    company_id: Uuid,
    note: &str,
    person_id: Uuid,
    by: &str,
    today: NaiveDate,
) -> Result<Vec<(String, String)>> {
    let mut tx = pool.begin().await?;
    lock(&mut tx, company_id).await?;
    ensure!(
        !closed(&mut *tx, company_id).await?,
        "selskapet er allerede avsluttet"
    );
    if let Some(first) = blockers(&mut *tx, company_id).await?.first() {
        anyhow::bail!(first.description());
    }
    insert(&mut tx, company_id, true, note, person_id, by).await?;
    sqlx::query(
        "update company_mail_inbox set active = false, revoked_at = now()
         where company_id = $1 and active",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
    let sessions: Vec<(String, Option<String>)> = sqlx::query_as(
        "update bank_connection set ended_at = now(), end_reason = 'selskapet er avsluttet'
         where company_id = $1 and ended_at is null returning provider, session_id",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await?;
    crate::firm_billing::release_in(
        &mut tx,
        company_id,
        None,
        crate::firm_billing::Release::Firm,
        today,
        by,
    )
    .await?;
    sqlx::query(
        "update abonnement set valid_to = greatest($2, valid_from + 1)
         where company_id = $1 and valid_to is null
           and not exists (select 1 from abonnement_stripe
                            where company_id = $1 and canceled_at is null)",
    )
    .bind(company_id)
    .bind(crate::firm_billing::next_first(today))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(sessions
        .into_iter()
        .filter_map(|(provider, session)| Some((provider, session?)))
        .collect())
}

/// Opens a closed company again. The mail address and the subscription do
/// not come back by themselves: a revoked address stays revoked.
pub async fn reopen(
    pool: &PgPool,
    company_id: Uuid,
    note: &str,
    person_id: Uuid,
    by: &str,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    lock(&mut tx, company_id).await?;
    ensure!(
        closed(&mut *tx, company_id).await?,
        "selskapet er ikke avsluttet"
    );
    insert(&mut tx, company_id, false, note, person_id, by).await?;
    tx.commit().await?;
    Ok(())
}

/// The company row first (what a firm's takeover of the subscription locks),
/// then the chain head (what every posting locks). `no key`, because a
/// posting holds the chain head when its foreign key asks for a share of the
/// company row: a plain `for update` would deadlock with it.
pub(crate) async fn lock(conn: &mut sqlx::PgConnection, company_id: Uuid) -> Result<()> {
    sqlx::query("select id from company where id = $1 for no key update")
        .bind(company_id)
        .fetch_optional(&mut *conn)
        .await?
        .context("ukjent selskap")?;
    sqlx::query("select last_seq from chain_head where company_id = $1 for update")
        .bind(company_id)
        .fetch_optional(conn)
        .await?;
    Ok(())
}

async fn insert(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    closed: bool,
    note: &str,
    person_id: Uuid,
    by: &str,
) -> Result<()> {
    ensure!(!note.trim().is_empty(), "oppgi en begrunnelse");
    sqlx::query(
        "insert into company_closure (id, company_id, closed, note, person_id, created_by,
                                      created_at)
         values ($1, $2, $3, $4, $5, $6, clock_timestamp())",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(closed)
    .bind(note.trim())
    .bind(person_id)
    .bind(by)
    .execute(conn)
    .await?;
    Ok(())
}
