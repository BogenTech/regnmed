//! Årsregnskap til Regnskapsregisteret (#12, docs/aarsregnskap.md):
//! the RR-0002 underskjema built from the ledger, as a preview and as the
//! XML file. Sending it is not built: signing needs a person in ID-porten
//! and the vendor access is not ordered (docs/aarsregnskap.md).
//!
//! - GET /companies/{id}/reports/arsregnskap?year=           → JSON preview
//! - GET /companies/{id}/reports/arsregnskap?year=&format=xml[&aarsverk=]
//!   → the underskjema as XML

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use regnmed_core::annual_accounts::{SubForm, Year};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response};

#[derive(Deserialize)]
pub struct AnnualAccountsQuery {
    year: Option<i32>,
    format: Option<String>,
    /// Gjennomsnittlig antall årsverk, the note a small company gives in
    /// the form itself.
    #[serde(rename = "aarsverk")]
    employees_fte: Option<String>,
}

async fn year(state: &AppState, company_id: Uuid, year: i32) -> Result<Year, ApiError> {
    let (start, end) = regnmed_core::fiscal_year::period(year)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?;
    let income =
        regnmed_db::balance_lines(&state.pool, company_id, Some(start), end, None, None).await?;
    let balance = regnmed_db::balance_lines(&state.pool, company_id, None, end, None, None).await?;
    Ok(Year::from_ledger(year, &income, &balance))
}

/// The form's four parts, for the preview's headings.
fn part(path: &str) -> &'static str {
    if path.contains("/overfoeringer/") {
        "Disponering"
    } else if path.starts_with("resultatregnskap") {
        "Resultatregnskap"
    } else if path.starts_with("balanseAnleggsmidlerOmloepsmidler") {
        "Eiendeler"
    } else {
        "Egenkapital og gjeld"
    }
}

pub async fn annual_accounts(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<AnnualAccountsQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let today = chrono::Utc::now().date_naive();
    let y = query
        .year
        .unwrap_or_else(|| regnmed_core::fiscal_year::of(today) - 1);
    let (_, end) = regnmed_core::fiscal_year::period(y)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?;

    let mut this_year = year(&state, company_id, y).await?;
    if today <= end {
        this_year
            .obstacles
            .insert(0, format!("Regnskapsåret {y} er ikke over."));
    }
    // Comparative figures (rskl. § 6-6) when the ledger has last year.
    // Kept when it has obstacles even if nothing could be placed, so an
    // unplaced balance last year is shown rather than dropped.
    let last_year = Some(year(&state, company_id, y - 1).await?)
        .filter(|l| !l.is_empty() || !l.obstacles.is_empty());
    let employees_fte = query
        .employees_fte
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let form = SubForm {
        this_year,
        last_year,
        employees_fte,
    };

    if query.format.as_deref() == Some("xml") {
        let xml =
            regnmed_core::annual_accounts::render_sub_form(&form).map_err(ApiError::BadRequest)?;
        return Ok(file_response(
            Vis::Attachment,
            &format!("arsregnskap-{y}-underskjema.xml"),
            "application/xml",
            xml,
        ));
    }

    let rows: Vec<_> = form
        .rows()
        .map(|l| {
            json!({
                "linje": l.key,
                "del": part(l.path),
                "ledetekst": l.label,
                "sum": l.sum,
                "ar_kr": form.this_year.get(l.key),
                "fjor_kr": form.last_year.as_ref().map(|ly| ly.get(l.key)),
            })
        })
        .collect();
    Ok(Json(json!({
        "ar": y,
        // rskl. § 8-2 and § 8-3: sent within a month of adoption, and the
        // late-filing fee runs from 1 August the year after.
        "frist": format!("{}-07-31", y + 1),
        "linjer": rows,
        "har_fjorar": form.last_year.is_some(),
        "avrunding_kr": form.this_year.rounding_kr,
        "hindringer": form.obstacles(),
        "innsending_mulig": false,
        "innsending": "Innsending fra regnmed er ikke bygget ennå. Last ned tallene og før dem inn i Altinn-skjemaet RR-0002, der styret signerer med ID-porten.",
    }))
    .into_response())
}
