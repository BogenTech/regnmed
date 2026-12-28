//! Lønn (docs/lonn.md, first part of #46):
//!
//! - GET/POST /companies/{id}/employees             employee register
//! - PUT  /companies/{id}/employees/{eid}/employment  arbeidsforhold for the a-melding
//! - PUT  /companies/{id}/employees/{eid}/end         the employment's last day (sluttdato)
//! - PUT  /companies/{id}/employees/{eid}/holiday-rate  the holiday pay rate from the next run
//! - GET/POST /companies/{id}/payroll               payroll runs
//! - GET  /companies/{id}/payroll/{rid}/slip/{eid}  payslip (PDF)
//! - GET  /companies/{id}/payroll/{rid}/amelding     a-melding preview / XML
//! - GET/POST /companies/{id}/payroll/{rid}/amelding/submissions   send + record
//! - POST /companies/{id}/payroll/{rid}/amelding/submissions/{sid}/feedback
//! - GET  /companies/{id}/payroll/months/{yyyy-mm}/amelding   ditto for a month
//!   without a payroll run (F108), with the same submissions/feedback routes
//! - GET  /companies/{id}/payroll/hours/{eid}       a month's logged hours + lock state
//!
//! Reading requires access; registering employees and running payroll
//! requires bokforing or admin. The fødselsnummer never leaves this
//! layer: the list carries the birth date, which is all anyone needs in
//! order to recognise an employee.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use chrono::Datelike;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response};
use regnmed_db::amelding_submission::Source;

fn employee_json(
    a: &regnmed_db::payroll::Employee,
    holiday_pay_owed_ore: i64,
) -> serde_json::Value {
    let year = chrono::Utc::now().year();
    json!({
        "id": a.id,
        "navn": a.name,
        "stilling": a.stilling,
        // Birth date, not fødselsnummer.
        "fodselsdato": a.birth_date,
        "ansatt_fra": a.employed_from,
        "ansatt_til": a.employed_to,
        "sluttarsak": a.end_reason,
        "manedslonn_ore": a.monthly_salary_ore,
        "timelonn_ore": a.hourly_wage_ore,
        "trekk_type": a.withholding_type,
        "trekk_prosent_bp": a.withholding_percent_bp,
        "trekk_tabell": a.withholding_table,
        "trekk_12_maneder": a.withholding_twelve_months,
        "frikort_grense_ore": a.tax_free_card_limit_ore,
        "feriepenger_bp": a.holiday_pay_bp,
        // The rate ferieloven § 10 nr. 3 calls for this year, when a current
        // employee's rate lacks the over-60 addition.
        "feriepenger_krevd_bp": a.birth_date
            .filter(|_| a.employed_to.is_none_or(|end| end.year() >= year))
            .and_then(|b| {
                regnmed_core::payroll::over_60_rate_due(a.holiday_pay_bp as i64, b.year(), year)
            }),
        // Earned here and not paid: what a final settlement has to cover.
        "feriepenger_til_gode_ore": holiday_pay_owed_ore,
        "bank_account": a.bank_account,
        "note": a.note,
        // The arbeidsforhold facts the a-melding requires (0073), and
        // which of them are still missing — named as the a-melding's own
        // refusal names them.
        "arbeidsforhold": details_json(&a.details),
        "amelding_mangler": a.amelding_missing(),
        // The linked portal user (docs/lonn.md, 0050) — null when the
        // employee has no portal access.
        "person": a.person_id.map(|pid| json!({
            "person_id": pid,
            "navn": a.person_name,
            "epost": a.person_email,
        })),
    })
}

fn details_json(d: &regnmed_db::payroll::EmploymentDetails) -> serde_json::Value {
    json!({
        "virksomhet_orgnr": d.business_unit_orgnumber,
        "yrkeskode": d.occupation_code,
        "stillingsprosent_bp": d.position_percent_bp,
        "timer_per_uke_hundredeler": d.full_time_hours_per_week_hundredths,
        "arbeidstidsordning": d.working_hours_scheme,
        "ansettelsesform": d.employment_form,
        "siste_lonnsendring": d.last_salary_change,
    })
}

/// The arbeidsforhold fields as they arrive on the wire — on employee
/// registration and on its own PUT.
#[derive(Deserialize, Default)]
pub struct EmploymentDetailsRequest {
    #[serde(rename = "virksomhet_orgnr")]
    business_unit_orgnumber: Option<String>,
    #[serde(rename = "yrkeskode")]
    occupation_code: Option<String>,
    #[serde(rename = "stillingsprosent_bp")]
    position_percent_bp: Option<i32>,
    #[serde(rename = "timer_per_uke_hundredeler")]
    full_time_hours_per_week_hundredths: Option<i32>,
    #[serde(rename = "arbeidstidsordning")]
    working_hours_scheme: Option<String>,
    #[serde(rename = "ansettelsesform")]
    employment_form: Option<String>,
    #[serde(rename = "siste_lonnsendring")]
    last_salary_change: Option<chrono::NaiveDate>,
}

impl EmploymentDetailsRequest {
    fn into_details(self) -> regnmed_db::payroll::EmploymentDetails {
        // An empty string from a form field means "not given", not a code.
        let text = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        regnmed_db::payroll::EmploymentDetails {
            business_unit_orgnumber: text(self.business_unit_orgnumber),
            occupation_code: text(self.occupation_code),
            position_percent_bp: self.position_percent_bp,
            full_time_hours_per_week_hundredths: self.full_time_hours_per_week_hundredths,
            working_hours_scheme: text(self.working_hours_scheme),
            employment_form: text(self.employment_form),
            last_salary_change: self.last_salary_change,
        }
    }
}

pub async fn list_employees(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRead).await?;
    let employees = regnmed_db::payroll::list_ansatte(&state.pool, company_id).await?;
    let owed = regnmed_db::payroll::holiday_pay_owed(&state.pool, company_id).await?;
    Ok(Json(json!({
        "ansatte": employees
            .iter()
            .map(|e| employee_json(e, owed.get(&e.id).copied().unwrap_or(0)))
            .collect::<Vec<_>>(),
        // The kodeliste values the a-melding accepts, served from the one
        // copy the renderer checks against.
        "koder": {
            "arbeidstidsordning": regnmed_core::amelding::WORKING_HOURS_SCHEMES,
            "ansettelsesform": regnmed_core::amelding::EMPLOYMENT_FORMS,
            "sluttarsak": regnmed_core::amelding::END_REASONS,
        },
        "can_fetch_tax_card": state.tax_card.is_some(),
    })))
}

