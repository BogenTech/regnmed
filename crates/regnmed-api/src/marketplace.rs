//! Marketplace endpoints — onboarding from the official registries:
//!
//! - GET  /registry/enheter/{orgnr}   preview: BRREG facts + autorisasjoner
//! - POST /companies                  {orgnr} — onboard from Enhetsregisteret
//! - POST /firms                      {orgnr, kind} — requires verified
//!                                    autorisasjon in Finanstilsynets register
//!
//! Any authenticated person may onboard: the creator becomes the
//! company's/firm's admin. Names always come from the registry, never
//! from user input — the marketplace's trust starts here.

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

fn validate_orgnumber(orgnumber: &str) -> Result<(), ApiError> {
    if !regnmed_core::orgnumber::is_valid(orgnumber) {
        return Err(ApiError::BadRequest(format!(
            "{orgnumber} er ikke et gyldig organisasjonsnummer"
        )));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    /// `false` skips the Finanstilsynet lookups: a customer lookup (Ny
    /// kunde) needs only Enhetsregisteret and should not wait on them.
    authorisations: Option<bool>,
}

pub async fn registry_preview(
    _person: AuthPerson,
    Path(orgnumber): Path<String>,
    Query(query): Query<PreviewQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_orgnumber(&orgnumber)?;
    let unit = regnmed_gov::brreg::BrregClient::from_env()
        .entity(&orgnumber)
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?
        .ok_or(ApiError::NotFound)?;

    let authorisation = if query.authorisations.unwrap_or(true) {
        let finanstilsynet = regnmed_gov::finanstilsynet::FinanstilsynetClient::from_env();
        let (statements, audit) = tokio::join!(
            finanstilsynet.has_authorisation(&orgnumber, "regnskap"),
            finanstilsynet.has_authorisation(&orgnumber, "revisjon"),
        );
        // Only a hint for the signup route, but an outage must show in the log.
        let held = |answer: anyhow::Result<bool>| {
            answer.unwrap_or_else(|e| {
                eprintln!("finanstilsynet lookup for {orgnumber}: {e:#}");
                false
            })
        };
        json!({ "regnskap": held(statements), "revisjon": held(audit) })
    } else {
        serde_json::Value::Null
    };

    Ok(Json(json!({
        "orgnr": unit.organization_number,
        "navn": unit.name,
        "organisasjonsform": unit.organisasjonsform.as_ref().map(|k| k.code.clone()),
        "naeringskode": unit.naeringskode1.as_ref().map(|k| format!("{} {}", k.code, k.description)),
        "mva_registrert": unit.registered_in_vat_register,
        "foretaksregistrert": unit.registrert_i_foretaksregisteret,
        "adresse": unit.forretningsadresse.as_ref().and_then(|a| a.one_line()),
        "konkurs": unit.konkurs,
        "under_avvikling": unit.under_avvikling || unit.under_tvangsavvikling,
        "slettet": unit.deleted_date.is_some(),
        "autorisasjon": authorisation,
    })))
}

#[derive(Deserialize)]
pub struct OnboardRequest {
    #[serde(rename = "orgnr")]
    orgnumber: String,
}

pub async fn onboard_company(
    State(state): State<AppState>,
    person: AuthPerson,
    Json(request): Json<OnboardRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (name, facts) = onboardable(&state, &request.orgnumber).await?;
    let onboarded = regnmed_db::onboard_company(
        &state.pool,
        &request.orgnumber,
        &name,
        person.person_id,
        &facts,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({
        "company_id": onboarded.company_id,
        "orgnr": request.orgnumber,
        "navn": onboarded.name,
        "seeded_accounts": onboarded.seeded_accounts,
    })))
}

