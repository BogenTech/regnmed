//! Bank reconciliation endpoints (web-first, engagement-guarded):
//!
//! - POST   /companies/{id}/bank/statements?account=1920   camt.053 XML or bank CSV body
//! - GET    /companies/{id}/bank/accounts                   the 19xx accounts
//! - GET    /companies/{id}/bank/reconciliation?account=1920
//! - GET    /companies/{id}/bank/entries?account=1920&q=    search open entries
//! - POST   /companies/{id}/bank/matches                    {bank_transaction_id, entry_id}
//! - DELETE /companies/{id}/bank/matches/{bank_transaction_id}
//! - POST   /companies/{id}/bank/transactions/{tid}/post    {konto, tekst} or {linjer: accounts and/or invoices, tekst}
//! - POST   /companies/{id}/bank/transactions/{tid}/payout-report  the provider's CSV -> sales, refunds, fee
//!
//! Reading is open to every access level (revisor included); importing
//! and matching require bokforing or admin.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use regnmed_db::BankLineTarget;

use crate::AppState;
use crate::access::{Right, require};
use crate::approval::refuse_machine_posting;
use crate::auth::{ApiError, AuthPerson};

#[derive(Deserialize)]
pub struct AccountQuery {
    account: String,
}

pub async fn import_statement(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<AccountQuery>,
    body: String,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::BankReconcile).await?;

    // Both file tiers land here: XML is camt.053, anything else goes
    // through the header-detecting CSV parser — same statement shape,
    // same engine (docs/bank.md).
    let statement = if body
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
    {
        regnmed_core::camt053::parse(&body)
            .map_err(|e| ApiError::BadRequest(format!("camt.053: {e}")))?
    } else {
        regnmed_core::bankcsv::parse(&body)
            .map_err(|e| ApiError::BadRequest(format!("CSV: {e}")))?
    };
    let imported_by = person.display();
    let summary = regnmed_db::import_statement(
        &state.pool,
        company_id,
        &query.account,
        &statement,
        imported_by,
    )
    .await
    .map_err(ApiError::domain)?;

    Ok(Json(json!({
        "statement_id": summary.statement_id,
        "statement_ref": statement.statement_ref,
        "transactions": summary.transactions,
        "skipped": summary.skipped,
        "auto_matched": summary.auto_matched,
    })))
}

fn entry_json(e: &regnmed_db::UnmatchedEntryRow) -> serde_json::Value {
    json!({
        "entry_id": e.entry_id,
        "voucher": e.voucher_label,
        "date": e.voucher_date.to_string(),
        "amount_ore": e.amount_ore,
        "description": e.description,
    })
}

