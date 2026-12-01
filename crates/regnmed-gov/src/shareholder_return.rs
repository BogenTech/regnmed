//! Skatteetatens API for the aksjonærregisteroppgave (RF-1086,
//! docs/aksjonaer.md, #182). OpenAPI 1.3.0 on SwaggerHub
//! (`skatteetaten/innrapportering-aksjonaerregister-api`).
//!
//! `regnmed_core::shareholder_return` renders the forms; this module moves
//! them. One filing is three steps, each with its own `idempotencyKey`:
//!
//! 1. `POST {base}/{inntektsaar}/1086H` — the hovedskjema (XML). Answers
//!    `{"hovedskjemaId": uuid}`.
//! 2. `POST {base}/{inntektsaar}/{hovedskjemaId}/1086U` — one underskjema
//!    per shareholder (XML). Answers 200 with no body.
//! 3. `POST {base}/{inntektsaar}/{hovedskjemaId}/bekreft?antall_underskjema=N`
//!    — closes the filing. Answers the `Leveransebekreftelse`
//!    (`dialogId`, `forsendelseId`), the only proof of delivery.
//!
//! **The outcome** is not in this API: Skatteetaten answers in the
//! receipt's Dialogporten dialog with a transmission related to our
//! `forsendelseId` — `Acceptance` («Innsending av godkjent
//! Aksjonærregisteroppgave …», about a minute after filing in test) or,
//! by Dialogporten's vocabulary, `Rejection` — carrying a tilbakemelding
//! PDF and XML. Established against the test environment 2026-11-11.
//!
//! Every call carries the **systembruker token for the company** (the
//! oppgavegiver). A key reused with the same body gets the first answer
//! back, so a retry of a filing that never got its receipt resends every
//! step with the keys it was stored with — nothing is filed twice.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use uuid::Uuid;

use crate::maskinporten::SystemUserTokens;

/// `altinn:events.subscribe` rides along so the same provider can create
/// the answer subscription (`altinn_events`); without it Altinn says 403.
pub const SCOPES: &str = "skatteetaten:innrapporteringaksjonaerregisteroppgave \
                          digdir:dialogporten altinn:events.subscribe";

pub struct ShareholderReturnClient {
    /// `https://api-test.sits.no/api/aksjonaerregister/v1` in test.
    pub base_url: String,
    /// `https://platform.tt02.altinn.no/dialogporten/api/v1` in test.
    pub dialogporten_url: String,
    http: reqwest::Client,
}

/// Skatteetaten's answer to one filing, from Dialogporten.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Outcome {
    /// Dialogporten's transmission type: `Acceptance`, `Rejection`, ...
    pub kind: String,
    pub transmission_id: String,
    /// The Norwegian title, e.g. «Innsending av godkjent ...».
    pub title: Option<String>,
    /// (file name, URL) of each tilbakemelding document, for a person.
    pub documents: Vec<(String, String)>,
}

/// Skatteetatens `Leveransebekreftelse`. Proof of delivery, not of an
/// approved oppgave — Skatteetaten processes it afterwards.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub dialog_id: String,
    pub forsendelse_id: String,
    #[serde(default)]
    pub oppgavegivers_leveranse_referanse: Option<String>,
}

/// One form and the key it is always sent with.
pub struct Form<'a> {
    pub xml: &'a str,
    pub idempotency_key: Uuid,
}

#[derive(Deserialize)]
struct MainFormId {
    // The spec says `hovedskjemaId`, the example in the documentation
    // `hovedskjemaid`; take either.
    #[serde(rename = "hovedskjemaId", alias = "hovedskjemaid")]
    id: String,
}

