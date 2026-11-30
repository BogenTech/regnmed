//! Næringsspesifikasjonen til skattemeldingen (#11, docs/skattemelding.md):
//! the resultatregnskap and balanseregnskap an AS files with its
//! skattemelding, built from the ledger as a preview. Validation and
//! filing are not wired: they need an ID-porten token with
//! `skatteetaten:formueinntekt/skattemelding`, which the test client
//! does not have yet.
//!
//! - GET /companies/{id}/reports/skattemelding?year=  → JSON preview

use axum::Json;
use axum::extract::{Path, Query, State};
use regnmed_core::tax_return::{BusinessSpecification, version};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

#[derive(Deserialize)]
pub struct TaxReturnQuery {
    year: Option<i32>,
}

pub async fn tax_return(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<TaxReturnQuery>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let today = chrono::Utc::now().date_naive();
    let year = query
        .year
        .unwrap_or_else(|| regnmed_core::fiscal_year::of(today) - 1);
    let (start, end) = regnmed_core::fiscal_year::period(year)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?;
    let income =
        regnmed_db::balance_lines(&state.pool, company_id, Some(start), end, None, None).await?;
    let balance = regnmed_db::balance_lines(&state.pool, company_id, None, end, None, None).await?;
    let spec = BusinessSpecification::from_ledger(year, &income, &balance);

    let mut obstacles = Vec::new();
    if today <= end {
        obstacles.push(format!("Inntektsåret {year} er ikke over."));
    }
    let settings = regnmed_db::company_settings(&state.pool, company_id).await?;
    // ENK files with the owner's personal skattemelding and ANS/DA with a
    // selskapsmelding: other documents, other people, not built.
    match settings.org_form.as_deref() {
        Some("AS") => {}
        Some(form) => obstacles.push(format!(
            "Skattemelding fra regnmed er bare bygget for aksjeselskap (AS). Organisasjonsformen er {form}."
        )),
        None => obstacles.push(
            "Organisasjonsformen er ukjent. Hent opplysningene fra Enhetsregisteret under Administrasjon → Firmaopplysninger."
                .into(),
        ),
    }
    obstacles.extend(spec.obstacles.iter().cloned());

    let lines: Vec<Value> = spec
        .lines
        .iter()
        .map(|l| {
            json!({
                "del": l.heading,
                "kode": l.code,
                "kontoer": l.accounts,
                "belop_ore": l.amount_ore,
            })
        })
        .collect();
    Ok(Json(json!({
        "ar": year,
        "versjon": version(year).ok().map(|v| json!({
            "naeringsspesifikasjon": format!("v{}", v.business_specification),
            "skattemelding": format!("v{}", v.corporate_return),
            "kilde": v.source,
        })),
        "linjer": lines,
        "driftsinntekter_ore": spec.operating_revenue_ore(),
        "driftskostnader_ore": spec.operating_cost_ore(),
        "arsresultat_ore": spec.annual_result_ore(),
        "eiendeler_ore": spec.assets_ore(),
        "egenkapital_og_gjeld_ore": spec.equity_and_liabilities_ore(),
        "hindringer": obstacles,
        "advarsler": spec.warnings,
        // The deadline for upersonlige skattepliktige (sktfvf. § 8-2).
        "frist": format!("{}-05-31", year + 1),
        "innsending_mulig": false,
        "innsending": "Innsending fra regnmed er ikke bygget ennå. Før tallene inn i næringsspesifikasjonen i skattemeldingen på skatteetaten.no.",
    })))
}
