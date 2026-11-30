//! Skatteetaten's mva-melding validation API.
//!
//! The melding XML (built by `regnmed_core::mvamelding`) is POSTed to the
//! validation endpoint before submission; Skatteetaten replies with a
//! `valideringsresultat` naming every deviation.
//!
//! **Validation wants the ID-porten token of a logged-in person, and
//! submission an Altinn token exchanged from it.** Maskinporten is not
//! accepted: the VAT rules require knowing which person filed (docs/gov.md).
//! Who signs in, and when, is `regnmed-db::vat_filing`; this file only moves
//! the documents.

use anyhow::{Context, Result};

#[cfg(test)]
use crate::altinn_app::http_with;
use crate::altinn_app::{filing_http, read, unresolved};
#[cfg(test)]
use std::time::Duration;
// The app-level types moved to `altinn_app`; named here too so callers of
// the mva-melding need not know which module holds them.
pub use crate::altinn_app::{AppClient, DataElement, FilingError, Instance, token_expiry};

pub struct VatReturnClient {
    /// Full URL of the validation endpoint.
    pub validation_url: String,
    http: reqwest::Client,
}

#[derive(Debug)]
pub struct ValidationOutcome {
    /// HTTP-level success and no deviation in the result document.
    pub valid: bool,
    /// The raw `valideringsresultat` XML, stored alongside the melding as
    /// documentation of the control.
    pub result_xml: String,
    /// Extracted `<avvik>`/`<sjekk>` texts, best effort.
    pub findings: Vec<String>,
}

impl VatReturnClient {
    pub fn new(validation_url: impl Into<String>) -> Self {
        Self {
            validation_url: validation_url.into(),
            http: filing_http(),
        }
    }

    /// Reads MVA_VALIDATION_URL (falls back to the test environment).
    ///
    /// Two hosts, one letter apart, and only one of them is real:
    /// `idporten-api-TEST.sits.no` is the current test endpoint (from
    /// Skatteetaten's api-dokumentasjon catalogue), while
    /// `idporten-api-SBSTEST.sits.no` — still printed on the older
    /// mva-meldingen documentation site — accepts a TLS handshake and
    /// then resets every request, on every path. Trust the catalogue.
    pub fn from_env() -> Self {
        Self::new(std::env::var("MVA_VALIDATION_URL").unwrap_or_else(|_| {
            "https://idporten-api-test.sits.no/api/mva/grensesnittstoette/mva-melding/valider"
                .to_string()
        }))
    }

    /// Validates with the person's ID-porten token.
    pub async fn validate_with_token(
        &self,
        token: &str,
        melding_xml: &str,
    ) -> Result<ValidationOutcome> {
        let response = self
            .http
            .post(&self.validation_url)
            .bearer_auth(token)
            .header("content-type", "application/xml")
            .body(melding_xml.to_string())
            .send()
            .await
            .context("calling mva-melding validation API")?;

        let status = response.status();
        let result_xml = response
            .text()
            .await
            .context("reading the validation answer")?;
        if !status.is_success() {
            anyhow::bail!("validation API returned {status}: {result_xml}");
        }

        let findings = extract_findings(&result_xml);
        // An answer we cannot read is never a clean melding.
        anyhow::ensure!(
            !findings.is_empty() || is_clean_result(&result_xml),
            "the validation API answered with something that is not a valideringsresultat"
        );
        Ok(ValidationOutcome {
            valid: findings.is_empty(),
            result_xml,
            findings,
        })
    }
}

impl Instance {
    /// Filed, by the only two states Skatteetaten documents for it: waiting
    /// in `Tilbakemelding`, or a process that has ended.
    pub fn is_submitted(&self) -> bool {
        let Some(process) = &self.process else {
            return false;
        };
        match &process.current_task {
            Some(task) => task.name.as_deref() == Some("Tilbakemelding"),
            None => process.ended.is_some(),
        }
    }
}

pub const ENVELOPE_DATA_TYPE: &str =
    "no.skatteetaten.fastsetting.avgift.mva.mvameldinginnsending.v1.0";
pub const MELDING_DATA_TYPE: &str = "mvamelding";

/// Altinn's mva-melding app, reached with the person's exchanged token.
pub struct VatFilingClient {
    pub validation: VatReturnClient,
    pub app: AppClient,
}

/// The generic app calls (`create_instance`, `process_next`, ...) are the
/// shared [`AppClient`]'s; what is the mva-melding's own is below.
impl std::ops::Deref for VatFilingClient {
    type Target = AppClient;
    fn deref(&self) -> &AppClient {
        &self.app
    }
}

impl VatFilingClient {
    pub fn new(
        validation: VatReturnClient,
        platform_url: impl Into<String>,
        instances_url: impl Into<String>,
    ) -> Result<Self> {
        Ok(Self {
            validation,
            app: AppClient::new(platform_url, instances_url),
        })
    }