impl ShareholderReturnClient {
    pub fn new(base_url: impl Into<String>, dialogporten_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            dialogporten_url: dialogporten_url.into().trim_end_matches('/').to_string(),
            // A user waits on the document download; never forever.
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .expect("a TLS backend"),
        }
    }

    /// Reads AKSJONAERREGISTER_URL and DIALOGPORTEN_URL, defaulting to the
    /// TEST environment — production is opted into, never fallen into.
    pub fn from_env() -> Self {
        let var =
            |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
        Self::new(
            var(
                "AKSJONAERREGISTER_URL",
                "https://api-test.sits.no/api/aksjonaerregister/v1",
            ),
            var(
                "DIALOGPORTEN_URL",
                "https://platform.tt02.altinn.no/dialogporten/api/v1",
            ),
        )
    }

    /// Skatteetaten's answer to the filing with this receipt, or `None`
    /// while it has not been produced.
    pub async fn outcome(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        dialog_id: &str,
        forsendelse_id: &str,
    ) -> Result<Option<Outcome>> {
        let token = tokens.token_for_systemuser(orgnumber).await?;
        dialog_outcome(
            &self.http,
            &self.dialogporten_url,
            &token,
            dialog_id,
            forsendelse_id,
        )
        .await
    }

    /// One feedback document from an [`Outcome`], through the API.
    pub async fn document(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        income_year: i32,
        url: &str,
    ) -> Result<Document> {
        let token = tokens.token_for_systemuser(orgnumber).await?;
        feedback_document(&self.http, &self.base_url, &token, income_year, url).await
    }

    /// Files one oppgave: hovedskjema, every underskjema, bekreft.
    pub async fn submit(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        income_year: i32,
        main_form: Form<'_>,
        sub_forms: &[Form<'_>],
        confirm_key: Uuid,
    ) -> Result<Receipt> {
        let token = tokens.token_for_systemuser(orgnumber).await?;
        let base = format!("{}/{income_year}", self.base_url);

        let body = self
            .post(&format!("{base}/1086H"), &token, &main_form)
            .await
            .context("sending the hovedskjema")?;
        let main_id = serde_json::from_str::<MainFormId>(&body)
            .with_context(|| format!("reading the hovedskjema id from {body}"))?
            .id;

        for (i, form) in sub_forms.iter().enumerate() {
            self.post(&format!("{base}/{main_id}/1086U"), &token, form)
                .await
                .with_context(|| format!("sending underskjema {} of {}", i + 1, sub_forms.len()))?;
        }

        let body = self
            .post(
                &format!(
                    "{base}/{main_id}/bekreft?antall_underskjema={}",
                    sub_forms.len()
                ),
                &token,
                &Form {
                    xml: "",
                    idempotency_key: confirm_key,
                },
            )
            .await
            .context("confirming the oppgave")?;
        serde_json::from_str(&body).with_context(|| format!("reading the receipt from {body}"))
    }

    async fn post(&self, url: &str, token: &str, form: &Form<'_>) -> Result<String> {
        let mut request = self
            .http
            .post(url)
            .bearer_auth(token)
            .header("idempotencyKey", form.idempotency_key.to_string())
            .header("accept", "application/json");
        if !form.xml.is_empty() {
            request = request
                .header("content-type", "application/xml")
                .body(form.xml.to_string());
        }
        let response = request.send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            // Skatteetatens `Feil` (kode, melding, spesifisering) verbatim:
            // it names the field and what is wrong with it.
            bail!("{status}: {body}");
        }
        Ok(body)
    }
}

/// Skatteetaten's answer to `forsendelse_id` in its Dialogporten dialog,
/// or `None` while there is none. Shared by the reporting APIs that answer
/// this way (RF-1086, payments to self-employed people).
pub(crate) async fn dialog_outcome(
    http: &reqwest::Client,
    dialogporten_url: &str,
    token: &str,
    dialog_id: &str,
    forsendelse_id: &str,
) -> Result<Option<Outcome>> {
    let response = http
        .get(format!("{dialogporten_url}/enduser/dialogs/{dialog_id}"))
        .bearer_auth(token)
        .header("accept", "application/json")
        .send()
        .await
        .context("reading the dialog in Dialogporten")?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("Dialogporten returned {status}: {body}");
    }
    let dialog: serde_json::Value = serde_json::from_str(&body)?;
    Ok(outcome_in(&dialog, forsendelse_id))
}

