//! SAF-T delivered to Skatteetaten in a control (#183, docs/saft/README.md
//! «Levering ved kontroll»; migration 0140). The rendering lives with the
//! export (`regnmed_core::saft`); this stores what was sent and moves it.

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub use regnmed_gov::control_submission::Contact;
use regnmed_gov::control_submission::{CallRefused, ControlSubmissionClient, SCOPES};

pub struct Rail {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: ControlSubmissionClient,
}

impl Rail {
    /// None without MASKINPORTEN_CLIENT_ID: the rail is off, not broken.
    pub fn from_env() -> Result<Option<Self>> {
        if std::env::var("MASKINPORTEN_CLIENT_ID").is_err() {
            return Ok(None);
        }
        let mut config = regnmed_gov::maskinporten::MaskinportenConfig::from_env()?;
        config.scopes = SCOPES.into();
        Ok(Some(Self {
            tokens: regnmed_gov::maskinporten::TokenProvider::new(config),
            client: ControlSubmissionClient::from_env(),
        }))
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Submission {
    pub id: Uuid,
    #[serde(rename = "regnskapsar")]
    pub fiscal_year: i32,
    #[serde(rename = "dialogid")]
    pub dialog_id: Uuid,
    #[serde(rename = "filnavn")]
    pub filename: String,
    pub sha256: String,
    #[serde(rename = "storrelse")]
    pub size_bytes: i64,
    #[serde(rename = "opprettet_av")]
    pub created_by: String,
    #[serde(rename = "opprettet")]
    pub created_at: DateTime<Utc>,
    /// `levert`, `feilet`, or `ikke_levert` (stored, no answer recorded).
    pub status: &'static str,
    pub forsendelse_id: Option<String>,
    #[serde(rename = "feil")]
    pub error: Option<String>,
}

/// The company's deliveries, newest first.
pub async fn submissions(pool: &PgPool, company_id: Uuid) -> Result<Vec<Submission>> {
    let rows = sqlx::query(
        "select s.id, s.fiscal_year, s.dialog_id, s.filename, s.sha256, s.size_bytes,
                s.created_by, s.created_at, e.kind, e.forsendelse_id,
                e.detail->>'error' as error
         from control_submission s
         left join control_submission_event e on e.submission_id = s.id
         where s.company_id = $1
         order by s.created_at desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Submission {
            id: r.get("id"),
            fiscal_year: r.get("fiscal_year"),
            dialog_id: r.get("dialog_id"),
            filename: r.get("filename"),
            sha256: r.get("sha256"),
            size_bytes: r.get("size_bytes"),
            created_by: r.get("created_by"),
            created_at: r.get("created_at"),
            status: match r.get::<Option<String>, _>("kind").as_deref() {
                Some("receipt") => "levert",
                Some(_) => "feilet",
                None => "ikke_levert",
            },
            forsendelse_id: r.get("forsendelse_id"),
            error: r.get("error"),
        })
        .collect())
}

/// What the person delivering is told when there is no receipt.
fn failure_message(e: &anyhow::Error) -> String {
    match e.downcast_ref::<CallRefused>() {
        Some(r) => format!(
            "Skatteetaten tok ikke imot filen (HTTP {}): {}",
            r.status.as_u16(),
            r.message
        ),
        None => format!("{e:#}"),
    }
}

/// Delivers `xml` for `fiscal_year` to the control behind `dialog_id`:
/// stored first, sent second. Refused unless the company has accepted the
/// terms in force. `acting` picks the system user (`altinn_agent::route`).
#[allow(clippy::too_many_arguments)]
pub async fn submit(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    fiscal_year: i32,
    dialog_id: Uuid,
    contact: &Contact<'_>,
    filename: &str,
    xml: Vec<u8>,
    by: &str,
    acting: crate::altinn_agent::Acting,
) -> Result<Submission> {
    ensure!(
        crate::terms::may_file(&crate::terms::acceptances(pool, company_id).await?),
        "selskapet har ikke godtatt gjeldende kundevilkår for kall mot myndighetene, så \
         filen sendes ikke. En administrator godtar dem under Administrasjon → \
         Firmaopplysninger."
    );
    let id = Uuid::now_v7();
    // Routed first: a company without a usable system user stores nothing.
    let orgnumber = crate::company_settings(pool, company_id).await?.orgnumber;
    let route =
        crate::altinn_agent::route(pool, company_id, acting, "control_submission", id).await?;
    sqlx::query(
        "insert into control_submission
             (id, company_id, fiscal_year, dialog_id, filename, sha256, size_bytes, created_by)
         values ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(id)
    .bind(company_id)
    .bind(fiscal_year)
    .bind(dialog_id)
    .bind(filename)
    .bind(hex::encode(regnmed_core::hash::sha256(&xml)))
    .bind(xml.len() as i64)
    .bind(by)
    .execute(pool)
    .await?;
    let result = rail
        .client
        .submit(
            &rail.tokens.via(&route),
            &orgnumber,
            dialog_id,
            contact,
            filename,
            xml,
        )
        .await;
    let insert = "insert into control_submission_event
                      (id, submission_id, kind, innsending_id, forsendelse_id, detail, created_by)
                  values ($1,$2,$3,$4,$5,$6,$7)";
    match result {
        Ok(receipt) => {
            sqlx::query(insert)
                .bind(Uuid::now_v7())
                .bind(id)
                .bind("receipt")
                .bind(&receipt.innsending_id)
                .bind(&receipt.forsendelse_id)
                .bind(serde_json::json!({ "dialog_id": receipt.dialog_id }))
                .bind(by)
                .execute(pool)
                .await?;
        }
        Err(e) => {
            let message = failure_message(&e);
            let detail = match e.downcast_ref::<CallRefused>() {
                Some(r) => serde_json::json!({
                    "error": message, "status": r.status.as_u16(), "response": r.body,
                }),
                None => serde_json::json!({ "error": message }),
            };
            sqlx::query(insert)
                .bind(Uuid::now_v7())
                .bind(id)
                .bind("failed")
                .bind(None::<String>)
                .bind(None::<String>)
                .bind(detail)
                .bind(by)
                .execute(pool)
                .await?;
            bail!("{message}. Ingenting er levert.");
        }
    }
    submissions(pool, company_id)
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .context("the delivery just sent")
}
