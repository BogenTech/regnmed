//! Nav's «Sykepenger API» for lønns- og personalsystemer: the employer's
//! inntektsmelding for sykepenger (docs/inntektsmelding.md, #184).
//! OpenAPI 3.1.1, «Sykepenger API» 1.0.0, vendored in
//! docs/inntektsmelding/ with its source and hash; the models below are
//! validated against it in the tests. The JSON keys are Nav's, pinned with
//! `serde(rename)`.
//!
//! Every call carries a **systembruker token for the employer** with
//! EXACTLY the scope [`SCOPES`] -- Nav rejects a token with more than one
//! scope, and it must not be exchanged for an Altinn token. The rail
//! therefore needs its own `TokenProvider`, like `tax_card` and `amelding`.
//!
//! **Proven against Nav's test environment, not wired.** On 2026-12-16
//! `tests/sick_pay_live.rs` read a real forespørsel and Nav's income
//! figures, answered it and corrected the answer, both `GODKJENT`
//! (docs/inntektsmelding.md §6). Nothing in regnmed calls the client yet.
//!
//! Amounts are integer øre in regnmed and `number` kroner on the wire; the
//! conversion happens only in [`kroner`].

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use regnmed_core::sick_pay::Departure;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::maskinporten::SystemUserTokens;

/// The only scope the token may carry.
pub const SCOPES: &str = "nav:helseytelser/sykepenger";

/// The Altinn resource regnmed's system must carry for the customer's
/// systembruker. Covers forespørsler, submission and `GET /v1/inntekt`.
pub const RESOURCE: &str = "nav_sykepenger_inntektsmelding";

pub struct SickPayClient {
    /// `https://sykepenger-api.ekstern.dev.nav.no` in test.
    pub base_url: String,
    http: reqwest::Client,
}

impl SickPayClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("a TLS backend"),
        }
    }

    /// Reads SYKEPENGER_API_URL, defaulting to the TEST environment --
    /// production (`https://sykepenger-api.nav.no`) is opted into, never
    /// fallen into.
    pub fn from_env() -> Self {
        Self::new(
            std::env::var("SYKEPENGER_API_URL")
                .unwrap_or_else(|_| "https://sykepenger-api.ekstern.dev.nav.no".into()),
        )
    }

    /// Every forespørsel for one UNDERENHET (`orgnr` must be the business
    /// unit the employee is reported on; the company's own number finds
    /// nothing). No `fraLoepenr` watermark: a status change is written on
    /// the same row, so only the whole list shows a forespørsel becoming
    /// `BESVART` or `FORKASTET`. `orgnumber` is the employer the token is
    /// for.
    pub async fn forespoersler(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        business_unit: &str,
    ) -> Result<Vec<Fetched>> {
        let body = serde_json::json!({ "orgnr": business_unit });
        let response = self
            .call(
                tokens,
                orgnumber,
                reqwest::Method::POST,
                "/v1/forespoersler",
            )
            .await?
            .json(&body)
            .send()
            .await
            .context("fetching forespørsler")?;
        if response.headers().contains_key("x-warning-limit-reached") {
            // shortcut: no paging, fine for a handful per company; page on fraLoepenr if hit.
            bail!("Nav returned its limit of 1000 forespørsler; paging is not built");
        }
        let list: Vec<serde_json::Value> = read(response).await?;
        list.into_iter()
            .enumerate()
            .map(|(i, raw)| {
                // serde's message would quote the value; name the position only.
                let request = Forespoersel::deserialize(&raw).map_err(|e| {
                    anyhow::anyhow!(
                        "forespørsel {} in Nav's answer did not parse: {:?} error",
                        i + 1,
                        e.classify()
                    )
                })?;
                Ok(Fetched { request, raw })
            })
            .collect()
    }

    /// The three months and the average Nav itself validates against.
    pub async fn nav_income(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        nav_reference_id: Uuid,
        income_date: NaiveDate,
    ) -> Result<NavIncome> {
        let response = self
            .call(tokens, orgnumber, reqwest::Method::GET, "/v1/inntekt")
            .await?
            .query(&[
                ("navReferanseId", nav_reference_id.to_string()),
                ("inntektsdato", income_date.to_string()),
            ])
            .send()
            .await
            .context("fetching Nav's income figures")?;
        read(response).await
    }

    /// Submits one inntektsmelding. A `409` is Nav's duplicate check.
    /// An error carrying [`MaybeReceived`] left regnmed without a readable
    /// answer: Nav may have it, so it is not a plain refusal.
    pub async fn submit(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        request: &Request,
    ) -> Result<Receipt> {
        let response = self
            .call(
                tokens,
                orgnumber,
                reqwest::Method::POST,
                "/v1/inntektsmelding",
            )
            .await?
            .json(request)
            .send()
            .await
            .context("submitting the inntektsmelding")
            .context(MaybeReceived)?;
        if response.status().is_success() {
            read(response).await.context(MaybeReceived)
        } else {
            read(response).await
        }
    }

    /// `MOTTATT` until Nav has validated it, then `GODKJENT` or `FEILET`.
    pub async fn status(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        submission_id: &str,
    ) -> Result<SubmissionStatus> {
        let path = format!("/v1/inntektsmelding/{submission_id}");
        let response = self
            .call(tokens, orgnumber, reqwest::Method::GET, &path)
            .await?
            .send()
            .await
            .context("fetching the inntektsmelding status")?;
        read(response).await
    }

    async fn call(
        &self,
        tokens: &SystemUserTokens<'_>,
        orgnumber: &str,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder> {
        let token = tokens.token_for_systemuser(orgnumber).await?;
        Ok(self
            .http
            .request(method, format!("{}{path}", self.base_url))
            .bearer_auth(token)
            .header("accept", "application/json"))
    }
}