    pub async fn put_envelope(
        &self,
        token: &str,
        instance_url: &str,
        element_id: &str,
        xml: &str,
    ) -> Result<(), FilingError> {
        self.app
            .put_data(
                token,
                instance_url,
                element_id,
                "application/xml",
                xml.as_bytes().to_vec(),
            )
            .await
    }

    pub async fn upload_melding(
        &self,
        token: &str,
        instance_url: &str,
        xml: &str,
    ) -> Result<(), FilingError> {
        self.app
            .post_data(
                token,
                instance_url,
                MELDING_DATA_TYPE,
                "text/xml",
                "mva-melding.xml",
                xml.as_bytes().to_vec(),
            )
            .await
    }

    pub async fn feedback_ready(
        &self,
        token: &str,
        instance_url: &str,
    ) -> Result<bool, FilingError> {
        let response = self
            .app
            .http
            .get(format!("{instance_url}/feedback/status"))
            .bearer_auth(token)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(unresolved)?;
        let body: serde_json::Value = serde_json::from_str(&read(response).await?)
            .map_err(|e| FilingError::Unresolved(format!("unreadable feedback status: {e}")))?;
        Ok(body["isFeedbackProvided"] == true)
    }
}

fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)?;
    Some(xml[start..start + end].trim())
}

/// The payment details in Skatteetaten's `betalingsinformasjon`.
pub fn payment_info(xml: &str) -> Option<serde_json::Value> {
    Some(serde_json::json!({
        "kid": tag(xml, "kundeidentifikasjonsnummer")?,
        "beloep": tag(xml, "beloep")?,
        "frist": tag(xml, "betalingsfrist")?,
        "konto": tag(xml, "norskKontonummer"),
    }))
}

/// The published `valideringsresultat` for a melding without deviations.
pub fn is_clean_result(xml: &str) -> bool {
    xml.contains("<valideringsresultat")
        && tag(xml, "avvikVedMeldingslevering") == Some("ingen avvik")
}

/// Whether the overall verdict rejects the melding. A deviation alone
/// does not: Skatteetaten can still accept it.
pub fn is_rejection(xml: &str) -> bool {
    tag(xml, "avvikVedMeldingslevering")
        .or_else(|| tag(xml, "status"))
        .is_some_and(|verdict| {
            let verdict = verdict.to_uppercase();
            verdict.contains("UGYLDIG") || verdict.contains("MANGELFULL")
        })
}

