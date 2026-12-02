//! Skatteetatens «Frister API» (docs/frister.md). OpenAPI 1.0.0 on
//! SwaggerHub (`skatteetaten/frister-api`).
//!
//! Two calls, both with the **systembruker token for the company** and the
//! rights package `regnskapssystem` in the path:
//!
//! - `GET {base}/regnskapssystem/{orgnr}/kommende?fraOgMed=` -- deadlines
//!   from a date, by default eleven months ahead;
//! - `GET {base}/regnskapssystem/{orgnr}/forfalte` -- deadlines passed.
//!
//! An answer is grouped per source (`skatt`, `merverdiavgift`), each with
//! its own `status`: a source that failed is said so, never shown as a
//! source without deadlines. Skatteetaten answers 404 `FRI-007` when it
//! has no deadlines for the company; that is an empty answer, not an error.
//!
//! Skatteetaten serves this only to a vendor integrated with a reporting
//! API, for a customer who has reported through it at least once.

use anyhow::{Context, Result};
use chrono::NaiveDate;
use serde_json::Value;

use crate::contractor_payments::{CallRefused, read_feil};
use crate::maskinporten::SystemUserTokens;

pub const SCOPES: &str = "skatteetaten:frister";
/// The Altinn resource a system user needs for it (docs/frister.md §1).
/// Not yet in `altinn_system_user::RESOURCES`: Altinn refuses a request
/// for a right the registered system lacks, so it joins that list in the
/// same change that runs `scripts/altinn-system.py update` (§4).
pub const RESOURCE: &str = "ske-frister";
/// The rights package for an end-user system acting through a system user.
const RIGHTS_PACKAGE: &str = "regnskapssystem";
/// «Ingen frister funnet for angitt organisasjonsnummer».
const NONE_FOUND: &str = "FRI-007";

pub struct DeadlinesClient {
    /// `https://frister.api.skatteetaten-test.no/v1` in test.
    pub base_url: String,
    http: reqwest::Client,
}

impl DeadlinesClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("a TLS backend"),
        }
    }

    /// Reads FRISTER_URL, defaulting to the TEST environment -- production
    /// is opted into, never fallen into.
    pub fn from_env() -> Self {
        Self::new(
            std::env::var("FRISTER_URL")
                .unwrap_or_else(|_| "https://frister.api.skatteetaten-test.no/v1".into()),
        )
    }

    /// Deadlines from `from` on, as far ahead as Skatteetaten serves by
    /// default (eleven months).
    pub async fn upcoming(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        from: NaiveDate,
    ) -> Result<Value> {
        let url = format!(
            "{}/{RIGHTS_PACKAGE}/{orgnumber}/kommende?fraOgMed={from}",
            self.base_url
        );
        self.get(tokens, orgnumber, &url).await
    }

    /// Deadlines already passed.
    pub async fn overdue(&self, tokens: &SystemUserTokens<'_>, orgnumber: &str) -> Result<Value> {
        let url = format!("{}/{RIGHTS_PACKAGE}/{orgnumber}/forfalte", self.base_url);
        self.get(tokens, orgnumber, &url).await
    }

    async fn get(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        url: &str,
    ) -> Result<Value> {
        let token = tokens.token_for_systemuser(orgnumber).await?;
        let response = self
            .http
            .get(url)
            .bearer_auth(token)
            .header("accept", "application/json")
            .send()
            .await
            .context("fetching frister")?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        answer(status, &body, orgnumber)
    }
}

/// The answer to one call: the body on success, an empty answer for
/// `FRI-007`, a [`CallRefused`] in Skatteetaten's own words otherwise.
fn answer(status: reqwest::StatusCode, body: &str, orgnumber: &str) -> Result<Value> {
    if status.is_success() {
        return serde_json::from_str(body).with_context(|| format!("reading frister {body}"));
    }
    let code = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["kode"].as_str().map(str::to_string));
    if status == reqwest::StatusCode::NOT_FOUND && code.as_deref() == Some(NONE_FOUND) {
        return Ok(serde_json::json!({ "kilder": [], "virksomhet": orgnumber }));
    }
    Err(CallRefused {
        status,
        message: read_feil(body).unwrap_or_else(|| "svaret hadde ingen forklaring".to_string()),
        body: body.to_string(),
    }
    .into())
}

/// One deadline, as Skatteetaten worded it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Deadline {
    /// `kilde`: `skatt` or `merverdiavgift`.
    #[serde(rename = "kilde")]
    pub source: String,
    /// `aktivitetstype`: `betalingskrav`, `rapporteringskrav`, ...
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "tittel")]
    pub title: String,
    #[serde(rename = "beskrivelse")]
    pub description: Option<String>,
    #[serde(rename = "frist")]
    pub date: NaiveDate,
}

/// One answer, read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Deadlines {
    /// Soonest first.
    pub items: Vec<Deadline>,
    /// Sources whose `status` was not OK: their deadlines are unknown.
    pub failed_sources: Vec<String>,
}