#[derive(Deserialize)]
pub struct WithholdingRequest {
    #[serde(rename = "trekk_type")]
    kind: String,
    #[serde(rename = "trekk_prosent_bp")]
    percent_bp: Option<i32>,
    #[serde(rename = "trekk_tabell")]
    table: Option<i32>,
    reason: String,
}

/// Sets an employee's withholding by hand, with the reason on the trail.
/// A later skattekort replaces it.
pub async fn update_withholding(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<WithholdingRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    regnmed_db::payroll::set_withholding(
        &state.pool,
        company_id,
        employee_id,
        &regnmed_db::payroll::WithholdingChange {
            kind: request.kind,
            percent_bp: request.percent_bp,
            table: request.table,
            reason: request.reason,
        },
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn withholding_history(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRead).await?;
    let rows =
        regnmed_db::payroll::withholding_history(&state.pool, company_id, employee_id).await?;
    Ok(Json(json!({
        "history": rows.iter().map(|h| json!({
            "from": {
                "trekk_type": h.old_type,
                "trekk_prosent_bp": h.old_percent_bp,
                "trekk_tabell": h.old_table,
                "trekk_12_maneder": h.old_twelve_months,
                "frikort_grense_ore": h.old_tax_free_card_limit_ore,
            },
            "to": {
                "trekk_type": h.new_type,
                "trekk_prosent_bp": h.new_percent_bp,
                "trekk_tabell": h.new_table,
                "trekk_12_maneder": false,
                "frikort_grense_ore": null,
            },
            "reason": h.reason,
            "changed_by": h.changed_by,
            "at": h.created_at.to_rfc3339(),
        })).collect::<Vec<_>>(),
    })))
}

/// The company's business units from Enhetsregisteret, to suggest in the
/// employment form. An outage leaves the list empty: the field is still
/// typed by hand, so a registry problem never blocks registering someone.
pub async fn business_units(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRead).await?;
    let orgnumber = regnmed_db::payroll::company_orgnumber(&state.pool, company_id).await?;
    let units = regnmed_gov::brreg::BrregClient::from_env()
        .business_units(&orgnumber)
        .await
        .unwrap_or_else(|e| {
            eprintln!("business unit lookup for {orgnumber}: {e:#}");
            Vec::new()
        });
    Ok(Json(json!({
        "units": units.iter().map(|u| json!({
            "orgnumber": u.orgnumber,
            "name": u.name,
            "municipality": u.location.as_ref().and_then(|l| l.municipality.as_deref()),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct OccupationQuery {
    #[serde(default)]
    q: String,
}

/// Searches SSB's occupation catalogue by code or job title.
pub async fn occupations(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<OccupationQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRead).await?;
    Ok(Json(json!({
        "occupations": regnmed_core::occupation::search(&query.q, 12)
            .into_iter()
            .map(|(code, name)| json!({"code": code, "name": name}))
            .collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct CreateEmployeeRequest {
    #[serde(rename = "fodselsnummer")]
    nin: String,
    #[serde(rename = "navn")]
    name: String,
    stilling: Option<String>,
    #[serde(rename = "ansatt_fra")]
    employed_from: chrono::NaiveDate,
    #[serde(rename = "manedslonn_ore")]
    monthly_salary_ore: Option<i64>,
    #[serde(rename = "timelonn_ore")]
    hourly_wage_ore: Option<i64>,
    #[serde(default = "percent")]
    #[serde(rename = "trekk_type")]
    withholding_type: String,
    #[serde(rename = "trekk_prosent_bp")]
    withholding_percent_bp: Option<i32>,
    #[serde(rename = "trekk_tabell")]
    withholding_table: Option<i32>,
    /// Ferieloven §10: 1020 as a minimum, 1250 from the earning year the
    /// employee turns 59, higher on tariff.
    #[serde(default = "lovens_minimum")]
    #[serde(rename = "feriepenger_bp")]
    holiday_pay_bp: i32,
    bank_account: Option<String>,
    note: Option<String>,
    #[serde(flatten)]
    details: EmploymentDetailsRequest,
}

fn percent() -> String {
    "prosent".into()
}
fn lovens_minimum() -> i32 {
    1020
}

pub async fn create_employee(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateEmployeeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    let id = regnmed_db::payroll::create_employee(
        &state.pool,
        company_id,
        &regnmed_db::payroll::NewEmployee {
            nin: request.nin,
            name: request.name,
            stilling: request.stilling,
            employed_from: request.employed_from,
            monthly_salary_ore: request.monthly_salary_ore,
            hourly_wage_ore: request.hourly_wage_ore,
            withholding_type: request.withholding_type,
            withholding_percent_bp: request.withholding_percent_bp,
            withholding_table: request.withholding_table,
            holiday_pay_bp: request.holiday_pay_bp,
            bank_account: request.bank_account,
            note: request.note,
            details: request.details.into_details(),
        },
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "employee_id": id })))
}

/// Sets the arbeidsforhold facts the a-melding requires. A full
/// replacement: a field left out is cleared, so the form can undo a
/// mistake.
pub async fn update_employment(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<EmploymentDetailsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    regnmed_db::payroll::update_employment_details(
        &state.pool,
        company_id,
        employee_id,
        &request.into_details(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "updated": true })))
}

#[derive(Deserialize)]
pub struct EndEmploymentRequest {
    /// The last day of the employment; null clears a mistaken one. The
    /// key is REQUIRED (`deserialize_with` turns off serde's missing-
    /// Option default), so a misspelt key cannot clear an end date.
    #[serde(rename = "ansatt_til", deserialize_with = "Option::deserialize")]
    end: Option<chrono::NaiveDate>,
    /// Required with a date: the a-melding takes neither alone (F297).
    #[serde(rename = "sluttarsak")]
    reason: Option<String>,
}

/// Ends (or corrects the end of) an employment -- what stops the
/// a-melding reporting it every month (F108).
pub async fn end_employment(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<EndEmploymentRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    let end = match (request.end, request.reason.as_deref()) {
        (Some(date), Some(reason)) => Some((date, reason)),
        (None, None) => None,
        _ => {
            return Err(ApiError::BadRequest(
                "sluttdato og årsak til sluttdato må oppgis sammen".into(),
            ));
        }
    };
    regnmed_db::payroll::end_employment(&state.pool, company_id, employee_id, end)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "updated": true })))
}

#[derive(Deserialize)]
pub struct HolidayRateRequest {
    #[serde(rename = "feriepenger_bp")]
    holiday_pay_bp: i32,
}

/// Changes the holiday pay rate from the next run (docs/lonn.md).
pub async fn update_holiday_rate(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<HolidayRateRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    regnmed_db::payroll::update_holiday_rate(
        &state.pool,
        company_id,
        employee_id,
        request.holiday_pay_bp,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "updated": true })))
}

