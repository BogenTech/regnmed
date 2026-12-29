//! Directory and oppdrag endpoints:
//!
//! - GET  /directory/firms?kind=regnskap        verified firms only
//! - GET  /firms/mine                           my firms + pending counts
//! - GET  /firms/{fid}/requests                 (firm member)
//! - POST /firms/{fid}/requests/{rid}/decision  {accept} (firm member)
//! - GET  /firms/{fid}/clients                  (firm member)
//! - GET  /companies/{id}/engagements           (any company access)
//! - POST /companies/{id}/engagement-requests   {firm_id, role?, message?} (admin)
//! - POST /companies/{id}/engagements/{eid}/end (admin)
//! - PUT  /companies/{id}/engagements/{eid}/role {role} (admin)

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, Role, require};
use crate::auth::{ApiError, AuthPerson};

/// The built-in scopes a regnskap oppdrag may cover (#419), widest
/// first. Not `admin` (a firm outside the company does not govern who
/// gets in) and not `ansatt` (self-service is not an oppdrag); migration
/// 0124 holds the same line in the table.
const ENGAGEMENT_ROLES: [Role; 3] = [Role::Bookkeeping, Role::Payroll, Role::Read];

/// What an oppdrag of `kind` will cover, from what the caller asked for.
/// A revisjon is always `revisor`; a regnskap oppdrag defaults to
/// `bokforing` and may be narrowed to another built-in scope or — when
/// the company is known — one of the company's own active roles (the
/// access lookup strips every right that cannot be delegated from those).
pub(crate) async fn engagement_role(
    state: &AppState,
    company_id: Option<Uuid>,
    kind: &str,
    requested: Option<&str>,
) -> Result<String, ApiError> {
    let requested = requested.map(str::trim).filter(|r| !r.is_empty());
    if kind == "revisjon" {
        return match requested {
            None | Some("revisor") => Ok("revisor".into()),
            Some(_) => Err(ApiError::BadRequest(
                "et revisjonsoppdrag gir alltid revisortilgang — omfanget kan ikke velges".into(),
            )),
        };
    }
    let Some(name) = requested else {
        return Ok(Role::Bookkeeping.slug().into());
    };
    if ENGAGEMENT_ROLES.iter().any(|r| r.slug() == name) {
        return Ok(name.into());
    }
    let own = match company_id {
        Some(id) => regnmed_db::roles::list_roller(&state.pool, id).await?,
        None => Vec::new(),
    };
    if own.iter().any(|r| r.active && r.name == name) {
        return Ok(name.into());
    }
    let choice: Vec<&str> = ENGAGEMENT_ROLES
        .iter()
        .map(|r| r.slug())
        .chain(own.iter().filter(|r| r.active).map(|r| r.name.as_str()))
        .collect();
    Err(ApiError::BadRequest(format!(
        "«{name}» kan ikke være omfanget av et oppdrag — velg en av: {}",
        choice.join(", ")
    )))
}

