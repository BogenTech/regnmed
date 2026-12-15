//! Anleggsregister (docs/anlegg.md, #40):
//!
//! - GET/POST /companies/{id}/assets                 register
//! - POST /companies/{id}/assets/depreciate          generate due months
//! - POST /companies/{id}/assets/{aid}/dispose      avhending (?preview=true)
//! - GET  /companies/{id}/assets/{aid}/runs         depreciation log
//! - GET  /companies/{id}/assets/saldo?year=        skattemessig saldo
//!
//! Reading is open to every access level (the revisor reads the
//! register); registering, depreciating and disposing require
//! bokforing or admin.

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

#[derive(Deserialize)]
pub struct CreateAssetRequest {
    #[serde(rename = "navn")]
    name: String,
    #[serde(rename = "anskaffelsesdato")]
    acquisition_date: chrono::NaiveDate,
    #[serde(rename = "kostpris_ore")]
    cost_price_ore: i64,
    #[serde(default, rename = "restverdi_ore")]
    residual_value_ore: i64,
    #[serde(rename = "levetid_maneder")]
    lifetime_months: i32,
    /// Defaults: balanse 1250, avskrivning 6000.
    #[serde(rename = "balansekonto")]
    balance_account: Option<String>,
    #[serde(rename = "avskrivningskonto")]
    depreciation_account: Option<String>,
    #[serde(rename = "saldogruppe")]
    depreciation_group: String,
    anskaffelse_voucher_id: Option<Uuid>,
}

