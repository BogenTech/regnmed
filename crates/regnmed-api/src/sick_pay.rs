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
//! `LONN_KJOR` is a changing right, but this is a read, so it is checked
//! with `lookup` and NOT through `require`'s subscription block: a lapsed
//! subscription stops changes, never reading (docs/abonnement.md).

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, lookup};
use crate::auth::{ApiError, AuthPerson};
use regnmed_core::sick_pay::{Basis, monthly_income};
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
    let access = lookup(&state, person.person_id, company_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if !access.has(Right::PayrollRun) {
        return Err(ApiError::Forbidden(Right::PayrollRun.slug()));
    }
    let basis =
        regnmed_db::sick_pay::income_basis(&state.pool, company_id, employee_id, q.income_date)
            .await
            .map_err(ApiError::Internal)?
            .ok_or(ApiError::NotFound)?;
    let income = monthly_income(q.income_date, basis.employment, &basis.paid);
    let reasons: Vec<ChangeReason> = income.departures.iter().map(|&d| d.into()).collect();
    // What Nav would receive as `inntekt` (Sykepenger API 1.0.0); none
    // when a person has to set the amount.
    let nav_block = income.average_ore.map(|amount_ore| Income {
        amount_ore,
        income_date: q.income_date,
        reasons: reasons.clone(),
    });
    Ok(Json(json!({
        "navn": basis.employee_name,
        "inntektsdato": q.income_date,
        "maneder": income.months.iter().map(|m| json!({
            "maned": format!("{:04}-{:02}", m.year, m.month),
            "belop_ore": m.pay_ore,
            "telles": m.counted,
            "feriepenger": m.holiday_pay,
        })).collect::<Vec<_>>(),
        "grunnlag": match income.basis {
            Basis::ThreeMonths => "tre_maneder",
            Basis::ShorterPeriod => "kortere_periode",
            Basis::AgreedSalary => "avtalt_manedslonn",
            Basis::None => "ingen",
        },
        "gjennomsnitt_ore": income.average_ore,
        "endringsaarsaker": reasons,
        "inntekt": nav_block,
    })))
}
