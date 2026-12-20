//! Nav's «Oppgjørsrapporter API» (navikt/sokos-oppgjorsrapporter, OpenAPI
//! `rapport-v1.yaml` 1.2.1): the report of what Nav paid the employer
//! (`ref-arbg`, formerly K27). docs/inntektsmelding.md §8.4, #490.
//!
//! Like the sykepenger API, every call carries a **systembruker token**
//! that is NOT exchanged for an Altinn token, with its own scope
//! [`SCOPES`]. An agent systembruker (a byrå acting for its client) must
//! always name the employer as `orgnr`, or Nav answers for the byrå
//! itself; regnmed always does.

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use serde::Deserialize;

use crate::maskinporten::SystemUserTokens;

/// The scope the token carries («Tilgjengelig for alle» in Samarbeidsportalen).
pub const SCOPES: &str = "nav:utbetaling/oppgjorsrapporter";

/// The Altinn resource the customer's systembruker must carry.
pub const RESOURCE: &str = "nav_utbetaling_oppgjorsrapport-refusjon-arbeidsgiver";

/// Report type `ref-arbg`: «Oppgjørsrapport arbeidsgiver – refusjoner fra Nav».
pub const REFUND_REPORT: &str = "ref-arbg";

/// Metadata for one report (`Rapport`). Nav's keys, pinned.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Report {
    pub id: i64,
    pub orgnr: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// The day Nav paid the money into the employer's account.
    #[serde(rename = "datoValutert")]
    pub paid_on: NaiveDate,
    #[serde(rename = "bankkonto")]
    pub bank_account: Option<String>,
    /// Kroner with two decimals as a STRING, so it is never a float.
    #[serde(rename = "belop")]
    pub amount: Option<String>,
}

pub struct SettlementClient {
    /// `https://sokos-oppgjorsrapporter.ekstern.dev.nav.no` in test.
    pub base_url: String,
    http: reqwest::Client,
}

impl SettlementClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("a TLS backend"),
        }
    }

    /// Reads NAV_SETTLEMENT_API_URL, defaulting to the TEST environment --
    /// production (`https://sokos-oppgjorsrapporter.nav.no`) is opted
    /// into, never fallen into.
    pub fn from_env() -> Self {
        Self::new(
            std::env::var("NAV_SETTLEMENT_API_URL")
                .unwrap_or_else(|_| "https://sokos-oppgjorsrapporter.ekstern.dev.nav.no".into()),
        )
    }

    /// Every refund report for `orgnumber` with an id above `after`
    /// (`etterId`), archived ones included: a report someone archived in
    /// Nav's portal was still paid.
    pub async fn refund_reports(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        after: i64,
    ) -> Result<Vec<Report>> {
        let body = serde_json::json!({
            "orgnr": orgnumber,
            "etterId": after,
            "rapportTyper": [REFUND_REPORT],
            "inkluderArkiverte": true,
        });
        let token = tokens.token_for_systemuser(orgnumber).await?;
        let response = self
            .http
            .post(format!("{}/api/rapport/v1", self.base_url))
            .bearer_auth(token)
            .header("accept", "application/json")
            .json(&body)
            .send()
            .await
            .context("searching Nav's settlement reports")?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{status}: {text}");
        }
        serde_json::from_str(&text).map_err(|e| {
            anyhow::anyhow!(
                "Nav's report list ({status}, {} bytes) did not parse: {:?} error at line {} column {}",
                text.len(),
                e.classify(),
                e.line(),
                e.column()
            )
        })
    }

    /// The report as CSV, the bytes exactly as Nav sent them (ISO-8859-1).
    pub async fn csv(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        id: i64,
    ) -> Result<Vec<u8>> {
        let token = tokens.token_for_systemuser(orgnumber).await?;
        let response = self
            .http
            .get(format!("{}/api/rapport/v1/{id}/innhold", self.base_url))
            .bearer_auth(token)
            .header("accept", "text/csv")
            .send()
            .await
            .context("fetching a settlement report")?;
        let status = response.status();
        if !status.is_success() {
            // The body of an error is Nav's prose, never the report.
            bail!("{status}: {}", response.text().await.unwrap_or_default());
        }
        Ok(response.bytes().await?.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navs_example_metadata_parses() {
        // The `Rapport` example in rapport-v1.yaml 1.2.1, with `belop`.
        let r: Report = serde_json::from_str(
            r#"{"id":42,"orgnr":"983887457","orgNavn":"ARBEIDS- OG INKLUDERINGSDEPARTEMENTET",
                "type":"ref-arbg","datoValutert":"2025-11-17","bankkonto":"12345678901",
                "belop":"1000.00","opprettet":"2025-11-18T06:30:00Z","arkivert":false}"#,
        )
        .unwrap();
        assert_eq!(r.id, 42);
        assert_eq!(r.kind, REFUND_REPORT);
        assert_eq!(r.paid_on, NaiveDate::from_ymd_opt(2025, 11, 17).unwrap());
        assert_eq!(r.amount.as_deref(), Some("1000.00"));
    }
}
