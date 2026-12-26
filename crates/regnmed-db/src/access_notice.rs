//! E-mail to a company or firm when the platform gives anyone a membership in
//! it (docs/auth.md §8). The row is written in the membership's own
//! transaction, so one without a notice cannot exist;
//! `regnmed-mail::access_notice` sends it and records why when it could not.

use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub enum Target {
    Company(Uuid),
    Firm(Uuid),
}

pub(crate) async fn queue_in(
    tx: &mut Transaction<'_, Postgres>,
    target: Target,
    about_person_id: Uuid,
    subject: &str,
    body: &str,
) -> Result<()> {
    let (company, firm) = match target {
        Target::Company(id) => (Some(id), None),
        Target::Firm(id) => (None, Some(id)),
    };
    sqlx::query(
        "insert into access_notice (id, company_id, firm_id, about_person_id, subject, body)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::now_v7())
    .bind(company)
    .bind(firm)
    .bind(about_person_id)
    .bind(subject)
    .bind(body)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Pending {
    pub id: Uuid,
    /// The active admins, without the person the notice is about; else the
    /// company's own address. Empty: nobody to tell.
    pub recipients: Vec<String>,
    pub subject: String,
    pub body: String,
}

/// Unsent notices whose turn it is, the longest untried first. One that keeps
/// failing waits half its age between attempts, never more than an hour.
pub async fn pending(pool: &PgPool) -> Result<Vec<Pending>> {
    let rows = sqlx::query(
        "select n.id, n.subject, n.body,
                coalesce(
                    (select array_agg(distinct lower(btrim(p.email)))
                       from (select person_id from company_member
                              where company_id = n.company_id and active and role = 'admin'
                             union
                             select person_id from firm_member
                              where firm_id = n.firm_id and active and role = 'admin') a
                       join person p on p.id = a.person_id
                      where p.id <> n.about_person_id and p.kind = 'menneske'
                        and btrim(p.email) <> ''),
                    (select array[c.email] from company c
                      where c.id = n.company_id and btrim(c.email) <> ''),
                    '{}') as recipients
           from access_notice n
          where n.sent_at is null
            and (n.last_attempt_at is null
                 or now() - n.last_attempt_at
                    >= least((n.last_attempt_at - n.created_at) / 2, interval '1 hour'))
          order by n.last_attempt_at nulls first, n.created_at
          limit 100",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Pending {
            id: r.get("id"),
            recipients: r.get("recipients"),
            subject: r.get("subject"),
            body: r.get("body"),
        })
        .collect())
}

pub async fn mark_sent(pool: &PgPool, id: Uuid, recipients: &[String]) -> Result<()> {
    sqlx::query(
        "update access_notice
            set sent_at = now(), last_attempt_at = now(), last_error = null, recipients = $2
          where id = $1 and sent_at is null",
    )
    .bind(id)
    .bind(recipients)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn mark_failed(pool: &PgPool, id: Uuid, error: &str) -> Result<()> {
    sqlx::query(
        "update access_notice set last_attempt_at = now(), last_error = $2
          where id = $1 and sent_at is null",
    )
    .bind(id)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

/// A notice as the platform console shows it.
#[derive(Debug, Clone)]
pub struct Unsent {
    pub company_id: Option<Uuid>,
    pub firm_id: Option<Uuid>,
    pub name: String,
    pub subject: String,
    pub created_at: DateTime<Utc>,
    pub last_error: Option<String>,
}

pub async fn unsent(pool: &PgPool) -> Result<Vec<Unsent>> {
    let rows = sqlx::query(
        "select n.company_id, n.firm_id, coalesce(c.name, f.name) as name, n.subject,
                n.created_at, n.last_error
           from access_notice n
           left join company c on c.id = n.company_id
           left join firm f on f.id = n.firm_id
          where n.sent_at is null
          order by n.created_at desc limit 100",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Unsent {
            company_id: r.get("company_id"),
            firm_id: r.get("firm_id"),
            name: r.get("name"),
            subject: r.get("subject"),
            created_at: r.get("created_at"),
            last_error: r.get("last_error"),
        })
        .collect())
}
