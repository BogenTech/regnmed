//! Publisher side of the shared outbound-mail rail (docs/faktura.md,
//! #32): regnmed enqueues on the SAME JetStream stream regnid's mail
//! workers consume — one rail for all outbound mail, one place SMTP is
//! configured. The stream name, subject and message shape are the wire
//! contract with regnid (its `mailq`/`mail` modules); the fields here
//! mirror regnid's `OutboundMail` exactly.
//!
//! Its own crate (#75) because BOTH binaries publish: the API sends on
//! human actions, the CLI's abonnement automation sends from CronJobs —
//! and a wire contract must have exactly one copy.
//!
//! The utsendelse id doubles as `Nats-Msg-Id`, so a retried publish is
//! deduplicated by the stream and the insert-only utsendelseslogg row
//! is the same event as the queue message.

use anyhow::{Context as _, Result};
// Re-exported so callers can name the context type without their own
// async-nats dependency.
pub use async_nats::jetstream;

pub mod access_notice;
pub mod chat_digest;
pub mod chatbus;
pub mod deletion_notice;
pub mod follow_up;
pub mod jobqueue;
pub mod peppol_events;
pub mod taskqueue;
pub mod terms_notice;
#[cfg(test)]
mod testnats;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use uuid::Uuid;

/// Wire contract with regnid — do not rename.
pub const STREAM: &str = "REGNID_MAIL";
pub const SUBJECT: &str = "regnid.mail.send";

#[derive(Debug, serde::Serialize)]
pub struct OutboundMail {
    pub id: Uuid,
    pub to: String,
    pub subject: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MailAttachment>,
}

#[derive(Debug, serde::Serialize)]
pub struct MailAttachment {
    pub filename: String,
    pub content_type: String,
    pub content_base64: String,
}

impl OutboundMail {
    pub fn from_payload(id: Uuid, payload: &regnmed_db::EmailPayload) -> Self {
        OutboundMail {
            id,
            to: payload.to.clone(),
            subject: payload.subject.clone(),
            text: payload.text.clone(),
            reply_to: payload.reply_to.clone(),
            // A salgsdokument mail carries its PDF; an invitation (#66)
            // carries none. An empty vec is skipped on the wire, which is
            // the same shape regnid's own attachment-free mail has.
            attachments: payload
                .attachment
                .iter()
                .map(|doc| MailAttachment {
                    filename: doc.filename.clone(),
                    content_type: "application/pdf".into(),
                    content_base64: BASE64.encode(&doc.pdf),
                })
                .collect(),
        }
    }
}

/// Connects and makes sure the stream exists (same idempotent config as
/// regnid's side), so a misconfigured queue fails at startup — not at
/// the first send.
pub async fn connect(
    url: &str,
    user: Option<String>,
    password: Option<String>,
) -> Result<jetstream::Context> {
    let mut opts = async_nats::ConnectOptions::new().name("regnmed");
    if let (Some(user), Some(password)) = (user, password) {
        opts = opts.user_and_password(user, password);
    }
    let client = opts
        .connect(url)
        .await
        .with_context(|| format!("connecting to NATS at {url}"))?;
    let js = jetstream::new(client);
    js.get_or_create_stream(jetstream::stream::Config {
        name: STREAM.into(),
        subjects: vec![SUBJECT.into()],
        retention: jetstream::stream::RetentionPolicy::WorkQueue,
        duplicate_window: std::time::Duration::from_secs(120),
        ..Default::default()
    })
    .await
    .context("creating/getting the mail stream")?;
    Ok(js)
}

pub async fn connect_from_env() -> Result<Option<jetstream::Context>> {
    let Ok(url) = std::env::var("NATS_URL") else {
        return Ok(None);
    };
    let js = connect(
        &url,
        std::env::var("NATS_USER").ok(),
        std::env::var("NATS_PASSWORD").ok(),
    )
    .await?;
    Ok(Some(js))
}

/// Publishes one mail and waits for the stream's ack.
pub async fn publish(js: &jetstream::Context, mail: &OutboundMail) -> Result<()> {
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", mail.id.to_string());
    js.publish_with_headers(SUBJECT, headers, serde_json::to_vec(mail)?.into())
        .await?
        .await
        .context("waiting for JetStream publish ack")?;
    Ok(())
}

/// Tells the person who gave a task that the agent asked a question
/// (docs/agent.md §8.5). Both rails call it -- the hosted worker and the
/// API, where an agent on the customer's own machine reports -- so the
/// rule for who is told lives in one place
/// ([`regnmed_db::agent_task::question_email`]). Returns whether a mail
/// was queued; nobody to tell is not an error.
pub async fn notify_question(
    js: &jetstream::Context,
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    question: &str,
    portal_base: Option<&str>,
) -> Result<bool> {
    let Some(payload) =
        regnmed_db::agent_task::question_email(pool, company_id, task_id, question, portal_base)
            .await?
    else {
        return Ok(false);
    };
    publish(js, &OutboundMail::from_payload(Uuid::now_v7(), &payload)).await?;
    Ok(true)
}