/// What a `valideringsresultat` objects to. Empty only when it says the
/// melding has no deviations: an overall verdict without a line still counts.
pub fn extract_findings(xml: &str) -> Vec<String> {
    let mut findings = Vec::new();
    for name in ["avvik", "sjekkResultat", "valideringsfeil"] {
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        let mut rest = xml;
        while let Some(start) = rest.find(&open) {
            let Some(end) = rest[start..].find(&close) else {
                break;
            };
            let block = &rest[start..start + end];
            let text = ["begrunnelse", "feilmelding", "beskrivelse"]
                .iter()
                .find_map(|t| tag(block, t))
                .unwrap_or_else(|| block[open.len()..].trim());
            findings.push(text.to_string());
            rest = &rest[start + end + close.len()..];
        }
    }
    let verdict = tag(xml, "avvikVedMeldingslevering")
        .filter(|v| *v != "ingen avvik")
        .or_else(|| {
            tag(xml, "status").filter(|s| {
                let s = s.to_uppercase();
                s.contains("UGYLDIG") || s.contains("MANGELFULL") || s.contains("AVVIK")
            })
        });
    if let (true, Some(verdict)) = (findings.is_empty(), verdict) {
        findings.push(verdict.to_string());
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_deviation_descriptions() {
        let xml = r#"<valideringsresultat>
            <avvik><avviksnavn>x</avviksnavn><description>fastsattMerverdiavgift stemmer ikke</description></avvik>
            <avvik><description>ugyldig sats</description></avvik>
        </valideringsresultat>"#;
        let findings = extract_findings(xml);
        assert_eq!(findings.len(), 2);
        assert!(findings[0].contains("stemmer ikke"));
        assert!(findings[1].contains("ugyldig sats"));
        assert!(extract_findings("<valideringsresultat/>").is_empty());
    }

    /// Skatteetaten's published examples, one per shape.
    #[test]
    fn reads_the_official_result_formats() {
        let clean = r#"<valideringsresultat xmlns="no:skatteetaten:fastsetting:avgift:mva:valideringsresultat:v1">
            <avvikVedMeldingslevering>ingen avvik</avvikVedMeldingslevering>
        </valideringsresultat>"#;
        assert!(extract_findings(clean).is_empty());

        let current = r#"<valideringsresultat>
            <avvikVedMeldingslevering>ugyldig skattemelding</avvikVedMeldingslevering>
            <avvik><stiTilAvvik>//x</stiTilAvvik><avviksinformasjon>
                <begrunnelse>Summen stemmer ikke</begrunnelse><avvikstype>ugyldig skattemelding</avvikstype>
            </avviksinformasjon></avvik>
        </valideringsresultat>"#;
        assert_eq!(extract_findings(current), ["Summen stemmer ikke"]);

        let older = r#"<valideringsresultat><status>UGYLDIG_SKATTEMELDING</status>
            <valideringsfeil><valideringsDetaljer><feilmelding>Må være gyldig</feilmelding>
            </valideringsDetaljer></valideringsfeil></valideringsresultat>"#;
        assert_eq!(extract_findings(older), ["Må være gyldig"]);

        let verdict_only = "<valideringsresultat><avvikVedMeldingslevering>mangelfull skattemelding</avvikVedMeldingslevering></valideringsresultat>";
        assert_eq!(extract_findings(verdict_only), ["mangelfull skattemelding"]);
    }

    #[test]
    fn only_an_error_verdict_is_a_rejection() {
        let verdict = |v: &str| {
            format!(
                "<valideringsresultat><avvikVedMeldingslevering>{v}</avvikVedMeldingslevering></valideringsresultat>"
            )
        };
        assert!(is_rejection(&verdict("ugyldig skattemelding")));
        assert!(is_rejection(&verdict("mangelfull skattemelding")));
        assert!(!is_rejection(&verdict("avvikende skattemelding")));
        assert!(!is_rejection(&verdict("ingen avvik")));
        assert!(is_rejection(
            "<r><status>UGYLDIG_SKATTEMELDING</status></r>"
        ));
        assert!(!is_rejection("<r/>"));
    }

    fn instance(process: serde_json::Value) -> Instance {
        serde_json::from_value(serde_json::json!({ "id": "1/g", "process": process })).unwrap()
    }

    #[test]
    fn only_the_documented_states_count_as_filed() {
        let task = |id: &str, name: &str| serde_json::json!({ "currentTask": { "elementId": id, "name": name } });
        assert!(instance(task("Task_3", "Tilbakemelding")).is_submitted());
        assert!(
            instance(serde_json::json!({ "currentTask": null, "ended": "2021-05-21T11:29:35Z" }))
                .is_submitted()
        );
        assert!(!instance(task("Task_3", "Noe annet")).is_submitted());
        assert!(!instance(serde_json::json!({ "currentTask": null })).is_submitted());
        assert!(!instance(serde_json::Value::Null).is_submitted());
    }

    async fn one_answer(raw: &'static str) -> VatReturnClient {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut seen = [0u8; 2048];
            let _ = socket.read(&mut seen).await;
            socket.write_all(raw.as_bytes()).await.unwrap();
        });
        VatReturnClient::new(format!("http://{address}/valider"))
    }

    #[tokio::test]
    async fn a_cut_off_answer_is_an_error() {
        let client = one_answer("HTTP/1.1 200 OK\r\ncontent-length: 500\r\n\r\n<valid").await;
        let error = client.validate_with_token("t", "<x/>").await.err().unwrap();
        assert!(format!("{error:#}").contains("reading the validation answer"));
    }

    #[tokio::test]
    async fn only_a_recognizable_result_counts_as_clean() {
        for body in [
            "HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\ncontent-length: 12\r\n\r\n<html></html",
            "HTTP/1.1 200 OK\r\ncontent-length: 22\r\n\r\n<valideringsresultat/>",
        ] {
            let client = one_answer(body).await;
            assert!(
                client.validate_with_token("t", "<x/>").await.is_err(),
                "{body}"
            );
        }
        assert!(is_clean_result(
            "<valideringsresultat xmlns=\"x\"><avvikVedMeldingslevering>ingen avvik</avvikVedMeldingslevering></valideringsresultat>"
        ));
        assert!(!is_clean_result(
            "<avvikVedMeldingslevering>ingen avvik</avvikVedMeldingslevering>"
        ));
    }

    #[tokio::test]
    async fn validation_gives_up_on_a_silent_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });
        let client = VatReturnClient {
            validation_url: format!("http://{address}/valider"),
            http: http_with(Duration::from_millis(100), Duration::from_millis(200)),
        };
        let attempt = tokio::time::timeout(
            Duration::from_secs(5),
            client.validate_with_token("token", "<x/>"),
        )
        .await
        .expect("the client's own timeout ends the call");
        assert!(attempt.is_err());
    }

    #[test]
    fn reads_the_payment_details() {
        let xml = r#"<betalingsinformasjon xmlns="x">
            <kundeidentifikasjonsnummer>99999999999999</kundeidentifikasjonsnummer>
            <beloep>250</beloep><betaleTil>Skatteetaten</betaleTil>
            <betalingsfrist>2021-05-21</betalingsfrist>
            <betalesTilKonto><norskKontonummer>12345678903</norskKontonummer></betalesTilKonto>
        </betalingsinformasjon>"#;
        let info = payment_info(xml).unwrap();
        assert_eq!(info["kid"], "99999999999999");
        assert_eq!(info["beloep"], "250");
        assert_eq!(info["konto"], "12345678903");
        assert!(payment_info("<x/>").is_none());
    }
}