/// The submission left, but no readable answer came back.
#[derive(Debug)]
pub struct MaybeReceived;

impl std::fmt::Display for MaybeReceived {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Nav ga ikke noe lesbart svar, så det er uvisst om inntektsmeldingen kom fram")
    }
}

/// Nav's `ErrorResponse` (`feilkode`, `feilmelding`) verbatim on failure.
/// A body that does not parse is NOT quoted: a forespørsel carries the
/// fødselsnummer and the sick-leave periods, which must not reach a log.
async fn read<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("{status}: {body}");
    }
    // Not serde's message either: «invalid type: string "…"» quotes the value.
    serde_json::from_str(&body).map_err(|e| {
        anyhow::anyhow!(
            "Nav's answer ({status}, {} bytes) did not parse: {:?} error at line {} column {}",
            body.len(),
            e.classify(),
            e.line(),
            e.column()
        )
    })
}

impl From<Departure> for ChangeReason {
    fn from(d: Departure) -> Self {
        match d {
            Departure::NewlyEmployed => Self::NewlyEmployed,
            Departure::PermanentPayChange { from } => Self::PermanentPayChange { from },
            Departure::HolidayDeduction => Self::HolidayDeduction,
        }
    }
}

/// Øre as Nav's `number` kroner. The value is formatted as an exact
/// two-decimal string and parsed to f64; serde_json prints the shortest
/// representation that round-trips, which is that same string (tested
/// below). No arithmetic is ever done on the float.
pub mod kroner {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn to_f64(ore: i64) -> f64 {
        let sign = if ore < 0 { "-" } else { "" };
        let abs = ore.unsigned_abs();
        format!("{sign}{}.{:02}", abs / 100, abs % 100)
            .parse()
            .expect("a decimal")
    }

    pub fn from_f64(kr: f64) -> i64 {
        (kr * 100.0).round() as i64
    }

    pub fn serialize<S: Serializer>(ore: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(to_f64(*ore))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        f64::deserialize(d).map(from_f64)
    }
}

// ---- Nav's wire models (components/schemas in the vendored OpenAPI) ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Period {
    #[serde(rename = "fom")]
    pub from: NaiveDate,
    #[serde(rename = "tom")]
    pub to: NaiveDate,
}

/// `InntektsmeldingRequest`: `POST /v1/inntektsmelding`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Request {
    #[serde(rename = "navReferanseId")]
    pub nav_reference_id: Uuid,
    /// Must be present; `null` when the forespørsel did not ask for it.
    #[serde(rename = "agp")]
    pub employer_period: Option<EmployerPeriod>,
    #[serde(rename = "inntekt")]
    pub income: Option<Income>,
    /// `null` = the employer claims no refund.
    #[serde(rename = "refusjon")]
    pub refund: Option<Refund>,
    /// Always empty from regnmed: payroll has no naturalytelser.
    #[serde(rename = "naturalytelser")]
    pub benefits_in_kind: Vec<BenefitInKind>,
    #[serde(rename = "sykmeldtFnr")]
    pub nin: String,
    #[serde(rename = "aarsakInnsending")]
    pub kind: SubmissionKind,
    /// The contact person's name.
    #[serde(rename = "kontaktinformasjon", skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
    #[serde(rename = "arbeidsgiverTlf")]
    pub employer_phone: String,
    #[serde(rename = "avsender")]
    pub sender: Sender,
}

