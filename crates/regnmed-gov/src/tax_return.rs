//! Skatteetaten's skattemelding API for an AS (#11, docs/skattemelding.md):
//! fetch the skattemelding Skatteetaten has drafted, wrap it with our
//! næringsspesifikasjon in the request envelope, and validate. Filing goes
//! through the Altinn app `skd/formueinntekt-skattemelding-v2` on the
//! shared [`crate::altinn_app::AppClient`]; this file names what is that
//! app's own.
//!
//! Every call wants a person's ID-porten token carrying
//! `skatteetaten:formueinntekt/skattemelding`. The envelope and the parsers
//! are tested against the vendored XSDs and Skatteetaten's own example
//! response; the HTTP calls are tested against mocks only, until the first
//! filing in TT02.

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use std::time::Duration;

pub const SCOPE: &str = "skatteetaten:formueinntekt/skattemelding";

/// The app's metadata and process, as read from TT02 on 2026-12-04 and
/// vendored in docs/skattemelding/altinn/: the envelope goes in as
/// `skattemeldingOgNaeringsspesifikasjon` during `Utfylling`, `Bekreftelse`
/// is left with `confirm`, and Skatteetaten puts its answer in
/// `tilbakemelding` during `Tilbakemelding`, after which the process ends.
/// The revisor's confirmation (`Task_2Revisor`) is taken only when the
/// instance says `skalBekreftesAvRevisor`, which regnmed never sets.
pub const APP: &str = "skd/formueinntekt-skattemelding-v2";
pub const DATA_TYPE_ENVELOPE: &str = "skattemeldingOgNaeringsspesifikasjon";
pub const DATA_TYPE_FEEDBACK: &str = "tilbakemelding";
pub const TASK_FILLING: &str = "Task_1";
pub const TASK_CONFIRM: &str = "Task_2";
pub const TASK_FEEDBACK: &str = "Task_3";
pub const ACTION_CONFIRM: &str = "confirm";
/// Skatteetaten's text: no double quotes around the name.
pub const ENVELOPE_FILENAME: &str = "skattemelding.xml";
/// Skatteetaten's text: `text/xml`, not the `application/xml` Altinn's own
/// documentation names.
pub const ENVELOPE_CONTENT_TYPE: &str = "text/xml";

/// Where the app's instances live, from `SKATTEMELDING_APP_URL`, e.g.
/// `https://skd.apps.tt02.altinn.no/skd/formueinntekt-skattemelding-v2`.
/// Unset, filing from regnmed is off: production is opted into, never
/// fallen into.
pub fn instances_url_from_env() -> Option<String> {
    std::env::var("SKATTEMELDING_APP_URL")
        .ok()
        .map(|url| format!("{}/instances", url.trim().trim_end_matches('/')))
}

pub struct TaxReturnClient {
    base_url: String,
    http: reqwest::Client,
    /// Asks Skatteetaten to prepare a party that has no draft. Only against
    /// the test environment, where test parties often lack one.
    pub prepares_parties: bool,
}

/// Skatteetaten's test environment for the skattemelding API.
pub const TEST_API_URL: &str = "https://idporten-api-test.sits.no";

/// The skattemelding Skatteetaten holds for the company now.
#[derive(Debug)]
pub struct Current {
    /// `dokumentreferanseTilGjeldendeDokument`: what the filing replaces.
    pub document_id: String,
    /// `skattemeldingUpersonligUtkast`, `skattemeldingPersonligUtkast`
    /// or `…Fastsatt`.
    pub document_type: String,
    /// The decoded skattemelding XML.
    pub return_xml: String,
    /// Skatteetaten's partsnummer, the næringsspesifikasjon's
    /// `partsreferanse`.
    pub party_number: i64,
}

impl Current {
    /// A person's skattemelding: an enkeltpersonforetak's owner.
    pub fn personal(&self) -> bool {
        self.document_type.starts_with("skattemeldingPersonlig")
    }

    /// The document type the envelope names, without Utkast/Fastsatt.
    fn kind(&self) -> &'static str {
        if self.personal() {
            "skattemeldingPersonlig"
        } else {
            "skattemeldingUpersonlig"
        }
    }
}

#[derive(Debug)]
pub struct Validation {
    /// `validertOK`: nothing in it would get the filing rejected.
    pub ok: bool,
    /// `aarsakTilValidertMedFeil`.
    pub reasons: Vec<String>,
    /// `avvikEtterBeregning` and `avvikVedValidering`: type and path.
    pub deviations: Vec<String>,
    /// `veiledningEtterKontroll`: the help text a person reads.
    pub guidance: Vec<String>,
    /// The whole answer, kept as the record of the control.
    pub response_xml: String,
}