pub async fn create(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateAssetRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetWrite).await?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let (id, warning) = regnmed_db::create_asset(
        &state.pool,
        company_id,
        &regnmed_db::AssetDraft {
            name: request.name,
            acquisition_date: request.acquisition_date,
            cost_price_ore: request.cost_price_ore,
            residual_value_ore: request.residual_value_ore,
            lifetime_months: request.lifetime_months,
            balance_account: request.balance_account.unwrap_or_else(|| "1250".into()),
            depreciation_account: request
                .depreciation_account
                .unwrap_or_else(|| "6000".into()),
            depreciation_group: request.depreciation_group,
            anskaffelse_voucher_id: request.anskaffelse_voucher_id,
        },
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "asset_id": id, "warning": warning })))
}

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetRead).await?;
    let assets = regnmed_db::list_assets(&state.pool, company_id).await?;
    Ok(Json(json!({
        "assets": assets.iter().map(|a| json!({
            "asset_id": a.id,
            "navn": a.name,
            "anskaffelsesdato": a.acquisition_date.to_string(),
            "kostpris_ore": a.cost_price_ore,
            "restverdi_ore": a.residual_value_ore,
            "levetid_maneder": a.lifetime_months,
            "balansekonto": a.balance_account,
            "avskrivningskonto": a.depreciation_account,
            "saldogruppe": a.depreciation_group,
            "akkumulert_ore": a.akkumulert_ore,
            "bokfort_ore": a.posted_ore,
            "avhendet_dato": a.disposed_date.map(|d| d.to_string()),
            "vederlag_ore": a.consideration_ore,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize, Default)]
pub struct DepreciateRequest {
    /// Generate every month ending on or before this date; default today.
    through: Option<chrono::NaiveDate>,
}

pub async fn depreciate(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    body: Option<Json<DepreciateRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetWrite).await?;
    let request = body.map(|Json(r)| r).unwrap_or_default();
    let through = match request.through {
        Some(d) => d,
        None => sqlx::query_scalar("select current_date")
            .fetch_one(&state.pool)
            .await
            .map_err(anyhow::Error::from)?,
    };
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let outcomes = regnmed_db::depreciate_due(&state.pool, company_id, through, created_by)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "generated": outcomes.iter().filter(|o| o.voucher.is_some()).count(),
        "failed": outcomes.iter().filter(|o| o.voucher.is_none()).count(),
        "outcomes": outcomes.iter().map(|o| json!({
            "navn": o.name,
            "period": o.period.to_string(),
            "amount_ore": o.amount_ore,
            "voucher": o.voucher.map(|(year, no)| format!("{year}-{no}")),
            "detail": o.detail,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct DisposeRequest {
    #[serde(rename = "dato")]
    date: chrono::NaiveDate,
    #[serde(default, rename = "vederlag_ore")]
    consideration_ore: i64,
    /// Defaults: motkonto 1920, gevinst 3880, tap 7880.
    #[serde(rename = "motkonto")]
    contra_account: Option<String>,
    #[serde(rename = "gevinstkonto")]
    gain_account: Option<String>,
    #[serde(rename = "tapskonto")]
    loss_account: Option<String>,
    /// The book value the person saw in the preview; the disposal is
    /// refused if it changed since.
    #[serde(default, rename = "forventet_bokfort_ore")]
    expected_posted_ore: Option<i64>,
}

#[derive(Deserialize)]
pub struct DisposeQuery {
    #[serde(default)]
    preview: bool,
}

pub async fn dispose(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, asset_id)): Path<(Uuid, Uuid)>,
    Query(query): Query<DisposeQuery>,
    Json(request): Json<DisposeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetWrite).await?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let disposal = regnmed_db::dispose_asset(
        &state.pool,
        company_id,
        asset_id,
        request.date,
        request.consideration_ore,
        request.contra_account.as_deref().unwrap_or("1920"),
        request.gain_account.as_deref().unwrap_or("3880"),
        request.loss_account.as_deref().unwrap_or("7880"),
        query.preview,
        request.expected_posted_ore,
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    // A capital good still in its period owes a samlet justering (mval.
    // § 9-2, § 9-5 (2)); the disposal itself does not post it.
    let lump_sum_due =
        regnmed_db::lump_sum_due(&state.pool, company_id, asset_id, request.date).await?;
    Ok(Json(json!({
        "kapitalvare_advarsel": lump_sum_due.then_some(
            "Driftsmidlet er en kapitalvare i justeringsperioden. Bokfør samlet justering av inngående mva (mval. § 9-5).",
        ),
        "bokfort_ore": disposal.posted_ore,
        "gevinst_ore": disposal.gain_ore,
        "linjer": disposal.lines.iter().map(|(account, amount, text)| json!({
            "konto": account,
            "belop_ore": amount,
            "tekst": text,
        })).collect::<Vec<_>>(),
        "voucher": disposal.voucher.map(|(year, no)| format!("{year}-{no}")),
    })))
}

pub async fn runs(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, asset_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetRead).await?;
    let runs = regnmed_db::list_depreciations(&state.pool, company_id, asset_id).await?;
    Ok(Json(json!({
        "runs": runs.iter().map(|r| json!({
            "period": r.period.to_string(),
            "amount_ore": r.amount_ore,
            "voucher": match (r.fiscal_year, r.voucher_number) {
                (Some(year), Some(no)) => Some(format!("{year}-{no}")),
                _ => None,
            },
            "bilagsdato": r.voucher_date.map(|d| d.to_string()),
            "detail": r.detail,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct BalanceQuery {
    year: i32,
}

pub async fn balance(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<BalanceQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetRead).await?;
    let rapport = regnmed_db::balance_report(&state.pool, company_id, query.year)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "year": rapport.year,
        "grupper": rapport.groups.iter().map(|g| json!({
            "gruppe": g.group,
            "beskrivelse": g.description,
            "inngaende_ore": g.opening_ore,
            "tilgang_ore": g.additions_ore,
            "vederlag_ore": g.consideration_ore,
            "grunnlag_ore": g.basis_ore,
            "sats_bp": g.rate_bp,
            "avskrivning_ore": g.avskrivning_ore,
            "utgaende_ore": g.closing_ore,
        })).collect::<Vec<_>>(),
        "bokfort_ore": rapport.posted_ore,
        "skattemessig_ore": rapport.skattemessig_ore,
        "forskjell_ore": rapport.forskjell_ore,
    })))
}

// Justering av inngående mva for kapitalvarer (mval. kap. 9, #86):
//
// - GET  /companies/{id}/capital-goods                  oppstillingen (FMVA § 9-1-2)
// - POST /companies/{id}/assets/{aid}/capital-good      register
// - POST /companies/{id}/capital-goods/{gid}/use        deduction share for a year
// - POST /companies/{id}/capital-goods/adjust           annual adjustment (?preview=true)
// - POST /companies/{id}/capital-goods/{gid}/lump-sum   samlet justering (?preview=true)

#[derive(Deserialize)]
pub struct RegisterCapitalGoodRequest {
    #[serde(rename = "type")]
    kind: String,
    /// Acquisition or completion; defaults to the asset's anskaffelsesdato.
    #[serde(rename = "startdato")]
    start_date: Option<chrono::NaiveDate>,
    #[serde(rename = "mva_ore")]
    total_vat_ore: i64,
    #[serde(rename = "fradrag_bp")]
    initial_bp: i32,
}

pub async fn register_capital_good(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, asset_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<RegisterCapitalGoodRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetWrite).await?;
    let kind = regnmed_core::capital_goods::Kind::from_slug(&request.kind).ok_or_else(|| {
        ApiError::BadRequest("Type må være «driftsmiddel» eller «fast_eiendom»".into())
    })?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let id = regnmed_db::register_capital_good(
        &state.pool,
        company_id,
        asset_id,
        kind,
        request.start_date,
        request.total_vat_ore,
        request.initial_bp,
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "id": id })))
}

pub async fn list_capital_goods(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetRead).await?;
    let goods = regnmed_db::list_capital_goods(&state.pool, company_id).await?;
    Ok(Json(json!({
        "kapitalvarer": goods.iter().map(|g| json!({
            "id": g.id,
            "asset_id": g.asset_id,
            "navn": g.name,
            "type": g.kind.slug(),
            "startdato": g.start_date.to_string(),
            "siste_ar": g.last_year,
            "kostpris_uten_mva_ore": g.cost_ex_vat_ore,
            "mva_ore": g.total_vat_ore,
            "fradragsfort_ore": g.deducted_ore,
            "fradrag_bp": g.initial_bp,
            "ar": g.years.iter().map(|y| json!({
                "ar": y.year,
                "fradrag_bp": y.deduction_bp,
                "justering_ore": y.amount_ore,
                "voucher": y.voucher,
                "samlet": y.lump_sum,
            })).collect::<Vec<_>>(),
            "samlet": g.lump_sum.as_ref().map(|l| json!({
                "hendelse": match l.event.as_str() {
                    "sale" => "salg",
                    "transfer" => "overdragelse",
                    _ => "opphor",
                },
                "dato": l.event_date.to_string(),
                "fra_ar": l.year,
                "antall_ar": l.years,
                "fradrag_bp": l.deduction_bp,
                "justering_ore": l.amount_ore,
                "voucher": l.voucher,
            })),
            "mangler_samlet_justering": g.disposed_without_lump_sum,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct CapitalGoodUseRequest {
    #[serde(rename = "ar")]
    year: i32,
    #[serde(rename = "fradrag_bp")]
    deduction_bp: i32,
    #[serde(default, rename = "notat")]
    note: String,
}

pub async fn record_capital_good_use(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, id)): Path<(Uuid, Uuid)>,
    Json(request): Json<CapitalGoodUseRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetWrite).await?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    regnmed_db::record_use(
        &state.pool,
        company_id,
        id,
        request.year,
        request.deduction_bp,
        &request.note,
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

fn outcome_json(o: &regnmed_db::AdjustmentOutcome) -> serde_json::Value {
    json!({
        "id": o.capital_good_id,
        "navn": o.name,
        "justering_ore": o.amount_ore,
        "voucher": o.voucher,
    })
}

#[derive(Deserialize)]
pub struct AdjustYearRequest {
    #[serde(rename = "ar")]
    year: i32,
    /// Default 7700 Andre kostnader.
    #[serde(rename = "motkonto")]
    contra_account: Option<String>,
}

pub async fn adjust_capital_goods(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<DisposeQuery>,
    Json(request): Json<AdjustYearRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetWrite).await?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let outcomes = regnmed_db::adjust_year(
        &state.pool,
        company_id,
        request.year,
        request
            .contra_account
            .as_deref()
            .unwrap_or(regnmed_db::CAPITAL_GOOD_CONTRA_ACCOUNT),
        query.preview,
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "justeringer": outcomes.iter().map(outcome_json).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct LumpSumRequest {
    /// salg (driftsmiddel med mva), overdragelse (fast eiendom), opphor.
    #[serde(rename = "hendelse")]
    event: String,
    #[serde(rename = "dato")]
    date: chrono::NaiveDate,
    /// Consideration excluding VAT; required on a sale (the 25 % cap).
    #[serde(rename = "vederlag_ore")]
    consideration_ore: Option<i64>,
    #[serde(rename = "motkonto")]
    contra_account: Option<String>,
}

pub async fn capital_good_lump_sum(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, id)): Path<(Uuid, Uuid)>,
    Query(query): Query<DisposeQuery>,
    Json(request): Json<LumpSumRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::AssetWrite).await?;
    let event = regnmed_db::CapitalGoodEvent::from_slug(&request.event).ok_or_else(|| {
        ApiError::BadRequest("Hendelsen må være «salg», «overdragelse» eller «opphor»".into())
    })?;
    let created_by = person.name.as_deref().unwrap_or(&person.sub);
    let outcome = regnmed_db::lump_sum(
        &state.pool,
        company_id,
        id,
        event,
        request.date,
        request.consideration_ore,
        request
            .contra_account
            .as_deref()
            .unwrap_or(regnmed_db::CAPITAL_GOOD_CONTRA_ACCOUNT),
        query.preview,
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(outcome_json(&outcome)))
}
