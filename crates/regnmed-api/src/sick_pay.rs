//! Inntektsmelding to Nav (docs/inntektsmelding.md, #184) -- the part
//! that needs no access from Nav:
//!
//! - GET /companies/{id}/employees/{eid}/income-report?inntektsdato=
//!   the beregnet månedsinntekt (§ 8-28) from regnmed's own payroll lines,
//!   the reasons the register shows for departing from it, and the
//!   `inntekt` block exactly as it would be sent.
//!
//! Requires `LONN_KJOR` (bokforing, admin), not `LONN_LES`: a revisor
//! reads payroll, but has no business knowing that someone is off sick.
//! The inntektsdato is the only hint of that here, and it is not stored.

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use regnmed_core::sick_pay::{monthly_income, suggested_departures};
use regnmed_gov::sick_pay::{ChangeReason, Income};

#[derive(Deserialize)]
pub struct IncomeQuery {
    #[serde(rename = "inntektsdato")]
    income_date: NaiveDate,
}

pub async fn income_preview(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<IncomeQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRun).await?;
    let basis =
        regnmed_db::sick_pay::income_basis(&state.pool, company_id, employee_id, q.income_date)
            .await
            .map_err(ApiError::Internal)?
            .ok_or(ApiError::NotFound)?;
    let income = monthly_income(q.income_date, &basis.paid);
    let reasons: Vec<ChangeReason> =
        suggested_departures(q.income_date, basis.employed_from, basis.last_salary_change)
            .into_iter()
            .map(Into::into)
            .collect();
    let nav_block = Income {
        amount_ore: income.average_ore,
        income_date: q.income_date,
        reasons: reasons.clone(),
    };
    Ok(Json(json!({
        "navn": basis.employee_name,
        "inntektsdato": q.income_date,
        "maneder": income.months.iter().map(|m| json!({
            "maned": format!("{:04}-{:02}", m.year, m.month),
            "belop_ore": m.pay_ore,
        })).collect::<Vec<_>>(),
        "gjennomsnitt_ore": income.average_ore,
        "endringsaarsaker": reasons,
        // What Nav would receive as `inntekt` (Sykepenger API 1.0.0).
        "inntekt": nav_block,
    })))
}