#[derive(Deserialize)]
pub struct BankAccountRequest {
    /// Eleven digits, with or without spaces and dots. Null clears it.
    bank_account: Option<String>,
}

/// Sets where the employee's pay goes (docs/betaling.md «Nettolønn»).
pub async fn update_bank_account(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<BankAccountRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    // An agent that read a forged request could send someone's pay elsewhere.
    if access.is_machine() {
        return Err(ApiError::Forbidden(
            "kontonummeret lønnen går til, endres av et menneske — ikke av en agent",
        ));
    }
    regnmed_db::payroll::set_bank_account(
        &state.pool,
        company_id,
        employee_id,
        request.bank_account.as_deref(),
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "updated": true })))
}

#[derive(Deserialize)]
pub struct AmeldingQuery {
    /// `json` (default) previews; `xml` downloads the melding itself.
    format: Option<String>,
}

/// The a-melding for one stored payroll run (docs/lonn.md).
///
/// The JSON form lists EVERYTHING that blocks delivery, so the
/// payroll person can fix it in one pass; `format=xml` returns the
/// melding only when that list is empty. Sending is `…/submissions`.
///
/// `LONN_KJOR`, not `LONN_LES`: the file carries every employee's
/// fødselsnummer, which the rest of the payroll API never shows — the
/// person who runs payroll and files the melding needs it, a reader
/// (or a revisor) does not.
pub async fn amelding(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<AmeldingQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRun).await?;
    let draft =
        regnmed_db::payroll::amelding_for_run(&state.pool, company_id, run_id, chrono::Utc::now())
            .await
            .map_err(ApiError::domain)?;
    amelding_response(draft, q)
}

/// The a-melding for a month WITHOUT a payroll run (docs/lonn.md, F108):
/// the arbeidsforhold alone. `period` is `YYYY-MM`. Same rights and same
/// shape as the run's.
pub async fn amelding_month(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, period)): Path<(Uuid, String)>,
    Query(q): Query<AmeldingQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRun).await?;
    let draft = regnmed_db::payroll::amelding_for_month(
        &state.pool,
        company_id,
        parse_month(&period)?,
        chrono::Utc::now(),
    )
    .await
    .map_err(ApiError::domain)?;
    amelding_response(draft, q)
}

fn parse_month(period: &str) -> Result<chrono::NaiveDate, ApiError> {
    chrono::NaiveDate::parse_from_str(&format!("{period}-01"), "%Y-%m-%d")
        .ok()
        .filter(|_| period.len() == 7)
        .ok_or_else(|| ApiError::BadRequest(format!("ugyldig måned «{period}» — bruk ÅÅÅÅ-MM")))
}

fn amelding_response(
    draft: regnmed_db::payroll::AmeldingDraft,
    q: AmeldingQuery,
) -> Result<Response, ApiError> {
    use axum::response::IntoResponse;
    let mut hindringer = draft.hindrances;
    // The renderer's own verdict only once ours is clean — otherwise it
    // repeats the first item of the list in other words.
    let xml = if hindringer.is_empty() {
        regnmed_core::amelding::render(&draft.melding)
            .map_err(|e| hindringer.push(e.to_string()))
            .ok()
    } else {
        None
    };
    let m = &draft.melding;
    if q.format.as_deref() == Some("xml") {
        let Some(xml) = xml else {
            return Err(ApiError::BadRequest(hindringer.join("\n")));
        };
        let filename = format!("a-melding-{}.xml", regnmed_core::amelding::period(m));
        return Ok(file_response(
            Vis::Attachment,
            &filename,
            "application/xml",
            xml,
        ));
    }
    Ok(Json(json!({
        "leverbar": hindringer.is_empty(),
        "hindringer": hindringer,
        // For a run: the month of the PAYMENT date, which is what the
        // melding reports.
        "kalendermaaned": regnmed_core::amelding::period(m),
        "inntektsmottakere": m.recipients.len(),
        "arbeidsgiveravgift_ore": m.employer_contribution_ore,
        // What Nav refunded in the month, already taken off the avgift.
        "refusjon_fradrag_ore": m.refund_deduction_ore,
        // The pension premium paid in the month, on top of the pay.
        "pensjonspremie_ore": m.pension_premium_ore,
        "pensjonsinnretninger": m.pension_providers,
    }))
    .into_response())
}

/// Skatteetatens verdict on THIS melding inside a tilbakemelding (which
/// covers the whole month): its `mottakstatus` and `avvik`.
fn verdict(feedback: &serde_json::Value, melding_id: &str) -> serde_json::Value {
    let received = feedback["mottak"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["mottattLeveranse"].as_array().into_iter().flatten())
        .find(|l| l["meldingsId"] == melding_id);
    match received {
        Some(l) => json!({ "mottakstatus": l["mottakstatus"], "avvik": l["avvik"] }),
        None => json!({ "mottakstatus": null, "avvik": null }),
    }
}

