//! Support access (docs/auth.md §8): BogenTech staff in ONE company's
//! accounts, opened by themselves with a reason, for at most 24 hours.
//!
//! Not a membership: `tenancy.rs` never sees it. `regnmed-api::access` asks
//! [`active_for`] on every request, so expiry, the customer ending it and a
//! revoked platform role all take effect on the next one.

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, Utc};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::access_notice::{self, Target};
use crate::terms;

/// An access that works right now.
#[derive(Debug, Clone)]
pub struct Active {
    pub id: Uuid,
    pub company_id: Uuid,
    pub company_name: String,
    pub orgnumber: String,
    pub org_form: Option<String>,
    pub person_name: String,
    pub expires_at: DateTime<Utc>,
    pub changes: bool,
    pub payroll: bool,
}

/// `a` works now: not expired, not ended, and its holder still has the
/// platform role it was opened with. A role granted again later opens nothing.
const WORKS: &str = "a.expires_at > now()
    and not exists (select 1 from support_access_event e
                     where e.support_access_id = a.id and e.kind = 'ended')
    and exists (select 1 from platform_member m
                 where m.person_id = a.person_id and m.created_at <= a.created_at
                   and m.valid_from <= current_date and current_date < m.valid_to)";

async fn active_where(pool: &PgPool, condition: &str, ids: &[Uuid]) -> Result<Vec<Active>> {
    // `condition` is one of the literals below — never caller input.
    let sql = format!(
        "select a.id, a.company_id, c.name, c.orgnr, c.orgform, a.expires_at,
                coalesce(p.name, p.oidc_sub) as person_name,
                exists (select 1 from support_access_event e
                         where e.support_access_id = a.id and e.kind = 'changes') as changes,
                exists (select 1 from support_access_event e
                         where e.support_access_id = a.id and e.kind = 'payroll') as payroll
           from support_access a
           join company c on c.id = a.company_id
           join person p on p.id = a.person_id
          where {condition} and {WORKS}
          order by a.created_at desc"
    );
    Ok(sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(ids)
        .fetch_all(pool)
        .await?
        .iter()
        .map(|r| Active {
            id: r.get("id"),
            company_id: r.get("company_id"),
            company_name: r.get("name"),
            orgnumber: r.get("orgnr"),
            org_form: r.get("orgform"),
            person_name: r.get("person_name"),
            expires_at: r.get("expires_at"),
            changes: r.get("changes"),
            payroll: r.get("payroll"),
        })
        .collect())
}

/// The person's working accesses, across companies.
pub async fn active_for(pool: &PgPool, person_id: Uuid) -> Result<Vec<Active>> {
    active_where(pool, "a.person_id = any($1)", &[person_id]).await
}

/// Who from support is in these companies right now.
pub async fn active_in(pool: &PgPool, company_ids: &[Uuid]) -> Result<Vec<Active>> {
    active_where(pool, "a.company_id = any($1)", company_ids).await
}

