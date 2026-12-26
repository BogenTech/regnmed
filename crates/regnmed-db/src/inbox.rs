//! Bilagsinnboks: uploaded dokumentasjon waiting to become vouchers.
//!
//! The key operation is [`bokfor_inbox_document`], which is atomic in
//! one transaction: post the voucher through the normal posting path,
//! copy the document into the append-only `attachment` table (bound to
//! the new voucher — oppbevaringsplikt starts here), and mark the inbox
//! entry 'bokfort'. Either everything lands or nothing does; a document
//! can never end up "posted" without its voucher, or attached twice.

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use regnmed_core::hash::sha256;
use regnmed_core::voucher::VoucherDraft;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::ledger::{PostedVoucher, post_voucher_in};

#[derive(Debug)]
pub struct InboxRow {
    pub id: Uuid,
    pub filename: String,
    pub content_type: String,
    pub byte_size: i64,
    pub sha256_hex: String,
    pub uploaded_by: String,
    pub created_at: DateTime<Utc>,
    pub status: String,
    pub voucher_id: Option<Uuid>,
    /// Decided `utlegg`: the claim the receipt became.
    pub expense_id: Option<Uuid>,
    pub decided_by: Option<String>,
    pub note: Option<String>,
    /// The governing attestation decision (newest row), if any.
    pub attestering: Option<String>,
    pub approved_by: Option<String>,
    /// `peppol`, `epost` or `opplasting`.
    pub source: String,
    /// Set when a document received over Peppol is not a readable EHF for
    /// this company (docs/efaktura.md §3.8).
    pub peppol_warning: Option<String>,
}