async fn require_firm_member(
    state: &AppState,
    person_id: Uuid,
    firm_id: Uuid,
) -> Result<(), ApiError> {
    if !regnmed_db::is_firm_member(&state.pool, person_id, firm_id).await? {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct DirectoryQuery {
    kind: Option<String>,
}

pub async fn directory(
    State(state): State<AppState>,
    _person: AuthPerson,
    Query(query): Query<DirectoryQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let firms = regnmed_db::list_verified_firms(&state.pool, query.kind.as_deref()).await?;
    Ok(Json(json!({
        "firms": firms.iter().map(|f| json!({
            "firm_id": f.firm_id,
            "orgnr": f.orgnumber,
            "name": f.name,
            "kind": f.kind,
            "client_count": f.client_count,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn my_firms(
    State(state): State<AppState>,
    person: AuthPerson,
) -> Result<Json<serde_json::Value>, ApiError> {
    let firms = regnmed_db::my_firms(&state.pool, person.person_id).await?;
    Ok(Json(json!({
        "firms": firms.iter().map(|f| json!({
            "firm_id": f.firm_id,
            "name": f.name,
            "kind": f.kind,
            "verified": f.verified,
            "pending_requests": f.pending_requests,
            "role": f.role,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn firm_requests(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_member(&state, person.person_id, firm_id).await?;
    let requests = regnmed_db::firm_requests(&state.pool, firm_id).await?;
    Ok(Json(json!({
        "requests": requests.iter().map(|r| json!({
            "request_id": r.request_id,
            "company": r.company_name,
            "orgnr": r.company_orgnumber,
            "kind": r.kind,
            "role": r.role,
            "message": r.message,
            "status": r.status,
            "created_at": r.created_at.to_rfc3339(),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct DecisionRequest {
    accept: bool,
}

pub async fn decide_request(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, request_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<DecisionRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Admin, not just member (#78): accepting an oppdrag commits the
    // firm to a client — once `ansatt` exists as a distinct role, that
    // decision belongs to the byrå's leadership, like GRFS puts the
    // oppdragsansvar with named responsibles. Members still SEE the
    // requests; they cannot answer them.
    crate::firm_members::require_firm_admin(&state, person.person_id, firm_id).await?;
    regnmed_db::decide_request(
        &state.pool,
        firm_id,
        request_id,
        person.person_id,
        request.accept,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "accepted": request.accept })))
}

pub async fn firm_clients(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_member(&state, person.person_id, firm_id).await?;
    let clients = regnmed_db::firm_clients(&state.pool, firm_id, person.person_id).await?;
    Ok(Json(json!({ "clients": engagement_rows(&clients) })))
}

/// The firm's work queue (#419 F17): per active client, what waits —
/// the next mva deadline, documents in the inbox, unreconciled bank
/// lines, overdue invoices. Each figure is shown only where the caller's
/// OWN access to that client holds the right the client's own page would
/// ask for; otherwise it is null, never a zero that looks like «nothing
/// to do». Membership of the firm alone opens nothing here.
pub async fn firm_client_work(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    use futures_util::{StreamExt, TryStreamExt, stream};
    require_firm_member(&state, person.person_id, firm_id).await?;
    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    let clients: Vec<_> = regnmed_db::firm_clients(&state.pool, firm_id, person.person_id)
        .await?
        .into_iter()
        .filter(|e| e.valid_to.is_none_or(|to| to > today))
        .collect();
    let ids: Vec<Uuid> = clients.iter().map(|c| c.company_id).collect();
    let work = regnmed_db::client_work(&state.pool, &ids).await?;

    let person_id = person.person_id;
    let rows: Vec<serde_json::Value> = stream::iter(clients.into_iter().map(|c| {
        let state = state.clone();
        let w = work.get(&c.company_id).cloned().unwrap_or_default();
        async move {
            let access = crate::access::lookup(&state, person_id, c.company_id).await?;
            let has = |right| access.as_ref().is_some_and(|a| a.has(right));
            let deadline = if has(Right::ReportRead) {
                // The next one to deliver; one sent and unanswered only
                // when nothing else is open (as on Oversikt).
                let open =
                    regnmed_db::vat_filing::open_vat_deadlines(&state.pool, c.company_id, today, 2)
                        .await?;
                open.iter().find(|d| !d.sent).or(open.first()).cloned()
            } else {
                None
            };
            Ok::<_, ApiError>(json!({
                "company_id": c.company_id,
                "company": c.company_name,
                "kind": c.kind,
                "access": access.is_some(),
                "next_deadline": deadline.map(|d| json!({
                    "label": d.label,
                    "date": d.deadline.to_string(),
                    "sent": d.sent,
                })),
                "inbox_waiting": has(Right::VoucherRead).then_some(w.inbox_waiting),
                "bank_unmatched": has(Right::BankRead).then_some(w.bank_unmatched),
                "bank_consent_until": w
                    .bank_consent_until
                    .filter(|_| has(Right::BankRead))
                    .map(|t| t.date_naive().to_string()),
                "overdue_count": has(Right::InvoiceRead).then_some(w.overdue_count),
                "overdue_ore": has(Right::InvoiceRead).then_some(w.overdue_ore),
            }))
        }
    }))
    .buffered(8)
    .try_collect()
    .await?;
    Ok(Json(json!({ "clients": rows })))
}

pub async fn company_engagements(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::EngagementRead).await?;
    let engagements = regnmed_db::company_engagements(&state.pool, company_id).await?;
    Ok(Json(
        json!({ "engagements": engagement_rows(&engagements) }),
    ))
}

fn engagement_rows(rows: &[regnmed_db::EngagementRow]) -> Vec<serde_json::Value> {
    rows.iter()
        .map(|e| {
            json!({
                "engagement_id": e.engagement_id,
                "firm_id": e.firm_id,
                "firm": e.firm_name,
                "company_id": e.company_id,
                "company": e.company_name,
                "kind": e.kind,
                "role": e.role,
                "valid_from": e.valid_from.to_string(),
                "valid_to": e.valid_to.map(|d| d.to_string()),
            })
        })
        .collect()
}

#[derive(Deserialize)]
pub struct EngagementRequestBody {
    firm_id: Uuid,
    /// What the oppdrag should cover (#419); absent = the kind's default.
    role: Option<String>,
    message: Option<String>,
}

pub async fn request_engagement(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<EngagementRequestBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::EngagementAdmin).await?;
    let kind = regnmed_db::firm_kind(&state.pool, request.firm_id)
        .await?
        .ok_or_else(|| ApiError::BadRequest("Fant ikke byrået".into()))?;
    let role = engagement_role(&state, Some(company_id), &kind, request.role.as_deref()).await?;
    let request_id = regnmed_db::request_engagement(
        &state.pool,
        company_id,
        request.firm_id,
        &role,
        request.message.as_deref(),
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "request_id": request_id })))
}

/// The company's own requests, so it can see what it is waiting for and
/// what the firm answered — without them a sent request was invisible.
pub async fn company_requests(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::EngagementRead).await?;
    let requests = regnmed_db::company_requests(&state.pool, company_id).await?;
    Ok(Json(json!({
        "requests": requests.iter().map(|r| json!({
            "request_id": r.request_id,
            "firm_id": r.firm_id,
            "firm": r.firm_name,
            "kind": r.kind,
            "role": r.role,
            "status": r.status,
            "created_at": r.created_at,
            "decided_at": r.decided_at,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn withdraw_request(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, request_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::EngagementAdmin).await?;
    regnmed_db::withdraw_request(&state.pool, company_id, request_id, person.person_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "withdrawn": true })))
}

pub async fn end_engagement(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, engagement_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::EngagementAdmin).await?;
    regnmed_db::end_engagement(&state.pool, engagement_id, Some(company_id), None)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ended": true })))
}

#[derive(Deserialize)]
pub struct EngagementRoleBody {
    role: String,
}

/// The company changes what an active oppdrag covers (#419) — wider or
/// narrower, without the firm having to accept again: the firm agreed to
/// the relationship, and it is the company's ledger. The old engagement
/// ends and a new one opens in one transaction, so the history keeps
/// which access the firm had when.
pub async fn change_engagement_role(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, engagement_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<EngagementRoleBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::EngagementAdmin).await?;
    let engagement = regnmed_db::company_engagements(&state.pool, company_id)
        .await?
        .into_iter()
        .find(|e| e.engagement_id == engagement_id && e.valid_to.is_none())
        .ok_or_else(|| ApiError::BadRequest("Oppdraget er avsluttet".into()))?;
    let role =
        engagement_role(&state, Some(company_id), &engagement.kind, Some(&body.role)).await?;
    let id = regnmed_db::change_engagement_role(&state.pool, company_id, engagement_id, &role)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "engagement_id": id, "role": role })))
}