/// Enhetsregisteret's name and facts for an enhet that may start keeping
/// its books with us, or why it may not. Shared by self-onboarding and by
/// accepting a firm's client invitation.
pub(crate) async fn onboardable(
    state: &AppState,
    orgnumber: &str,
) -> Result<(String, regnmed_db::RegistryFacts), ApiError> {
    validate_orgnumber(orgnumber)?;
    let unit = regnmed_gov::brreg::BrregClient::from_env()
        .entity(orgnumber)
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?
        .ok_or_else(|| ApiError::BadRequest("orgnr finnes ikke i Enhetsregisteret".into()))?;
    if unit.deleted_date.is_some() {
        return Err(ApiError::BadRequest(
            "enheten er slettet i Enhetsregisteret".into(),
        ));
    }
    if unit.konkurs {
        return Err(ApiError::BadRequest(
            "enheten er registrert som konkurs".into(),
        ));
    }
    // Avvikling er ikke konkurs, så konkurs-sjekken over fanger den
    // ikke — men en enhet under avvikling er ikke et selskap som skal
    // start keeping its books with us.
    if unit.under_tvangsavvikling {
        return Err(ApiError::BadRequest(
            "enheten er under tvangsavvikling eller tvangsoppløsning".into(),
        ));
    }
    if unit.under_avvikling {
        return Err(ApiError::BadRequest("enheten er under avvikling".into()));
    }

    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    let capital = unit.capital.as_ref();
    let facts = regnmed_db::RegistryFacts {
        org_form: unit.organisasjonsform.as_ref().map(|k| k.code.clone()),
        address: unit.forretningsadresse.as_ref().and_then(|a| a.one_line()),
        email: unit.epostadresse.clone(),
        naeringskode: unit.naeringskode1.as_ref().map(|k| k.code.clone()),
        share_capital_ore: capital.and_then(|k| k.amount_ore()),
        share_count: capital.and_then(|k| k.share_count),
        registreringer: unit.registration_timeline(today),
    };
    Ok((unit.name, facts))
}

#[derive(Deserialize)]
pub struct FirmRequest {
    #[serde(rename = "orgnr")]
    orgnumber: String,
    /// 'regnskap' or 'revisjon'.
    kind: String,
}

pub async fn create_firm(
    State(state): State<AppState>,
    person: AuthPerson,
    Json(request): Json<FirmRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_orgnumber(&request.orgnumber)?;
    let unit = regnmed_gov::brreg::BrregClient::from_env()
        .entity(&request.orgnumber)
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?
        .ok_or_else(|| ApiError::BadRequest("orgnr finnes ikke i Enhetsregisteret".into()))?;
    // Same registry facts gate as company onboarding: a deleted,
    // bankrupt or liquidating enhet cannot become a firm either.
    if unit.deleted_date.is_some() {
        return Err(ApiError::BadRequest(
            "enheten er slettet i Enhetsregisteret".into(),
        ));
    }
    if unit.konkurs {
        return Err(ApiError::BadRequest(
            "enheten er registrert som konkurs".into(),
        ));
    }
    if unit.under_tvangsavvikling {
        return Err(ApiError::BadRequest(
            "enheten er under tvangsavvikling eller tvangsoppløsning".into(),
        ));
    }
    if unit.under_avvikling {
        return Err(ApiError::BadRequest("enheten er under avvikling".into()));
    }

    if !["regnskap", "revisjon"].contains(&request.kind.as_str()) {
        return Err(ApiError::BadRequest(
            "kind må være «regnskap» eller «revisjon»".into(),
        ));
    }
    let verified = regnmed_gov::finanstilsynet::FinanstilsynetClient::from_env()
        .has_authorisation(&request.orgnumber, &request.kind)
        .await
        .map_err(|e| {
            eprintln!("finanstilsynet lookup for {}: {e:#}", request.orgnumber);
            ApiError::BadRequest(
                "Fikk ikke kontrollert autorisasjonen hos Finanstilsynet. Prøv igjen senere."
                    .into(),
            )
        })?;
    if !verified {
        return Err(ApiError::Forbidden(
            "orgnr har ingen aktiv autorisasjon i Finanstilsynets register",
        ));
    }

    let firm_id = regnmed_db::create_verified_firm(
        &state.pool,
        &request.orgnumber,
        &unit.name,
        &request.kind,
        "finanstilsynet-virksomhetsregister",
        person.person_id,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({
        "firm_id": firm_id,
        "orgnr": request.orgnumber,
        "navn": unit.name,
        "kind": request.kind,
        "autorisasjon_verified": true,
    })))
}

/// SAF-T migration import: XML body, admin only, into an empty ledger
/// or on top of previous SAF-T imports (one file per fiscal year,
/// oldest first — a follow-up file's opening balances must reconcile
/// against the imported history). Each file lands in one transaction
/// or not at all.

