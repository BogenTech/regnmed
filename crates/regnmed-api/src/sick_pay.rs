//! Inntektsmelding for sykepenger to Nav (docs/inntektsmelding.md, #184):
//!
//! - GET  /companies/{id}/employees/{eid}/income-report?inntektsdato=
//!   the beregnet månedsinntekt (§ 8-28) from regnmed's own payroll lines.
//! - GET  /companies/{id}/payroll/sick-pay            forespørsler, newest status
//! - POST /companies/{id}/payroll/sick-pay/fetch      ask Nav now
//! - GET  /companies/{id}/payroll/sick-pay/{ref}/draft     a suggested answer
//! - POST /companies/{id}/payroll/sick-pay/{ref}/submit    send it
//! - POST /companies/{id}/payroll/sick-pay/submissions/{sid}/status  ask Nav again
//! - PUT  /companies/{id}/payroll/sick-pay/refund-basis   when the refund
//!   claim is booked (#490); the claims themselves come with the list.
//!
//! Reading and drafting take `LONN_SYKEPENGER_LES`, sending takes
//! `LONN_SYKEPENGER_SEND` (never a machine: a declaration names a person).
//! Neither is held by revisor or `les`: they read payroll, but have no
//! business knowing who is sick. Every read of stored forespørsler is
//! logged, and no answer carries a fødselsnummer.

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, lookup, require};
use crate::auth::{ApiError, AuthPerson};
use regnmed_core::sick_pay::{Basis, employer_period, monthly_income};
use regnmed_db::altinn_agent::Acting;
use regnmed_db::sick_pay as db;
use regnmed_db::sick_pay_refund as refund;
use regnmed_gov::sick_pay::{
    ChangeReason, EmployerPeriod, Income, Period, ReducedPay, Refund, RefundChange,
};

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
    if !access.has(Right::SickPayRead) {
        return Err(ApiError::Forbidden(Right::SickPayRead.slug()));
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

fn rail(state: &AppState) -> Result<std::sync::Arc<db::Rail>, ApiError> {
    state
        .sick_pay
        .clone()
        .ok_or_else(|| ApiError::BadRequest("forespørsler fra Nav er ikke satt opp her".into()))
}

fn periods(ps: &[(NaiveDate, NaiveDate)]) -> serde_json::Value {
    json!(
        ps.iter()
            .map(|(f, t)| json!({"fom": f, "tom": t}))
            .collect::<Vec<_>>()
    )
}

fn submission_json(s: &db::SubmissionView) -> serde_json::Value {
    json!({
        "id": s.id,
        "type": s.kind,
        "sendt_av": s.submitted_by,
        "sendt": s.created_at,
        "status": s.status,
        "feilkode": s.error_code,
        "feil": s.detail,
    })
}

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::SickPayRead).await?;
    db::log_read(&state.pool, company_id, person.person_id, "liste").await?;
    let requests = db::list(&state.pool, company_id).await?;
    Ok(Json(json!({
        "satt_opp": state.sick_pay.is_some(),
        "kan_sende": access.has(Right::SickPaySubmit),
        "telefon": db::company_phone(&state.pool, company_id).await?,
        "forespoersler": requests.iter().map(|r| json!({
            "id": r.nav_reference_id,
            "status": r.status,
            "underenhet": r.business_unit,
            "ansatt": r.employee.as_ref().map(|(id, name)| json!({"id": id, "navn": name})),
            "inntektsdato": r.income_date,
            "sykmeldt": periods(&r.sick_leave),
            "egenmeldt": periods(&r.self_certified),
            "agp_paakrevd": r.employer_period_required,
            "inntekt_paakrevd": r.income_required,
            "innsendinger": r.submissions.iter().map(submission_json).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        // Nav cannot ask about these: no underenhet registered.
        "uten_underenhet": db::employees_without_unit(&state.pool, company_id)
            .await?
            .iter()
            .map(|(id, name)| json!({"id": id, "navn": name}))
            .collect::<Vec<_>>(),
        "hentinger": db::last_fetches(&state.pool, company_id).await?,
        // The refund claim on Nav (#490): when it is booked, and what is.
        "refusjon": {
            "grunnlag": refund::basis(&state.pool, company_id).await?,
            "krav": refund::claims(&state.pool, company_id).await?.iter().map(|c| json!({
                "forespoersel": c.nav_reference_id,
                "maaned": c.month,
                "krav_ore": c.claimed_ore,
            })).collect::<Vec<_>>(),
            // What Nav paid, report by report.
            "oppgjor": regnmed_db::nav_settlement::reports(&state.pool, company_id).await?.iter().map(|r| json!({
                "rapport": r.nav_id,
                "utbetalt": r.paid_on,
                "belop_ore": r.amount_ore,
                "mot_krav_ore": r.claim_ore,
                "avgiftsfradrag_ore": r.contribution_basis_ore,
                "bilag": r.voucher_id,
                // 'before_start' or 'refused', with why: a person books it.
                "ikke_bokfort": r.not_booked,
                "avvist_fordi": r.refused_reason,
            })).collect::<Vec<_>>(),
            // Claimed against paid, and what stands on 1576.
            "per_ansatt": regnmed_db::nav_settlement::by_employee(&state.pool, company_id).await?.iter().map(|e| json!({
                "ansatt": e.name,
                // A payment that only lowered 1576 as a whole.
                "ikke_fordelt": e.nin.is_none(),
                "krav_ore": e.claimed_ore,
                "betalt_ore": e.paid_ore,
            })).collect::<Vec<_>>(),
            "saldo_ore": regnmed_db::nav_settlement::receivable_balance(&state.pool, company_id).await?,
            "oppgjor_satt_opp": state.sick_pay.as_ref().is_some_and(|r| r.settlement.is_some()),
        },
    })))
}

#[derive(Deserialize)]
pub struct RefundBasisRequest {
    #[serde(rename = "grunnlag")]
    basis: String,
}

/// PUT /companies/{id}/payroll/sick-pay/refund-basis: book the refund claim
/// when Nav approves it ('claim') or when Nav pays ('payment'). Takes
/// `LONN_SYKEPENGER_SEND`: whoever claims the refund decides how it is
/// booked, and a machine never decides an accounting policy.
pub async fn set_refund_basis(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(body): Json<RefundBasisRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SickPaySubmit).await?;
    refund::set_basis(&state.pool, company_id, &body.basis)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "grunnlag": body.basis })))
}

