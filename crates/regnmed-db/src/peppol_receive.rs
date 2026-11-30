//! Receiving EHF over Peppol into the bilagsinnboks (docs/efaktura.md §3.8).
//!
//! The API only queues the signed webhook. A worker fetches the document,
//! stores the XML exactly as the access point hands it over (its own
//! re-serialized copy, not the sender's bytes; docs/efaktura.md §3.8) as
//! an inbox document, and only
//! then marks it read at the provider. Nothing here posts anything: the
//! inbox suggests, a human decides (docs/bilagstolkning.md).

use anyhow::{Context, Result, bail};
use regnmed_core::hash::sha256;
use regnmed_gov::recommand::Recommand;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::job::{Claimed, Runtime};

/// The newest decision and what the provider last confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiverState {
    /// None until someone has decided.
    pub wanted: Option<bool>,
    pub registered: bool,
}

pub async fn receiver_state(pool: &PgPool, company_id: Uuid) -> Result<ReceiverState> {
    let wanted = latest_decision(pool, company_id).await?;
    let registered: Option<bool> =
        sqlx::query_scalar("select is_receiver from peppol_sender where company_id = $1")
            .bind(company_id)
            .fetch_optional(pool)
            .await?;
    Ok(ReceiverState {
        wanted,
        registered: registered.unwrap_or(false),
    })
}

async fn latest_decision(pool: &PgPool, company_id: Uuid) -> Result<Option<bool>> {
    Ok(sqlx::query_scalar(
        "select receive from peppol_receiver_change where company_id = $1
         order by created_at desc, id desc limit 1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?)
}

pub async fn record_decision(
    pool: &PgPool,
    company_id: Uuid,
    receive: bool,
    changed_by: &str,
    person_id: Option<Uuid>,
) -> Result<()> {
    sqlx::query(
        "insert into peppol_receiver_change (id, company_id, receive, changed_by, person_id)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(receive)
    .bind(changed_by)
    .bind(person_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// The decision log, newest first.
pub async fn decisions(pool: &PgPool, company_id: Uuid) -> Result<Vec<Value>> {
    let rows = sqlx::query(
        "select receive, changed_by, created_at from peppol_receiver_change
         where company_id = $1 order by created_at desc, id desc limit 20",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "mottar": r.get::<bool, _>("receive"),
                "av": r.get::<String, _>("changed_by"),
                "tidspunkt": r.get::<chrono::DateTime<chrono::Utc>, _>("created_at").to_rfc3339(),
            })
        })
        .collect())
}

/// Applies the newest decision at the access point. A decision made while
/// this runs is picked up before it returns, so on-then-off never ends on.
pub(crate) async fn run_receiver_setup(
    pool: &PgPool,
    job: &Claimed,
    runtime: &Runtime,
) -> Result<Value> {
    let provider = runtime
        .peppol
        .as_deref()
        .context("EHF-mottak er ikke konfigurert")?;
    let Some(sender) = crate::peppol::load_sender(pool, job.company_id).await? else {
        bail!("Selskapet må først aktiveres for EHF-utsendelse.");
    };
    let mut applied = None;
    loop {
        let wanted = latest_decision(pool, job.company_id)
            .await?
            .context("no receive decision to apply")?;
        if applied == Some(wanted) {
            return Ok(json!({ "mottar": wanted }));
        }
        // The provider publishes only a verified company; ask, in case
        // the verification webhook was lost.
        if wanted && !provider.is_verified(&sender.provider_company_id).await? {
            bail!("Selskapet må være verifisert før det kan ta imot EHF.");
        }
        let now = provider
            .set_receiver(&sender.provider_company_id, wanted)
            .await?;
        sqlx::query(
            "update peppol_sender set is_receiver = $2, updated_at = now() where company_id = $1",
        )
        .bind(job.company_id)
        .bind(now)
        .execute(pool)
        .await?;
        if now != wanted {
            bail!("Tilgangspunktet registrerte ikke endringen.");
        }
        applied = Some(wanted);
    }
}

/// What one received document became.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub inbox_document_id: Uuid,
    /// False when this provider id was already stored: a replay.
    pub new: bool,
}

