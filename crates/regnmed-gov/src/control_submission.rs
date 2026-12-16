//! Skatteetatens API for submitting control information
//! (`innrapportering-kontroll-api` 1.0.0 on SwaggerHub; docs/saft/README.md
//! «Levering ved kontroll», #183): the SAF-T Financial file a company hands
//! over when Skatteetaten asks for it in a control.
//!
//! One delivery is four calls: create the submission against the control's
//! Dialogporten dialog, upload the file, poll until Skatteetaten has
//! validated it, and send it in. The answer is a `Leveransebekreftelse`
//! (`dialogId`, `forsendelseId`) — proof of delivery.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use uuid::Uuid;

pub use crate::contractor_payments::CallRefused;
use crate::contractor_payments::read_feil;
use crate::maskinporten::SystemUserTokens;

pub const SCOPES: &str = "skatteetaten:innleveringkontroll";

/// The Altinn resource the company's own system user must carry.
pub const RESOURCE: &str = "ske-kontroll";

pub struct ControlSubmissionClient {
    /// `https://innrapporteringkontroll.api.skatteetaten-test.no/api/v1` in test.
    pub base_url: String,
    /// Validation is asynchronous; this is how long to wait between polls…
    pub poll_interval: Duration,
    /// …and how many polls before giving up.
    pub poll_attempts: u32,
    http: reqwest::Client,
}

/// Who Skatteetaten's case worker contacts about the files.
pub struct Contact<'a> {
    pub name: &'a str,
    pub email: &'a str,
}

/// What Skatteetaten gave back for a delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub innsending_id: String,
    pub dialog_id: String,
    pub forsendelse_id: String,
}

#[derive(Deserialize)]
struct Created {
    id: String,
}

#[derive(Deserialize)]
struct Status {
    status: String,
    #[serde(default)]
    opplastinger: Vec<Upload>,
}

