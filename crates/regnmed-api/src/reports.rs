//! Report endpoints — the web is the product; the CLI wraps the same
//! crate functions for ops. Every report a user or workflow can trigger
//! is exposed here, guarded per company through the engagement model:
//! any access level (admin/bokforing/les — revisor included) may read
//! reports, since reports never mutate the ledger.
//!
//! Routes (all require a Bearer token):
//! - GET /companies/{id}/reports/mva?year=&termin=      → JSON spesifikasjon
//! - GET /companies/{id}/reports/mva-melding?year=&termin= → XML download
//! - GET /companies/{id}/reports/saft?year= (or from=&to=) → XML download

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use chrono::NaiveDate;
use regnmed_core::vat::{Direction, Period, direction};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response};

/// 404 (not 403) when the person has no path to the company: a caller
/// without access must not learn that the company exists.

/// Resolves the company's ordning for the year and validates the
/// periode number against it (docs/mva.md, #51).
pub(crate) async fn scheme_period(
    state: &AppState,
    company_id: Uuid,
    year: i32,
    period: u8,
) -> Result<(regnmed_core::vat::PeriodScheme, Period), ApiError> {
    let jan1 = NaiveDate::from_ymd_opt(year, 1, 1)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?;
    let scheme = regnmed_db::period_scheme_on(&state.pool, company_id, jan1).await?;
    let period = scheme.new_period(year, period).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "terminen må være 1–{} under ordningen {}",
            scheme.period_count(),
            scheme.as_str()
        ))
    })?;
    Ok((scheme, period))
}

#[derive(Deserialize)]
pub struct VatPeriodQuery {
    year: i32,
    #[serde(rename = "termin")]
    period: u8,
}

pub async fn vat_report(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<VatPeriodQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let (scheme, period) = scheme_period(&state, company_id, query.year, query.period).await?;

    let lines = regnmed_db::vat_specification(
        &state.pool,
        company_id,
        scheme.start(period),
        scheme.end(period),
    )
    .await?;

    // Payable-positive per line, by the same rule as the mva-melding:
    // what is owed on the screen is what the return will say.
    let effects: Vec<i64> = lines
        .iter()
        .map(|l| regnmed_core::vat::payable_effect_ore(&l.code, l.tax_ore))
        .collect();
    let (output, input) = regnmed_core::vat::vat_totals(&lines);

    Ok(Json(json!({
        "year": period.year,
        "termin": period.number,
        "ordning": scheme.as_str(),
        "antall_perioder": scheme.period_count(),
        "label": scheme.label(period),
        "frist": scheme.deadline(period).to_string(),
        "start": scheme.start(period).to_string(),
        "end": scheme.end(period).to_string(),
        "lines": lines.iter().zip(&effects).map(|(l, effect)| json!({
            "code": l.code,
            "description": l.description,
            "rate_bp": l.rate_bp,
            "grunnlag_ore": l.basis_ore,
            "avgift_ore": l.tax_ore,
            "virkning_ore": effect,
            "retning": match direction(&l.code) {
                Direction::Output => "utgaende",
                Direction::Input => "inngaende",
                Direction::ReverseChargeDeductible => "omvendt_med_fradrag",
                Direction::ReverseChargeNonDeductible => "omvendt_uten_fradrag",
                Direction::CostMarker => "kostnadsmarkor",
                Direction::None => "annen",
            },
        })).collect::<Vec<_>>(),
        "utgaende_ore": output,
        "inngaende_ore": input,
        "netto_ore": output - input,
    })))
}

#[derive(Deserialize)]
pub struct VatPostingsQuery {
    year: i32,
    #[serde(rename = "termin")]
    period: u8,
    #[serde(rename = "kode")]
    code: String,
}