/// The highest amount Nav accepts anywhere in the inntektsmelding
/// (`ValidateUtils.kt`: under 1 000 000 kr).
pub const MAX_AMOUNT_ORE: i64 = 100_000_000;

impl Request {
    /// Nav's own rules from its domain library (docs/inntektsmelding.md §6,
    /// «Navs modeller og klienten»), checked BEFORE Nav sees the
    /// inntektsmelding, so a person gets the reason in Norwegian at once
    /// instead of a `FEILET` later. The message is shown to users.
    pub fn check(&self) -> std::result::Result<(), String> {
        if !regnmed_core::sick_pay::is_valid_phone(&self.employer_phone) {
            return Err(format!(
                "Telefonnummeret «{}» godtas ikke av Nav: det skal ha 8–15 siffer, \
                 eller 10–17 med +/00 foran.",
                self.employer_phone
            ));
        }
        if let Some(contact) = &self.contact
            && regnmed_core::sick_pay::contact_name(contact).as_deref() != Some(contact.as_str())
        {
            return Err(format!(
                "Kontaktnavnet «{contact}» godtas ikke av Nav: bare bokstaver, \
                 sifre, mellomrom og . , _ - (2–64 tegn)."
            ));
        }
        let amount_ok = |ore: i64| (0..MAX_AMOUNT_ORE).contains(&ore);
        if let Some(agp) = &self.employer_period {
            let mut days = 0;
            for p in &agp.periods {
                if p.from > p.to {
                    return Err(format!(
                        "Perioden {} – {} slutter før den begynner.",
                        p.from, p.to
                    ));
                }
                days += (p.to - p.from).num_days() + 1;
            }
            if days > regnmed_core::sick_pay::EMPLOYER_PERIOD_DAYS {
                return Err(format!(
                    "Arbeidsgiverperioden er {days} dager. Den kan være høyst 16."
                ));
            }
            if agp
                .reduced_pay
                .as_ref()
                .is_some_and(|r| !amount_ok(r.amount_ore))
            {
                return Err("Beløpet for redusert lønn må være under 1 000 000 kr.".into());
            }
        }
        if let Some(income) = &self.income
            && !amount_ok(income.amount_ore)
        {
            return Err("Månedsinntekten må være under 1 000 000 kr.".into());
        }
        if let Some(refund) = &self.refund {
            let ceiling = self.income.as_ref().map(|i| i.amount_ore);
            for amount in std::iter::once(refund.monthly_ore)
                .chain(refund.changes.iter().map(|c| c.amount_ore))
            {
                if !amount_ok(amount) {
                    return Err("Refusjonen må være under 1 000 000 kr i måneden.".into());
                }
                if ceiling.is_some_and(|c| amount > c) {
                    return Err("Refusjonen kan ikke være høyere enn månedsinntekten.".into());
                }
            }
            if let Some(income) = &self.income
                && let Some(early) = refund.changes.iter().find(|c| c.from < income.income_date)
            {
                return Err(format!(
                    "En endring i refusjonen ({}) kan ikke være før inntektsdatoen {}.",
                    early.from, income.income_date
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubmissionKind {
    /// To an `AKTIV` forespørsel (also after a `FEILET` submission).
    #[serde(rename = "Ny")]
    New,
    /// A correction to a `BESVART` one.
    #[serde(rename = "Endring")]
    Correction,
}

/// `Arbeidsgiverperiode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmployerPeriod {
    #[serde(rename = "perioder")]
    pub periods: Vec<Period>,
    #[serde(rename = "redusertLoennIAgp")]
    pub reduced_pay: Option<ReducedPay>,
}

/// `RedusertLoennIAgp`: only when the employer did not pay full salary
/// in the arbeidsgiverperiode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReducedPay {
    #[serde(rename = "beloep", with = "kroner")]
    pub amount_ore: i64,
    /// Nav's code verbatim (`LovligFravaer`, `ArbeidOpphoert`, ...); the
    /// schema test holds it to the published enum.
    #[serde(rename = "begrunnelse")]
    pub reason: String,
}

/// `Inntekt`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Income {
    /// The beregnet månedsinntekt, § 8-28.
    #[serde(rename = "beloep", with = "kroner")]
    pub amount_ore: i64,
    #[serde(rename = "inntektsdato")]
    pub income_date: NaiveDate,
    #[serde(rename = "endringAarsaker")]
    pub reasons: Vec<ChangeReason>,
}

/// `InntektEndringAarsak`, tagged by `aarsak`: why the amount departs
/// from the three-month average.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "aarsak")]
pub enum ChangeReason {
    Bonus,
    #[serde(rename = "Feilregistrert")]
    Misregistered,
    #[serde(rename = "Ferie")]
    Holiday {
        #[serde(rename = "ferier")]
        periods: Vec<Period>,
    },
    #[serde(rename = "Ferietrekk")]
    HolidayDeduction,
    #[serde(rename = "NyStilling")]
    NewPosition {
        #[serde(rename = "gjelderFra")]
        from: NaiveDate,
    },
    #[serde(rename = "NyStillingsprosent")]
    NewPositionPercent {
        #[serde(rename = "gjelderFra")]
        from: NaiveDate,
    },
    #[serde(rename = "Nyansatt")]
    NewlyEmployed,
    #[serde(rename = "Permisjon")]
    Leave {
        #[serde(rename = "permisjoner")]
        periods: Vec<Period>,
    },
    #[serde(rename = "Permittering")]
    Layoff {
        #[serde(rename = "permitteringer")]
        periods: Vec<Period>,
    },
    #[serde(rename = "Sykefravaer")]
    SickLeave {
        #[serde(rename = "sykefravaer")]
        periods: Vec<Period>,
    },
    #[serde(rename = "Tariffendring")]
    TariffChange {
        #[serde(rename = "gjelderFra")]
        from: NaiveDate,
        #[serde(rename = "bleKjent")]
        known: NaiveDate,
    },
    #[serde(rename = "VarigLoennsendring")]
    PermanentPayChange {
        #[serde(rename = "gjelderFra")]
        from: NaiveDate,
    },
}

/// `Refusjon`: the employer pays salary during the absence and claims it
/// back. Always the FULL salary, also for gradert fravær (nav.no).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refund {
    #[serde(rename = "beloepPerMaaned", with = "kroner")]
    pub monthly_ore: i64,
    /// Amount 0 from a date stops the refund.
    #[serde(rename = "endringer")]
    pub changes: Vec<RefundChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefundChange {
    #[serde(rename = "beloep", with = "kroner")]
    pub amount_ore: i64,
    #[serde(rename = "startdato")]
    pub from: NaiveDate,
}

/// `Naturalytelse` that lapses during the absence.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenefitInKind {
    /// Nav's code verbatim (`BIL`, `BOLIG`, ...).
    #[serde(rename = "naturalytelse")]
    pub code: String,
    #[serde(rename = "verdiBeloep", with = "kroner")]
    pub value_ore: i64,
    #[serde(rename = "sluttdato")]
    pub ends: NaiveDate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sender {
    #[serde(rename = "systemNavn")]
    pub system_name: String,
    #[serde(rename = "systemVersjon")]
    pub system_version: String,
}

/// One forespørsel as read, and as Nav sent it: the raw value is what
/// regnmed stores, so nothing Nav adds later is lost.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub request: Forespoersel,
    pub raw: serde_json::Value,
}

/// `ForespoerselResponse`: Nav asking for an inntektsmelding. No
/// diagnosis, but the periods ARE health information (GDPR art. 9).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Forespoersel {
    #[serde(rename = "loepenr")]
    pub serial: i64,
    #[serde(rename = "navReferanseId")]
    pub nav_reference_id: Uuid,
    /// The UNDERENHET, not the company's own number.
    #[serde(rename = "orgnr")]
    pub business_unit: String,
    #[serde(rename = "fnr")]
    pub nin: String,
    pub status: ForespoerselStatus,
    #[serde(rename = "sykmeldingsperioder")]
    pub sick_leave_periods: Vec<Period>,
    #[serde(rename = "egenmeldingsperioder")]
    pub self_certified_periods: Vec<Period>,
    #[serde(rename = "inntektsdato")]
    pub income_date: NaiveDate,
    #[serde(rename = "arbeidsgiverperiodePaakrevd")]
    pub employer_period_required: bool,
    #[serde(rename = "inntektPaakrevd")]
    pub income_required: bool,
    /// Verbatim. Nav sends local time with no offset
    /// (`2026-12-16T10:40:16.536710`) although the schema says
    /// `date-time`; a typed field refused every answer in the test
    /// environment on 2026-12-16. Nothing reads it, so it stays text and
    /// cannot fail the list whichever form Nav settles on.
    #[serde(rename = "opprettetTid")]
    pub created: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum ForespoerselStatus {
    /// Nav is waiting.
    #[serde(rename = "AKTIV")]
    Active,
    /// Nav has approved an inntektsmelding; it may still be corrected.
    #[serde(rename = "BESVART")]
    Answered,
    /// Withdrawn; cannot be answered.
    #[serde(rename = "FORKASTET")]
    Discarded,
}

/// `InnsendingResponse`, the 201 to a submission.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Receipt {
    #[serde(rename = "innsendingId")]
    pub submission_id: String,
}

/// The parts of `InntektsmeldingResponse` regnmed reads: whether Nav
/// approved it, and why not.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SubmissionStatus {
    pub id: Uuid,
    #[serde(rename = "navReferanseId")]
    pub nav_reference_id: Uuid,
    pub status: Outcome,
    #[serde(rename = "valideringsfeil", default)]
    pub error: Option<ValidationError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Outcome {
    #[serde(rename = "MOTTATT")]
    Received,
    #[serde(rename = "GODKJENT")]
    Approved,
    #[serde(rename = "FEILET")]
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ValidationError {
    /// `INNTEKT_AVVIKER_FRA_A_ORDNINGEN`, `DUPLIKAT`, `TEKNISK_FEIL`.
    #[serde(rename = "feilkode")]
    pub code: String,
    #[serde(rename = "feilmelding")]
    pub message: Option<String>,
}

/// `InntektMedGjennomsnittResponse` from `GET /v1/inntekt`: the figure Nav
/// itself validates against, to show beside regnmed's own. The month key
/// format is not specified by the schema and is kept verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct NavIncome {
    #[serde(rename = "inntektPerMaaned", deserialize_with = "ore_per_month")]
    pub per_month: std::collections::BTreeMap<String, Option<i64>>,
    #[serde(
        rename = "gjennomsnittAvMaaneder",
        default,
        deserialize_with = "optional_ore"
    )]
    pub average_ore: Option<i64>,
}