#[derive(Deserialize)]
struct Upload {
    status: String,
    #[serde(default)]
    feilliste: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delivered {
    dialog_id: String,
    forsendelse_id: String,
}

/// One `Feilspesifisering` as a sentence; `angittVerdi` left out as in
/// [`read_feil`].
fn spec(v: &serde_json::Value) -> String {
    let text = |key: &str| v[key].as_str().filter(|s| !s.trim().is_empty());
    let m = text("melding").unwrap_or("ukjent feil");
    match (text("kode"), text("sti")) {
        (Some(k), Some(sti)) => format!("{m} ({k}, {sti})"),
        (Some(k), None) => format!("{m} ({k})"),
        _ => m.to_string(),
    }
}

impl ControlSubmissionClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            poll_interval: Duration::from_secs(2),
            poll_attempts: 60,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(300))
                .build()
                .expect("a TLS backend"),
        }
    }

    /// Reads CONTROL_SUBMISSION_URL, defaulting to the TEST environment —
    /// production is opted into, never fallen into.
    pub fn from_env() -> Self {
        Self::new(std::env::var("CONTROL_SUBMISSION_URL").unwrap_or_else(|_| {
            "https://innrapporteringkontroll.api.skatteetaten-test.no/api/v1".into()
        }))
    }

    async fn call(&self, request: reqwest::RequestBuilder, what: &str) -> Result<String> {
        let response = request
            .header("accept", "application/json")
            .send()
            .await
            .with_context(|| what.to_string())?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            let message =
                read_feil(&body).unwrap_or_else(|| "svaret hadde ingen forklaring".to_string());
            return Err(CallRefused {
                status,
                message,
                body,
            }
            .into());
        }
        Ok(body)
    }

    /// Delivers `xml` as `filename` to the control behind `dialog_id`.
    pub async fn submit(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        dialog_id: Uuid,
        contact: &Contact<'_>,
        filename: &str,
        xml: Vec<u8>,
    ) -> Result<Receipt> {
        let token = tokens.token_for_systemuser(orgnumber).await?;
        let body = serde_json::json!({
            "dialogid": dialog_id,
            "metadata": {"kontaktinformasjon": {"navn": contact.name, "epostadresse": contact.email}},
        });
        let created: Created = serde_json::from_str(
            &self
                .call(
                    self.http
                        .post(format!("{}/innsendinger", self.base_url))
                        .bearer_auth(&token)
                        .json(&body),
                    "creating the submission",
                )
                .await?,
        )
        .context("reading the new submission")?;
        let id = created.id;

        self.call(
            self.http
                .post(format!("{}/innsendinger/{id}/opplastinger", self.base_url))
                .bearer_auth(&token)
                .header("filnavn", filename)
                .header("content-type", "application/xml")
                .body(xml),
            "uploading the file",
        )
        .await?;

        // shortcut: a submission that never validates is left at Skatteetaten
        // unsent (no DELETE); harmless, as nothing reaches the case worker.
        let mut ready = false;
        for _ in 0..self.poll_attempts {
            let s: Status = serde_json::from_str(
                &self
                    .call(
                        self.http
                            .get(format!("{}/innsendinger/{id}", self.base_url))
                            .bearer_auth(&token),
                        "checking the validation",
                    )
                    .await?,
            )
            .context("reading the submission's status")?;
            match s.status.as_str() {
                "KLAR_TIL_INNSENDING" => {
                    ready = true;
                    break;
                }
                "VALIDERING_FEILET" | "TEKNISK_FEIL" => {
                    let errors: Vec<String> = s
                        .opplastinger
                        .iter()
                        .flat_map(|u| u.feilliste.iter().map(spec))
                        .collect();
                    let failed = s
                        .opplastinger
                        .iter()
                        .any(|u| u.status == "VALIDERING_FEILET");
                    bail!(
                        "Skatteetaten {} filen: {}",
                        if failed {
                            "godtok ikke"
                        } else {
                            "fikk en teknisk feil med"
                        },
                        if errors.is_empty() {
                            "ingen forklaring".to_string()
                        } else {
                            errors.join("; ")
                        }
                    );
                }
                _ => tokio::time::sleep(self.poll_interval).await,
            }
        }
        if !ready {
            bail!("Skatteetaten ble ikke ferdig med å kontrollere filen. Prøv igjen om litt");
        }

        let delivered: Delivered = serde_json::from_str(
            &self
                .call(
                    self.http
                        .put(format!("{}/innsending", self.base_url))
                        .bearer_auth(&token)
                        // The body is the submission's id as a bare JSON string.
                        .json(&id),
                    "sending in",
                )
                .await?,
        )
        .context("reading the receipt")?;
        Ok(Receipt {
            innsending_id: id,
            dialog_id: delivered.dialog_id,
            forsendelse_id: delivered.forsendelse_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, State};
    use axum::http::HeaderMap;
    use axum::routing::{get, post, put};
    use axum::{Json, Router};
    use std::sync::{Arc, Mutex};

    /// Every call as "METHOD path headers body".
    type Seen = Arc<Mutex<Vec<String>>>;

    /// Answers like Skatteetaten's examples: one poll still validating,
    /// then ready — or failed with a feilliste when `fail` is set.
    async fn mock(fail: bool) -> (String, Seen) {
        let seen: Seen = Default::default();
        let polls = Arc::new(Mutex::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route(
                "/token",
                post(|| async {
                    Json(serde_json::json!({"access_token": "sysuser-token", "expires_in": 120}))
                }),
            )
            .route(
                "/api/v1/innsendinger",
                post(|State(seen): State<Seen>, body: String| async move {
                    seen.lock().unwrap().push(format!("POST /innsendinger {body}"));
                    Json(serde_json::json!({"id": "8d53faf7-08db-43f1-9307-9b42e713e5d4",
                        "status": "UNDER_INNSENDING", "opplastinger": []}))
                }),
            )
            .route(
                "/api/v1/innsendinger/{id}/opplastinger",
                post(
                    |State(seen): State<Seen>,
                     Path(id): Path<String>,
                     headers: HeaderMap,
                     body: String| async move {
                        seen.lock().unwrap().push(format!(
                            "POST {id}/opplastinger {} {} {body}",
                            headers["filnavn"].to_str().unwrap(),
                            headers["content-type"].to_str().unwrap()
                        ));
                        Json(serde_json::json!({"id": "6df3", "status": "LASTER_OPP"}))
                    },
                ),
            )
            .route(
                "/api/v1/innsendinger/{id}",
                get(move || {
                    let polls = polls.clone();
                    async move {
                        let mut n = polls.lock().unwrap();
                        *n += 1;
                        let (status, upload, errors) = match (*n, fail) {
                            (1, _) => ("UNDER_INNSENDING", "TIL_VALIDERING", serde_json::json!([])),
                            (_, true) => (
                                "VALIDERING_FEILET",
                                "VALIDERING_FEILET",
                                serde_json::json!([{"kode": "GLD_010",
                                    "melding": "cvc-complex-type.2.4.a: Invalid content",
                                    "sti": "linje 12, kolonne 7", "angittVerdi": "x"}]),
                            ),
                            _ => ("KLAR_TIL_INNSENDING", "VALIDERT_OK", serde_json::json!([])),
                        };
                        Json(serde_json::json!({"id": "8d53", "status": status,
                            "opplastinger": [{"id": "6df3", "status": upload, "feilliste": errors}]}))
                    }
                }),
            )
            .route(
                "/api/v1/innsending",
                put(|State(seen): State<Seen>, headers: HeaderMap, body: String| async move {
                    assert_eq!(headers["authorization"], "Bearer sysuser-token");
                    seen.lock().unwrap().push(format!("PUT /innsending {body}"));
                    Json(serde_json::json!({"dialogId": "3fa85f64-5717-4562-b3fc-2c963f66afa6",
                        "forsendelseId": "2dc69668-86c1-4837-a363-32ab35cbb8c4"}))
                }),
            )
            .with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, seen)
    }

    async fn deliver(fail: bool) -> (Result<Receipt>, Seen) {
        let (base, seen) = mock(fail).await;
        let (config, _) = crate::maskinporten::tests::test_config(&format!("{base}/token"));
        let mut client = ControlSubmissionClient::new(format!("{base}/api/v1/"));
        client.poll_interval = Duration::from_millis(1);
        let result = client
            .submit(
                &crate::maskinporten::TokenProvider::new(config).own(),
                "311032240",
                "3fa85f64-5717-4562-b3fc-2c963f66afa6".parse().unwrap(),
                &Contact {
                    name: "Kari Nordmann",
                    email: "kari@example.no",
                },
                "SAF-T Financial_311032240.xml",
                b"<AuditFile/>".to_vec(),
            )
            .await;
        (result, seen)
    }

    #[tokio::test]
    async fn creates_uploads_waits_for_validation_and_sends_in() {
        let (receipt, seen) = deliver(false).await;
        assert_eq!(
            receipt.unwrap(),
            Receipt {
                innsending_id: "8d53faf7-08db-43f1-9307-9b42e713e5d4".into(),
                dialog_id: "3fa85f64-5717-4562-b3fc-2c963f66afa6".into(),
                forsendelse_id: "2dc69668-86c1-4837-a363-32ab35cbb8c4".into(),
            }
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3, "{seen:?}");
        let created: serde_json::Value =
            serde_json::from_str(seen[0].strip_prefix("POST /innsendinger ").unwrap()).unwrap();
        assert_eq!(
            created,
            serde_json::json!({"dialogid": "3fa85f64-5717-4562-b3fc-2c963f66afa6",
                "metadata": {"kontaktinformasjon": {"navn": "Kari Nordmann",
                    "epostadresse": "kari@example.no"}}})
        );
        assert_eq!(
            seen[1],
            "POST 8d53faf7-08db-43f1-9307-9b42e713e5d4/opplastinger \
             SAF-T Financial_311032240.xml application/xml <AuditFile/>"
        );
        // The submission's id as a bare JSON string, per the `InnsendingId` schema.
        assert_eq!(
            seen[2],
            "PUT /innsending \"8d53faf7-08db-43f1-9307-9b42e713e5d4\""
        );
    }

    #[tokio::test]
    async fn a_failed_validation_is_never_sent_in_and_says_why() {
        let (result, seen) = deliver(true).await;
        let message = result.unwrap_err().to_string();
        assert_eq!(
            message,
            "Skatteetaten godtok ikke filen: cvc-complex-type.2.4.a: Invalid content \
             (GLD_010, linje 12, kolonne 7)"
        );
        assert!(
            !seen.lock().unwrap().iter().any(|c| c.starts_with("PUT")),
            "nothing sent in"
        );
    }
}