/// Stores an uploaded document. `expected_sha256` is what the client
/// computed before sending (the mobile queue does — docs/portal.md,
/// #48): a mismatch means the bytes changed on the way, and we say so
/// rather than storing a damaged receipt.
///
/// The same content twice is refused BY CONTENT. Retries on a flaky
/// mobile connection are normal, and a bilag must not become two
/// because the phone was unsure whether the first attempt arrived.
/// A copy that was REJECTED does not block: rejection is the answer to
/// that upload, and sending the same receipt in again is a new question.
///
/// `reuse_pending` is for a caller that only needs the document to BE in
/// the inbox -- a message attachment: a copy still waiting (`ny`) is then
/// the answer rather than an error. Returns the id and whether it was
/// already there.
pub async fn upload_inbox_document(
    pool: &PgPool,
    company_id: Uuid,
    filename: &str,
    content_type: &str,
    content: &[u8],
    uploaded_by: &str,
    expected_sha256: Option<&str>,
    reuse_pending: bool,
) -> Result<(Uuid, bool)> {
    ensure!(!content.is_empty(), "document is empty");
    let digest = sha256(content);
    if let Some(expected) = expected_sha256 {
        ensure!(
            expected.eq_ignore_ascii_case(&hex::encode(digest)),
            "dokumentet ble skadet underveis — last opp på nytt"
        );
    }
    // Check and insert under one lock per (company, content), as the
    // expense register does: a queue retry racing the original request
    // would otherwise pass the check twice.
    let mut tx = pool.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1::text || encode($2, 'hex'), 0))")
        .bind(company_id)
        .bind(digest.as_slice())
        .execute(&mut *tx)
        .await?;
    // A rejected copy does not count: rejection says "not like this",
    // and sending the same receipt in again is then a deliberate redo.
    let duplicate: Option<(Uuid, String, String)> = sqlx::query_as(
        "select id, filename, status from inbox_document
         where company_id = $1 and sha256 = $2 and status <> 'avvist'
         order by created_at desc limit 1",
    )
    .bind(company_id)
    .bind(digest.as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((existing, filename, status)) = duplicate {
        if reuse_pending && status == "ny" {
            return Ok((existing, true));
        }
        let state = match status.as_str() {
            "bokfort" => "og er allerede bokført",
            "utlegg" => "og er allerede gjort om til et utlegg",
            _ => "og venter på behandling",
        };
        bail!("nøyaktig dette dokumentet ligger allerede i innboksen som «{filename}» {state}");
    }
    let in_row = crate::blob::blobs().store(content).await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into inbox_document (id, company_id, filename, content_type, byte_size,
                                     sha256, content, uploaded_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(company_id)
    .bind(filename)
    .bind(content_type)
    .bind(content.len() as i64)
    .bind(digest.as_slice())
    .bind(in_row)
    .bind(uploaded_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((id, false))
}

/// Inbox documents, newest first. `status` is a stored status (`ny`,
/// `bokfort`, `avvist`) or `behandlet` for everything decided; `limit`
/// caps the answer (None = all) so the decided history, which only grows,
/// is never downloaded whole.
pub async fn list_inbox(
    pool: &PgPool,
    company_id: Uuid,
    status: Option<&str>,
    limit: Option<i64>,
) -> Result<Vec<InboxRow>> {
    let rows = sqlx::query(
        "select d.id, d.filename, d.content_type, d.byte_size, d.sha256, d.uploaded_by,
                d.created_at, d.status, d.voucher_id, d.expense_id, d.decided_by, d.note,
                att.decision as attestering, att.decided_by as attestert_av,
                case when pr.inbox_document_id is not null then 'peppol'
                     when d.inbox_mail_id is not null then 'epost'
                     else 'opplasting' end as source,
                pr.warning as peppol_warning
         from inbox_document d
         left join lateral (
             select a.decision, a.decided_by from attestation a
             where a.company_id = d.company_id
               and a.target_kind = 'inbox_document' and a.target_id = d.id
             order by a.created_at desc, a.id desc limit 1
         ) att on true
         left join lateral (
             -- Only the delivery that CREATED the document is its source.
             select p.inbox_document_id, p.warning from peppol_received p
             where p.inbox_document_id = d.id and not p.joined
         ) pr on true
         where d.company_id = $1
           and ($2::text is null
                or d.status = $2
                or ($2 = 'behandlet' and d.status <> 'ny'))
         order by d.created_at desc
         limit $3",
    )
    .bind(company_id)
    .bind(status)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| InboxRow {
            id: r.get("id"),
            filename: r.get("filename"),
            content_type: r.get("content_type"),
            byte_size: r.get("byte_size"),
            sha256_hex: hex::encode(r.get::<Vec<u8>, _>("sha256")),
            uploaded_by: r.get("uploaded_by"),
            created_at: r.get("created_at"),
            status: r.get("status"),
            voucher_id: r.get("voucher_id"),
            expense_id: r.get("expense_id"),
            decided_by: r.get("decided_by"),
            note: r.get("note"),
            attestering: r.get("attestering"),
            approved_by: r.get("attestert_av"),
            source: r.get("source"),
            peppol_warning: r.get("peppol_warning"),
        })
        .collect())
}