/// Stores one received document. Keyed on the provider's id, so storing it
/// twice is a no-op; and the same bytes under a new id point at the inbox
/// document that already holds them rather than making a second one.
pub async fn store_received(
    pool: &PgPool,
    company_id: Uuid,
    provider_document_id: &str,
    sender_id: Option<&str>,
    xml: &[u8],
) -> Result<Stored> {
    let digest = sha256(xml);
    let orgnumber = crate::company_settings(pool, company_id).await?.orgnumber;
    let mut tx = pool.begin().await?;
    // The same lock key as an upload, so the two serialize on the content.
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1::text || encode($2, 'hex'), 0))")
        .bind(company_id)
        .bind(digest.as_slice())
        .execute(&mut *tx)
        .await?;
    if let Some(existing) = sqlx::query_scalar::<_, Uuid>(
        "select inbox_document_id from peppol_received where provider_document_id = $1",
    )
    .bind(provider_document_id)
    .fetch_optional(&mut *tx)
    .await?
    {
        return Ok(Stored {
            inbox_document_id: existing,
            new: false,
        });
    }
    let text = String::from_utf8_lossy(xml);
    let (filename, warning) = describe(&text, &orgnumber, provider_document_id);
    // A rejected copy does not count, as for an upload.
    let existing: Option<Uuid> = sqlx::query_scalar(
        "select id from inbox_document
         where company_id = $1 and sha256 = $2 and status <> 'avvist'
         order by created_at desc limit 1",
    )
    .bind(company_id)
    .bind(digest.as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    let joined = existing.is_some();
    let inbox_document_id = match existing {
        Some(id) => id,
        None => {
            let in_row = crate::blob::blobs().store(xml).await?;
            let id = Uuid::now_v7();
            sqlx::query(
                "insert into inbox_document (id, company_id, filename, content_type, byte_size,
                                             sha256, content, uploaded_by)
                 values ($1, $2, $3, 'application/xml', $4, $5, $6, $7)",
            )
            .bind(id)
            .bind(company_id)
            .bind(&filename)
            .bind(xml.len() as i64)
            .bind(digest.as_slice())
            .bind(in_row)
            .bind(format!(
                "Peppol {}",
                sender_id.unwrap_or("(ukjent avsender)")
            ))
            .execute(&mut *tx)
            .await?;
            id
        }
    };
    sqlx::query(
        "insert into peppol_received (provider_document_id, company_id, inbox_document_id,
                                      sender_id, warning, joined)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(provider_document_id)
    .bind(company_id)
    .bind(inbox_document_id)
    .bind(sender_id)
    .bind(warning)
    .bind(joined)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Stored {
        inbox_document_id,
        new: true,
    })
}

/// A filename for the inbox and a warning when the document is not a
/// readable EHF invoice or credit note addressed to this company.
fn describe(xml: &str, orgnumber: &str, provider_document_id: &str) -> (String, Option<String>) {
    match regnmed_core::ehf_import::parse(xml) {
        Ok(invoice) => {
            let kind = if invoice.is_credit_note {
                "kreditnota"
            } else {
                "faktura"
            };
            // The number comes from a stranger's XML; keep the filename plain.
            let number: String = invoice
                .invoice_number
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .take(40)
                .collect();
            let warning = match invoice.buyer_orgnumber.as_deref() {
                Some(buyer) if buyer != orgnumber => Some(format!(
                    "Kjøperen i dokumentet har orgnr {buyer}, ikke selskapets {orgnumber}."
                )),
                _ => None,
            };
            let number = if number.is_empty() {
                provider_document_id
            } else {
                &number
            };
            (format!("EHF-{kind} {number}.xml"), warning)
        }
        Err(e) => (
            format!("Peppol-dokument {provider_document_id}.xml"),
            Some(format!(
                "Kan ikke leses som EHF-faktura eller kreditnota: {e}"
            )),
        ),
    }
}

/// The company a provider company id belongs to.
async fn company_for(pool: &PgPool, provider_company_id: &str) -> Result<Option<Uuid>> {
    Ok(
        sqlx::query_scalar("select company_id from peppol_sender where provider_company_id = $1")
            .bind(provider_company_id)
            .fetch_optional(pool)
            .await?,
    )
}

/// Fetches, stores and acknowledges one received document. Every step can
/// be repeated: a failure anywhere leaves it unread at the provider, and the
/// next delivery or inbox poll starts over.
pub async fn receive(pool: &PgPool, provider: &Recommand, document_id: &str) -> Result<Stored> {
    let document = provider.document(document_id).await?;
    if document.direction.as_deref() != Some("incoming") {
        bail!("peppol document {document_id} is not incoming");
    }
    let provider_company = document.provider_company_id.as_deref();
    let company_id = match provider_company {
        Some(id) => company_for(pool, id).await?,
        None => None,
    };
    let (Some(company_id), Some(xml)) = (company_id, document.xml.as_deref()) else {
        let reason = if company_id.is_none() {
            "ingen selskap hos oss for leverandørens selskaps-id"
        } else {
            "leverandøren ga ingen XML"
        };
        record_unroutable(pool, document_id, provider_company, reason).await?;
        bail!("received document {document_id} could not be placed: {reason}");
    };
    let stored = store_received(
        pool,
        company_id,
        document_id,
        document.sender_id.as_deref(),
        xml.as_bytes(),
    )
    .await?;
    // Only now: a document marked read before it is stored could be lost.
    provider.mark_as_read(document_id).await?;
    Ok(stored)
}

/// Once per provider document: the retries that follow add nothing.
async fn record_unroutable(
    pool: &PgPool,
    document_id: &str,
    provider_company_id: Option<&str>,
    reason: &str,
) -> Result<()> {
    sqlx::query(
        "insert into peppol_unroutable (provider_document_id, provider_company_id, reason)
         values ($1, $2, $3) on conflict (provider_document_id) do nothing",
    )
    .bind(document_id)
    .bind(provider_company_id)
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(())
}

/// The safety net for lost webhooks: everything still unread at the
/// provider. One failing document does not stop the rest.
pub async fn receive_inbox(pool: &PgPool, provider: &Recommand) -> Result<usize> {
    let mut stored = 0;
    for id in provider.inbox().await? {
        match receive(pool, provider, &id).await {
            Ok(s) if s.new => stored += 1,
            Ok(_) => {}
            Err(e) => eprintln!("peppol inbox: {id}: {e:#}"),
        }
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_document_is_named_and_warned_about() {
        let (name, warning) = describe("<Order/>", "123456785", "doc_1");
        assert_eq!(name, "Peppol-dokument doc_1.xml");
        assert!(warning.unwrap().contains("Kan ikke leses"));
    }
}
