//! Bilagsinnboks endpoints — the client/accountant daily loop:
//!
//! - POST /companies/{id}/inbox?filename=…            upload (bytes; admin/bokforing)
//! - GET  /companies/{id}/inbox[?status=ny]           list (any access)
//! - GET  /companies/{id}/inbox/{doc}/content         download, hash-checked
//! - POST /companies/{id}/inbox/{doc}/bokfor          voucher draft → posted +
//!                                                    attached + marked, one tx
//! - POST /companies/{id}/inbox/{doc}/avvis           {note} (admin/bokforing)

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::Response;
use regnmed_core::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response};

#[derive(Deserialize)]
pub struct UploadQuery {
    filename: String,
    /// What the client hashed before sending (the mobile offline queue
    /// does — docs/portal.md, #48).
    sha256: Option<String>,
    /// `true` from a message attachment: a copy still waiting in the
    /// inbox is linked instead of refused (`existing: true` in the answer).
    #[serde(default)]
    reuse_pending: bool,
}

pub async fn upload(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<UploadQuery>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherUpload).await?;
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let uploaded_by = person.name.as_deref().unwrap_or(&person.sub);
    let (id, existing) = regnmed_db::upload_inbox_document(
        &state.pool,
        company_id,
        &query.filename,
        &content_type,
        &body,
        uploaded_by,
        query.sha256.as_deref(),
        query.reuse_pending,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "document_id": id, "existing": existing })))
}

