//! SAF-T delivered to Skatteetaten in a control (#183, docs/saft/README.md
//! «Levering ved kontroll»).
//!
//! - POST /companies/{id}/saft/submit?year=   deliver the year's SAF-T (SKATTEMELDING_SEND)
//! - GET  /companies/{id}/saft/submissions    the deliveries (RAPPORT_LES)
//!
//! SKATTEMELDING_SEND because this speaks to Skatteetaten on the company's
//! behalf, like the tax return; downloading the same file stays RAPPORT_LES.

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use regnmed_db::control_submission as db;

#[derive(Deserialize)]
pub struct YearQuery {
    year: i32,
}

#[derive(Deserialize)]
pub struct SubmitRequest {
    /// The control's dialog, from Skatteetaten's request in Altinn.
    #[serde(rename = "dialogid")]
    dialog_id: Uuid,
    /// Who the case worker contacts; defaults to the person delivering.
    #[serde(default, rename = "kontaktnavn")]
    contact_name: Option<String>,
    #[serde(default, rename = "epost")]
    email: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let rows = db::submissions(&state.pool, company_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "innsending_mulig": state.control_submission.is_some(),
        "innsendinger": rows,
    })))
}

pub async fn submit(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<YearQuery>,
    Json(r): Json<SubmitRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::TaxReturnSubmit).await?;
    let rail = state.control_submission.clone().ok_or_else(|| {
        ApiError::BadRequest(
            "levering av SAF-T til Skatteetaten er ikke satt opp på denne serveren \
             (Maskinporten). Last ned filen og lever den slik Skatteetaten ber om."
                .into(),
        )
    })?;
    let filled = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let name = filled(r.contact_name)
        .or_else(|| person.name.clone())
        .ok_or_else(|| ApiError::BadRequest("oppgi kontaktnavn".into()))?;
    let email = filled(r.email)
        .or_else(|| person.email.clone())
        .ok_or_else(|| ApiError::BadRequest("oppgi epost".into()))?;
    let period = regnmed_core::fiscal_year::period(q.year)
        .ok_or_else(|| ApiError::BadRequest("ugyldig år".into()))?;
    // The same person heads the file, as first and last name.
    let header = name.trim().rsplit_once(' ').ok_or_else(|| {
        ApiError::BadRequest("oppgi kontaktnavn med både fornavn og etternavn".into())
    })?;
    let (filename, xml) =
        crate::reports::render_saft(&state, &person, company_id, period, Some(header)).await?;
    let s = db::submit(
        &state.pool,
        company_id,
        &rail,
        q.year,
        r.dialog_id,
        &db::Contact {
            name: &name,
            email: &email,
        },
        &filename,
        xml.into_bytes(),
        person.display(),
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!(s)))
}
