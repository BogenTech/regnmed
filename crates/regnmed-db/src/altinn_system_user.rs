//! Where a company's Altinn system user stands (docs/gov.md).

use anyhow::Result;
use sqlx::{PgPool, Row};
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemUserRow {
    pub altinn_request_id: Option<String>,
    pub status: String,
    pub confirm_url: Option<String>,
    /// The rights regnmed has seen approved; `None` when unknown.
    pub granted_rights: Option<Vec<String>>,
    /// The latest change request regnmed sent for an approved system user.
    pub change_request_id: Option<String>,
    pub change_status: Option<String>,
    pub change_confirm_url: Option<String>,
}

pub async fn get(pool: &PgPool, company_id: Uuid) -> Result<Option<SystemUserRow>> {
    let row = sqlx::query(
        "select altinn_request_id, status, confirm_url, granted_rights,
                change_request_id, change_status, change_confirm_url
         from altinn_system_user where company_id = $1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| SystemUserRow {
        altinn_request_id: r.get("altinn_request_id"),
        status: r.get("status"),
        confirm_url: r.get("confirm_url"),
        granted_rights: r.get("granted_rights"),
        change_request_id: r.get("change_request_id"),
        change_status: r.get("change_status"),
        change_confirm_url: r.get("change_confirm_url"),
    }))
}

pub async fn save(
    pool: &PgPool,
    company_id: Uuid,
    row: &SystemUserRow,
    requested_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into altinn_system_user
             (company_id, altinn_request_id, status, confirm_url, requested_by)
         values ($1, $2, $3, $4, $5)
         on conflict (company_id) do update set
             altinn_request_id = excluded.altinn_request_id,
             status = excluded.status,
             confirm_url = excluded.confirm_url,
             requested_by = excluded.requested_by,
             -- A new request is a new system user once approved.
             granted_rights = null,
             change_request_id = null,
             change_status = null,
             change_confirm_url = null,
             updated_at = now()",
    )
    .bind(company_id)
    .bind(&row.altinn_request_id)
    .bind(&row.status)
    .bind(&row.confirm_url)
    .bind(requested_by)
    .execute(pool)
    .await?;
    Ok(())
}

/// Records what Altinn said about this request. A check that raced a newer
/// request changes nothing, and who asked for the approval stays recorded.
pub async fn update_status(
    pool: &PgPool,
    company_id: Uuid,
    altinn_request_id: &str,
    status: &str,
    confirm_url: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "update altinn_system_user
         set status = $3, confirm_url = $4, updated_at = now()
         where company_id = $1 and altinn_request_id = $2",
    )
    .bind(company_id)
    .bind(altinn_request_id)
    .bind(status)
    .bind(confirm_url)
    .execute(pool)
    .await?;
    Ok(())
}

/// Records the approved system user's rights and its change request. Like
/// [`update_status`], a write that raced a newer request changes nothing, and
/// neither does one that raced a newer change request: `read_change_id` is
/// the change request id the caller started from.
pub async fn update_change(
    pool: &PgPool,
    company_id: Uuid,
    altinn_request_id: &str,
    read_change_id: Option<&str>,
    row: &SystemUserRow,
) -> Result<()> {
    sqlx::query(
        "update altinn_system_user
         set granted_rights = $3, change_request_id = $4, change_status = $5,
             change_confirm_url = $6, updated_at = now()
         where company_id = $1 and altinn_request_id = $2
           and change_request_id is not distinct from $7",
    )
    .bind(company_id)
    .bind(altinn_request_id)
    .bind(&row.granted_rights)
    .bind(&row.change_request_id)
    .bind(&row.change_status)
    .bind(&row.change_confirm_url)
    .bind(read_change_id)
    .execute(pool)
    .await?;
    Ok(())
}