/// One feedback document in an [`Outcome`]: its content type and bytes.
pub struct Document {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// The (forsendelse, dokument) ids at the end of an [`Outcome`] document
/// URL (`…/forsendelser/{f}/dokumenter/{d}`). Dialogporten hands out a
/// link into Skatteetaten's web, which answers a machine with a browser
/// check; the ids are the same ones the API's own document endpoint takes.
pub fn document_ids(url: &str) -> Option<(Uuid, Uuid)> {
    let mut parts = url.trim_end_matches('/').rsplit('/');
    let dokument = Uuid::parse_str(parts.next()?).ok()?;
    (parts.next()? == "dokumenter").then_some(())?;
    let forsendelse = Uuid::parse_str(parts.next()?).ok()?;
    (parts.next()? == "forsendelser").then_some(())?;
    Some((forsendelse, dokument))
}

/// `GET {base}/{inntektsaar}/forsendelser/{f}/dokumenter/{d}` — «Hent ut
/// dokument», the same path in RF-1086's and the self-employed report's
/// APIs.
pub(crate) async fn feedback_document(
    http: &reqwest::Client,
    base_url: &str,
    token: &str,
    income_year: i32,
    url: &str,
) -> Result<Document> {
    let (forsendelse, dokument) =
        document_ids(url).with_context(|| format!("no document ids in {url}"))?;
    let response = http
        .get(format!(
            "{base_url}/{income_year}/forsendelser/{forsendelse}/dokumenter/{dokument}"
        ))
        .bearer_auth(token)
        .send()
        .await
        .context("fetching the document")?;
    let status = response.status();
    if !status.is_success() {
        // The refusal can be a whole HTML page; a user reads this.
        let body: String = response
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        bail!("{status}: {body}");
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    Ok(Document {
        content_type,
        bytes: response.bytes().await?.to_vec(),
    })
}

/// The transmission answering `forsendelse_id`: related to it, and not
/// our own submission.
fn outcome_in(dialog: &serde_json::Value, forsendelse_id: &str) -> Option<Outcome> {
    let t = dialog["transmissions"]
        .as_array()?
        .iter()
        .find(|t| t["relatedTransmissionId"] == forsendelse_id && t["type"] != "Submission")?;
    let nb = |texts: &serde_json::Value| {
        texts.as_array().and_then(|v| {
            v.iter()
                .find(|x| x["languageCode"] == "nb")
                .or(v.first())
                .and_then(|x| x["value"].as_str())
                .map(str::to_string)
        })
    };
    Some(Outcome {
        kind: t["type"].as_str()?.to_string(),
        transmission_id: t["id"].as_str()?.to_string(),
        title: nb(&t["content"]["title"]["value"]),
        documents: t["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let url = a["urls"].as_array()?.first()?["url"].as_str()?.to_string();
                Some((nb(&a["displayName"]).unwrap_or_default(), url))
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, Query, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use axum::{Json, Router};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Seen {
        /// (path, idempotencyKey, body) per call, in order.
        calls: Vec<(String, String, String)>,
    }

    type S = State<Arc<Mutex<Seen>>>;

    fn record(seen: &S, path: String, headers: &HeaderMap, body: String) {
        assert_eq!(headers["authorization"], "Bearer sysuser-token");
        let key = headers["idempotencyKey"].to_str().unwrap().to_string();
        seen.0.lock().unwrap().calls.push((path, key, body));
    }

    async fn mock(fail_second_sub: bool) -> (String, Arc<Mutex<Seen>>) {
        let seen = Arc::new(Mutex::new(Seen::default()));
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
                "/v1/{year}/1086H",
                post(
                    |seen: S, Path(year): Path<String>, headers: HeaderMap, body: String| async move {
                        assert_eq!(headers["content-type"], "application/xml");
                        record(&seen, format!("{year}/1086H"), &headers, body);
                        Json(serde_json::json!({"hovedskjemaId": "h-1"}))
                    },
                ),
            )
            .route(
                "/v1/{year}/{main}/1086U",
                post(
                    move |seen: S,
                          Path((year, main)): Path<(String, String)>,
                          headers: HeaderMap,
                          body: String| async move {
                        record(&seen, format!("{year}/{main}/1086U"), &headers, body);
                        let subs = seen.0.lock().unwrap().calls.len() - 1;
                        if fail_second_sub && subs == 2 {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(serde_json::json!({"kode": "GLD_010", "melding": "feil i post 23"})),
                            );
                        }
                        (StatusCode::OK, Json(serde_json::json!(null)))
                    },
                ),
            )
            .route(
                "/v1/{year}/{main}/bekreft",
                post(
                    |seen: S,
                     Path((year, main)): Path<(String, String)>,
                     Query(q): Query<HashMap<String, String>>,
                     headers: HeaderMap| async move {
                        record(
                            &seen,
                            format!("{year}/{main}/bekreft?{}", q["antall_underskjema"]),
                            &headers,
                            String::new(),
                        );
                        Json(serde_json::json!({
                            "oppgavegiversLeveranseReferanse": "h-1",
                            "dialogId": "d-1",
                            "forsendelseId": "f-1"
                        }))
                    },
                ),
            )
            .with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, seen)
    }

    #[tokio::test]
    async fn files_main_form_every_sub_form_then_confirms() {
        let (base, seen) = mock(false).await;
        let (config, _) = crate::maskinporten::tests::test_config(&format!("{base}/token"));
        let provider = crate::maskinporten::TokenProvider::new(config);
        let tokens = provider.own();
        let client = ShareholderReturnClient::new(format!("{base}/v1/"), "unused");
        let keys: Vec<Uuid> = (0..4).map(|_| Uuid::new_v4()).collect();
        let form = |xml, i: usize| Form {
            xml,
            idempotency_key: keys[i],
        };

        let receipt = client
            .submit(
                &tokens,
                "311032240",
                2026,
                form("<H/>", 0),
                &[form("<U1/>", 1), form("<U2/>", 2)],
                keys[3],
            )
            .await
            .unwrap();
        assert_eq!(
            receipt,
            Receipt {
                dialog_id: "d-1".into(),
                forsendelse_id: "f-1".into(),
                oppgavegivers_leveranse_referanse: Some("h-1".into()),
            }
        );
        let calls = &seen.lock().unwrap().calls;
        let k = |i: usize| keys[i].to_string();
        assert_eq!(
            *calls,
            vec![
                ("2026/1086H".into(), k(0), "<H/>".into()),
                ("2026/h-1/1086U".into(), k(1), "<U1/>".into()),
                ("2026/h-1/1086U".into(), k(2), "<U2/>".into()),
                ("2026/h-1/bekreft?2".into(), k(3), String::new()),
            ]
        );
    }

    /// The dialog as Dialogporten returned it in test 2026-11-11, trimmed.
    #[test]
    fn the_outcome_is_the_transmission_answering_our_forsendelse() {
        let dialog = serde_json::json!({"transmissions": [
            {"id": "f-1", "type": "Submission", "relatedTransmissionId": null,
             "content": {"title": {"value": [{"languageCode": "nb", "value": "Dere har sendt inn"}]}}},
            {"id": "a-1", "type": "Acceptance", "relatedTransmissionId": "f-1",
             "content": {"title": {"value": [{"languageCode": "nb",
                "value": "Innsending av godkjent Aksjonærregisteroppgave for organisasjonsnummer 311032240"}]}},
             "attachments": [{"displayName": [{"languageCode": "nb", "value": "tilbakemelding.pdf"}],
                              "urls": [{"consumerType": "Gui", "url": "https://x/doc.pdf"}]}]},
            {"id": "f-2", "type": "Submission", "relatedTransmissionId": null}
        ]});
        let o = outcome_in(&dialog, "f-1").unwrap();
        assert_eq!(o.kind, "Acceptance");
        assert_eq!(o.transmission_id, "a-1");
        assert!(o.title.unwrap().contains("godkjent"));
        assert_eq!(
            o.documents,
            vec![("tilbakemelding.pdf".into(), "https://x/doc.pdf".into())]
        );
        // A later filing in the same dialog has no answer yet.
        assert_eq!(outcome_in(&dialog, "f-2"), None);
    }

    /// A document link as Dialogporten stored it in test 2026-11-29: the
    /// ids go to the API's own endpoint, the web host is never called.
    #[tokio::test]
    async fn a_feedback_document_is_fetched_through_the_api_not_the_web_link() {
        let stored = "https://skatt-test.sits.no/web/aksjonaerregister/uthenting/v1/dialoger/\
                      01a1cc59-886f-7194-a8da-b07631bee713/forsendelser/\
                      01a21c5b-b26a-7177-a0ae-4dc664dd7a1c/dokumenter/\
                      01a21c5b-b396-741e-a265-ec048de5a8a8";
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
                "/v1/{*rest}",
                axum::routing::get(|Path(rest): Path<String>, headers: HeaderMap| async move {
                    assert_eq!(headers["authorization"], "Bearer sysuser-token");
                    assert_eq!(
                        rest,
                        "2026/forsendelser/01a21c5b-b26a-7177-a0ae-4dc664dd7a1c/\
                         dokumenter/01a21c5b-b396-741e-a265-ec048de5a8a8"
                    );
                    (
                        [("content-type", "application/xml;charset=UTF-8")],
                        "<tilbakemelding/>",
                    )
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (config, _) = crate::maskinporten::tests::test_config(&format!("{base}/token"));
        let client = ShareholderReturnClient::new(format!("{base}/v1"), "unused");
        let doc = client
            .document(
                &crate::maskinporten::TokenProvider::new(config).own(),
                "311032240",
                2026,
                stored,
            )
            .await
            .unwrap();
        assert_eq!(doc.content_type, "application/xml;charset=UTF-8");
        assert_eq!(doc.bytes, b"<tilbakemelding/>");
        // Anything that is not that shape is refused before a call is made.
        assert_eq!(document_ids("https://x/doc.pdf"), None);
        assert_eq!(
            document_ids(
                "https://x/forsendelser/../dokumenter/01a21c5b-b396-741e-a265-ec048de5a8a8"
            ),
            None
        );
    }

    #[tokio::test]
    async fn a_refused_sub_form_stops_before_bekreft_and_says_which() {
        let (base, seen) = mock(true).await;
        let (config, _) = crate::maskinporten::tests::test_config(&format!("{base}/token"));
        let client = ShareholderReturnClient::new(format!("{base}/v1"), "unused");
        let f = |xml| Form {
            xml,
            idempotency_key: Uuid::new_v4(),
        };
        let err = client
            .submit(
                &crate::maskinporten::TokenProvider::new(config).own(),
                "311032240",
                2026,
                f("<H/>"),
                &[f("<U1/>"), f("<U2/>"), f("<U3/>")],
                Uuid::new_v4(),
            )
            .await
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(
            err.contains("underskjema 2 of 3") && err.contains("GLD_010"),
            "{err}"
        );
        // Never confirmed: an oppgave with a missing shareholder must not
        // be closed.
        assert_eq!(seen.lock().unwrap().calls.len(), 3);
    }
}
