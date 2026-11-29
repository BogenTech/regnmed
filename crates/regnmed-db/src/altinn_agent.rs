//! An accounting firm's client system user in Altinn, and which system user
//! a filing goes through (docs/gov.md, «Klient-systembruker»).

use anyhow::Result;
use chrono::{DateTime, Utc};
use regnmed_gov::maskinporten::Route;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// Altinn's word for an approved system user request.
pub const ACCEPTED: &str = "Accepted";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRow {
    pub altinn_request_id: Option<String>,
    pub access_package: String,
    pub status: String,
    pub confirm_url: Option<String>,
    pub clients_checked_at: Option<DateTime<Utc>>,
}

pub async fn get(pool: &PgPool, firm_id: Uuid) -> Result<Option<AgentRow>> {
    let row = sqlx::query(
        "select altinn_request_id, access_package, status, confirm_url, clients_checked_at
         from altinn_agent_system_user where firm_id = $1",
    )
    .bind(firm_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| AgentRow {
        altinn_request_id: r.get("altinn_request_id"),
        access_package: r.get("access_package"),
        status: r.get("status"),
        confirm_url: r.get("confirm_url"),
        clients_checked_at: r.get("clients_checked_at"),
    }))
}

/// Records a new request. The clients of an earlier system user are not
/// this one's, so they go in the same transaction.
pub async fn save(pool: &PgPool, firm_id: Uuid, row: &AgentRow, requested_by: &str) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "insert into altinn_agent_system_user
             (firm_id, altinn_request_id, access_package, status, confirm_url, requested_by)
         values ($1, $2, $3, $4, $5, $6)
         on conflict (firm_id) do update set
             altinn_request_id = excluded.altinn_request_id,
             access_package = excluded.access_package,
             status = excluded.status,
             confirm_url = excluded.confirm_url,
             requested_by = excluded.requested_by,
             clients_checked_at = null,
             updated_at = now()",
    )
    .bind(firm_id)
    .bind(&row.altinn_request_id)
    .bind(&row.access_package)
    .bind(&row.status)
    .bind(&row.confirm_url)
    .bind(requested_by)
    .execute(&mut *tx)
    .await?;
    sqlx::query("delete from altinn_agent_client where firm_id = $1")
        .bind(firm_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Records what Altinn said about the request. Anything but an approval
/// takes the clients with it: no approval, no client may be filed for.
pub async fn update_status(
    pool: &PgPool,
    firm_id: Uuid,
    altinn_request_id: &str,
    status: &str,
    confirm_url: Option<&str>,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let updated = sqlx::query(
        "update altinn_agent_system_user
         set status = $3, confirm_url = $4, updated_at = now()
         where firm_id = $1 and altinn_request_id = $2",
    )
    .bind(firm_id)
    .bind(altinn_request_id)
    .bind(status)
    .bind(confirm_url)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated > 0 && status != ACCEPTED {
        sqlx::query("delete from altinn_agent_client where firm_id = $1")
            .bind(firm_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Replaces the clients with what Altinn listed just now.
pub async fn replace_clients(pool: &PgPool, firm_id: Uuid, orgnumbers: &[String]) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Locks the row, so two checks cannot interleave their deletes and inserts.
    let accepted: Option<bool> = sqlx::query_scalar(
        "update altinn_agent_system_user set clients_checked_at = now()
         where firm_id = $1 returning status = $2",
    )
    .bind(firm_id)
    .bind(ACCEPTED)
    .fetch_optional(&mut *tx)
    .await?;
    sqlx::query("delete from altinn_agent_client where firm_id = $1")
        .bind(firm_id)
        .execute(&mut *tx)
        .await?;
    if accepted == Some(true) {
        sqlx::query(
            "insert into altinn_agent_client (firm_id, orgnumber)
             select $1, unnest($2::text[]) on conflict do nothing",
        )
        .bind(firm_id)
        .bind(orgnumbers)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn clients(pool: &PgPool, firm_id: Uuid) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "select orgnumber from altinn_agent_client where firm_id = $1 order by orgnumber",
    )
    .bind(firm_id)
    .fetch_all(pool)
    .await?)
}

/// Which system user a call for `company_id` goes through.
///
/// The company's own approved system user always wins: the company itself
/// gave it. Otherwise a regnskapsfører firm's client system user, but only
/// when ALL hold today — an active 'regnskap' engagement with the company,
/// the firm's approval in Altinn, and the company among the clients Altinn
/// listed at the last check. With `acting` set, the person must also be an
/// active member of that firm: someone who comes through the company's own
/// membership does not file in the firm's name. `None` (a webhook, a
/// scheduled fetch) is regnmed acting on a filing someone already made.
///
/// Anything else is [`Route::Own`], which fails at Maskinporten exactly as
/// it did before client system users existed.
pub async fn route(pool: &PgPool, company_id: Uuid, acting: Option<Uuid>) -> Result<Route> {
    let row = sqlx::query(
        "select
           exists (select 1 from altinn_system_user
                   where company_id = $1 and status = $3) as own,
           (select f.orgnr
            from engagement e
            join firm f on f.id = e.firm_id and f.kind = 'regnskap'
            join company c on c.id = e.company_id
            join altinn_agent_system_user a on a.firm_id = f.id and a.status = $3
            join altinn_agent_client ac on ac.firm_id = f.id and ac.orgnumber = c.orgnr
            where e.company_id = $1 and e.kind = 'regnskap'
              and e.valid_from <= current_date
              and (e.valid_to is null or e.valid_to > current_date)
              and ($2::uuid is null or exists (
                    select 1 from firm_member fm
                    where fm.firm_id = f.id and fm.person_id = $2 and fm.active))
            order by f.orgnr
            limit 1) as firm",
    )
    .bind(company_id)
    .bind(acting)
    .bind(ACCEPTED)
    .fetch_one(pool)
    .await?;
    let own: bool = row.get("own");
    let firm: Option<String> = row.get("firm");
    Ok(match firm {
        Some(firm) if !own => Route::Firm(firm),
        _ => Route::Own,
    })
}

/// The firm's org number and kind ('regnskap' or 'revisjon').
pub async fn firm(pool: &PgPool, firm_id: Uuid) -> Result<(String, String)> {
    let row = sqlx::query("select orgnr, kind from firm where id = $1")
        .bind(firm_id)
        .fetch_one(pool)
        .await?;
    Ok((row.get("orgnr"), row.get("kind")))
}

/// One line of the firm's view: a client it has an engagement with, a
/// client Altinn lists, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientLine {
    pub orgnumber: String,
    /// Only for a company the firm has an active engagement with: a
    /// delegation alone is no reason to tell the firm what regnmed knows.
    pub name: Option<String>,
    pub engaged: bool,
    pub delegated: bool,
}

pub async fn client_lines(pool: &PgPool, firm_id: Uuid) -> Result<Vec<ClientLine>> {
    let rows = sqlx::query(
        "with engaged as (
             select distinct c.orgnr, c.name
             from engagement e join company c on c.id = e.company_id
             where e.firm_id = $1 and e.kind = 'regnskap'
               and e.valid_from <= current_date
               and (e.valid_to is null or e.valid_to > current_date)),
         delegated as (
             select orgnumber from altinn_agent_client where firm_id = $1)
         select coalesce(e.orgnr, d.orgnumber) as orgnumber, e.name,
                e.orgnr is not null as engaged, d.orgnumber is not null as delegated
         from engaged e full join delegated d on d.orgnumber = e.orgnr
         order by e.name nulls last, 1",
    )
    .bind(firm_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| ClientLine {
            orgnumber: r.get("orgnumber"),
            name: r.get("name"),
            engaged: r.get("engaged"),
            delegated: r.get("delegated"),
        })
        .collect())
}