/// Every avvik Skatteetaten holds against a month, at any level of its
/// `mottattPeriode`. The delivery's own `avvik` says nothing about these:
/// a melding can be `mottatt` while the month is missing an arbeidsforhold.
fn month_deviations(block: &serde_json::Value) -> Vec<serde_json::Value> {
    fn walk(v: &serde_json::Value, employment: Option<&str>, out: &mut Vec<serde_json::Value>) {
        match v {
            serde_json::Value::Object(o) => {
                let employment = o
                    .get("arbeidsforholdId")
                    .and_then(|id| id.as_str())
                    .or(employment);
                for (key, child) in o {
                    if key == "avvik" {
                        out.extend(child.as_array().into_iter().flatten().map(|a| {
                            json!({
                                "id": a["id"],
                                "navn": a["navn"],
                                "detaljer": a["detaljer"].as_str().map(mask_national_ids),
                                "alvorlighetsgrad": a["alvorlighetsgrad"],
                                "arbeidsforhold_id": employment,
                            })
                        }));
                    } else {
                        walk(child, employment, out);
                    }
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|c| walk(c, employment, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(&block["mottattPeriode"], None, &mut out);
    out
}

/// Skatteetaten's free text can name the income recipient by national ID,
/// which the payroll summary never shows. Masks every run of exactly 11
/// digits, the shape of a fødselsnummer or D-nummer.
fn mask_national_ids(text: &str) -> String {
    fn flush(out: &mut String, digits: &mut String) {
        out.push_str(if digits.len() == 11 {
            "***********"
        } else {
            digits
        });
        digits.clear();
    }
    let (mut out, mut digits) = (String::with_capacity(text.len()), String::new());
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            flush(&mut out, &mut digits);
            out.push(c);
        }
    }
    flush(&mut out, &mut digits);
    out
}

/// The months to report again, or at all (`levert` false), for what Nav has
/// refunded or a pension premium, with the run whose a-melding it is (none: the month's own).
async fn unreported_contributions(
    state: &AppState,
    company_id: Uuid,
) -> Result<Vec<serde_json::Value>, ApiError> {
    Ok(
        regnmed_db::nav_refund_contribution::unreported(&state.pool, company_id)
            .await?
            .into_iter()
            .map(|m| json!({ "periode": m.period, "kjoring": m.run_id, "levert": m.delivered }))
            .collect(),
    )
}

/// Each month Skatteetaten has answered for, with what it holds against it.
async fn amelding_months(
    state: &AppState,
    company_id: Uuid,
) -> Result<Vec<serde_json::Value>, ApiError> {
    let months =
        regnmed_db::amelding_submission::latest_month_feedback(&state.pool, company_id).await?;
    Ok(months
        .iter()
        .map(|(period, block)| json!({ "periode": period, "avvik": month_deviations(block) }))
        .collect())
}

fn submission_json(
    s: &regnmed_db::amelding_submission::Submission,
    status: &regnmed_db::amelding_submission::SubmissionStatus,
) -> serde_json::Value {
    use regnmed_db::amelding_submission::SubmissionStatus as S;
    let mut v = json!({
        "id": s.id,
        "melding_id": s.melding_id,
        "periode": s.period,
        "erstatter_melding_id": s.replaces_melding_id,
        "opprettet": s.created_at,
        "opprettet_av": s.created_by,
        "status": status.slug(),
    });
    match status {
        S::NotDelivered { last_error } => v["siste_feil"] = json!(last_error),
        S::Delivered {
            dialog_id,
            forsendelse_id,
        } => {
            v["dialog_id"] = json!(dialog_id);
            v["forsendelse_id"] = json!(forsendelse_id);
        }
        S::Feedback {
            dialog_id,
            forsendelse_id,
            feedback,
        } => {
            v["dialog_id"] = json!(dialog_id);
            v["forsendelse_id"] = json!(forsendelse_id);
            v["tilbakemelding"] = verdict(feedback, &s.melding_id);
        }
    }
    v
}

pub async fn list_amelding_submissions(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    list_submissions(&state, &person, company_id, Source::Run(run_id)).await
}

pub async fn list_month_amelding_submissions(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, period)): Path<(Uuid, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let source = Source::Month(parse_month(&period)?);
    list_submissions(&state, &person, company_id, source).await
}

async fn list_submissions(
    state: &AppState,
    person: &AuthPerson,
    company_id: Uuid,
    source: Source,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(state, person.person_id, company_id, Right::PayrollRead).await?;
    let list =
        regnmed_db::amelding_submission::list_submissions(&state.pool, company_id, source).await?;
    Ok(Json(json!({
        "innsendinger": list.iter().map(|(s, st)| submission_json(s, st)).collect::<Vec<_>>(),
        "innsending_mulig": state.amelding.is_some(),
        "amelding_maaneder": amelding_months(state, company_id).await?,
        // Months whose a-melding lacks a refund from Nav or a pension premium.
        "avgift_ikke_meldt": unreported_contributions(state, company_id).await?,
    })))
}

#[derive(Deserialize, Default)]
pub struct SubmitRequest {
    /// Send a run that is already delivered as a replacement melding.
    #[serde(default, rename = "erstatt")]
    replace: bool,
}

/// Sends the run's a-melding to Skatteetaten (docs/lonn.md,
/// «Innsendingssporet»). The submission is STORED before it is sent: an
/// undelivered one is resent as it is (same body, same idempotency key),
/// and a delivered run is only sent again as an explicit replacement —
/// two meldinger for one month add up at Skatteetaten.
pub async fn submit_amelding(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    request: Option<Json<SubmitRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    submit(&state, &person, company_id, Source::Run(run_id), request).await
}

/// The same for a month without a payroll run (F108). Once the month gets
/// a run, the run's first melding replaces this one.
pub async fn submit_month_amelding(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, period)): Path<(Uuid, String)>,
    request: Option<Json<SubmitRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let source = Source::Month(parse_month(&period)?);
    submit(&state, &person, company_id, source, request).await
}