pub async fn fetch(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SickPayRead).await?;
    let rail = rail(&state)?;
    crate::terms::require_accepted(&state, company_id).await?;
    let by = person.display();
    let summary = db::fetch(
        &state.pool,
        company_id,
        &rail,
        by,
        Acting::Person(person.person_id),
    )
    .await
    .map_err(ApiError::domain)?;
    regnmed_db::schedule::ensure(
        &state.pool,
        company_id,
        regnmed_db::job::Kind::SickPayFetch,
        by,
    )
    .await?;
    Ok(Json(json!({
        "underenheter": summary.units,
        "antall": summary.listed,
        "nye": summary.new,
        "feilet": summary.failed,
        "statuser": summary.statuses,
        "refusjonskrav": summary.refund_claims,
        "oppgjor": summary.settlements,
        "oppgjor_ikke_bokfort": summary.settlements_not_booked,
    })))
}

/// Nav's own file for one settlement report: names, fødselsnumre and who
/// was paid sykepenger, so behind the sick-pay right and logged like every
/// other read of it. The voucher carries a nameless summary.
pub async fn settlement_report(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, nav_id)): Path<(Uuid, i64)>,
) -> Result<impl axum::response::IntoResponse, ApiError> {
    require(&state, person.person_id, company_id, Right::SickPayRead).await?;
    let csv = regnmed_db::nav_settlement::report_csv(&state.pool, company_id, nav_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    db::log_read(
        &state.pool,
        company_id,
        person.person_id,
        &format!("oppgjorsrapport {nav_id}"),
    )
    .await?;
    use axum::http::header;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "text/csv; charset=iso-8859-1".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"oppgjorsrapport-{nav_id}.csv\""),
            ),
        ],
        csv,
    ))
}