/// One request made with the access. The caller must refuse the request if
/// this fails: unlogged support access must not happen.
pub async fn log(pool: &PgPool, id: Uuid, method: &str, path: &str) -> Result<()> {
    sqlx::query(
        "insert into support_access_log (id, support_access_id, method, path)
         values ($1, $2, $3, $4)",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(method)
    .bind(path)
    .execute(pool)
    .await?;
    Ok(())
}

/// Opens the access, or says why not.
pub async fn open(pool: &PgPool, company_id: Uuid, person_id: Uuid, reason: &str) -> Result<Uuid> {
    open_since(
        pool,
        company_id,
        person_id,
        reason,
        terms::SUPPORT_ACCESS_SINCE,
    )
    .await
}

/// [`open`] with the terms date given, for the tests: no terms allow support
/// access yet, and nothing outside a test may say otherwise.
#[doc(hidden)]
pub async fn open_since(
    pool: &PgPool,
    company_id: Uuid,
    person_id: Uuid,
    reason: &str,
    since: Option<&str>,
) -> Result<Uuid> {
    let reason = reason.trim();
    ensure!(
        !reason.is_empty(),
        "skriv hvorfor du trenger tilgang — kunden får lese det"
    );
    ensure!(
        crate::active_platform_role(pool, person_id)
            .await?
            .is_some(),
        "støttetilgang krever en aktiv plattformrolle"
    );
    ensure!(
        terms::allows_support_access(pool, company_id, since).await?,
        "selskapet har ikke godtatt kundevilkår som åpner for støttetilgang — \
         be kunden invitere deg"
    );
    ensure!(
        !crate::company_access_for_person(pool, person_id)
            .await?
            .iter()
            .any(|a| a.company_id == company_id),
        "du har allerede vanlig tilgang til selskapet"
    );
    let mut tx = pool.begin().await?;
    // One at a time, or ending "the" access would leave a second one open.
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('support_access:' || $1 || $2, 0))")
        .bind(company_id.to_string())
        .bind(person_id.to_string())
        .execute(&mut *tx)
        .await?;
    let open: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select exists (select 1 from support_access a
                         where a.company_id = $1 and a.person_id = $2 and {WORKS})"
    )))
    .bind(company_id)
    .bind(person_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(!open, "du har allerede en åpen støttetilgang til selskapet");
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into support_access (id, company_id, person_id, reason, expires_at)
         values ($1, $2, $3, $4, now() + interval '24 hours')",
    )
    .bind(id)
    .bind(company_id)
    .bind(person_id)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    notify(
        &mut tx,
        id,
        "BogenTech har åpnet støttetilgang",
        "har åpnet støttetilgang til regnskapet. Tilgangen er lesing, uten lønn.",
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Turns on changes or payroll, on the word of someone at the customer.
pub async fn extend(
    pool: &PgPool,
    company_id: Uuid,
    id: Uuid,
    person_id: Uuid,
    kind: &str,
    customer_contact: &str,
    customer_asked_at: DateTime<Utc>,
) -> Result<()> {
    let what = match kind {
        "changes" => "å gjøre endringer",
        "payroll" => "å se lønn",
        _ => anyhow::bail!("ukjent utvidelse «{kind}» — gyldige er changes og payroll"),
    };
    let contact = customer_contact.trim();
    ensure!(!contact.is_empty(), "skriv hvem hos kunden som ba om det");
    // A minute's slack for a clock that runs ahead of ours.
    ensure!(
        customer_asked_at <= Utc::now() + Duration::minutes(1),
        "tidspunktet kunden ba om det, kan ikke ligge i framtiden"
    );
    let mut tx = pool.begin().await?;
    // Only one's own, and only while it works.
    let works: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select exists (select 1 from support_access a
                         where a.id = $1 and a.company_id = $2 and a.person_id = $3 and {WORKS})"
    )))
    .bind(id)
    .bind(company_id)
    .bind(person_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(works, "du har ingen åpen støttetilgang å utvide her");
    let new = sqlx::query(
        "insert into support_access_event
             (support_access_id, kind, person_id, customer_contact, customer_asked_at)
         values ($1, $2, $3, $4, $5) on conflict do nothing",
    )
    .bind(id)
    .bind(kind)
    .bind(person_id)
    .bind(contact)
    .bind(customer_asked_at)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    ensure!(new, "det er allerede slått på");
    let asked = oslo(&mut tx, customer_asked_at).await?;
    notify(
        &mut tx,
        id,
        "BogenTech har utvidet støttetilgangen",
        &format!(
            "har utvidet støttetilgangen til {what}. Registrert at {contact} hos dere ba om det \
             {asked}."
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Ends an access. Either side may; ending an ended one changes nothing.
pub async fn end(pool: &PgPool, company_id: Uuid, id: Uuid, person_id: Uuid) -> Result<()> {
    let found: bool = sqlx::query_scalar(
        "select exists (select 1 from support_access where id = $1 and company_id = $2)",
    )
    .bind(id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    ensure!(found, "ukjent støttetilgang");
    sqlx::query(
        "insert into support_access_event (support_access_id, kind, person_id)
         values ($1, 'ended', $2) on conflict do nothing",
    )
    .bind(id)
    .bind(person_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// "27.12.2026 kl. 14.05", in Norwegian time.
async fn oslo(tx: &mut Transaction<'_, Postgres>, t: DateTime<Utc>) -> Result<String> {
    Ok(sqlx::query_scalar(
        "select to_char($1::timestamptz at time zone 'Europe/Oslo', 'DD.MM.YYYY \"kl.\" HH24.MI')",
    )
    .bind(t)
    .fetch_one(&mut **tx)
    .await?)
}

/// Queues the e-mail that tells the company, in the caller's transaction.
async fn notify(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    subject: &str,
    what: &str,
) -> Result<()> {
    let r = sqlx::query(
        "select a.company_id, a.person_id, a.reason, a.expires_at, c.name,
                coalesce(p.name, p.oidc_sub) as person_name
           from support_access a
           join company c on c.id = a.company_id
           join person p on p.id = a.person_id
          where a.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .context("no such support access")?;
    let company: String = r.get("name");
    let until = oslo(tx, r.get("expires_at")).await?;
    let body = format!(
        "Hei,\n\n\
         {} i BogenTech {what}\n\n\
         Selskap: {company}\n\
         Begrunnelse: {}\n\
         Tilgangen slutter av seg selv {until}.\n\n\
         En administrator kan avslutte den når som helst, og se alt som blir gjort, i regnmed \
         under Administrasjon → Brukere og roller.\n\n\
         Hilsen\nregnmed (BogenTech AS)\n",
        r.get::<String, _>("person_name"),
        r.get::<String, _>("reason"),
    );
    access_notice::queue_in(
        tx,
        Target::Company(r.get("company_id")),
        r.get("person_id"),
        &format!("{subject}: {company}"),
        &body,
    )
    .await
}

/// One access as the customer and the console see it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub id: Uuid,
    pub person_id: Uuid,
    pub person_name: String,
    pub reason: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub active: bool,
    /// kind, who, customer contact, when they asked, when recorded.
    pub events: serde_json::Value,
    /// The newest requests, at most 200.
    pub requests: serde_json::Value,
    pub request_count: i64,
}

/// Every support access the company has had, newest first.
pub async fn list(pool: &PgPool, company_id: Uuid) -> Result<Vec<Entry>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select a.id, a.person_id, coalesce(p.name, p.oidc_sub) as person_name, a.reason,
                a.created_at, a.expires_at, ({WORKS}) as active,
                (select coalesce(jsonb_agg(jsonb_build_object(
                            'kind', e.kind, 'by', coalesce(q.name, q.oidc_sub),
                            'customer_contact', e.customer_contact,
                            'customer_asked_at', e.customer_asked_at,
                            'at', e.created_at) order by e.created_at), '[]')
                   from support_access_event e join person q on q.id = e.person_id
                  where e.support_access_id = a.id) as events,
                (select coalesce(jsonb_agg(jsonb_build_object(
                            'method', l.method, 'path', l.path, 'at', l.created_at)
                            order by l.created_at desc), '[]')
                   from (select method, path, created_at from support_access_log
                          where support_access_id = a.id
                          order by created_at desc limit 200) l) as requests,
                (select count(*) from support_access_log
                  where support_access_id = a.id) as request_count
           from support_access a join person p on p.id = a.person_id
          where a.company_id = $1
          order by a.created_at desc
          limit 50"
    )))
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Entry {
            id: r.get("id"),
            person_id: r.get("person_id"),
            person_name: r.get("person_name"),
            reason: r.get("reason"),
            created_at: r.get("created_at"),
            expires_at: r.get("expires_at"),
            active: r.get("active"),
            events: r.get("events"),
            requests: r.get("requests"),
            request_count: r.get("request_count"),
        })
        .collect())
}