async fn submit(
    state: &AppState,
    person: &AuthPerson,
    company_id: Uuid,
    source: Source,
    request: Option<Json<SubmitRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(state, person.person_id, company_id, Right::PayrollRun).await?;
    let Some(rail) = state.amelding.clone() else {
        return Err(ApiError::BadRequest(
            "innsending av a-melding er ikke satt opp på denne serveren (Maskinporten)".into(),
        ));
    };
    crate::terms::require_accepted(state, company_id).await?;
    let replace = request.map(|Json(r)| r.replace).unwrap_or_default();
    let by = person.display();
    let s = regnmed_db::amelding_submission::prepare_submission(
        &state.pool,
        company_id,
        source,
        replace,
        by,
    )
    .await
    .map_err(ApiError::domain)?;
    let orgnumber = regnmed_db::company_settings(&state.pool, company_id)
        .await?
        .orgnumber;
    let route = regnmed_db::altinn_agent::route(
        &state.pool,
        company_id,
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
        "amelding",
        s.id,
    )
    .await?;
    let tokens = rail.tokens.via(&route);
    match rail
        .client
        .submit(
            &tokens,
            &orgnumber,
            &s.period,
            s.body.clone(),
            s.idempotency_key,
        )
        .await
    {
        Ok(receipt) => {
            regnmed_db::amelding_submission::record_receipt(
                &state.pool,
                s.id,
                &receipt.dialog_id,
                &receipt.forsendelse_id,
                by,
            )
            .await?;
            ensure_event_subscription(
                state,
                &tokens,
                &rail.events,
                rail.events_endpoint.as_deref(),
                company_id,
                &orgnumber,
                regnmed_gov::altinn_events::AMELDING_RESOURCE,
                by,
            )
            .await;
        }
        Err(e) => {
            regnmed_db::amelding_submission::record_failure(&state.pool, s.id, &e.to_string(), by)
                .await?;
            return Err(ApiError::BadRequest(format!(
                "Skatteetaten tok ikke imot a-meldingen: {e}. Den er lagret og sendes uendret \
                 (samme idempotensnøkkel) neste gang du sender — den telles ikke dobbelt."
            )));
        }
    }
    let (s, status) =
        regnmed_db::amelding_submission::submission(&state.pool, company_id, s.id).await?;
    Ok(Json(submission_json(&s, &status)))
}

/// Fetches Skatteetatens tilbakemelding for a delivered submission and
/// stores it. Answers with the submission as it stands — still
/// `levert` when Skatteetaten has not answered yet.
/// Fetches the feedback for a delivered submission and stores it when
/// Skatteetaten has produced it. Shared by the button and the webhook.
async fn fetch_feedback(
    state: &AppState,
    rail: &crate::AmeldingRail,
    company_id: Uuid,
    s: &regnmed_db::amelding_submission::Submission,
    status: &regnmed_db::amelding_submission::SubmissionStatus,
    by: &str,
    acting: regnmed_db::altinn_agent::Acting,
) -> anyhow::Result<()> {
    let regnmed_db::amelding_submission::SubmissionStatus::Delivered {
        dialog_id,
        forsendelse_id,
    } = status
    else {
        return Ok(());
    };
    let orgnumber = regnmed_db::company_settings(&state.pool, company_id)
        .await?
        .orgnumber;
    let receipt = regnmed_gov::amelding::Receipt {
        dialog_id: dialog_id.clone(),
        forsendelse_id: forsendelse_id.clone(),
        meldings_id: s.melding_id.clone(),
    };
    let route =
        regnmed_db::altinn_agent::route(&state.pool, company_id, acting, "amelding", s.id).await?;
    if let Some(feedback) = rail
        .client
        .feedback(&rail.tokens.via(&route), &orgnumber, &receipt)
        .await?
    {
        regnmed_db::amelding_submission::record_feedback(&state.pool, s.id, feedback, by).await?;
    }
    Ok(())
}

/// Subscribes the company to Dialogporten's transmission events for its
/// dialogs under `resource`, so Skatteetaten's answer arrives at
/// `/webhooks/altinn`. A recorded subscription is checked with Altinn on
/// every delivery and replaced when Altinn answers 404: it can disappear
/// there while our row stays (311032240 in TT02, November 2026), and the
/// row alone would then keep events off for good. Best effort: without it
/// the fetch button still works, so a failure is logged, never returned to
/// the person who just sent.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ensure_event_subscription(
    state: &AppState,
    tokens: &regnmed_gov::maskinporten::SystemUserTokens<'_>,
    events: &regnmed_gov::altinn_events::EventsClient,
    endpoint: Option<&str>,
    company_id: Uuid,
    orgnumber: &str,
    resource: &str,
    by: &str,
) {
    use regnmed_gov::altinn_events::TRANSMISSION_CREATED;
    let Some(endpoint) = endpoint else {
        return;
    };
    let result = async {
        if let Some(id) = regnmed_db::amelding_submission::event_subscription(
            &state.pool,
            company_id,
            resource,
            TRANSMISSION_CREATED,
            endpoint,
            tokens.firm(),
        )
        .await?
        {
            // An error here is not a lost subscription: leave it be. The row
            // is this route's own, so `None` means Altinn lost it (404); a
            // 403 can still come from a row written before migration 0146.
            if events.subscription(tokens, orgnumber, id).await?.is_some() {
                return Ok(());
            }
            eprintln!(
                "altinn events: subscription {id} for company {company_id} is gone at Altinn; subscribing again"
            );
        }
        let subscription = events
            .subscribe(tokens, orgnumber, endpoint, resource)
            .await?;
        regnmed_db::amelding_submission::record_event_subscription(
            &state.pool,
            company_id,
            subscription.id,
            resource,
            TRANSMISSION_CREATED,
            endpoint,
            tokens.firm(),
            by,
        )
        .await
    }
    .await;
    if let Err(e) = result {
        eprintln!("altinn events: could not subscribe company {company_id}: {e:#}");
    }
}