/// Content download, hash-checked on the way out like attachments.
pub async fn get_inbox_document(
    pool: &PgPool,
    company_id: Uuid,
    document_id: Uuid,
) -> Result<(String, String, Vec<u8>)> {
    let row = sqlx::query(
        "select filename, content_type, sha256, content
         from inbox_document where id = $1 and company_id = $2",
    )
    .bind(document_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("no such inbox document")?;
    let stored: Vec<u8> = row.get("sha256");
    let content = crate::blob::blobs()
        .load(row.get("content"), &stored)
        .await
        .with_context(|| format!("inbox document {document_id}"))?;
    Ok((row.get("filename"), row.get("content_type"), content))
}

/// Post the voucher, attach the document to it, mark the entry bokført —
/// one transaction, all or nothing. When the attestering policy is
/// active (docs/attestering.md, #47), a voucher at or over the
/// beløpsgrense requires a governing 'godkjent' attestation decided by
/// SOMEONE ELSE than the bokfører — checked here, inside the
/// transaction, never just in UI.
pub async fn bokfor_inbox_document(
    pool: &PgPool,
    company_id: Uuid,
    document_id: Uuid,
    draft: &VoucherDraft,
    terms: &crate::payments::PayableTermsDraft,
    decided_by: &str,
    decided_by_person: Uuid,
) -> Result<PostedVoucher> {
    let mut tx = pool.begin().await?;

    let document = sqlx::query(
        "select filename, content_type, byte_size, sha256, content, status
         from inbox_document where id = $1 and company_id = $2 for update",
    )
    .bind(document_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("no such inbox document")?;
    let status: String = document.get("status");
    ensure!(status == "ny", "document is already decided ({status})");

    if let Some(policy) = crate::approval::current_policy(&mut *tx, company_id).await?
        && policy.active
    {
        let debetsum: i64 = draft.entries.iter().map(|e| e.amount.0.max(0)).sum();
        // An agent's bilag is worth a look because nobody saw it, not
        // because of its size (#101, migration 0063) — so the machine
        // rule is OR'ed with the threshold, never folded into it.
        let machine_posts: bool =
            sqlx::query_scalar("select kind = 'integrasjon' from person where id = $1")
                .bind(decided_by_person)
                .fetch_one(&mut *tx)
                .await?;
        let maskinkrav = machine_posts && policy.require_for_machine == Some(true);
        let principal = crate::integration::principal_of(&mut *tx, decided_by_person).await?;
        if maskinkrav
            || policy
                .amount_limit_ore
                .is_none_or(|limit| debetsum >= limit)
        {
            let state = crate::approval::attestation_state(
                &mut *tx,
                company_id,
                "inbox_document",
                document_id,
            )
            .await?;
            match state {
                None => bail!("bilaget krever attestering før bokføring (policy aktiv)"),
                Some(a) if a.decision == "avvist" => bail!(
                    "bilaget er avvist i attestering av {}: {}",
                    a.decided_by,
                    a.note.as_deref().unwrap_or("")
                ),
                Some(a) if a.decided_by_person == principal => bail!(
                    "attestert og bokført av samme person — bokføringen må gjøres av en annen (fire øyne)"
                ),
                // Two agents are not two pairs of eyes: the point of the
                // flag is that a HUMAN saw it.
                Some(a) if maskinkrav => {
                    let menneske: bool =
                        sqlx::query_scalar("select kind = 'menneske' from person where id = $1")
                            .bind(a.decided_by_person)
                            .fetch_one(&mut *tx)
                            .await?;
                    ensure!(
                        menneske,
                        "bilaget er attestert av en integrasjon ({}) — \
                         policyen krever at et menneske attesterer det en maskin bokfører",
                        a.decided_by
                    );
                }
                Some(_) => {}
            }
        }
    }

    let posted = post_voucher_in(&mut tx, company_id, draft, decided_by).await?;
    crate::payments::record_payable_terms_in(&mut tx, company_id, posted.id, terms, decided_by)
        .await?;

    // The attachment names the same bytes: in the row when the document
    // holds them, otherwise the same object in the store (content-addressed,
    // so nothing is copied).
    let content: Option<Vec<u8>> = document.get("content");
    sqlx::query(
        "insert into attachment (id, company_id, voucher_id, filename, content_type,
                                 byte_size, sha256, content, uploaded_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(posted.id)
    .bind(document.get::<String, _>("filename"))
    .bind(document.get::<String, _>("content_type"))
    .bind(document.get::<i64, _>("byte_size"))
    .bind(document.get::<Vec<u8>, _>("sha256"))
    .bind(&content)
    .bind(decided_by)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "update inbox_document
         set status = 'bokfort', voucher_id = $3, decided_by = $4, decided_at = now()
         where id = $1 and company_id = $2",
    )
    .bind(document_id)
    .bind(company_id)
    .bind(posted.id)
    .bind(decided_by)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(posted)
}

pub async fn avvis_inbox_document(
    pool: &PgPool,
    company_id: Uuid,
    document_id: Uuid,
    note: &str,
    decided_by: &str,
) -> Result<()> {
    ensure!(!note.trim().is_empty(), "a rejection needs a note");
    let updated = sqlx::query(
        "update inbox_document
         set status = 'avvist', decided_by = $4, decided_at = now(), note = $3
         where id = $1 and company_id = $2 and status = 'ny'",
    )
    .bind(document_id)
    .bind(company_id)
    .bind(note.trim())
    .bind(decided_by)
    .execute(pool)
    .await?
    .rows_affected();
    ensure!(updated == 1, "no undecided inbox document with that id");
    Ok(())
}