/// The postings behind one line of the spesifikasjon — what the
/// accountant opens before filing.
pub async fn vat_postings(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<VatPostingsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let (scheme, period) = scheme_period(&state, company_id, query.year, query.period).await?;
    let (postings, total) = regnmed_db::vat_postings(
        &state.pool,
        company_id,
        scheme.start(period),
        scheme.end(period),
        &query.code,
        500,
    )
    .await?;
    Ok(Json(json!({
        "kode": query.code,
        "total": total,
        "postings": postings.iter().map(|p| json!({
            "voucher_id": p.voucher_id,
            "voucher": p.voucher_label,
            "date": p.date.to_string(),
            "account": p.account,
            "account_name": p.account_name,
            "description": p.description,
            "party_no": p.party_no,
            "grunnlag_ore": p.basis_ore,
            "rate_bp": p.rate_bp,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn vat_return(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<VatPeriodQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let built = build_vat_return(&state, company_id, query.year, query.period).await?;
    let (orgnumber, period) = (&built.message.orgnumber, built.message.period);
    let filename = format!(
        "mva-melding_{}_{}-termin{}.xml",
        orgnumber, period.year, period.number
    );
    Ok(xml_download(built.xml, &filename))
}

pub(crate) struct BuiltVatReturn {
    pub scheme: regnmed_core::vat::PeriodScheme,
    pub message: regnmed_core::vat_return::VatReturn,
    pub xml: String,
}

/// The melding for a period as the ledger stands now.
pub(crate) async fn build_vat_return(
    state: &AppState,
    company_id: Uuid,
    year: i32,
    period: u8,
) -> Result<BuiltVatReturn, ApiError> {
    let (scheme, period) = scheme_period(state, company_id, year, period).await?;
    let built = regnmed_db::vat_filing::build(&state.pool, company_id, scheme, period)
        .await?
        .ok_or_else(|| {
            ApiError::BadRequest(format!(
                "no VAT postings in {} — nothing to report",
                scheme.label(period)
            ))
        })?;
    Ok(BuiltVatReturn {
        scheme,
        message: built.message,
        xml: built.xml,
    })
}

#[derive(Deserialize)]
pub struct SaftQuery {
    year: Option<i32>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    /// Norwegian SAF-T requires a contact person in the header; defaults
    /// to the authenticated person's name.
    contact_first: Option<String>,
    contact_last: Option<String>,
}

pub async fn saft_export(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<SaftQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;

    let (start, end) = match (query.year, query.from, query.to) {
        // year= betyr regnskapsåret; definisjonen ligger i
        // regnmed-core::fiscal_year (docs/regelverk.md, #52).
        (Some(year), None, None) => regnmed_core::fiscal_year::period(year)
            .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?,
        (None, Some(from), Some(to)) if from <= to => (from, to),
        _ => {
            return Err(ApiError::BadRequest(
                "pass year=, or from= and to= (from before to)".into(),
            ));
        }
    };
    // Income-statement accounts restart every year, so a selection across
    // New Year would mix two years in one closing balance.
    if regnmed_core::fiscal_year::of(start) != regnmed_core::fiscal_year::of(end) {
        return Err(ApiError::BadRequest(
            "En SAF-T-fil gjelder ett regnskapsår. Velg en periode innenfor samme år.".into(),
        ));
    }

    // The exporting person is the natural header contact.
    let (first, last) = match (&query.contact_first, &query.contact_last) {
        (Some(first), Some(last)) => (first.clone(), last.clone()),
        _ => person
            .name
            .as_deref()
            .and_then(|n| n.trim().rsplit_once(' '))
            .map(|(first, last)| (first.to_string(), last.to_string()))
            .ok_or_else(|| {
                ApiError::BadRequest(
                    "no full name on the token; pass contact_first= and contact_last=".into(),
                )
            })?,
    };

    let input =
        regnmed_db::load_saft_input(&state.pool, company_id, start, end, &first, &last).await?;
    let filename = format!(
        "SAF-T Financial_{}_{}.xml",
        input.orgnumber,
        chrono::Utc::now().format("%Y%m%d%H%M%S")
    );
    let xml = regnmed_core::saft::render(&input).map_err(ApiError::BadRequest)?;
    Ok(xml_download(xml, &filename))
}

fn xml_download(xml: String, filename: &str) -> Response {
    file_response(Vis::Attachment, filename, "application/xml", xml)
}

// ---- Lovpålagte spesifikasjoner (bokføringsforskriften §3-1) ----

#[derive(Deserialize)]
pub struct PeriodQuery {
    from: NaiveDate,
    to: NaiveDate,
    account: Option<String>,
    /// Dimension filters (resultat per avdeling/prosjekt).
    #[serde(rename = "avdeling")]
    department: Option<String>,
    #[serde(rename = "prosjekt")]
    project: Option<String>,
    /// Paging for the two long specifications. Without `limit` the whole
    /// period comes back, as it always has (MCP tools and the account page
    /// rely on that).
    limit: Option<usize>,
    offset: Option<usize>,
    /// `csv` downloads the whole period, never a page: the file is the
    /// specification the forskrift asks for, not a view of it.
    format: Option<String>,
}

/// One page of `items` per the query, plus the total so the client can
/// page. The query runs over the whole period either way: the running
/// saldo needs every row before the page, and the cost is in rendering,
/// not in the read.
fn page<'a, T>(items: &'a [T], query: &PeriodQuery) -> &'a [T] {
    let start = query.offset.unwrap_or(0).min(items.len());
    let end = match query.limit {
        Some(limit) => start.saturating_add(limit).min(items.len()),
        None => items.len(),
    };
    &items[start..end]
}

fn wants_csv(query: &PeriodQuery) -> bool {
    query.format.as_deref() == Some("csv")
}

/// Semicolon-separated, decimal comma, UTF-8 with BOM: what a Norwegian
/// spreadsheet opens without an import dialog.
fn csv_response(filename: &str, header: &[&str], rows: Vec<Vec<String>>) -> Response {
    let mut out = String::from("\u{feff}");
    for line in
        std::iter::once(header.iter().map(|h| h.to_string()).collect::<Vec<_>>()).chain(rows)
    {
        out.push_str(
            &line
                .iter()
                .map(|f| csv_field(f))
                .collect::<Vec<_>>()
                .join(";"),
        );
        out.push_str("\r\n");
    }
    file_response(Vis::Attachment, filename, "text/csv", out)
}

/// One CSV cell. A text a spreadsheet would read as a formula (a
/// supplier's line text can say anything) is written as text with a
/// leading apostrophe; our own negative amounts start with '-' too and
/// stay numbers.
fn csv_field(raw: &str) -> String {
    let formula =
        raw.starts_with(['=', '+', '@', '\t', '\r']) || (raw.starts_with('-') && !is_ore_text(raw));
    let raw = if formula {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    if raw.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw
    }
}

/// `-1234,56`, as [`ore`] writes a negative amount.
fn is_ore_text(raw: &str) -> bool {
    let digits = raw.trim_start_matches('-');
    let Some((kroner, ore)) = digits.split_once(',') else {
        return false;
    };
    !kroner.is_empty()
        && kroner.bytes().all(|b| b.is_ascii_digit())
        && ore.len() == 2
        && ore.bytes().all(|b| b.is_ascii_digit())
}

fn ore(amount: i64) -> String {
    regnmed_core::money::Ore(amount).to_string()
}

fn check_period(from: NaiveDate, to: NaiveDate) -> Result<(), ApiError> {
    if from > to {
        return Err(ApiError::BadRequest("from must not be after to".into()));
    }
    Ok(())
}

pub async fn trial_balance(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<PeriodQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    check_period(query.from, query.to)?;
    let rows = regnmed_db::trial_balance(&state.pool, company_id, query.from, query.to).await?;
    Ok(Json(json!({
        "accounts": rows.iter().map(|r| json!({
            "number": r.number,
            "name": r.name,
            "inngaende_ore": r.opening_ore,
            "debet_ore": r.debit_ore,
            "kredit_ore": r.credit_ore,
            "utgaende_ore": r.closing_ore,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn account_specification(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<PeriodQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    check_period(query.from, query.to)?;
    let posts = regnmed_db::account_specification(
        &state.pool,
        company_id,
        query.account.as_deref(),
        query.from,
        query.to,
    )
    .await?;
    if wants_csv(&query) {
        let rows = posts
            .iter()
            .map(|p| {
                vec![
                    p.number.clone(),
                    p.account_name.clone(),
                    format!("{}-{}-{}", p.journal_code, p.fiscal_year, p.voucher_number),
                    p.voucher_date.to_string(),
                    p.description.clone(),
                    ore(p.amount_ore),
                    ore(p.balance_ore),
                    p.party_no.clone().unwrap_or_default(),
                    p.department.clone().unwrap_or_default(),
                    p.project.clone().unwrap_or_default(),
                ]
            })
            .collect();
        return Ok(csv_response(
            &format!("kontospesifikasjon_{}_{}.csv", query.from, query.to),
            &[
                "Konto",
                "Kontonavn",
                "Bilag",
                "Dato",
                "Tekst",
                "Beløp",
                "Saldo",
                "Part",
                "Avdeling",
                "Prosjekt",
            ],
            rows,
        ));
    }
    Ok(Json(json!({
        "total": posts.len(),
        "posts": page(&posts, &query).iter().map(|p| json!({
            "voucher_id": p.voucher_id,
            "account": p.number,
            "account_name": p.account_name,
            "bilag": format!("{}-{}-{}", p.journal_code, p.fiscal_year, p.voucher_number),
            "date": p.voucher_date.to_string(),
            "description": p.description,
            "amount_ore": p.amount_ore,
            "saldo_ore": p.balance_ore,
            "party_no": p.party_no,
            "avdeling": p.department,
            "prosjekt": p.project,
        })).collect::<Vec<_>>(),
    }))
    .into_response())
}

pub async fn customer_specification(
    state: State<AppState>,
    person: AuthPerson,
    path: Path<Uuid>,
    query: Query<PeriodQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    subledger_specification(state, person, path, query, "kunde").await
}

pub async fn supplier_specification(
    state: State<AppState>,
    person: AuthPerson,
    path: Path<Uuid>,
    query: Query<PeriodQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    subledger_specification(state, person, path, query, "leverandor").await
}

/// Kunde-/leverandørspesifikasjon (bokføringsforskriften §3-1 nr. 3–4):
/// per party, inngående saldo + every posting with running saldo and
/// bilagshenvisning + utgående saldo, for any period.
async fn subledger_specification(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<PeriodQuery>,
    kind: &str,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    check_period(query.from, query.to)?;
    let parties =
        regnmed_db::subledger_specification(&state.pool, company_id, kind, query.from, query.to)
            .await?;
    Ok(Json(json!({
        "parties": parties.iter().map(|p| json!({
            "party_no": p.party_no,
            "name": p.party_name,
            "inngaende_ore": p.opening_ore,
            "utgaende_ore": p.closing_ore,
            "posts": p.posts.iter().map(|l| json!({
                "voucher_id": l.voucher_id,
                "bilag": format!("{}-{}-{}", l.journal_code, l.fiscal_year, l.voucher_number),
                "date": l.voucher_date.to_string(),
                "account": l.account_number,
                "description": l.description,
                "amount_ore": l.amount_ore,
                "saldo_ore": l.balance_ore,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })))
}

pub async fn posting_specification(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<PeriodQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    check_period(query.from, query.to)?;
    let vouchers =
        regnmed_db::posting_specification(&state.pool, company_id, query.from, query.to).await?;
    if wants_csv(&query) {
        let rows = vouchers
            .iter()
            .flat_map(|v| {
                let bilag = format!("{}-{}-{}", v.journal_code, v.fiscal_year, v.voucher_number);
                v.lines.iter().map(move |l| {
                    vec![
                        bilag.clone(),
                        v.voucher_date.to_string(),
                        v.description.clone(),
                        l.line_no.to_string(),
                        l.account_number.clone(),
                        l.account_name.clone(),
                        ore(l.amount_ore),
                        l.vat_code.clone().unwrap_or_default(),
                        l.description.clone().unwrap_or_default(),
                        l.party_no.clone().unwrap_or_default(),
                    ]
                })
            })
            .collect();
        return Ok(csv_response(
            &format!("bokforingsspesifikasjon_{}_{}.csv", query.from, query.to),
            &[
                "Bilag",
                "Dato",
                "Bilagstekst",
                "Linje",
                "Konto",
                "Kontonavn",
                "Beløp",
                "Mva-kode",
                "Linjetekst",
                "Part",
            ],
            rows,
        ));
    }
    Ok(Json(json!({
        "total": vouchers.len(),
        "vouchers": page(&vouchers, &query).iter().map(|v| json!({
            "voucher_id": v.voucher_id,
            "bilag": format!("{}-{}-{}", v.journal_code, v.fiscal_year, v.voucher_number),
            "date": v.voucher_date.to_string(),
            "description": v.description,
            "lines": v.lines.iter().map(|l| json!({
                "line_no": l.line_no,
                "account": l.account_number,
                "account_name": l.account_name,
                "amount_ore": l.amount_ore,
                "vat_code": l.vat_code,
                "description": l.description,
                "party_no": l.party_no,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    }))
    .into_response())
}

fn seksjon_json(s: &regnmed_core::statements::Section) -> serde_json::Value {
    json!({
        "heading": s.heading,
        "sum_ore": s.sum_ore,
        "lines": s.lines.iter().map(|l| json!({
            "number": l.number,
            "name": l.name,
            "saldo_ore": l.balance_ore,
        })).collect::<Vec<_>>(),
    })
}

pub async fn result(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<PeriodQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    check_period(query.from, query.to)?;
    let lines = regnmed_db::balance_lines(
        &state.pool,
        company_id,
        Some(query.from),
        query.to,
        query.department.as_deref(),
        query.project.as_deref(),
    )
    .await?;
    let r = regnmed_core::statements::result(&lines);
    Ok(Json(json!({
        "seksjoner": r.sections.iter().map(seksjon_json).collect::<Vec<_>>(),
        "driftsresultat_ore": r.operating_result_ore,
        "arsresultat_ore": r.annual_result_ore,
        "avdeling": query.department,
        "prosjekt": query.project,
    })))
}

#[derive(Deserialize)]
pub struct ProjectReportQuery {
    year: Option<i32>,
    #[serde(rename = "prosjekt")]
    project: Option<String>,
}

/// Prosjektlønnsomhet (#71, docs/rapporter.md): does the project make
/// money? Pure composition of what already exists — dimension-filtered
/// SUM queries folded with `statements::profitability` (presentation signs
/// in one place), the timesheet summary's billed/unbilled split, and
/// the kunde link from #80. No new stored state.
pub async fn project_profitability(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ProjectReportQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let year = match query.year {
        Some(y) => y,
        None => {
            let today: NaiveDate = sqlx::query_scalar("select current_date")
                .fetch_one(&state.pool)
                .await
                .map_err(anyhow::Error::from)?;
            regnmed_core::fiscal_year::of(today)
        }
    };
    let (from, to) = regnmed_core::fiscal_year::period(year)
        .ok_or_else(|| ApiError::BadRequest(format!("ugyldig år {year}")))?;

    let dims = regnmed_db::list_dimensions(&state.pool, company_id, person.person_id).await?;
    let timer = regnmed_db::timesheet_summary(&state.pool, company_id, from, to).await?;
    let timer_for = |code: &str| timer.iter().find(|t| t.project.as_deref() == Some(code));
    let timer_json = |t: Option<&regnmed_db::timesheet::ProjectSum>| match t {
        Some(t) => json!({
            "minutter": t.minutes,
            "fakturerte_minutter": t.fakturerte_minutter,
            "fakturert_ore": t.fakturert_ore,
            "ufakturert_ore": t.ufakturert_ore,
        }),
        None => json!({
            "minutter": 0, "fakturerte_minutter": 0,
            "fakturert_ore": 0, "ufakturert_ore": 0,
        }),
    };

    if let Some(code) = &query.project {
        let dim = dims
            .iter()
            .find(|d| d.kind == "prosjekt" && &d.code == code)
            .ok_or_else(|| ApiError::BadRequest(format!("ingen prosjekt med kode {code}")))?;
        let lines =
            regnmed_db::balance_lines(&state.pool, company_id, Some(from), to, None, Some(code))
                .await?;
        let l = regnmed_core::statements::profitability(&lines);
        let r = regnmed_core::statements::result(&lines);
        return Ok(Json(json!({
            "year": year,
            "prosjekt": dim.code,
            "name": dim.name,
            "active": dim.active,
            "kunde": dim.customer,
            "kunde_navn": dim.customer_name,
            "inntekter_ore": l.revenue_ore,
            "kostnader_ore": l.cost_ore,
            "resultat_ore": l.result_ore(),
            "timer": timer_json(timer_for(code)),
            "seksjoner": r.sections.iter().map(seksjon_json).collect::<Vec<_>>(),
        })));
    }

    let balance = regnmed_db::project_balance_lines(&state.pool, company_id, from, to).await?;
    let rows = dims
        .iter()
        .filter(|d| d.kind == "prosjekt")
        .map(|d| {
            let lines: Vec<regnmed_core::statements::BalanceLine> = balance
                .iter()
                .filter(|(p, _)| p == &d.code)
                .map(|(_, l)| regnmed_core::statements::BalanceLine {
                    number: l.number.clone(),
                    name: l.name.clone(),
                    balance_ore: l.balance_ore,
                })
                .collect();
            let l = regnmed_core::statements::profitability(&lines);
            json!({
                "prosjekt": d.code,
                "name": d.name,
                "active": d.active,
                "kunde": d.customer,
                "kunde_navn": d.customer_name,
                "inntekter_ore": l.revenue_ore,
                "kostnader_ore": l.cost_ore,
                "resultat_ore": l.result_ore(),
                "timer": timer_json(timer_for(&d.code)),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "year": year, "prosjekter": rows })))
}

#[derive(Deserialize)]
pub struct DateQuery {
    date: NaiveDate,
}

pub async fn balance_sheet(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<DateQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let lines =
        regnmed_db::balance_lines(&state.pool, company_id, None, query.date, None, None).await?;
    let b = regnmed_core::statements::balance_sheet(&lines);
    Ok(Json(json!({
        "eiendeler": seksjon_json(&b.assets),
        "egenkapital_gjeld": seksjon_json(&b.equity_and_liabilities),
        "udisponert_resultat_ore": b.undistributed_result_ore,
        "differanse_ore": b.difference_ore(),
    })))
}

// ---- Revisorens verifikasjonsrapport (issue #24) ----

#[derive(Deserialize)]
pub struct AuditQuery {
    format: Option<String>,
}

/// Every guarantee checked against the live ledger, in one document.
/// Any access level may generate it — the revisor (engagement 'revisjon'
/// → 'les') is exactly who it is for. `?format=tekst` downloads the
/// deterministic plain-text rendering for the revisor's own archive.
pub async fn audit(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<AuditQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let generated_by = person.name.as_deref().unwrap_or(&person.sub);
    let report = regnmed_db::build_audit_report(
        &state.pool,
        company_id,
        generated_by,
        env!("CARGO_PKG_VERSION"),
    )
    .await?;

    if query.format.as_deref() == Some("tekst") {
        let filename = format!("verifikasjonsrapport_{}.txt", report.orgnumber);
        return Ok(file_response(
            Vis::Attachment,
            &filename,
            "text/plain",
            regnmed_core::audit::render_text(&report),
        ));
    }

    Ok(Json(regnmed_db::audit::audit_json(&report)).into_response())
}

/// The company's mva-terminordning (docs/mva.md, #51): current
/// ordning, this year's perioder with frister, and the registered
/// history. To-måneder is the default and needs no row.
#[derive(Deserialize, Default)]
pub struct SchemeQuery {
    /// The scheme that governs this year (the one in force on 1 January,
    /// as the report and the melding use); this year when left out.
    year: Option<i32>,
}

pub async fn period_scheme(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<SchemeQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let today: NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    let (scheme, year) = match query.year {
        Some(year) => {
            let jan1 = NaiveDate::from_ymd_opt(year, 1, 1)
                .ok_or_else(|| ApiError::BadRequest("ugyldig år".into()))?;
            (
                regnmed_db::period_scheme_on(&state.pool, company_id, jan1).await?,
                year,
            )
        }
        None => (
            regnmed_db::period_scheme_on(&state.pool, company_id, today).await?,
            chrono::Datelike::year(&today),
        ),
    };
    let perioder: Vec<serde_json::Value> = (1..=scheme.period_count())
        .filter_map(|n| scheme.new_period(year, n))
        .map(|t| {
            json!({
                "termin": t.number,
                "label": scheme.label(t),
                "start": scheme.start(t).to_string(),
                "end": scheme.end(t).to_string(),
                "frist": scheme.deadline(t).to_string(),
            })
        })
        .collect();
    let history = regnmed_db::list_period_schemes(&state.pool, company_id).await?;
    Ok(Json(json!({
        "ordning": scheme.as_str(),
        "antall_perioder": scheme.period_count(),
        "year": year,
        "perioder": perioder,
        "history": history.iter().map(|h| json!({
            "valid_from": h.valid_from.to_string(),
            "ordning": h.scheme,
            "note": h.note,
            "created_by": h.created_by,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct SetSchemeRequest {
    /// to-maneder | arlig | primaernaering
    #[serde(rename = "ordning")]
    scheme: String,
    valid_from: NaiveDate,
    /// Reference to Skatteetatens vedtak — the ordning is GRANTED,
    /// never inferred.
    note: Option<String>,
}

pub async fn set_period_scheme(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<SetSchemeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VatSchemeAdmin).await?;
    let scheme = regnmed_core::vat::PeriodScheme::parse(&request.scheme).ok_or_else(|| {
        ApiError::BadRequest("ordning must be to-maneder, arlig or primaernaering".into())
    })?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    regnmed_db::set_period_scheme(
        &state.pool,
        company_id,
        request.valid_from,
        scheme,
        request.note.as_deref(),
        created_by,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(
        json!({ "ordning": scheme.as_str(), "valid_from": request.valid_from.to_string() }),
    ))
}

#[derive(Deserialize, Default)]
pub struct NokkeltallQuery {
    /// The month columns and the year-to-date figures apply to this year;
    /// defaults to the current one. Liquidity and deadlines are always NOW.
    year: Option<i32>,
}

/// Key figures for the overview (docs/rapporter.md, #36): plain queries
/// over numbers we already have — result, liquidity picture and upcoming
/// mva deadlines under the company's terminordning.
pub async fn key_figures(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<NokkeltallQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let today: NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    let year = query.year.unwrap_or(chrono::Datelike::year(&today));
    let figures = regnmed_db::key_figures(&state.pool, company_id, year, today).await?;

    // Mva owed for the current period (net computed so far) and the next
    // deadlines, under the company's ordning.
    let scheme = regnmed_db::period_scheme_on(&state.pool, company_id, today).await?;
    let naa = scheme.period_of(today);
    let spes = regnmed_db::vat_specification(
        &state.pool,
        company_id,
        scheme.start(naa),
        scheme.end(naa).min(today),
    )
    .await?;
    // The same rule as the Mva page and the melding.
    let (output, input) = regnmed_core::vat::vat_totals(&spes);
    let vat_net = output - input;

    // Whether Skatteetaten's own list, when fetched, has an mva deadline
    // on the same day (docs/frister.md §3); null when it cannot say.
    let fetched = regnmed_db::deadlines::view(&state.pool, company_id).await?;
    let vat = "merverdiavgift";
    let confirmed = |date: NaiveDate| {
        (fetched.fetched_at.is_some() && !fetched.failed_sources.iter().any(|s| s == vat)).then(
            || {
                fetched
                    .upcoming
                    .iter()
                    .chain(&fetched.overdue)
                    .any(|d| d.source == vat && d.date == date)
            },
        )
    };

    // From last year: its last term (or a yearly one) is due early this
    // year. Three years ahead keeps two deadlines in a yearly scheme after
    // the current term is delivered.
    let this_year = chrono::Datelike::year(&today);
    let mut frister = Vec::new();
    'years: for y in this_year - 1..=this_year + 2 {
        for n in 1..=scheme.period_count() {
            if frister.len() == 2 {
                break 'years;
            }
            let Some(period) = scheme.new_period(y, n) else {
                continue;
            };
            let deadline = scheme.deadline(period);
            if deadline < today {
                continue;
            }
            // An unregistered company files no mva-melding (mval. §15-1).
            // shortcut: registered at the term's start or end; a stint
            // strictly inside one term is not seen — revisit if that occurs.
            let mut registered = false;
            for d in [scheme.start(period), scheme.end(period)] {
                registered |= regnmed_db::registrering_on(&state.pool, company_id, d)
                    .await?
                    .vat_registered;
            }
            if !registered {
                continue;
            }
            // A term delivered through regnmed is not a to-do; one sent and
            // still unanswered is shown as such, not as «lever».
            let state =
                regnmed_db::vat_filing::term_state(&state.pool, company_id, y, n.into()).await?;
            if state == regnmed_db::vat_filing::TermState::Delivered {
                continue;
            }
            frister.push(serde_json::json!({
                "type": "mva",
                "ar": y,
                "termin": n,
                "label": scheme.label(period),
                "frist": deadline.to_string(),
                "sendt": state == regnmed_db::vat_filing::TermState::AwaitingAnswer,
                "skatteetaten": confirmed(deadline),
            }));
        }
    }

    let disponibelt = figures.bank_ore + figures.kundefordringer_ore
        - figures.leverandorgjeld_ore
        - vat_net.max(0);
    Ok(Json(json!({
        "year": figures.year,
        "resultat_hittil_ore": figures.result_ytd_ore,
        "resultat_fjor_ore": figures.result_last_year_ore,
        "maaneder": figures.maaneder,
        "likviditet": {
            "bank_ore": figures.bank_ore,
            "kundefordringer_ore": figures.kundefordringer_ore,
            "leverandorgjeld_ore": figures.leverandorgjeld_ore,
            "mva_netto_ore": vat_net,
            "disponibelt_ore": disponibelt,
        },
        "frister": frister,
    })))
}

#[cfg(test)]
mod csv_tests {
    use super::{csv_field, ore};

    #[test]
    fn formulas_become_text_and_amounts_stay_numbers() {
        assert_eq!(csv_field("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_field("+47 22 00 00 00"), "'+47 22 00 00 00");
        assert_eq!(csv_field("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_field("-cmd"), "'-cmd");
        assert_eq!(csv_field(&ore(-1_000_000)), "-10000,00");
        assert_eq!(csv_field(&ore(250)), "2,50");
        assert_eq!(csv_field("Salg; vare"), "\"Salg; vare\"");
        assert_eq!(csv_field("Faktura 1"), "Faktura 1");
    }
}