/// `POST /webhooks/altinn` — Altinn Events' webhook. Public: Altinn does not
/// authenticate or sign its deliveries, so NOTHING in the event is trusted.
/// It is a hint naming a dialog; the feedback is then fetched through our
/// own systembruker-authenticated client, and only for a submission we
/// delivered and are still waiting on. The answer is always 2xx — an
/// unknown dialog is not an error worth Altinn retrying, and a failed
/// fetch leaves the button as the fallback.
pub async fn altinn_event(
    State(state): State<AppState>,
    Json(event): Json<regnmed_gov::altinn_events::CloudEvent>,
) -> axum::http::StatusCode {
    use regnmed_gov::altinn_events::{
        AMELDING_RESOURCE, SHAREHOLDER_RETURN_RESOURCE, TRANSMISSION_CREATED,
    };
    let ok = axum::http::StatusCode::OK;
    // Only a new transmission can carry an answer; the subscription's
    // validation event and anything else are acknowledged and dropped.
    if event.kind != TRANSMISSION_CREATED {
        return ok;
    }
    if let (Some(SHAREHOLDER_RETURN_RESOURCE), Some(dialog)) =
        (event.resource.as_deref(), event.resourceinstance.as_deref())
    {
        crate::share_register::outcome_event(&state, dialog).await;
        return ok;
    }
    let (Some(rail), Some(AMELDING_RESOURCE), Some(dialog)) = (
        state.amelding.clone(),
        event.resource.as_deref(),
        event.resourceinstance.as_deref(),
    ) else {
        return ok;
    };
    let waiting =
        match regnmed_db::amelding_submission::awaiting_feedback_for_dialog(&state.pool, dialog)
            .await
        {
            Ok(waiting) => waiting,
            Err(e) => {
                eprintln!("altinn events: looking up dialog {dialog}: {e:#}");
                return ok;
            }
        };
    for (company_id, s) in waiting {
        let result = async {
            let (_, status) =
                regnmed_db::amelding_submission::submission(&state.pool, company_id, s.id).await?;
            fetch_feedback(
                &state,
                &rail,
                company_id,
                &s,
                &status,
                "altinn-events",
                regnmed_db::altinn_agent::Acting::FollowUp,
            )
            .await
        }
        .await;
        if let Err(e) = result {
            eprintln!("altinn events: feedback for submission {}: {e:#}", s.id);
        }
    }
    ok
}

pub async fn amelding_feedback(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, _run_id, submission_id)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    feedback(&state, &person, company_id, submission_id).await
}

pub async fn month_amelding_feedback(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, _period, submission_id)): Path<(Uuid, String, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    feedback(&state, &person, company_id, submission_id).await
}

async fn feedback(
    state: &AppState,
    person: &AuthPerson,
    company_id: Uuid,
    submission_id: Uuid,
) -> Result<Json<serde_json::Value>, ApiError> {
    use regnmed_db::amelding_submission::SubmissionStatus as S;
    require(state, person.person_id, company_id, Right::PayrollRun).await?;
    let (s, status) =
        regnmed_db::amelding_submission::submission(&state.pool, company_id, submission_id)
            .await
            .map_err(ApiError::domain)?;
    if matches!(status, S::Delivered { .. }) {
        let Some(rail) = state.amelding.clone() else {
            return Err(ApiError::BadRequest(
                "innsending av a-melding er ikke satt opp på denne serveren (Maskinporten)".into(),
            ));
        };
        fetch_feedback(
            state,
            &rail,
            company_id,
            &s,
            &status,
            person.display(),
            regnmed_db::altinn_agent::Acting::Person(person.person_id),
        )
        .await
        .map_err(|e| ApiError::domain(e.context("kunne ikke hente tilbakemeldingen")))?;
    }
    let (s, status) =
        regnmed_db::amelding_submission::submission(&state.pool, company_id, submission_id).await?;
    Ok(Json(submission_json(&s, &status)))
}

#[derive(Deserialize)]
pub struct YearQuery {
    year: Option<i32>,
}

fn run_json(k: &regnmed_db::payroll::PayrollRun) -> serde_json::Value {
    json!({
        "id": k.id,
        "ar": k.year,
        "maned": k.month,
        "utbetalt_dato": k.paid_date,
        "sone": k.zone,
        "brutto_ore": k.sum.gross_ore,
        "feriepenger_utbetalt_ore": k.sum.holiday_pay_paid_ore,
        "forskuddstrekk_ore": k.sum.withholding_ore,
        "kjoregodtgjorelse_ore": k.sum.allowance_ore,
        "netto_ore": k.sum.net_ore,
        "feriepengeavsetning_ore": k.sum.holiday_pay_accrual_ore,
        "aga_ore": k.sum.employer_contribution_ore,
        "aga_feriepenger_ore": k.sum.employer_contribution_holiday_pay_ore,
        "lonnskostnad_ore": k.sum.payroll_cost_ore(),
        "voucher_id": k.voucher_id,
        // Undone (docs/lonn.md «Rette en lønnskjøring»); `gjelder_i_amelding`
        // while Skatteetaten still counts what it reported.
        "tilbakefort": k.reversal.as_ref().map(|r| json!({
            "voucher_id": r.voucher_id,
            "begrunnelse": r.note,
            "av": r.created_by,
            "tidspunkt": r.created_at,
            "gjelder_i_amelding": r.still_reported,
        })),
        // The reversed run for the same month this one took over for.
        "erstatter_kjoring": k.replaces_run_id,
        "ansatte": k.employees.iter().map(|(id, name)| json!({
            "employee_id": id, "navn": name,
        })).collect::<Vec<_>>(),
    })
}

pub async fn list_payroll(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<YearQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRead).await?;
    let runs = regnmed_db::payroll::list_kjoringer(&state.pool, company_id, q.year).await?;
    Ok(Json(json!({
        "kjoringer": runs.iter().map(run_json).collect::<Vec<_>>(),
        "amelding_maaneder": amelding_months(&state, company_id).await?,
        // Months whose a-melding lacks a refund from Nav or a pension premium.
        "avgift_ikke_meldt": unreported_contributions(&state, company_id).await?,
    })))
}

#[derive(Deserialize)]
pub struct ReverseRunRequest {
    /// Why the run was wrong: the documentation of the reversal.
    #[serde(rename = "begrunnelse")]
    note: String,
}

/// Undoes a payroll run so the month can be run again (docs/lonn.md
/// «Rette en lønnskjøring»). The reversal voucher takes the run's own date,
/// or today when that period is locked.
pub async fn reverse_run(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<ReverseRunRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRun).await?;
    let reversal = regnmed_db::payroll::reverse_payroll_run(
        &state.pool,
        company_id,
        run_id,
        &request.note,
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    let posted = &reversal.posted;
    Ok(Json(json!({
        "voucher_id": posted.id,
        "voucher": format!("{}-{}", posted.fiscal_year, posted.voucher_number),
        "bank_unmatched": reversal.bank_unmatched,
    })))
}