/// Every deadline in an answer. An answer for another company, or a
/// deadline without a date, fails the whole answer: a partial list would
/// make the deadline left out look absent.
pub fn parse(answer: &Value, orgnumber: &str) -> std::result::Result<Deadlines, String> {
    if let Some(other) = answer["virksomhet"].as_str()
        && other != orgnumber
    {
        return Err(format!("svaret fra Skatteetaten gjelder {other}"));
    }
    let sources = answer["kilder"]
        .as_array()
        .ok_or("svaret fra Skatteetaten har ingen kilder")?;
    let mut out = Deadlines::default();
    for s in sources {
        let source = s["kilde"].as_str().unwrap_or("ukjent").to_string();
        if s["status"]
            .as_str()
            .is_some_and(|st| !st.eq_ignore_ascii_case("ok"))
        {
            out.failed_sources.push(source);
            continue;
        }
        for f in s["frister"].as_array().into_iter().flatten() {
            let text = |key: &str| {
                f[key]
                    .as_str()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string)
            };
            let kind = text("aktivitetstype").unwrap_or_else(|| "ukjent".into());
            let date = text("frist")
                .and_then(|d| {
                    NaiveDate::parse_from_str(&d, "%Y-%m-%d")
                        .or_else(|_| NaiveDate::parse_from_str(&d, "%Y%m%d"))
                        .ok()
                })
                .ok_or_else(|| format!("en frist fra kilden {source} mangler dato"))?;
            out.items.push(Deadline {
                source: source.clone(),
                title: text("tittel").unwrap_or_else(|| kind.clone()),
                kind,
                description: text("aktivitetsbeskrivelse"),
                date,
            });
        }
    }
    out.items
        .sort_by(|a, b| a.date.cmp(&b.date).then(a.title.cmp(&b.title)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn the_documentations_example_is_read() {
        // docs/api/frister.md in Skatteetaten/api-dokumentasjon, verbatim.
        let example = json!({
          "kilder": [{
              "frister": [{
                  "tittel": "Husk å levere skattemeldingen for selskap.",
                  "aktivitetsbeskrivelse": "Det er mulig å søke utsatt frist.",
                  "aktivitetstype": "rapporteringskrav",
                  "frist": "2026-05-31"
              }],
              "kilde": "skatt",
              "status": "OK"
          }],
          "virksomhet": "123456789"
        });
        let read = parse(&example, "123456789").unwrap();
        assert_eq!(
            read.items,
            vec![Deadline {
                source: "skatt".into(),
                kind: "rapporteringskrav".into(),
                title: "Husk å levere skattemeldingen for selskap.".into(),
                description: Some("Det er mulig å søke utsatt frist.".into()),
                date: date("2026-05-31"),
            }]
        );
        assert!(read.failed_sources.is_empty());
    }

    #[test]
    fn a_failed_source_is_said_and_the_rest_is_sorted() {
        let answer = json!({"kilder": [
            {"kilde": "merverdiavgift", "status": "Feilet", "frister": []},
            {"kilde": "skatt", "status": "OK", "frister": [
                {"aktivitetstype": "betalingskrav", "frist": "20260315"},
                {"tittel": "B", "aktivitetstype": "rapporteringskrav", "frist": "2026-02-10",
                 "aktivitetsbeskrivelse": "  "},
            ]},
        ]});
        let read = parse(&answer, "123456789").unwrap();
        assert_eq!(read.failed_sources, vec!["merverdiavgift"]);
        let dates: Vec<_> = read.items.iter().map(|d| d.date).collect();
        assert_eq!(dates, vec![date("2026-02-10"), date("2026-03-15")]);
        assert_eq!(read.items[0].description, None, "blank is absent");
        assert_eq!(read.items[1].title, "betalingskrav", "no title: the type");
    }

    #[test]
    fn an_answer_that_cannot_be_trusted_whole_fails_whole() {
        assert!(
            parse(
                &json!({"kilder": [], "virksomhet": "999999999"}),
                "123456789"
            )
            .is_err()
        );
        assert!(parse(&json!({"kode": "FRI-001"}), "123456789").is_err());
        let undated = json!({"kilder": [{"kilde": "skatt", "status": "OK",
            "frister": [{"tittel": "x", "frist": "snart"}]}]});
        assert!(parse(&undated, "123456789").is_err());
    }

    #[test]
    fn no_deadlines_found_is_an_empty_answer_and_any_other_refusal_is_not() {
        use reqwest::StatusCode;
        let none = answer(
            StatusCode::NOT_FOUND,
            r#"{"kode":"FRI-007","melding":"Ingen frister funnet"}"#,
            "123456789",
        )
        .unwrap();
        assert_eq!(parse(&none, "123456789").unwrap(), Deadlines::default());

        let err = answer(
            StatusCode::NOT_FOUND,
            r#"{"kode":"FRI-003","melding":"Ukjent url","korrelasjonsid":"k1"}"#,
            "123456789",
        )
        .unwrap_err();
        let refused = err.downcast_ref::<CallRefused>().unwrap();
        assert_eq!(refused.message, "Ukjent url (FRI-003). Korrelasjons-id k1");

        let err = answer(StatusCode::FORBIDDEN, "<html>", "123456789").unwrap_err();
        assert_eq!(
            err.to_string(),
            "403 Forbidden: svaret hadde ingen forklaring"
        );
    }
}
