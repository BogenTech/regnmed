//! Private withdrawals and deposits for a sole proprietor (ENK, #97,
//! docs/enk.md):
//!
//! - POST /companies/{id}/owner-equity        post one (`?preview=true` rolls back)
//! - GET  /companies/{id}/reports/egenkapital equity statement + withdrawals

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::NaiveDate;
use regnmed_core::owner_equity::Kind;
use regnmed_db::AccountPost;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::approval::refuse_machine_posting;
use crate::auth::{ApiError, AuthPerson};

#[derive(Deserialize)]
pub struct OwnerTransactionRequest {
    /// `uttak_penger`, `uttak_varer`, `uttak_tjenester` or `innskudd`.
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "dato")]
    date: NaiveDate,
    /// Money: the amount. Goods and services: the market value WITHOUT
    /// VAT (mval. § 4-9).
    #[serde(rename = "belop_ore")]
    amount_ore: i64,
    /// The bank or cash account (19xx) the money went through.
    #[serde(rename = "pengekonto")]
    money_account: Option<String>,
    /// Goods and services: 3, 31, 32, 33 (taxable), 5 (zero-rated) or 6
    /// (no VAT). Required from a VAT-registered company.
    vat_code: Option<String>,
    #[serde(rename = "beskrivelse")]
    description: Option<String>,
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    /// Post and roll back: the voucher's lines without keeping them.
    #[serde(default)]
    preview: bool,
}

pub async fn create(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<PreviewQuery>,
    Json(request): Json<OwnerTransactionRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherPost).await?;
    refuse_machine_posting(&state, &person, company_id).await?;
    let kind = Kind::parse(&request.kind).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "ukjent type «{}»; gyldige er {}",
            request.kind,
            Kind::ALL.map(Kind::slug).join(", ")
        ))
    })?;
    let given = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
    let (posted, draft) = regnmed_db::post_owner_transaction(
        &state.pool,
        company_id,
        &regnmed_db::OwnerTransaction {
            kind,
            date: request.date,
            amount_ore: request.amount_ore,
            money_account: given(&request.money_account).as_deref(),
            vat_code: given(&request.vat_code).as_deref(),
            description: request.description.as_deref().unwrap_or_default(),
        },
        person.name.as_deref().unwrap_or(&person.sub),
        query.preview,
    )
    .await
    .map_err(ApiError::domain)?;
    // A previewed voucher was rolled back: it has no number to show.
    let kept = !query.preview;
    Ok(Json(json!({
        "voucher_id": kept.then_some(posted.id),
        "voucher": kept.then(|| format!("{}-{}", posted.fiscal_year, posted.voucher_number)),
        "beskrivelse": draft.description,
        "linjer": draft.entries.iter().map(|e| json!({
            "konto": e.account_number,
            "belop_ore": e.amount.0,
            "vat_code": e.vat_code,
            "tekst": e.description,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct EquityQuery {
    from: NaiveDate,
    to: NaiveDate,
}

/// `sign` turns the ledger's debit/credit into the way the list reads:
/// withdrawals and deposits are both positive, a reversal negative.
fn posts_json(posts: &[AccountPost], sign: i64) -> Vec<serde_json::Value> {
    posts
        .iter()
        .map(|p| {
            json!({
                "voucher_id": p.voucher_id,
                "bilag": format!("{}-{}-{}", p.journal_code, p.fiscal_year, p.voucher_number),
                "date": p.voucher_date.to_string(),
                "description": p.description,
                "amount_ore": sign * p.amount_ore,
            })
        })
        .collect()
}

pub async fn report(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<EquityQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    crate::reports::check_period(query.from, query.to)?;
    let r = regnmed_db::equity_report(&state.pool, company_id, query.from, query.to)
        .await
        .map_err(ApiError::domain)?;
    let s = &r.statement;
    Ok(Json(json!({
        "inngaende_ore": s.opening_ore,
        "resultat_ore": s.result_ore,
        "uttak_ore": s.withdrawals_ore,
        "innskudd_ore": s.deposits_ore,
        "andre_endringer_ore": s.other_ore,
        "utgaende_ore": s.closing_ore,
        "differanse_ore": s.difference_ore(),
        "uttak": posts_json(&r.withdrawals, 1),
        "innskudd": posts_json(&r.deposits, -1),
    })))
}