#[derive(Deserialize)]
pub struct PayrollLine {
    employee_id: Uuid,
    /// Omitted uses the employee's månedslønn.
    #[serde(rename = "brutto_ore")]
    gross_ore: Option<i64>,
    #[serde(default)]
    #[serde(rename = "feriepenger_ore")]
    holiday_pay_ore: i64,
    /// How much of the holiday pay is the over-60 supplement. Omitted, the
    /// run works it out for last year's whole accrual and refuses otherwise.
    #[serde(default)]
    holiday_pay_supplement_ore: Option<i64>,
    /// Pay from hours logged this month instead. The timesheet month
    /// must be locked first (docs/lonn.md).
    #[serde(default)]
    #[serde(rename = "fra_timer")]
    from_timesheet: bool,
    /// Death, or paid regularly with each wage payment under an agreement
    /// (skattebetalingsforskriften § 5-7-1 (1) c and d).
    #[serde(default)]
    #[serde(rename = "feriepenger_trekkfri")]
    holiday_pay_exempt: bool,
    /// Final settlement: pay all earned holiday pay, this run's included,
    /// instead of `feriepenger_ore` (ferieloven § 11 nr. 3).
    #[serde(default)]
    #[serde(rename = "feriepenger_alt")]
    settle_holiday_pay: bool,
}

#[derive(Deserialize)]
pub struct RunPayrollRequest {
    #[serde(rename = "ar")]
    year: i32,
    #[serde(rename = "maned")]
    month: u32,
    #[serde(rename = "utbetalt_dato")]
    paid_date: chrono::NaiveDate,
    /// Arbeidsgiveravgiftssone: I, II, III, IV, IVa or V. Ia is refused
    /// — its reduced rate is bounded by a yearly fribeløp regnmed
    /// cannot see in full (docs/lonn.md).
    #[serde(rename = "sone")]
    zone: String,
    #[serde(rename = "linjer")]
    lines: Vec<PayrollLine>,
    /// The trekkpålegg set the preview returned (`trekkpalegg_sett`),
    /// sent back unchanged when booking. Required when an order applies.
    #[serde(rename = "trekkpalegg_sett", default)]
    garnishment_set: Option<Vec<GarnishmentKey>>,
}

/// One order in the set: (registrering, versjon) for a hand entry,
/// (trekkid, trekkversjon) for an order fetched from Skatteetaten.
#[derive(Deserialize, serde::Serialize, Clone)]
#[serde(untagged)]
pub enum GarnishmentKey {
    Registered {
        #[serde(rename = "registrering")]
        order: Uuid,
        #[serde(rename = "versjon")]
        version: i32,
    },
    Fetched {
        #[serde(rename = "trekkid")]
        external_id: String,
        #[serde(rename = "trekkversjon")]
        external_version: i32,
    },
}

impl From<GarnishmentKey> for regnmed_db::garnishment::Key {
    fn from(k: GarnishmentKey) -> Self {
        match k {
            GarnishmentKey::Registered { order, version } => Self::Registered(order, version),
            GarnishmentKey::Fetched {
                external_id,
                external_version,
            } => Self::Fetched(external_id, external_version),
        }
    }
}

impl From<regnmed_db::garnishment::Key> for GarnishmentKey {
    fn from(k: regnmed_db::garnishment::Key) -> Self {
        match k {
            regnmed_db::garnishment::Key::Registered(order, version) => {
                Self::Registered { order, version }
            }
            regnmed_db::garnishment::Key::Fetched(external_id, external_version) => Self::Fetched {
                external_id,
                external_version,
            },
        }
    }
}

#[derive(Deserialize)]
pub struct RunQuery {
    /// `true` computes the run and returns it without booking anything
    /// (no voucher, no voucher number, no payroll row).
    #[serde(default)]
    preview: bool,
}

pub async fn run_payroll(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<RunQuery>,
    Json(request): Json<RunPayrollRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::PayrollRun).await?;
    // Who owes what is for LONN_LES (docs/trekkpalegg.md §3 point 4); the
    // set itself is opaque ids, needed to book.
    let sees_garnishments = access.has(Right::PayrollRead);
    let poster: Vec<_> = request
        .lines
        .iter()
        .map(|l| regnmed_db::payroll::PayrollEntry {
            employee_id: l.employee_id,
            gross_ore: l.gross_ore,
            holiday_pay_ore: l.holiday_pay_ore,
            holiday_pay_supplement_ore: l.holiday_pay_supplement_ore,
            from_timesheet: l.from_timesheet,
            holiday_pay_exempt: l.holiday_pay_exempt,
            settle_holiday_pay: l.settle_holiday_pay,
        })
        .collect();
    let run = if q.preview {
        regnmed_db::payroll::preview_payroll(
            &state.pool,
            company_id,
            request.year,
            request.month,
            request.paid_date,
            &request.zone,
            &poster,
        )
        .await
    } else {
        let set: Option<Vec<regnmed_db::garnishment::Key>> = request
            .garnishment_set
            .clone()
            .map(|s| s.into_iter().map(Into::into).collect());
        regnmed_db::payroll::run_payroll_as_previewed(
            &state.pool,
            company_id,
            request.year,
            request.month,
            request.paid_date,
            &request.zone,
            &poster,
            person.display(),
            set.as_deref(),
        )
        .await
    }
    .map_err(ApiError::domain)?;

    Ok(Json(json!({
        "kjoring": run_json(&run),
        "linjer": run.lines.iter().map(|l| json!({
            "employee_id": l.employee_id,
            "navn": l.name,
            "brutto_ore": l.calculation.gross_ore,
            "feriepenger_ore": l.calculation.holiday_pay_ore,
            "feriepenger_trekkfri": l.holiday_pay_exempt,
            "forskuddstrekk_ore": l.calculation.withholding_ore,
            "kjoregodtgjorelse_ore": l.calculation.allowance_ore,
            "netto_ore": l.calculation.net_ore,
            "feriepengeavsetning_ore": l.holiday_pay_accrual_ore,
            "aga_feriepenger_ore": l.employer_contribution_holiday_pay_ore,
            "halv_trekk": l.calculation.half_withholding,
            "trekkpalegg": if sees_garnishments {
                l.garnishments.iter().map(|w| garnishment_json(company_id, w)).collect()
            } else {
                Vec::new()
            },
        })).collect::<Vec<_>>(),
        "trekkpalegg_sett": run.garnishment_set.iter().cloned().map(GarnishmentKey::from)
            .collect::<Vec<_>>(),
        "trekkpalegg_konto": run.garnishment_account,
        "advarsler": run.warnings,
        "forhandsvisning": q.preview,
    })))
}

