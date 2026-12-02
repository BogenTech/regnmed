//! Frister from Skatteetaten (docs/frister.md): what regnmed last fetched,
//! and «Hent frister», which fetches now and schedules the daily fetch.

use axum::Json;
use axum::extract::{Path, State};
use regnmed_db::deadlines as db;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

fn view_json(state: &AppState, view: &db::View) -> serde_json::Value {
    json!({
        "satt_opp": state.deadlines.is_some(),
        "hentet": view.fetched_at,
        "kommende": view.upcoming,
        "forfalte": view.overdue,
        "kilder_feilet": view.failed_sources,
        "siste_feil": view.last_failure.as_ref().map(|(at, detail)| json!({
            "tidspunkt": at,
            "melding": detail,
        })),
    })
}

/// The newest fetch, as stored. Deadlines are company facts, readable
/// wherever reports are.
pub async fn view(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let view = db::view(&state.pool, company_id).await?;
    Ok(Json(view_json(&state, &view)))
}

/// «Hent frister»: a call to Skatteetaten on the company's behalf, so it
/// takes the right to file with them, and the terms.
pub async fn fetch(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VatReturnSubmit).await?;
    let Some(rail) = state.deadlines.clone() else {
        return Err(ApiError::BadRequest(
            "henting av frister fra Skatteetaten er ikke satt opp her".into(),
        ));
    };
    crate::terms::require_accepted(&state, company_id).await?;
    let by = person.display();
    let view = db::fetch(
        &state.pool,
        company_id,
        &rail,
        by,
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
    )
    .await
    .map_err(|e| match e.downcast_ref::<db::NotFetched>() {
        Some(why) => ApiError::BadRequest(why.to_string()),
        None => ApiError::from(e),
    })?;
    regnmed_db::schedule::ensure(
        &state.pool,
        company_id,
        regnmed_db::job::Kind::DeadlineFetch,
        by,
    )
    .await?;
    Ok(Json(view_json(&state, &view)))
}