fn ore_per_month<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<std::collections::BTreeMap<String, Option<i64>>, D::Error> {
    let kr = std::collections::BTreeMap::<String, Option<f64>>::deserialize(d)?;
    Ok(kr
        .into_iter()
        .map(|(k, v)| (k, v.map(kroner::from_f64)))
        .collect())
}

fn optional_ore<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.map(kroner::from_f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const SCHEMA: &str = include_str!("../../../docs/inntektsmelding/sykepenger-api-1.0.0.json");

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    /// Validates against Nav's published schema with a real JSON Schema
    /// validator (OpenAPI 3.1 = draft 2020-12), formats asserted. Nav's
    /// objects allow unknown keys, so a misspelled OPTIONAL key would pass
    /// unnoticed: every object with `properties` is closed first.
    fn validate(schema: &str, value: &Value) -> Result<(), String> {
        let mut spec: Value = serde_json::from_str(SCHEMA).unwrap();
        for (_, s) in spec["components"]["schemas"].as_object_mut().unwrap() {
            if s.get("properties").is_some() {
                s["additionalProperties"] = json!(false);
            }
        }
        let mut schemas = boon::Schemas::new();
        let mut compiler = boon::Compiler::new();
        compiler.set_default_draft(boon::Draft::V2020_12);
        compiler.enable_format_assertions();
        compiler.add_resource("urn:nav", spec).unwrap();
        let id = compiler
            .compile(
                &format!("urn:nav#/components/schemas/{schema}"),
                &mut schemas,
            )
            .unwrap();
        schemas.validate(value, id).map_err(|e| format!("{e:#}"))
    }

    fn period(from: &str, to: &str) -> Period {
        Period {
            from: d(from),
            to: d(to),
        }
    }

    /// Every optional part and every shape of `endringAarsaker` filled.
    fn request() -> Request {
        Request {
            nav_reference_id: Uuid::nil(),
            employer_period: Some(EmployerPeriod {
                periods: vec![period("2026-10-01", "2026-10-16")],
                reduced_pay: Some(ReducedPay {
                    amount_ore: 1_000_000,
                    reason: "LovligFravaer".into(),
                }),
            }),
            income: Some(Income {
                amount_ore: 4_666_667,
                income_date: d("2026-10-01"),
                reasons: vec![
                    Departure::NewlyEmployed.into(),
                    Departure::PermanentPayChange {
                        from: d("2026-08-01"),
                    }
                    .into(),
                    ChangeReason::TariffChange {
                        from: d("2026-05-01"),
                        known: d("2026-06-15"),
                    },
                    ChangeReason::Holiday {
                        periods: vec![period("2026-07-06", "2026-07-24")],
                    },
                    ChangeReason::Bonus,
                    ChangeReason::HolidayDeduction,
                    ChangeReason::Misregistered,
                    ChangeReason::NewPosition {
                        from: d("2026-09-01"),
                    },
                    ChangeReason::NewPositionPercent {
                        from: d("2026-09-01"),
                    },
                    ChangeReason::Leave { periods: vec![] },
                    ChangeReason::Layoff { periods: vec![] },
                    ChangeReason::SickLeave { periods: vec![] },
                ],
            }),
            refund: Some(Refund {
                monthly_ore: 4_666_667,
                changes: vec![RefundChange {
                    amount_ore: 0,
                    from: d("2026-12-01"),
                }],
            }),
            benefits_in_kind: vec![BenefitInKind {
                code: "BIL".into(),
                value_ore: 300_000,
                ends: d("2026-10-31"),
            }],
            // Synthetic test number (Tenor convention), never a real one.
            nin: "12898099868".into(),
            kind: SubmissionKind::New,
            contact: Some("Kari Lønn".into()),
            employer_phone: "+4712345678".into(),
            sender: Sender {
                system_name: "regnmed".into(),
                system_version: "test".into(),
            },
        }
    }

    #[test]
    fn a_full_request_is_valid_against_navs_schema() {
        let value = serde_json::to_value(request()).unwrap();
        validate("InntektsmeldingRequest", &value).unwrap();
        assert_eq!(value["inntekt"]["beloep"], json!(46666.67));
        assert_eq!(
            value["inntekt"]["endringAarsaker"][0],
            json!({"aarsak": "Nyansatt"})
        );
        assert_eq!(
            value["inntekt"]["endringAarsaker"][1],
            json!({"aarsak": "VarigLoennsendring", "gjelderFra": "2026-08-01"})
        );
    }

    #[test]
    fn what_was_not_asked_for_is_null_not_absent() {
        let mut r = request();
        r.employer_period = None;
        r.income = None;
        r.refund = None;
        r.contact = None;
        r.benefits_in_kind = vec![];
        r.kind = SubmissionKind::Correction;
        let value = serde_json::to_value(&r).unwrap();
        validate("InntektsmeldingRequest", &value).unwrap();
        let object = value.as_object().unwrap();
        for key in ["agp", "inntekt", "refusjon"] {
            assert_eq!(object.get(key), Some(&Value::Null), "{key}");
        }
        assert!(!object.contains_key("kontaktinformasjon"));
        assert_eq!(value["aarsakInnsending"], "Endring");
    }

    #[test]
    fn the_schema_check_is_seen_to_fail() {
        let good = serde_json::to_value(request()).unwrap();
        let mut bad = good.clone();
        bad["inntekt"]["endringAarsaker"][0] = json!({"aarsak": "Nyansat"});
        assert!(validate("InntektsmeldingRequest", &bad).is_err());
        let mut bad = good.clone();
        bad["kontaktInformasjon"] = json!("x");
        assert!(validate("InntektsmeldingRequest", &bad).is_err());
        let mut bad = good.clone();
        bad["agp"]["redusertLoennIAgp"]["begrunnelse"] = json!("Syk");
        assert!(validate("InntektsmeldingRequest", &bad).is_err());
        let mut bad = good;
        bad["inntekt"]["inntektsdato"] = json!("01.10.2026");
        assert!(validate("InntektsmeldingRequest", &bad).is_err());
    }

    /// Every rule in `Request::check` is seen to refuse its own case.
    #[test]
    fn navs_rules_are_checked_before_sending() {
        request().check().unwrap();
        let refused = |change: &dyn Fn(&mut Request), needle: &str| {
            let mut r = request();
            change(&mut r);
            let e = r.check().unwrap_err();
            assert!(e.contains(needle), "{needle}: {e}");
        };
        refused(&|r| r.employer_phone = "1234567".into(), "Telefonnummeret");
        refused(&|r| r.contact = Some("André".into()), "Kontaktnavnet");
        refused(
            &|r| {
                r.employer_period.as_mut().unwrap().periods =
                    vec![period("2026-10-01", "2026-10-17")]
            },
            "17 dager",
        );
        refused(
            &|r| {
                r.employer_period.as_mut().unwrap().periods =
                    vec![period("2026-10-02", "2026-10-01")]
            },
            "slutter før",
        );
        refused(
            &|r| {
                r.employer_period
                    .as_mut()
                    .unwrap()
                    .reduced_pay
                    .as_mut()
                    .unwrap()
                    .amount_ore = MAX_AMOUNT_ORE
            },
            "redusert lønn",
        );
        refused(
            &|r| r.income.as_mut().unwrap().amount_ore = MAX_AMOUNT_ORE,
            "Månedsinntekten",
        );
        refused(
            &|r| r.refund.as_mut().unwrap().monthly_ore = 4_666_668,
            "høyere enn",
        );
        refused(
            &|r| r.refund.as_mut().unwrap().changes[0].from = d("2026-09-30"),
            "før inntektsdatoen",
        );
        // Without an income block there is nothing to compare the refund with.
        let mut r = request();
        r.income = None;
        r.refund.as_mut().unwrap().monthly_ore = 9_000_000;
        r.check().unwrap();
    }

    fn forespoersel() -> Value {
        json!({
            "loepenr": 7,
            "navReferanseId": "6f1d2c1e-6b0f-4d1e-9a51-2f6a0e1f9b11",
            "orgnr": "315587336",
            "fnr": "12898099868",
            "status": "AKTIV",
            "sykmeldingsperioder": [{"fom": "2026-10-05", "tom": "2026-10-31"}],
            "egenmeldingsperioder": [{"fom": "2026-10-01", "tom": "2026-10-02"}],
            "inntektsdato": "2026-10-01",
            "arbeidsgiverperiodePaakrevd": true,
            "inntektPaakrevd": true,
            // The shape Nav's test environment sent on 2026-12-16, not the
            // schema's: no offset, microseconds.
            "opprettetTid": "2026-11-02T09:15:00.536710"
        })
    }

    #[test]
    fn navs_answers_parse() {
        // Nav's schema says `date-time` (RFC 3339, offset required) and
        // refuses Nav's own answer; the rest of the shape is checked
        // with an offset added.
        let real = forespoersel();
        let refused = validate("ForespoerselResponse", &real).unwrap_err();
        assert!(refused.contains("opprettetTid"), "{refused}");
        let mut with_offset = real;
        with_offset["opprettetTid"] = json!("2026-11-02T09:15:00.536710+01:00");
        validate("ForespoerselResponse", &with_offset).unwrap();
        let f: Forespoersel = serde_json::from_value(forespoersel()).unwrap();
        assert_eq!(f.status, ForespoerselStatus::Active);
        // The schema's own form is read too, should Nav start sending it.
        serde_json::from_value::<Forespoersel>(with_offset).unwrap();
        assert_eq!(f.sick_leave_periods[0].to, d("2026-10-31"));

        let nav = json!({
            "inntektPerMaaned": {"2026-07": 45000.0, "2026-08": null},
            "gjennomsnittAvMaaneder": 15000.0
        });
        validate("InntektMedGjennomsnittResponse", &nav).unwrap();
        let n: NavIncome = serde_json::from_value(nav).unwrap();
        assert_eq!(n.per_month["2026-07"], Some(4_500_000));
        assert_eq!(n.per_month["2026-08"], None);
        assert_eq!(n.average_ore, Some(1_500_000));

        let receipt = json!({"innsendingId": "0b7c4e8a-1f0e-4c3e-8b2a-9d6c5e4f3a21"});
        validate("InnsendingResponse", &receipt).unwrap();
        serde_json::from_value::<Receipt>(receipt).unwrap();

        // The parts of InntektsmeldingResponse regnmed reads.
        let status = json!({
            "id": "0b7c4e8a-1f0e-4c3e-8b2a-9d6c5e4f3a21",
            "navReferanseId": "6f1d2c1e-6b0f-4d1e-9a51-2f6a0e1f9b11",
            "status": "FEILET",
            "valideringsfeil": {"feilkode": "INNTEKT_AVVIKER_FRA_A_ORDNINGEN", "feilmelding": null}
        });
        let s: SubmissionStatus = serde_json::from_value(status).unwrap();
        assert_eq!(s.status, Outcome::Failed);
        assert_eq!(s.error.unwrap().code, "INNTEKT_AVVIKER_FRA_A_ORDNINGEN");
    }

    #[test]
    fn kroner_on_the_wire_are_the_exact_ore() {
        for ore in [
            0,
            1,
            7,
            10,
            99,
            100,
            12_345,
            4_666_667,
            99_999_999,
            -250,
            12_345_678_901,
        ] {
            let wire = serde_json::to_string(&kroner::to_f64(ore)).unwrap();
            let abs = ore.unsigned_abs();
            let sign = if ore < 0 { "-" } else { "" };
            let exact = format!("{sign}{}.{:02}", abs / 100, abs % 100);
            // serde_json prints 1.0 for 1.00 and 0.1 for 0.10: compare
            // without trailing zeros.
            let exact = exact.trim_end_matches('0').trim_end_matches('.');
            assert_eq!(wire.trim_end_matches(".0"), exact, "{ore}");
            assert_eq!(kroner::from_f64(kroner::to_f64(ore)), ore);
        }
    }

    #[tokio::test]
    async fn the_client_sends_the_unit_and_the_token_and_reads_navs_answers() {
        use axum::http::{HeaderMap, StatusCode};
        use axum::routing::post;
        use axum::{Json, Router};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route(
                "/token",
                post(|| async { Json(json!({"access_token": "sysuser-token", "expires_in": 120})) }),
            )
            .route(
                "/v1/forespoersler",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers["authorization"], "Bearer sysuser-token");
                    assert_eq!(body, json!({"orgnr": "315587336"}));
                    Json(json!([forespoersel()]))
                }),
            )
            .route(
                "/v1/inntektsmelding",
                post(|Json(body): Json<Value>| async move {
                    if body["aarsakInnsending"] == "Endring" {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"feilkode": "UGYLDIG", "feilmelding": "Forespørselen er ikke besvart"})),
                        );
                    }
                    (StatusCode::CREATED, Json(json!({"innsendingId": "abc"})))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let (config, _) = crate::maskinporten::tests::test_config(&format!("{base}/token"));
        let provider = crate::maskinporten::TokenProvider::new(config);
        let tokens = provider.own();
        let client = SickPayClient::new(format!("{base}/"));
        let list = client
            .forespoersler(&tokens, "311032240", "315587336")
            .await
            .unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].request.income_required);
        assert_eq!(list[0].raw["loepenr"], 7);

        let receipt = client
            .submit(&tokens, "311032240", &request())
            .await
            .unwrap();
        assert_eq!(receipt.submission_id, "abc");
        let mut correction = request();
        correction.kind = SubmissionKind::Correction;
        let err = format!(
            "{:#}",
            client
                .submit(&tokens, "311032240", &correction)
                .await
                .unwrap_err()
        );
        assert!(err.contains("400") && err.contains("ikke besvart"), "{err}");

        // An answer that does not parse is never quoted: it may carry a
        // fødselsnummer and sick-leave periods.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let odd = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/v1/forespoersler",
            post(|| async { Json(json!([{"fnr": 12898099868_u64, "status": "AKTIV"}])) }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let err = format!(
            "{:#}",
            SickPayClient::new(odd)
                .forespoersler(&tokens, "311032240", "315587336")
                .await
                .unwrap_err()
        );
        assert!(
            err.contains("did not parse") && !err.contains("12898099868"),
            "{err}"
        );
    }
}