impl TaxReturnClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(120))
                .build()
                .expect("a TLS backend"),
            prepares_parties: false,
        }
    }

    /// Reads SKATTEMELDING_API_URL; the test host is the one Skatteetaten's
    /// api-dokumentasjon names (the same host as the mva validation).
    pub fn from_env() -> Self {
        let url = std::env::var("SKATTEMELDING_API_URL").unwrap_or_else(|_| TEST_API_URL.into());
        let mut client = Self::new(url);
        client.prepares_parties = client.base_url == TEST_API_URL;
        client
    }

    /// POST /api/skattemelding/v2/klargjoerpart/{år}/{orgnr}: prepares a
    /// party that has no draft for an active year. The verdict is in the
    /// body's `status` (`OK`, or why not), not in the HTTP status.
    pub async fn prepare_party(&self, token: &str, year: i32, orgnumber: &str) -> Result<String> {
        let url = format!(
            "{}/api/skattemelding/v2/klargjoerpart/{year}/{orgnumber}",
            self.base_url
        );
        let request = self
            .http
            .post(url)
            .bearer_auth(token)
            .header("content-type", "application/json");
        let body = self.call(request).await?;
        let answer: serde_json::Value =
            serde_json::from_str(&body).context("reading the klargjoerpart answer")?;
        Ok(answer["status"].as_str().unwrap_or("").to_string())
    }

    /// GET /api/skattemelding/v2/{år}/{orgnr}
    pub async fn current(&self, token: &str, year: i32, orgnumber: &str) -> Result<Current> {
        let url = format!("{}/api/skattemelding/v2/{year}/{orgnumber}", self.base_url);
        parse_current(&self.call(self.http.get(url).bearer_auth(token)).await?)
    }

    /// POST /api/skattemelding/v2/valider/{år}/{orgnr}
    pub async fn validate(
        &self,
        token: &str,
        year: i32,
        orgnumber: &str,
        envelope: &str,
    ) -> Result<Validation> {
        let url = format!(
            "{}/api/skattemelding/v2/valider/{year}/{orgnumber}",
            self.base_url
        );
        let request = self
            .http
            .post(url)
            .bearer_auth(token)
            .header("content-type", "application/xml")
            .body(envelope.to_string());
        parse_validation(&self.call(request).await?)
    }

    async fn call(&self, request: reqwest::RequestBuilder) -> Result<String> {
        let response = request
            .send()
            .await
            // The URL carries the taxpayer, for a person their fødselsnummer.
            .map_err(reqwest::Error::without_url)
            .context("calling the skattemelding API")?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(reqwest::Error::without_url)
            .context("reading the answer")?;
        if !status.is_success() {
            return Err(Refused {
                status: status.as_u16(),
                body,
            }
            .into());
        }
        Ok(body)
    }
}

/// The skattemelding API answered, and said no. `body` is Skatteetaten's
/// own reason, such as «Skatteplikt ikke registrert».
#[derive(Debug)]
pub struct Refused {
    pub status: u16,
    pub body: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the skattemelding API returned {}: {}",
            self.status, self.body
        )
    }
}

impl std::error::Error for Refused {}

/// Every text between `<tag>` and `</tag>`, in order. Skatteetaten writes
/// these documents with a default namespace and no prefixes.
fn texts<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else { break };
        out.push(after[..end].trim());
        rest = &after[end + close.len()..];
    }
    out
}

fn text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    texts(xml, tag).into_iter().next()
}

