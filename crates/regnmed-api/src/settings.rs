//! Company kontaktinfo (docs/faktura.md, #32):
//!
//! - GET /companies/{id}/settings        address, kontonummer, orgform
//! - PUT /companies/{id}/settings        update (admin only)
//! - PUT /companies/{id}/parties/{pid}/contact   party address/e-mail
//!
//! Master data the salgsdokument-PDF and e-postutsendelsen read;
//! nothing here touches the ledger or any hash.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

pub async fn get_settings(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyRead).await?;
    let s = regnmed_db::company_settings(&state.pool, company_id).await?;
    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    let reg = regnmed_db::registrering_on(&state.pool, company_id, today).await?;
    let history = regnmed_db::registrering_history(&state.pool, company_id).await?;
    Ok(Json(json!({
        "name": s.name,
        "orgnr": s.orgnumber,
        "address": s.address,
        "bank_account": s.bank_account,
        "orgform": s.org_form,
        "email": s.email,
        // KID is a bank agreement, not a property of the invoice number
        // (#104): off means the document carries no KID at all.
        "kid_avtale": s.kid_agreement,
        // The layout the agreement prescribes; null length = default (9).
        "kid_length": s.kid_length,
        "kid_check": s.kid_check,
        "match_difference_limit_ore": s.match_difference_limit_ore,
        // Whose diett rates the company pays (docs/utlegg.md «Reise og
        // diett»): `trekkfri` or `statens`.
        "reise_satser": regnmed_db::travel::travel_scheme(&state.pool, company_id)
            .await?
            .slug(),
        // Registreringsstatus (§5-1-2, #81): lagret og datert, aldri
        // utledet av dokumentet som rendres.
        "mva_registrert": reg.vat_registered,
        "foretaksregistrert": reg.business_registered,
        "registrering_historikk": history.iter().map(|(date, r, source, note)| json!({
            "valid_from": date.to_string(),
            "mva_registrert": r.vat_registered,
            "foretaksregistrert": r.business_registered,
            "kilde": source,
            "notat": note,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct UpdateSettingsRequest {
    address: Option<String>,
    bank_account: Option<String>,
    #[serde(rename = "orgform")]
    org_form: Option<String>,
    email: Option<String>,
    #[serde(rename = "kid_avtale")]
    kid_agreement: Option<bool>,
    /// 4–25, or 0 for regnmed's default.
    kid_length: Option<i16>,
    /// `mod10` or `mod11`.
    kid_check: Option<String>,
    #[serde(rename = "reise_satser")]
    travel_rate_scheme: Option<String>,
    /// The largest difference a subledger match may close, in øre (#91).
    match_difference_limit_ore: Option<i64>,
}

pub async fn update_settings(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<UpdateSettingsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    // Checked first: a refused value must not leave the rest saved.
    if request
        .match_difference_limit_ore
        .is_some_and(|l| !(0..=regnmed_db::MAX_MATCH_DIFFERENCE_ORE).contains(&l))
    {
        return Err(ApiError::BadRequest(
            "Grensen må være mellom 0 og 1 000 kr. Et større avvik er et tap på krav, ikke et øreavvik."
                .into(),
        ));
    }
    let kid_format = request.kid_length.is_some() || request.kid_check.is_some();
    if kid_format {
        regnmed_db::check_kid_format(
            &state.pool,
            company_id,
            request.kid_length,
            request.kid_check.as_deref(),
        )
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    }
    regnmed_db::update_company_settings(
        &state.pool,
        company_id,
        request.address.as_deref(),
        request.bank_account.as_deref(),
        request.org_form.as_deref(),
        request.email.as_deref(),
        request.kid_agreement,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    if kid_format {
        regnmed_db::set_kid_format(
            &state.pool,
            company_id,
            request.kid_length,
            request.kid_check.as_deref(),
        )
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    }
    if let Some(limit) = request.match_difference_limit_ore {
        regnmed_db::set_match_difference_limit(&state.pool, company_id, limit)
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    }
    if let Some(scheme) = &request.travel_rate_scheme {
        regnmed_db::travel::set_travel_scheme(&state.pool, company_id, scheme)
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    }
    Ok(Json(json!({ "updated": true })))
}

#[derive(Deserialize)]
pub struct RegistreringRequest {
    #[serde(rename = "mva_registrert")]
    vat_registered: bool,
    #[serde(rename = "foretaksregistrert")]
    business_registered: bool,
    /// The date the status took effect. Omitted = today; a registration
    /// that happened earlier should say so, since documents dated
    /// before it must not carry the påtegning.
    valid_from: Option<chrono::NaiveDate>,
    #[serde(rename = "notat")]
    note: Option<String>,
}

/// Records the company's registration status (§5-1-2, #81). A new dated
/// row — the previous one stays as the record of what applied then, so
/// old salgsdokumenter keep rendering with the status they were issued
/// under.
pub async fn set_registrering(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<RegistreringRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let valid_from = match request.valid_from {
        Some(date) => date,
        None => sqlx::query_scalar("select current_date")
            .fetch_one(&state.pool)
            .await
            .map_err(anyhow::Error::from)?,
    };
    regnmed_db::record_registrering(
        &state.pool,
        company_id,
        valid_from,
        regnmed_db::Registrering {
            vat_registered: request.vat_registered,
            business_registered: request.business_registered,
        },
        "manuell",
        request.note.as_deref(),
        person.name.as_deref().unwrap_or(&person.sub),
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "valid_from": valid_from.to_string() })))
}

#[derive(Deserialize)]
pub struct PartyContactRequest {
    address: Option<String>,
    email: Option<String>,
    /// Kontonummer for remittering (11 siffer, MOD11-validert).
    bank_account: Option<String>,
    /// The customer's standing "Deres referanse" (#221); empty clears it.
    buyer_reference: Option<String>,
    /// The customer's document language (#92): "nb" or "en".
    language: Option<String>,
    /// The customer's standing discount in basis points (#94), suggested
    /// on new lines; 0 removes it.
    #[serde(rename = "standard_rabatt_bp")]
    default_discount_bp: Option<i64>,
}

pub async fn update_party_contact(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, party_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<PartyContactRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ContactWrite).await?;
    let language = request
        .language
        .as_deref()
        .map(|code| {
            regnmed_core::language::Language::parse(code).ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "ukjent dokumentspråk «{code}» — velg nb (bokmål) eller en (engelsk)"
                ))
            })
        })
        .transpose()?;
    regnmed_db::update_party_contact_with_reference(
        &state.pool,
        company_id,
        party_id,
        request.address.as_deref(),
        request.email.as_deref(),
        request.bank_account.as_deref(),
        request.buyer_reference.as_deref(),
        language,
        request.default_discount_bp,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "updated": true })))
}