fn garnishment_json(company_id: Uuid, w: &regnmed_db::payroll::Withheld) -> serde_json::Value {
    let o = &w.order;
    let mut j = json!({
        "versjon": o.version,
        "type": o.kind.slug(),
        "belop_ore": match o.size { regnmed_core::garnishment::Size::AmountOre(a) => Some(a), _ => None },
        "prosent_bp": match o.size { regnmed_core::garnishment::Size::PercentBp(p) => Some(p), _ => None },
        "kid": o.kid,
        "mottaker_orgnr": o.payee_orgnumber,
        "onsket_ore": w.wanted_ore,
        "trukket_ore": w.withheld_ore,
    });
    let source = match &o.source {
        regnmed_db::garnishment::Source::Registered {
            id,
            letter_id,
            letter_filename,
        } => json!({
            "registrering": id,
            "brev_url": crate::garnishment::letter_url(company_id, *letter_id),
            "brev_filnavn": letter_filename,
        }),
        regnmed_db::garnishment::Source::Fetched {
            external_id,
            case_number,
            ..
        } => json!({
            "trekkid": external_id,
            "trekkversjon": o.version,
            "saksnummer": case_number,
        }),
    };
    j.as_object_mut()
        .expect("object")
        .extend(source.as_object().expect("object").clone());
    j
}

/// The payslip for one employee in one run, as PDF.
///
/// Rendered on demand rather than stored: the payroll line is
/// insert-only, so the same line yields the same bytes forever — and
/// not storing it means one fewer copy of personal data to guard. That
/// is the opposite choice from the faktura PDF, where the document *is*
/// the salgsdokument and must be kept exactly as issued.
pub async fn payslip_pdf(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, run_id, employee_id)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<Response, ApiError> {
    // Sin egen slipp får man alltid; andres krever LONNSSLIPP_LES_ALLE.
    // Note this is NOT #55: that issue takes LONNSSLIPP_LES_ALLE OUT of
    // the reading bundle. Here only the scope is added, without changing
    // who has what.
    let role = require(&state, person.person_id, company_id, Right::PayslipReadOwn).await?;
    if !role.has(Right::PayslipReadAll) {
        let owner =
            regnmed_db::payroll::employee_person(&state.pool, company_id, employee_id).await?;
        if owner != Some(person.own_id()) {
            return Err(ApiError::NotFound);
        }
    }
    let input = regnmed_db::payroll::payslip(&state.pool, company_id, run_id, employee_id)
        .await
        .map_err(|_| ApiError::NotFound)?;
    let filename = format!("lonnsslipp-{}-{:02}.pdf", input.year, input.month);
    let pdf = regnmed_core::payslip::render_payslip(&input);
    Ok(file_response(
        Vis::Inline,
        &filename,
        "application/pdf",
        pdf,
    ))
}

#[derive(Deserialize)]
pub struct HoursQuery {
    #[serde(rename = "ar")]
    year: i32,
    #[serde(rename = "maned")]
    month: u32,
}

/// What an employee's logged hours come to for a month, and whether the
/// timesheet is locked — so the portal can offer hours-based pay only
/// when it is actually safe to run.
pub async fn payroll_hours(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<HoursQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRead).await?;
    let g = regnmed_db::payroll::hour_basis(&state.pool, company_id, employee_id, q.year, q.month)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "minutter": g.minutes,
        "timesats_ore": g.hourly_rate_ore,
        "belop_ore": g.amount_ore,
        "laast": g.locked,
    })))
}

#[derive(Deserialize)]
pub struct LinkRequest {
    person_id: Uuid,
}

/// Manually links an employee to an EXISTING portal user — the fallback
/// when the invitation path (invite with `employee_id`) does not fit.
/// The picker in the portal is limited to the company's members; the
/// guards here hold regardless of what the UI sends: unlinked employee
/// only, humans only, one employee per person (docs/lonn.md).
pub async fn link_employee(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<LinkRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    regnmed_db::payroll::link_employee_person(
        &state.pool,
        company_id,
        employee_id,
        request.person_id,
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "koblet": true })))
}

/// Clears the link. Re-linking afterwards is a fresh, audited decision.
pub async fn unlink_employee(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollWrite).await?;
    regnmed_db::payroll::unlink_employee_person(
        &state.pool,
        company_id,
        employee_id,
        person.person_id,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "frakoblet": true })))
}

/// Who linked whom, when — read when a link is questioned.
pub async fn employee_link_history(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, employee_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::PayrollRead).await?;
    let rader =
        regnmed_db::payroll::employee_link_history(&state.pool, company_id, employee_id).await?;
    Ok(Json(json!({
        "historikk": rader.iter().map(|h| json!({
            "endring": h.change,
            "kilde": h.source,
            "person": h.person_name,
            "utfort_av": h.performed_by,
            "tidspunkt": h.created_at.to_rfc3339(),
        })).collect::<Vec<_>>(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_request_has_no_default_zone() {
        let mut body = json!({
            "ar": 2026,
            "maned": 11,
            "utbetalt_dato": "2026-11-23",
            "linjer": [],
        });
        assert!(serde_json::from_value::<RunPayrollRequest>(body.clone()).is_err());
        body["sone"] = json!("IV");
        let request: RunPayrollRequest = serde_json::from_value(body).unwrap();
        assert_eq!(request.zone, "IV");
    }
}