/// The body is raw SAF-T XML, or (content-type application/json) the
/// wizard envelope -- see `regnmed_db::saft_import::parse_import_body`.
pub(crate) fn parse_import_body(
    headers: &axum::http::HeaderMap,
    body: String,
) -> Result<(regnmed_core::saft_import::SaftFile, String), ApiError> {
    regnmed_db::saft_import::parse_import_body(is_json(headers), body).map_err(ApiError::BadRequest)
}

pub(crate) fn is_json(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/json"))
}

pub async fn import_saft(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<uuid::Uuid>,
    headers: axum::http::HeaderMap,
    body: String,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::MigrationAdmin).await?;
    let (file, source_xml) = parse_import_body(&headers, body)?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let report = regnmed_db::import_saft(&state.pool, company_id, &file, &source_xml, created_by)
        .await
        .map_err(|e| ApiError::BadRequest(format!("{e:#}")))?;
    Ok(Json(json!({
        "accounts": report.accounts,
        "customers": report.customers,
        "suppliers": report.suppliers,
        "vouchers": report.vouchers,
        "opening_posted": report.opening_posted,
        "opening_reconciled": report.opening_reconciled,
        "warnings": report.warnings,
    })))
}

/// The files a migrated ledger was built from — readable by anyone who
/// can read the ledger itself: where the history came from is part of
/// the history.
pub async fn saft_import_log(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<uuid::Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherRead).await?;
    let rows = regnmed_db::saft_import_log(&state.pool, company_id)
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({
        "imports": rows.iter().map(|r| json!({
            "sha256": r.sha256_hex,
            "accounts": r.accounts,
            "vouchers": r.vouchers,
            "opening_posted": r.opening_posted,
            "created_by": r.created_by,
            "created_at": r.created_at.to_rfc3339(),
        })).collect::<Vec<_>>(),
    })))
}

/// Kontoplan wizard, step 1: parse the file and suggest a mapping to
/// NS 4102 for every account. Nothing is written; the administrator
/// reviews, adjusts, and re-posts to the import endpoint with the
/// mapping envelope.
pub async fn analyze_saft(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<uuid::Uuid>,
    body: String,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::MigrationAdmin).await?;
    let file = regnmed_core::saft_import::parse(&body)
        .map_err(|e| ApiError::BadRequest(format!("SAF-T: {e}")))?;
    // Caught at upload, before anyone maps a chart for the wrong company.
    regnmed_db::require_same_company(&state.pool, company_id, &file)
        .await
        .map_err(|e| ApiError::BadRequest(format!("{e:#}")))?;
    let accounts: Vec<(String, String)> = file
        .accounts
        .iter()
        .map(|a| (a.account_id.clone(), a.name.clone()))
        .collect();
    let suggestions = regnmed_core::chart_of_accounts::suggest(&accounts);
    let needs_mapping = suggestions.iter().any(|s| s.reason != "allerede NS 4102");
    Ok(Json(json!({
        "needs_mapping": needs_mapping,
        "transactions": file.transactions.len(),
        "customers": file.customers.len(),
        "suppliers": file.suppliers.len(),
        "accounts": suggestions.iter().map(|s| json!({
            "account_id": s.account_id,
            "name": s.name,
            "suggested": s.suggested,
            "standard_name": s.standard_name,
            "reason": s.reason,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(serde::Deserialize)]
pub struct OpeningLine {
    account: String,
    amount_ore: i64,
}

#[derive(serde::Deserialize)]
pub struct OpeningRequest {
    date: chrono::NaiveDate,
    lines: Vec<OpeningLine>,
}

/// Manual åpningsbalanse for companies without a SAF-T export.
pub async fn opening_balance(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<uuid::Uuid>,
    Json(request): Json<OpeningRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::MigrationAdmin).await?;
    let lines: Vec<(String, i64)> = request
        .lines
        .iter()
        .map(|l| (l.account.clone(), l.amount_ore))
        .collect();
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let report =
        regnmed_db::post_opening_balance(&state.pool, company_id, request.date, &lines, created_by)
            .await
            .map_err(|e| ApiError::BadRequest(format!("{e:#}")))?;
    Ok(Json(json!({
        "voucher": format!("{}-{}", report.posted.fiscal_year, report.posted.voucher_number),
        "warnings": report.warnings,
    })))
}
