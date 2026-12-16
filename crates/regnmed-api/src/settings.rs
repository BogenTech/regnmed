//! Company kontaktinfo (docs/faktura.md, #32):
//!
//! - GET /companies/{id}/settings        address, kontonummer, orgform
//! - PUT /companies/{id}/settings        update (admin only)
//! - PUT /companies/{id}/parties/{pid}/contact   party address/e-mail
//! - GET/PUT/DELETE /companies/{id}/settings/logo  the logo on salgsdokumenter (#93)
//!
//! Master data the salgsdokument-PDF and e-postutsendelsen read;
//! nothing here touches the ledger or any hash.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::IntoResponse;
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
        "telefon": s.phone,
        // KID is a bank agreement, not a property of the invoice number
        // (#104): off means the document carries no KID at all.
        "kid_avtale": s.kid_agreement,
        // The layout the agreement prescribes; null length = default (9).
        "kid_length": s.kid_length,
        "kid_check": s.kid_check,
        "match_difference_limit_ore": s.match_difference_limit_ore,
        // Document settings (#93): suggestions the portal fills into the
        // forms, never values that override what a user wrote.
        "forfall_dager": s.invoice_due_days,
        "fakturatekst": s.invoice_text,
        "tilbudstekst": s.quote_text,
        "eposttekst": s.email_text,
        "har_logo": s.has_logo,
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
    /// Document settings (#93); "" clears a text.
    #[serde(rename = "forfall_dager")]
    invoice_due_days: Option<i32>,
    #[serde(rename = "fakturatekst")]
    invoice_text: Option<String>,
    #[serde(rename = "tilbudstekst")]
    quote_text: Option<String>,
    #[serde(rename = "eposttekst")]
    email_text: Option<String>,
    /// Sent to Nav with every inntektsmelding; "" clears it.
    #[serde(rename = "telefon")]
    phone: Option<String>,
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
    let documents = regnmed_db::DocumentSettings {
        invoice_due_days: request.invoice_due_days,
        invoice_text: request.invoice_text.as_deref(),
        quote_text: request.quote_text.as_deref(),
        email_text: request.email_text.as_deref(),
    };
    regnmed_db::check_document_settings(&documents).map_err(ApiError::domain)?;
    if let Some(phone) = &request.phone {
        let phone = regnmed_core::sick_pay::normalize_phone(phone);
        if !phone.is_empty() && !regnmed_core::sick_pay::is_valid_phone(&phone) {
            return Err(ApiError::BadRequest(
                "Telefonnummeret skal ha 8–15 siffer, eller 10–17 med +/00 foran.".into(),
            ));
        }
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
        .map_err(ApiError::domain)?;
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
    .map_err(ApiError::domain)?;
    if kid_format {
        regnmed_db::set_kid_format(
            &state.pool,
            company_id,
            request.kid_length,
            request.kid_check.as_deref(),
        )
        .await
        .map_err(ApiError::domain)?;
    }
    if let Some(limit) = request.match_difference_limit_ore {
        regnmed_db::set_match_difference_limit(&state.pool, company_id, limit)
            .await
            .map_err(ApiError::domain)?;
    }
    if let Some(phone) = &request.phone {
        regnmed_db::sick_pay::set_company_phone(&state.pool, company_id, phone)
            .await
            .map_err(ApiError::domain)?;
    }
    if let Some(scheme) = &request.travel_rate_scheme {
        regnmed_db::travel::set_travel_scheme(&state.pool, company_id, scheme)
            .await
            .map_err(ApiError::domain)?;
    }
    regnmed_db::update_document_settings(&state.pool, company_id, &documents)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "updated": true })))
}

/// The largest logo file accepted. A logo is a few kilobytes; this
/// leaves room for a photo-sized one without taking a camera original.
const MAX_LOGO_BYTES: usize = 2 * 1024 * 1024;

pub async fn put_logo(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    if body.len() > MAX_LOGO_BYTES {
        return Err(ApiError::BadRequest(
            "Logoen kan være høyst 2 MB. Lagre den i en mindre størrelse.".into(),
        ));
    }
    let updated_by = person.name.as_deref().unwrap_or(&person.sub);
    regnmed_db::set_company_logo(&state.pool, company_id, &body, updated_by)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "updated": true })))
}

pub async fn get_logo(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyRead).await?;
    let (content_type, bytes) = regnmed_db::company_logo(&state.pool, company_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(([(header::CONTENT_TYPE, content_type)], bytes))
}

pub async fn delete_logo(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let deleted = regnmed_db::delete_company_logo(&state.pool, company_id).await?;
    Ok(Json(json!({ "deleted": deleted })))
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
    .map_err(ApiError::domain)?;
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
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "updated": true })))
}