#[derive(Deserialize)]
pub struct ListQuery {
    /// `ny`, `bokfort`, `avvist`, or `behandlet` (everything decided).
    status: Option<String>,
    /// At most this many, newest first (1..=200). Absent = all.
    limit: Option<i64>,
}

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherRead).await?;
    let limit = query.limit.map(|n| n.clamp(1, 200));
    let rows =
        regnmed_db::list_inbox(&state.pool, company_id, query.status.as_deref(), limit).await?;
    Ok(Json(json!({
        "documents": rows.iter().map(|d| json!({
            "document_id": d.id,
            "filename": d.filename,
            "content_type": d.content_type,
            "byte_size": d.byte_size,
            "sha256": d.sha256_hex,
            "uploaded_by": d.uploaded_by,
            "uploaded_at": d.created_at.to_rfc3339(),
            "status": d.status,
            "voucher_id": d.voucher_id,
            "expense_id": d.expense_id,
            "decided_by": d.decided_by,
            "note": d.note,
            "attestering": d.attestering,
            "attestert_av": d.approved_by,
            "kilde": d.source,
            "peppol_advarsel": d.peppol_warning,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn download(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherRead).await?;
    let (filename, content_type, content) =
        regnmed_db::get_inbox_document(&state.pool, company_id, document_id)
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    // The uploader does not decide what we say the bytes are (#64).
    Ok(file_response(
        Vis::Attachment,
        &filename,
        &content_type,
        content,
    ))
}

#[derive(Deserialize)]
pub struct BokforLine {
    account: String,
    amount_ore: i64,
    vat_code: Option<String>,
    party_no: Option<String>,
    description: Option<String>,
    /// Dimension codes (docs/dimensjoner.md).
    #[serde(rename = "avdeling")]
    department: Option<String>,
    #[serde(rename = "prosjekt")]
    project: Option<String>,
}

#[derive(Deserialize)]
pub struct BokforRequest {
    journal_code: String,
    date: chrono::NaiveDate,
    description: String,
    lines: Vec<BokforLine>,
    /// The supplier invoice's due date and KID, kept beside the supplier
    /// posting in the same transaction (docs/betaling.md).
    due_date: Option<chrono::NaiveDate>,
    kid: Option<String>,
}

pub async fn bokfor(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<BokforRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherPost).await?;
    let draft = VoucherDraft {
        journal_code: request.journal_code,
        voucher_date: request.date,
        description: request.description,
        reverses: None,
        entries: request
            .lines
            .iter()
            .map(|l| EntryDraft {
                account_number: l.account.clone(),
                amount: Ore(l.amount_ore),
                vat_code: l.vat_code.clone(),
                description: l.description.clone(),
                party_no: l.party_no.clone(),
                department: l.department.clone(),
                project: l.project.clone(),
                currency: None,
            })
            .collect(),
    };
    let decided_by = person.name.as_deref().unwrap_or(&person.sub);
    let posted = regnmed_db::bokfor_inbox_document(
        &state.pool,
        company_id,
        document_id,
        &draft,
        &regnmed_db::PayableTermsDraft {
            due_date: request.due_date,
            kid: request.kid,
        },
        decided_by,
        person.person_id,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({
        "voucher_id": posted.id,
        "voucher": format!("{}-{}", posted.fiscal_year, posted.voucher_number),
        "chain_seq": posted.chain_seq,
    })))
}

#[derive(Deserialize)]
pub struct AvvisRequest {
    note: String,
}

pub async fn avvis(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<AvvisRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherPost).await?;
    let decided_by = person.name.as_deref().unwrap_or(&person.sub);
    regnmed_db::avvis_inbox_document(
        &state.pool,
        company_id,
        document_id,
        &request.note,
        decided_by,
    )
    .await
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(json!({ "avvist": true })))
}

/// The posting suggestion derived from a stored EHF document — computed
/// on every read, never stored (docs/ehf.md). When the document is not
/// EHF the endpoint says so; the human then posts it by hand as before.
pub async fn ehf_suggestion(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherRead).await?;
    let suggestion = regnmed_db::inbox_ehf_suggestion(&state.pool, company_id, document_id)
        .await
        .map_err(|e| ApiError::BadRequest(format!("{e:#}")))?;
    let m = &suggestion.received;
    Ok(Json(json!({
        "er_kreditnota": m.is_credit_note,
        "fakturanr": m.invoice_number,
        "fakturadato": m.invoice_date.map(|d| d.to_string()),
        "forfallsdato": m.due_date.map(|d| d.to_string()),
        "valuta": m.currency,
        "selger_navn": m.seller_name,
        "selger_orgnr": m.seller_orgnumber,
        "kid": m.kid,
        "kontonummer": m.account_number,
        "netto_ore": m.net_ore,
        "mva_ore": m.vat_ore,
        "brutto_ore": m.gross_ore,
        "linjer": m.linjer.iter().map(|l| json!({
            "beskrivelse": l.description,
            "netto_ore": l.net_ore,
            "mva_sats_bp": l.vat_rate_bp,
        })).collect::<Vec<_>>(),
        "leverandor_no": suggestion.supplier_no,
        "leverandor_navn": suggestion.supplier_name,
        "warnings": suggestion.warnings,
    })))
}

/// The suggestion for a document, with a photo read by the
/// text-recognition sidecar first when one is configured (`OCR_URL`).
/// Without it, or when it fails, a photo yields no fields and the
/// warnings say why -- the form still works, by hand.
pub(crate) async fn read_document(
    state: &AppState,
    company_id: Uuid,
    content_type: &str,
    content: &[u8],
) -> Result<regnmed_db::Bokforingsforslag, ApiError> {
    let photo = content.starts_with(&[0xFF, 0xD8, 0xFF]) || content.starts_with(b"\x89PNG");
    let mut failed = None;
    let mut image_text = None;
    // The same bytes always read the same, and every opening of a draft
    // asks again: cache by content hash. A receipt's text is a few
    // hundred bytes. shortcut: per process and cleared wholesale at 1000
    // entries; a shared cache is for when there are several replicas.
    type Cache = std::sync::Mutex<std::collections::HashMap<Vec<u8>, String>>;
    static TEXTS: std::sync::LazyLock<Cache> = std::sync::LazyLock::new(Default::default);
    let digest = <sha2::Sha256 as sha2::Digest>::digest(content).to_vec();
    if photo && let Some(hit) = TEXTS.lock().unwrap().get(&digest) {
        image_text = Some(hit.clone());
    } else if photo && let Some(reader) = regnmed_gov::textreader::TextReader::from_env() {
        match reader.read(content.to_vec()).await {
            Ok(text) => {
                let mut texts = TEXTS.lock().unwrap();
                if texts.len() >= 1000 {
                    texts.clear();
                }
                texts.insert(digest, text.clone());
                image_text = Some(text);
            }
            Err(e) => {
                eprintln!("text reader: {e:#}");
                failed = Some("tekstgjenkjenningen svarte ikke akkurat nå — prøv igjen senere");
            }
        }
    }
    let mut f =
        regnmed_db::document_suggestion(&state.pool, company_id, content_type, content, image_text)
            .await
            .map_err(|e| ApiError::BadRequest(format!("{e:#}")))?;
    f.warnings.extend(failed.map(String::from));
    Ok(f)
}

/// "What should this bilag become?" for ANY document
/// (docs/bilagstolkning.md, #34): EHF is read exactly, a PDF with a text
/// layer and a photo (through the text reader) are interpreted
/// heuristically, anything else yields nothing — and says so. Every
/// field carries a justification, and nothing is posted: the suggestion
/// fills the form, the human decides.
pub async fn suggestion(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, document_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::VoucherRead).await?;
    let (_, content_type, content) =
        regnmed_db::get_inbox_document(&state.pool, company_id, document_id)
            .await
            .map_err(|e| ApiError::BadRequest(format!("{e:#}")))?;
    let f = read_document(&state, company_id, &content_type, &content).await?;
    Ok(Json(json!({
        "kilde": f.source,
        "selger_navn": f.seller_name,
        "orgnr": f.orgnumber,
        "fakturanr": f.invoice_number,
        "dato": f.date.map(|d| d.to_string()),
        "forfall": f.due_date.map(|d| d.to_string()),
        "kid": f.kid,
        "kontonummer": f.account_number,
        "netto_ore": f.net_ore,
        "mva_ore": f.vat_ore,
        "brutto_ore": f.gross_ore,
        "leverandor_no": f.supplier_no,
        "leverandor_navn": f.supplier_name,
        "konto": f.account,
        "konto_begrunnelse": f.account_reason,
        "begrunnelser": f.begrunnelser.iter().map(|(felt, hvorfor)| json!({
            "felt": felt, "hvorfor": hvorfor,
        })).collect::<Vec<_>>(),
        "warnings": f.warnings,
    })))
}
