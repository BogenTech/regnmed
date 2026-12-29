//! The engagement (oppdrag) flow: directory of verified firms, requests,
//! decisions, lifecycle. Accepting a request opens an engagement — the
//! same first-class relationship the entire authorization model resolves
//! access through, so a fresh oppdrag takes effect on the accountant's
//! next request, no re-login.

use anyhow::{Context, Result, ensure};
use sqlx::{PgPool, Row};
use uuid::Uuid;

#[derive(Debug)]
pub struct DirectoryFirm {
    pub firm_id: Uuid,
    pub orgnumber: String,
    pub name: String,
    pub kind: String,
    pub client_count: i64,
}

/// The public directory: only firms with verified autorisasjon, with an
/// honest signal of size (active engagements).
pub async fn list_verified_firms(pool: &PgPool, kind: Option<&str>) -> Result<Vec<DirectoryFirm>> {
    let rows = sqlx::query(
        "select f.id, f.orgnr, f.name, f.kind,
                (select count(*) from engagement e
                 where e.firm_id = f.id and e.valid_to is null)::bigint as client_count
         from firm f
         where f.autorisasjon_verified_at is not null
           and ($1::text is null or f.kind = $1)
         order by f.name",
    )
    .bind(kind)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| DirectoryFirm {
            firm_id: r.get("id"),
            orgnumber: r.get("orgnr"),
            name: r.get("name"),
            kind: r.get("kind"),
            client_count: r.get("client_count"),
        })
        .collect())
}

pub async fn is_firm_member(pool: &PgPool, person_id: Uuid, firm_id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from firm_member
         where firm_id = $1 and person_id = $2 and active)",
    )
    .bind(firm_id)
    .bind(person_id)
    .fetch_one(pool)
    .await?)
}

#[derive(Debug)]
pub struct MyFirm {
    pub firm_id: Uuid,
    pub name: String,
    pub kind: String,
    pub verified: bool,
    pub pending_requests: i64,
    /// My own role in the firm — the portal shows member administration
    /// to admins only (the server enforces it regardless).
    pub role: String,
}

pub async fn my_firms(pool: &PgPool, person_id: Uuid) -> Result<Vec<MyFirm>> {
    let rows = sqlx::query(
        "select f.id, f.name, f.kind, (f.autorisasjon_verified_at is not null) as verified,
                (select count(*) from engagement_request r
                 where r.firm_id = f.id and r.status = 'pending')::bigint as pending_requests,
                m.role
         from firm f
         join firm_member m on m.firm_id = f.id and m.person_id = $1 and m.active
         order by f.name",
    )
    .bind(person_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| MyFirm {
            firm_id: r.get("id"),
            name: r.get("name"),
            kind: r.get("kind"),
            verified: r.get("verified"),
            pending_requests: r.get("pending_requests"),
            role: r.get("role"),
        })
        .collect())
}

/// The firm's kind, if the firm exists — an oppdrag's kind is always the
/// firm's: a revisor firm gives revisjon, a regnskapsfirma gives regnskap.
pub async fn firm_kind(pool: &PgPool, firm_id: Uuid) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("select kind from firm where id = $1")
        .bind(firm_id)
        .fetch_optional(pool)
        .await?)
}

/// A company asks a verified firm for an oppdrag covering `role` (#419).
/// The caller has checked the role against the firm's kind and the
/// company's roles; the table's constraints are the last line.
pub async fn request_engagement(
    pool: &PgPool,
    company_id: Uuid,
    firm_id: Uuid,
    role: &str,
    message: Option<&str>,
    requested_by: Uuid,
) -> Result<Uuid> {
    let firm = sqlx::query(
        "select kind, autorisasjon_verified_at is not null as verified from firm where id = $1",
    )
    .bind(firm_id)
    .fetch_optional(pool)
    .await?
    .context("Fant ikke byrået")?;
    ensure!(
        firm.get::<bool, _>("verified"),
        "Byråets autorisasjon er ikke verifisert hos Finanstilsynet"
    );
    let kind: String = firm.get("kind");

    let open: bool = sqlx::query_scalar(
        "select exists (select 1 from engagement
         where firm_id = $1 and company_id = $2 and kind = $3 and valid_to is null)",
    )
    .bind(firm_id)
    .bind(company_id)
    .bind(&kind)
    .fetch_one(pool)
    .await?;
    ensure!(
        !open,
        "Selskapet har allerede et aktivt oppdrag hos dette byrået"
    );

    let id = Uuid::now_v7();
    let inserted = sqlx::query(
        "insert into engagement_request (id, firm_id, company_id, kind, role, message, requested_by)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(firm_id)
    .bind(company_id)
    .bind(&kind)
    .bind(role)
    .bind(message)
    .bind(requested_by)
    .execute(pool)
    .await;
    // The partial unique index allows one pending request per firm/company/kind.
    if let Err(e) = &inserted
        && e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505")
    {
        anyhow::bail!("Selskapet har allerede en ventende forespørsel til dette byrået");
    }
    inserted?;
    Ok(id)
}