pub async fn draft(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, nav_reference_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SickPayRead).await?;
    let f = db::request(&state.pool, company_id, nav_reference_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    db::log_read(
        &state.pool,
        company_id,
        person.person_id,
        &nav_reference_id.to_string(),
    )
    .await?;
    let pairs = |ps: &[Period]| ps.iter().map(|p| (p.from, p.to)).collect::<Vec<_>>();
    let mut absence = pairs(&f.self_certified_periods);
    absence.extend(pairs(&f.sick_leave_periods));
    let employee = db::employee_for(&state.pool, company_id, &f).await?;
    // regnmed's own figure, beside Nav's: neither is chosen silently (§3).
    let mut own = serde_json::Value::Null;
    let mut monthly_salary: Option<i64> = None;
    if let Some((employee_id, _)) = &employee
        && let Some(basis) =
            regnmed_db::sick_pay::income_basis(&state.pool, company_id, *employee_id, f.income_date)
                .await
                .map_err(ApiError::Internal)?
    {
        monthly_salary = basis.employment.agreed_monthly_ore;
        let income = monthly_income(f.income_date, basis.employment, &basis.paid);
        let reasons: Vec<ChangeReason> = income.departures.iter().map(|&d| d.into()).collect();
        own = json!({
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
        });
    }
    let mut nav = serde_json::Value::Null;
    if f.income_required
        && let Some(rail) = &state.sick_pay
    {
        // Any failure, the route included, is Nav's figure missing, not
        // the draft failing: regnmed's own figure still stands.
        nav = match db::nav_income(
            &state.pool,
            company_id,
            rail,
            person.person_id,
            person.display(),
            nav_reference_id,
            f.income_date,
        )
        .await
        {
            Ok(n) => json!({
                "maneder": n.per_month.iter().map(|(m, ore)| json!({"maned": m, "belop_ore": ore}))
                    .collect::<Vec<_>>(),
                "gjennomsnitt_ore": n.average_ore,
            }),
            Err(e) => json!({"feil": format!("{e:#}")}),
        };
    }
    Ok(Json(json!({
        "id": nav_reference_id,
        "status": match f.status {
            regnmed_gov::sick_pay::ForespoerselStatus::Active => "AKTIV",
            regnmed_gov::sick_pay::ForespoerselStatus::Answered => "BESVART",
            regnmed_gov::sick_pay::ForespoerselStatus::Discarded => "FORKASTET",
        },
        "ansatt": employee.as_ref().map(|(id, name)| json!({"id": id, "navn": name})),
        "inntektsdato": f.income_date,
        "sykmeldt": periods(&pairs(&f.sick_leave_periods)),
        "egenmeldt": periods(&pairs(&f.self_certified_periods)),
        "agp_paakrevd": f.employer_period_required,
        "inntekt_paakrevd": f.income_required,
        // Suggestions a person confirms: the first 16 days of absence, and
        // the agreed monthly salary as the refund (always the full salary).
        "agp_forslag": periods(&employer_period(&absence)),
        "refusjon_forslag_ore": monthly_salary,
        "regnmed": own,
        "nav": nav,
        "telefon": db::company_phone(&state.pool, company_id).await?,
        "innsendinger": db::submissions(&state.pool, company_id, nav_reference_id)
            .await?
            .iter()
            .map(submission_json)
            .collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct RefundRequest {
    beloep_per_maaned_ore: i64,
    #[serde(default)]
    endringer: Vec<RefundChangeRequest>,
}

#[derive(Deserialize)]
pub struct RefundChangeRequest {
    beloep_ore: i64,
    startdato: NaiveDate,
}

#[derive(Deserialize)]
pub struct ReducedPayRequest {
    beloep_ore: i64,
    begrunnelse: String,
}

#[derive(Deserialize)]
pub struct SubmitRequest {
    /// The arbeidsgiverperiode as confirmed; sent only when Nav asked.
    #[serde(default)]
    agp: Vec<Period>,
    redusert_loenn: Option<ReducedPayRequest>,
    /// The beregnet månedsinntekt; sent only when Nav asked.
    #[serde(default)]
    inntekt_ore: i64,
    /// Nav's `InntektEndringAarsak` objects verbatim.
    #[serde(default)]
    endringsaarsaker: Vec<ChangeReason>,
    /// null: no refund claimed.
    refusjon: Option<RefundRequest>,
}

pub async fn submit(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, nav_reference_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<SubmitRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SickPaySubmit).await?;
    let rail = rail(&state)?;
    crate::terms::require_accepted(&state, company_id).await?;
    let answer = db::Answer {
        employer_period: EmployerPeriod {
            periods: request.agp,
            reduced_pay: request.redusert_loenn.map(|r| ReducedPay {
                amount_ore: r.beloep_ore,
                reason: r.begrunnelse,
            }),
        },
        income_ore: request.inntekt_ore,
        reasons: request.endringsaarsaker,
        refund: request.refusjon.map(|r| Refund {
            monthly_ore: r.beloep_per_maaned_ore,
            changes: r
                .endringer
                .into_iter()
                .map(|c| RefundChange {
                    amount_ore: c.beloep_ore,
                    from: c.startdato,
                })
                .collect(),
        }),
    };
    let id = db::submit(
        &state.pool,
        company_id,
        &rail,
        person.person_id,
        person.display(),
        nav_reference_id,
        answer,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "innsending": id, "status": "MOTTATT" })))
}

pub async fn status(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SickPayRead).await?;
    if !db::is_company_submission(&state.pool, company_id, submission_id).await? {
        return Err(ApiError::NotFound);
    }
    let rail = rail(&state)?;
    let status = db::refresh_status(
        &state.pool,
        company_id,
        &rail,
        submission_id,
        person.display(),
        Acting::Person(person.person_id),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "status": status })))
}
