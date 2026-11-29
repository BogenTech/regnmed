//! The yearly statement to each employee (skatteforvaltningsforskriften
//! § 7-13-2; docs/lonn.md «Sammenstillingen til de ansatte», #367):
//!
//! - GET  /companies/{id}/payroll/statements?ar=YYYY           the year's statements
//! - GET  /companies/{id}/payroll/statements/{year}/{eid}      one as PDF
//! - POST /companies/{id}/payroll/statements/{year}/{eid}/send e-mail it to the employee
//!
//! Like the payslip: LONNSSLIPP_LES_ALLE reads everyone's, an employee
//! with LONNSSLIPP_LES_EGEN their own and nobody else's (404, never 403).
//! The fødselsnummer is in neither the listing nor the PDF: the birth date
//! and the ansattnummer identify, as on the payslip.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use regnmed_db::annual_statement as db;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response};
use crate::mailq::{OutboundMail, publish};

#[derive(Deserialize)]
pub struct YearQuery {
    #[serde(rename = "ar")]
    year: i32,
}

fn bad(e: anyhow::Error) -> ApiError {
    ApiError::BadRequest(format!("{e:#}"))
}

/// The year as this person may read it: everyone's statements, or only
/// their own employee's (and then no list of unreported runs).
async fn readable(
    state: &AppState,
    person: &AuthPerson,
    company_id: Uuid,
    year: i32,
) -> Result<db::YearStatements, ApiError> {
    let role = require(state, person.person_id, company_id, Right::PayslipReadOwn).await?;
    let mut y = db::year(&state.pool, company_id, year).await.map_err(bad)?;
    if role.has(Right::PayslipReadAll) {
        return Ok(y);
    }
    let mut own = Vec::new();
    for s in y.statements {
        let owner =
            regnmed_db::payroll::employee_person(&state.pool, company_id, s.employee_id).await?;
        if owner == Some(person.person_id) {
            own.push(s);
        }
    }
    y.statements = own;
    y.unreported_runs.clear();
    Ok(y)
}

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<YearQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let y = readable(&state, &person, company_id, q.year).await?;
    let rows: Vec<_> = y
        .statements
        .iter()
        .map(|e| {
            let s = &e.statement;
            json!({
                "employee_id": e.employee_id,
                "navn": s.employee_name,
                "fodselsdato": s.birth_date,
                // The trekkpliktig part: the tax-free allowances are not income.
                "trekkpliktig_ore": s.income.iter().filter(|i| i.withholdable)
                    .map(|i| i.amount_ore).sum::<i64>(),
                "forskuddstrekk_kr": s.withholding_kr,
                "feriepengegrunnlag_ore": s.holiday_pay_basis_ore,
                "maaneder": s.months,
                "epost": e.email,
                "endret_etter_utsendelse": e.changed_since_sent,
                "sluttet": e.has_left,
                "utsendelser": e.sent.iter().map(|(to, by, at)| json!({
                    "to": to, "sent_by": by, "sent_at": at,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({
        "ar": q.year,
        "utsending_mulig": state.mailq.is_some(),
        "ikke_rapporterte_kjoringer": y.unreported_runs,
        "sammenstillinger": rows,
    })))
}

pub async fn pdf(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, year, employee_id)): Path<(Uuid, i32, Uuid)>,
) -> Result<Response, ApiError> {
    let s = readable(&state, &person, company_id, year)
        .await?
        .statements
        .into_iter()
        .find(|s| s.employee_id == employee_id)
        .ok_or(ApiError::NotFound)?;
    Ok(file_response(
        Vis::Inline,
        &db::filename(&s.statement),
        "application/pdf",
        regnmed_core::annual_statement::render_pdf(&s.statement),
    ))
}

/// Sending is a human's explicit action, one employee at a time, and only
/// to the address of the portal user linked to the employee.
pub async fn send(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, year, employee_id)): Path<(Uuid, i32, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRun).await?;
    let Some(js) = &state.mailq else {
        return Err(ApiError::BadRequest(
            "e-postutsendelse er ikke konfigurert (NATS_URL)".into(),
        ));
    };
    let s = db::statement(&state.pool, company_id, year, employee_id)
        .await
        .map_err(bad)?
        .ok_or(ApiError::NotFound)?;
    let settings = regnmed_db::company_settings(&state.pool, company_id).await?;
    let payload = db::email_payload(&s, settings.email).map_err(bad)?;
    let id = Uuid::now_v7();
    publish(js, &OutboundMail::from_payload(id, &payload))
        .await
        .map_err(|e| ApiError::BadRequest(format!("kunne ikke legge i utsendelseskøen: {e:#}")))?;
    db::log_dispatch(
        &state.pool,
        id,
        company_id,
        employee_id,
        year,
        s.statement.figures_digest(),
        &payload.to,
        &payload.subject,
        person.display(),
    )
    .await?;
    Ok(Json(json!({
        "utsendelse_id": id,
        "to": payload.to,
        "subject": payload.subject,
    })))
}