pub async fn accounts(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::BankRead).await?;
    let rows = regnmed_db::bank_accounts(&state.pool, company_id).await?;
    Ok(Json(json!({
        "accounts": rows.iter().map(|a| json!({
            "number": a.number,
            "name": a.name,
            "balance_ore": a.balance_ore,
            "last_statement_to": a.last_statement_to.map(|d| d.to_string()),
            "unmatched_bank": a.unmatched_bank,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn reconciliation(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<AccountQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::BankRead).await?;

    let status = regnmed_db::reconciliation_status(&state.pool, company_id, &query.account)
        .await
        .map_err(ApiError::domain)?;

    Ok(Json(json!({
        "account": status.account_number,
        "ledger_balance_ore": status.ledger_balance_ore,
        "ledger_at_statement_ore": status.ledger_at_statement_ore,
        "statement_closing_ore": status.statement_closing_ore,
        "statement_to_date": status.statement_to_date.map(|d| d.to_string()),
        "matched_count": status.matched_count,
        "unmatched_bank": status.unmatched_bank.iter()
            .zip(&status.suggestions)
            .zip(&status.invoice_suggestions)
            .map(|((t, s), invoice)| json!({
                "bank_transaction_id": t.id,
                "booking_date": t.booking_date.to_string(),
                "amount_ore": t.amount_ore,
                "description": t.description,
                "reference": t.reference,
                "suggestions": s.iter().map(entry_json).collect::<Vec<_>>(),
                "invoice": invoice.as_ref().map(|i| json!({
                    "invoice_id": i.invoice_id,
                    "invoice_no": i.invoice_no,
                    "customer": i.party_name,
                    "remaining_ore": i.remaining_ore,
                })),
            })).collect::<Vec<_>>(),
        "unmatched_entries": status.unmatched_entries.iter().map(entry_json).collect::<Vec<_>>(),
        "statements": status.statements.iter().map(|s| json!({
            "statement_id": s.id,
            "statement_ref": s.statement_ref,
            "from_date": s.from_date.map(|d| d.to_string()),
            "to_date": s.to_date.map(|d| d.to_string()),
            "closing_ore": s.closing_ore,
            "transactions": s.transactions,
            "imported_by": s.imported_by,
            "imported_at": s.imported_at,
        })).collect::<Vec<_>>(),
        "recent_matches": status.recent_matches.iter().map(|m| json!({
            "bank_transaction_id": m.bank_transaction_id,
            "booking_date": m.booking_date.to_string(),
            "amount_ore": m.amount_ore,
            "description": m.description,
            "voucher": m.voucher_label,
            "method": m.method,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    account: String,
    #[serde(default)]
    q: String,
}

pub async fn search_entries(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::BankRead).await?;
    let rows = regnmed_db::search_open_entries(&state.pool, company_id, &query.account, &query.q)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "entries": rows.iter().map(entry_json).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct PostLineRequest {
    /// The one account the whole line goes to. Leave it out with `linjer`.
    #[serde(rename = "konto", default)]
    account: String,
    #[serde(rename = "tekst", default)]
    text: String,
    /// Optional: the counter side's VAT code, split at the booking date's
    /// rate (#98).
    vat_code: Option<String>,
    /// Several accounts or invoices instead of `konto`, adding up to the bank line.
    #[serde(rename = "linjer", default)]
    parts: Vec<PostLinePart>,
}

#[derive(Deserialize)]
pub struct PostLinePart {
    /// Either the account, or the issued invoice this part pays.
    #[serde(rename = "konto", default)]
    account: String,
    invoice_id: Option<Uuid>,
    /// The bank's sign: positive is money in, a fee held back is negative.
    #[serde(rename = "belop_ore")]
    amount_ore: i64,
    vat_code: Option<String>,
    /// The day of the sale, when it is earlier than the bank's booking date.
    #[serde(rename = "dato")]
    date: Option<NaiveDate>,
}

/// Posts a bank line that has no voucher behind it (fee, interest) and
/// matches it in the same transaction — reconciling AND posting, so it
/// takes both rights.
pub async fn post_line(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, bank_transaction_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<PostLineRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::BankReconcile).await?;
    if !access.has(Right::VoucherPost) {
        return Err(ApiError::Forbidden(Right::VoucherPost.slug()));
    }
    refuse_machine_posting(&state, &person, company_id).await?;
    let created_by = person.display();
    let part = |target, amount_ore, vat_code: Option<String>, date| regnmed_db::BankLinePart {
        target,
        amount_ore,
        vat_code: vat_code.filter(|c| !c.is_empty()),
        date,
    };
    let account = |number: &str| BankLineTarget::Account(number.trim().to_string());
    let mut parts = Vec::new();
    for p in request.parts {
        let target = match p.invoice_id {
            Some(_) if !p.account.is_empty() => {
                return Err(ApiError::BadRequest(
                    "en linje har enten «konto» eller «invoice_id», ikke begge".into(),
                ));
            }
            Some(id) => BankLineTarget::Invoice(id),
            None => account(&p.account),
        };
        parts.push(part(target, Some(p.amount_ore), p.vat_code, p.date));
    }
    if parts.is_empty() {
        parts.push(part(
            account(&request.account),
            None,
            request.vat_code,
            None,
        ));
    } else if !request.account.is_empty() || request.vat_code.is_some() {
        return Err(ApiError::BadRequest(
            "oppgi enten «konto» eller «linjer», ikke begge".into(),
        ));
    }
    let (posted, earlier) = regnmed_db::post_from_bank_line(
        &state.pool,
        company_id,
        bank_transaction_id,
        &parts,
        &request.text,
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    let voucher = |v: &regnmed_db::PostedVoucher| json!({ "voucher": format!("{}-{}", v.fiscal_year, v.voucher_number), "voucher_id": v.id });
    let mut answer = voucher(&posted);
    // What was posted on earlier days, each in its own voucher.
    answer["earlier"] = earlier.iter().map(voucher).collect();
    Ok(Json(answer))
}

/// Reads the payment provider's report for the payout on this bank line:
/// sales, refunds and fee, in all and per VAT period. Only an answer; nothing is stored or posted.
pub async fn read_payout_report(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, bank_transaction_id)): Path<(Uuid, Uuid)>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::BankReconcile).await?;
    let (amount_ore, booked, bank_text) =
        regnmed_db::bank_line(&state.pool, company_id, bank_transaction_id)
            .await?
            .ok_or(ApiError::NotFound)?;
    let payout = regnmed_core::payout_report::payout_for(&body, amount_ore, &bank_text, booked)
        .map_err(ApiError::BadRequest)?;
    let sums = |s: &regnmed_core::payout_report::Sums| {
        json!({
            "sales_ore": s.sales_ore,
            "refunds_ore": s.refunds_ore,
            "fees_ore": s.fees_ore,
            "other_ore": s.other_ore,
            "from": s.first,
            "to": s.last,
        })
    };
    let mut answer = sums(&payout.total());
    answer["provider"] = payout.provider.into();
    answer["reference"] = payout.reference.clone().into();
    answer["amount_ore"] = payout.amount_ore.into();
    answer["periods"] = payout.periods.values().map(sums).collect();
    Ok(Json(answer))
}

#[derive(Deserialize)]
pub struct SettleRequest {
    invoice_id: Uuid,
}

/// A payment in, settled against its invoice and reconciled in one step
/// (#419 F13). Reconciling AND posting, so it takes both rights, like
/// `post_line`.
pub async fn settle_invoice(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, bank_transaction_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<SettleRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = require(&state, person.person_id, company_id, Right::BankReconcile).await?;
    if !access.has(Right::VoucherPost) {
        return Err(ApiError::Forbidden(Right::VoucherPost.slug()));
    }
    refuse_machine_posting(&state, &person, company_id).await?;
    let created_by = person.display();
    let posted = regnmed_db::settle_invoice_from_bank_line(
        &state.pool,
        company_id,
        bank_transaction_id,
        request.invoice_id,
        created_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "voucher_id": posted.id,
        "voucher": format!("{}-{}", posted.fiscal_year, posted.voucher_number),
    })))
}

#[derive(Deserialize)]
pub struct MatchRequest {
    bank_transaction_id: Uuid,
    entry_id: Uuid,
}

pub async fn create_match(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<MatchRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::BankReconcile).await?;
    let matched_by = person.display();
    regnmed_db::manual_match(
        &state.pool,
        company_id,
        request.bank_transaction_id,
        request.entry_id,
        matched_by,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "matched": true })))
}

pub async fn delete_match(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, bank_transaction_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::BankReconcile).await?;
    regnmed_db::unmatch(&state.pool, company_id, bank_transaction_id)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "matched": false })))
}