/// A request as the company that sent it sees it.
#[derive(Debug)]
pub struct CompanyRequestRow {
    pub request_id: Uuid,
    pub firm_id: Uuid,
    pub firm_name: String,
    pub kind: String,
    pub role: String,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub decided_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// The company's own requests, pending first. Bounded: the history is
/// for seeing what is still open and what was answered lately.
pub async fn company_requests(pool: &PgPool, company_id: Uuid) -> Result<Vec<CompanyRequestRow>> {
    let rows = sqlx::query(
        "select r.id, r.firm_id, f.name, r.kind, r.role, r.status, r.created_at, r.decided_at
         from engagement_request r
         join firm f on f.id = r.firm_id
         where r.company_id = $1
         order by r.status = 'pending' desc, r.created_at desc
         limit 50",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| CompanyRequestRow {
            request_id: r.get("id"),
            firm_id: r.get("firm_id"),
            firm_name: r.get("name"),
            kind: r.get("kind"),
            role: r.get("role"),
            status: r.get("status"),
            created_at: r.get("created_at"),
            decided_at: r.get("decided_at"),
        })
        .collect())
}

/// The company withdraws a request the firm has not decided yet. Same
/// one-time transition as the firm's decision, recorded with who did it.
pub async fn withdraw_request(
    pool: &PgPool,
    company_id: Uuid,
    request_id: Uuid,
    withdrawn_by: Uuid,
) -> Result<()> {
    let withdrawn = sqlx::query(
        "update engagement_request
         set status = 'withdrawn', decided_by = $3, decided_at = now()
         where id = $1 and company_id = $2 and status = 'pending'",
    )
    .bind(request_id)
    .bind(company_id)
    .bind(withdrawn_by)
    .execute(pool)
    .await?;
    ensure!(
        withdrawn.rows_affected() == 1,
        "Forespørselen er ikke lenger ventende — byrået kan ha svart på den"
    );
    Ok(())
}

#[derive(Debug)]
pub struct RequestRow {
    pub request_id: Uuid,
    pub company_name: String,
    pub company_orgnumber: String,
    pub kind: String,
    pub role: String,
    pub message: Option<String>,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub async fn firm_requests(pool: &PgPool, firm_id: Uuid) -> Result<Vec<RequestRow>> {
    let rows = sqlx::query(
        "select r.id, c.name, c.orgnr, r.kind, r.role, r.message, r.status, r.created_at
         from engagement_request r
         join company c on c.id = r.company_id
         where r.firm_id = $1
         order by r.status = 'pending' desc, r.created_at desc
         limit 100",
    )
    .bind(firm_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| RequestRow {
            request_id: r.get("id"),
            company_name: r.get("name"),
            company_orgnumber: r.get("orgnr"),
            kind: r.get("kind"),
            role: r.get("role"),
            message: r.get("message"),
            status: r.get("status"),
            created_at: r.get("created_at"),
        })
        .collect())
}

/// Firm-side decision. Accepting opens the engagement in the same
/// transaction as the status flip — a request can only be decided once.
pub async fn decide_request(
    pool: &PgPool,
    firm_id: Uuid,
    request_id: Uuid,
    decided_by: Uuid,
    accept: bool,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let request = sqlx::query(
        "update engagement_request
         set status = $3, decided_by = $4, decided_at = now()
         where id = $1 and firm_id = $2 and status = 'pending'
         returning company_id, kind, role",
    )
    .bind(request_id)
    .bind(firm_id)
    .bind(if accept { "accepted" } else { "declined" })
    .bind(decided_by)
    .fetch_optional(&mut *tx)
    .await?
    .context("Forespørselen er ikke lenger ventende — selskapet kan ha trukket den tilbake")?;

    if accept {
        sqlx::query(
            "insert into engagement (id, firm_id, company_id, kind, role) values ($1, $2, $3, $4, $5)
             on conflict (firm_id, company_id, kind) where valid_to is null do nothing",
        )
        .bind(Uuid::now_v7())
        .bind(firm_id)
        .bind(request.get::<Uuid, _>("company_id"))
        .bind(request.get::<String, _>("kind"))
        .bind(request.get::<String, _>("role"))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Debug)]
pub struct EngagementRow {
    pub engagement_id: Uuid,
    pub firm_id: Uuid,
    pub firm_name: String,
    pub company_id: Uuid,
    pub company_name: String,
    pub kind: String,
    /// What the oppdrag covers: the role its firm's staff get (#419).
    pub role: String,
    pub valid_from: chrono::NaiveDate,
    pub valid_to: Option<chrono::NaiveDate>,
}

pub async fn company_engagements(pool: &PgPool, company_id: Uuid) -> Result<Vec<EngagementRow>> {
    engagements(pool, "e.company_id = $1", company_id).await
}