/// Character content as a person reads it: the predefined entities and
/// numeric references resolved.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(end) = after.find(';') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let entity = &after[..end];
        let resolved = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .map(|h| u32::from_str_radix(h, 16).ok())
                .unwrap_or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match resolved {
            Some(c) => {
                out.push(c);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn parse_current(xml: &str) -> Result<Current> {
    let document =
        text(xml, "skattemeldingdokument").context("the answer holds no skattemeldingdokument")?;
    let document_type = text(document, "type").unwrap_or_default().to_string();
    if !document_type.starts_with("skattemeldingUpersonlig")
        && !document_type.starts_with("skattemeldingPersonlig")
    {
        bail!("expected a skattemelding, got {document_type:?}");
    }
    let content = text(document, "content").context("the skattemelding has no content")?;
    let decoded = STANDARD
        .decode(content.split_whitespace().collect::<String>())
        .context("the skattemelding is not base64")?;
    let return_xml = String::from_utf8(decoded).context("the skattemelding is not UTF-8")?;
    // The upersonlig skattemelding says partsnummer, the personlig one
    // partsreferanse.
    let party_number = text(&return_xml, "partsnummer")
        .or_else(|| text(&return_xml, "partsreferanse"))
        .context("the skattemelding has no partsnummer")?
        .parse()
        .context("the partsnummer is not a number")?;
    Ok(Current {
        document_id: text(document, "id")
            .context("the skattemelding has no id")?
            .to_string(),
        document_type,
        return_xml,
        party_number,
    })
}

/// The request envelope for validation and for the Altinn app, with the
/// skattemelding as given (the caller fills in what it must) and our
/// næringsspesifikasjon beside it. `komplett` for an AS: Altinn takes
/// nothing else (`kunKomplettTillatt`, TT02 2026-12-04), so the
/// skattemelding sent is the one Skatteetaten assesses. `ikkeKomplett` for
/// a person: the owner finishes their own skattemelding on skatteetaten.no,
/// where the næringsspesifikasjon stands locked as delivered from an
/// accounting system (Skatteetaten's «Ikke-komplett innsending»).
pub fn render_request(
    year: i32,
    current: &Current,
    business_specification_xml: &str,
    created_by: &str,
) -> String {
    let doc = |kind: &str, xml: &str| {
        format!(
            "    <dokument>\n      <type>{kind}</type>\n      <encoding>utf-8</encoding>\n      <content>{}</content>\n    </dokument>\n",
            STANDARD.encode(xml)
        )
    };
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <skattemeldingOgNaeringsspesifikasjonRequest xmlns=\"no:skatteetaten:fastsetting:formueinntekt:skattemeldingognaeringsspesifikasjon:request:v2\">\n\
         \x20 <dokumenter>\n{}{}  </dokumenter>\n\
         \x20 <dokumentreferanseTilGjeldendeDokument>\n\
         \x20   <dokumenttype>{kind}</dokumenttype>\n\
         \x20   <dokumentidentifikator>{}</dokumentidentifikator>\n\
         \x20 </dokumentreferanseTilGjeldendeDokument>\n\
         \x20 <inntektsaar>{year}</inntektsaar>\n\
         \x20 <innsendingsinformasjon>\n\
         \x20   <innsendingstype>{submission}</innsendingstype>\n\
         \x20   <opprettetAv>{}</opprettetAv>\n\
         \x20   <innsendingsformaal>egenfastsetting</innsendingsformaal>\n\
         \x20 </innsendingsinformasjon>\n\
         </skattemeldingOgNaeringsspesifikasjonRequest>\n",
        doc(current.kind(), &current.return_xml),
        doc("naeringsspesifikasjon", business_specification_xml),
        escape(&current.document_id),
        escape(created_by),
        kind = current.kind(),
        submission = if current.personal() {
            "ikkeKomplett"
        } else {
            "komplett"
        },
    )
}

pub fn parse_validation(xml: &str) -> Result<Validation> {
    let result =
        text(xml, "resultatAvValidering").context("the answer holds no resultatAvValidering")?;
    let ok = match result {
        "validertOK" => true,
        "validertMedFeil" => false,
        other => bail!("unknown resultatAvValidering {other:?}"),
    };
    let deviations = texts(xml, "avvik")
        .into_iter()
        .map(|a| {
            unescape(&format!(
                "{}: {}",
                text(a, "avvikstype").unwrap_or_default(),
                text(a, "sti").unwrap_or_default()
            ))
        })
        .collect();
    let guidance = texts(xml, "veiledning")
        .into_iter()
        .map(|v| {
            unescape(
                text(v, "hjelpetekst")
                    .or(text(v, "veiledningstype"))
                    .unwrap_or_default(),
            )
        })
        .collect();
    Ok(Validation {
        ok,
        reasons: texts(xml, "aarsakTilValidertMedFeil")
            .into_iter()
            .map(unescape)
            .collect(),
        deviations,
        guidance,
        response_xml: xml.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs(file: &str) -> String {
        format!(
            "{}/../../docs/skattemelding/{file}",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn xmllint(xml: &str, xsd: &str, name: &str) {
        let path = std::env::temp_dir().join(format!("{name}-{}.xml", std::process::id()));
        std::fs::write(&path, xml).unwrap();
        let output = std::process::Command::new("xmllint")
            .args(["--noout", "--schema", &docs(xsd)])
            .arg(&path)
            .output();
        std::fs::remove_file(&path).ok();
        match output {
            Ok(o) => assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr)),
            Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
        }
    }

    const RETURN: &str = r#"<?xml version="1.0" encoding="UTF-8"?><skattemelding xmlns="urn:no:skatteetaten:fastsetting:formueinntekt:skattemelding:upersonlig:ekstern:v5"><partsnummer>3001217497</partsnummer><inntektsaar>2025</inntektsaar></skattemelding>"#;

    /// A "hent gjeldende" answer as the forespørsel-response XSD shapes it.
    fn current_answer() -> String {
        format!(
            r#"<skattemeldingOgNaeringsspesifikasjonforespoerselResponse xmlns="no:skatteetaten:fastsetting:formueinntekt:skattemeldingognaeringsspesifikasjon:forespoersel:response:v2">
  <dokumenter>
    <skattemeldingdokument>
      <id>SKI:755:14847</id>
      <encoding>utf-8</encoding>
      <content>{}</content>
      <type>skattemeldingUpersonligUtkast</type>
    </skattemeldingdokument>
  </dokumenter>
</skattemeldingOgNaeringsspesifikasjonforespoerselResponse>"#,
            STANDARD.encode(RETURN)
        )
    }

    #[test]
    fn reads_the_current_return_and_its_party_number() {
        let answer = current_answer();
        xmllint(
            &answer,
            "skattemeldingognaeringsspesifikasjonforespoerselresponse_v2_kompakt.xsd",
            "current",
        );
        let current = parse_current(&answer).unwrap();
        assert_eq!(current.document_id, "SKI:755:14847");
        assert_eq!(current.document_type, "skattemeldingUpersonligUtkast");
        assert_eq!(current.party_number, 3_001_217_497);
        assert_eq!(current.return_xml, RETURN);
    }

    /// An enkeltpersonforetak's owner: the personlig skattemelding names
    /// its party partsreferanse, and goes back ikkeKomplett.
    #[test]
    fn a_personal_return_goes_back_not_complete() {
        let personal = RETURN
            .replace(":upersonlig:", ":")
            .replace("partsnummer", "partsreferanse");
        let answer = current_answer()
            .replace("UpersonligUtkast", "PersonligUtkast")
            .replace(&STANDARD.encode(RETURN), &STANDARD.encode(&personal));
        let current = parse_current(&answer).unwrap();
        assert!(current.personal());
        assert_eq!(current.party_number, 3_001_217_497);
        let envelope = render_request(2025, &current, "<naeringsspesifikasjon/>", "regnmed");
        xmllint(
            &envelope,
            "skattemeldingognaeringsspesifikasjonrequest_v2.xsd",
            "personal-envelope",
        );
        for wanted in [
            "<type>skattemeldingPersonlig</type>",
            "<dokumenttype>skattemeldingPersonlig</dokumenttype>",
            "<innsendingstype>ikkeKomplett</innsendingstype>",
        ] {
            assert!(envelope.contains(wanted), "{wanted} missing in {envelope}");
        }
        assert!(parse_current(&current_answer().replace("UpersonligUtkast", "Annet")).is_err());
    }

    #[test]
    fn the_envelope_validates_against_the_official_xsd() {
        let current = parse_current(&current_answer()).unwrap();
        let envelope = render_request(2025, &current, "<naeringsspesifikasjon/>", "regnmed <&>");
        xmllint(
            &envelope,
            "skattemeldingognaeringsspesifikasjonrequest_v2.xsd",
            "envelope",
        );
        assert!(envelope.contains("<innsendingstype>komplett</innsendingstype>"));
        assert!(envelope.contains("<opprettetAv>regnmed &lt;&amp;&gt;</opprettetAv>"));
        assert!(
            envelope.contains(&STANDARD.encode(RETURN)),
            "returned unchanged"
        );
    }

    /// Skatteetaten's own example answer (eksempler/2021 in
    /// Skatteetaten/skattemeldingen).
    #[test]
    fn reads_skatteetatens_example_answer() {
        let xml = std::fs::read_to_string(docs("eksempel-valideringsrespons-2021.xml")).unwrap();
        xmllint(
            &xml,
            "skattemeldingognaeringsspesifikasjonresponse_v2.xsd",
            "answer",
        );
        let v = parse_validation(&xml).unwrap();
        assert!(!v.ok);
        assert_eq!(v.reasons, vec!["avvikNaeringsopplysninger"]);
        assert_eq!(v.deviations.len(), 29);
        assert!(
            v.deviations[0].starts_with("manglerSkattemelding: naering/"),
            "{:?}",
            v.deviations[0]
        );
        assert!(
            v.guidance
                .contains(&"Du må fordele hele årsresultatet ditt.".to_string())
        );
    }

    #[test]
    fn texts_are_read_as_a_person_reads_them() {
        assert_eq!(
            unescape("Inntekt &amp; fradrag &#229;&#xE6; &lt;x&gt;"),
            "Inntekt & fradrag åæ <x>"
        );
        assert_eq!(unescape("a & b &bogus; c"), "a & b &bogus; c");
    }

    #[test]
    fn an_answer_without_a_result_is_not_a_clean_one() {
        assert!(parse_validation("<html>502</html>").is_err());
    }
}
