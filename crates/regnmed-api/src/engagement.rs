//! Directory and oppdrag endpoints:
//!
//! - GET  /directory/firms?kind=regnskap        verified firms only
//! - GET  /firms/mine                           my firms + pending counts
//! - GET  /firms/{fid}/requests                 (firm member)
//! - POST /firms/{fid}/requests/{rid}/decision  {accept} (firm member)
//! - GET  /firms/{fid}/clients                  (firm member)
//! - GET  /companies/{id}/engagements           (any company access)
//! - POST /companies/{id}/engagement-requests   {firm_id, message?} (admin)
//! - POST /companies/{id}/engagements/{eid}/end (admin)

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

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
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "accepted": request.accept })))
}

pub async fn firm_clients(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_firm_member(&state, person.person_id, firm_id).await?;
    let clients = regnmed_db::firm_clients(&state.pool, firm_id).await?;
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
    let clients: Vec<_> = regnmed_db::firm_clients(&state.pool, firm_id)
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
                "valid_from": e.valid_from.to_string(),
                "valid_to": e.valid_to.map(|d| d.to_string()),
            })
        })
        .collect()
}

#[derive(Deserialize)]
pub struct EngagementRequestBody {
    firm_id: Uuid,
    message: Option<String>,
}

pub async fn request_engagement(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<EngagementRequestBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::EngagementAdmin).await?;
    let request_id = regnmed_db::request_engagement(
        &state.pool,
        company_id,
        request.firm_id,
        request.message.as_deref(),
        person.person_id,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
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
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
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
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "ended": true })))
}