/// The firm's clients that `person_id` works with, ended ones included.
pub async fn firm_clients(
    pool: &PgPool,
    firm_id: Uuid,
    person_id: Uuid,
) -> Result<Vec<EngagementRow>> {
    let mut rows = engagements(pool, "e.firm_id = $1", firm_id).await?;
    let mine: Vec<Uuid> = sqlx::query_scalar(
        "select engagement_id from firm_member_engagement where firm_id = $1 and person_id = $2",
    )
    .bind(firm_id)
    .bind(person_id)
    .fetch_all(pool)
    .await?;
    rows.retain(|r| mine.contains(&r.engagement_id));
    Ok(rows)
}

async fn engagements(pool: &PgPool, filter: &str, id: Uuid) -> Result<Vec<EngagementRow>> {
    let sql = format!(
        "select e.id, e.firm_id, f.name as firm_name, e.company_id, c.name as company_name,
                e.kind, e.role, e.valid_from, e.valid_to
         from engagement e
         join firm f on f.id = e.firm_id
         join company c on c.id = e.company_id
         where {filter}
         order by e.valid_to is not null, e.valid_from desc"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .iter()
        .map(|r| EngagementRow {
            engagement_id: r.get("id"),
            firm_id: r.get("firm_id"),
            firm_name: r.get("firm_name"),
            company_id: r.get("company_id"),
            company_name: r.get("company_name"),
            kind: r.get("kind"),
            role: r.get("role"),
            valid_from: r.get("valid_from"),
            valid_to: r.get("valid_to"),
        })
        .collect())
}

/// Ends an active engagement (valid_to = today). `scope` restricts to
/// the caller's side: a company ends its own oppdrag, a firm its own.
pub async fn end_engagement(
    pool: &PgPool,
    engagement_id: Uuid,
    company_scope: Option<Uuid>,
    firm_scope: Option<Uuid>,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let ended: Option<(Uuid, Uuid, chrono::NaiveDate)> = sqlx::query_as(
        "update engagement set valid_to = current_date
         where id = $1 and valid_to is null
           and ($2::uuid is null or company_id = $2)
           and ($3::uuid is null or firm_id = $3)
         returning firm_id, company_id, current_date",
    )
    .bind(engagement_id)
    .bind(company_scope)
    .bind(firm_scope)
    .fetch_optional(&mut *tx)
    .await?;
    let (firm_id, company_id, today) = ended.context("Oppdraget er allerede avsluttet")?;
    // A firm that paid for the client stops paying with its last
    // engagement (#423); the client's coverage falls back to it with the
    // ordinary grace period, never a block on the spot.
    let still_engaged: bool = sqlx::query_scalar(
        "select exists(select 1 from engagement
                       where firm_id = $1 and company_id = $2
                         and valid_from <= $3 and (valid_to is null or valid_to > $3))",
    )
    .bind(firm_id)
    .bind(company_id)
    .bind(today)
    .fetch_one(&mut *tx)
    .await?;
    if !still_engaged {
        crate::firm_billing::release_in(
            &mut tx,
            company_id,
            Some(firm_id),
            crate::firm_billing::Release::Firm,
            today,
            "oppdraget ble avsluttet",
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Changes what an active oppdrag covers (#419): ends it and opens a new
/// one with the same firm and kind in ONE transaction, so the history
/// shows which access the firm had when. Returns the new engagement's id.
///
/// An oppdrag that has not started yet is replaced from its own start
/// date — its old row ends the day it would have begun and so never
/// grants anything.
pub async fn change_engagement_role(
    pool: &PgPool,
    company_id: Uuid,
    engagement_id: Uuid,
    role: &str,
) -> Result<Uuid> {
    let mut tx = pool.begin().await?;
    let old = sqlx::query(
        "select firm_id, kind, role, greatest(valid_from, current_date) as starts
         from engagement
         where id = $1 and company_id = $2 and valid_to is null
         for update",
    )
    .bind(engagement_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("Oppdraget er avsluttet")?;
    ensure!(
        old.get::<String, _>("role") != role,
        "Oppdraget har allerede det omfanget"
    );
    let starts: chrono::NaiveDate = old.get("starts");
    sqlx::query("update engagement set valid_to = $2 where id = $1")
        .bind(engagement_id)
        .bind(starts)
        .execute(&mut *tx)
        .await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into engagement (id, firm_id, company_id, kind, role, valid_from)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(old.get::<Uuid, _>("firm_id"))
    .bind(company_id)
    .bind(old.get::<String, _>("kind"))
    .bind(role)
    .bind(starts)
    .execute(&mut *tx)
    .await?;
    // Who the client talks to at the firm belongs to the relationship,
    // not to one scope of it.
    sqlx::query(
        "insert into engagement_contact (engagement_id, person_ids, set_by)
         select $2, person_ids, set_by from engagement_contact where engagement_id = $1",
    )
    .bind(engagement_id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}
