//! Brønnøysundregistrene: Enhetsregisteret lookups (open API, no auth).
//!
//! `https://data.brreg.no/enhetsregisteret/api/enheter/{orgnr}` — the
//! base URL is configurable (BRREG_API_URL) so tests run against a local
//! mock and an outage can be pointed at a mirror.

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct BrregEntity {
    #[serde(rename = "organisasjonsnummer")]
    pub organization_number: String,
    #[serde(rename = "navn")]
    pub name: String,
    #[serde(default)]
    pub organisasjonsform: Option<Code>,
    #[serde(default)]
    pub naeringskode1: Option<Code>,
    #[serde(default, rename = "registrertIMvaregisteret")]
    pub registered_in_vat_register: bool,
    /// Registrert i Foretaksregisteret. Governs the "Foretaksregisteret"
    /// note on the salgsdokument (§5-1-2) — which covers more than
    /// AS/ASA: ANS/DA, NUF and næringsdrivende ENK register too, so it
    /// cannot be inferred from the organisasjonsform (#81).
    #[serde(default, rename = "registrertIForetaksregisteret")]
    pub registrert_i_foretaksregisteret: bool,
    /// The DATE the entity entered each register. The flags alone are not
    /// enough: registreringsstatus is dated master data (#81), and a
    /// company that registered for mva in 2019 must not have the "MVA"
    /// note on documents dated before that.
    #[serde(default, rename = "registreringsdatoMerverdiavgiftsregisteret")]
    pub mva_registration_date: Option<String>,
    /// The only VAT date BRREG's test register carries. A separate field and
    /// not a serde alias: live BRREG sends both, and an alias would then fail.
    #[serde(
        default,
        rename = "registreringsdatoMerverdiavgiftsregisteretEnhetsregisteret"
    )]
    pub mva_registration_date_in_er: Option<String>,
    #[serde(default, rename = "registreringsdatoForetaksregisteret")]
    pub foretaksregisteret_registration_date: Option<String>,
    #[serde(default)]
    pub forretningsadresse: Option<Address>,
    /// Registered contact address — a better default for `company.email`
    /// than an empty field the user has to discover.
    #[serde(default)]
    pub epostadresse: Option<String>,
    #[serde(default, rename = "kapital")]
    pub capital: Option<Capital>,
    #[serde(default)]
    pub konkurs: bool,
    /// Voluntary liquidation, and the compulsory kind. Neither is
    /// bankruptcy, so the konkurs check misses both — but an entity being
    /// wound up is not a going concern to onboard.
    #[serde(default, rename = "underAvvikling")]
    pub under_avvikling: bool,
    #[serde(default, rename = "underTvangsavviklingEllerTvangsopplosning")]
    pub under_tvangsavvikling: bool,
    #[serde(default)]
    #[serde(rename = "slettedato")]
    pub deleted_date: Option<String>,
}

/// Registered share capital. Only meaningful for AS/ASA.
#[derive(Debug, Deserialize)]
pub struct Capital {
    #[serde(default)]
    #[serde(rename = "belop")]
    pub amount: Option<serde_json::Number>,
    #[serde(default, rename = "antallAksjer")]
    pub share_count: Option<i64>,
    #[serde(default)]
    #[serde(rename = "valuta")]
    pub currency: Option<String>,
}

impl Capital {
    /// Aksjekapital in øre. The registry sends a JSON number; it is
    /// stringified and parsed DECIMALLY (the same parser the valutakurs
    /// uses) so no float ever touches money.
    pub fn amount_ore(&self) -> Option<i64> {
        // Capital in another currency is not comparable to the ledger's
        // øre, so it is not converted — better absent than wrong.
        if self.currency.as_deref().is_some_and(|v| v != "NOK") {
            return None;
        }
        let raw = self.amount.as_ref()?.to_string();
        regnmed_core::currency::parse_rate(&raw).map(|micro| micro / 10_000)
    }
}

/// Enhetsregisterets adresseform: `adresse` is an array of street
/// lines, with postnummer/poststed alongside.
#[derive(Debug, Deserialize)]
pub struct Address {
    #[serde(default, rename = "adresse")]
    pub address: Vec<String>,
    #[serde(default, rename = "postnummer")]
    pub postal_code: Option<String>,
    #[serde(default, rename = "poststed")]
    pub postal_city: Option<String>,
}

impl Address {
    /// One line, in the shape the rest of regnmed stores addresses in
    /// ("Storgata 1, 0155 Oslo") — the form `regnmed_db::ehf` knows how
    /// to split again for EHF.
    pub fn one_line(&self) -> Option<String> {
        let gate = self
            .address
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let sted = match (&self.postal_code, &self.postal_city) {
            (Some(number), Some(sted)) => format!("{} {}", number.trim(), sted.trim()),
            (None, Some(sted)) => sted.trim().to_string(),
            (Some(number), None) => number.trim().to_string(),
            (None, None) => String::new(),
        };
        match (gate.is_empty(), sted.is_empty()) {
            (true, true) => None,
            (false, true) => Some(gate),
            (true, false) => Some(sted),
            (false, false) => Some(format!("{gate}, {sted}")),
        }
    }
}

/// A code from Enhetsregisteret. The field names here mirror BRREG's
/// own JSON, which is Norwegian — so they carry `serde(rename)` rather
/// than Norwegian identifiers. An external schema is not ours to
/// translate, but it is not a reason to name our fields after it.
#[derive(Debug, Deserialize)]
pub struct Code {
    #[serde(rename = "kode")]
    pub code: String,
    #[serde(default, rename = "beskrivelse")]
    pub description: String,
}

impl BrregEntity {
    /// The registered NACE code, or None when BRREG has none. BRREG
    /// fills the gap with the placeholder "00.000 Uoppgitt", which is not
    /// a næringskode and must not reach the preview or `company`.
    pub fn naeringskode(&self) -> Option<&Code> {
        self.naeringskode1.as_ref().filter(|k| k.code != "00.000")
    }

    /// The registration history as dated observations
    /// `(fra og med, mva-registrert, foretaksregistrert)`, oldest first.
    ///
    /// The two registers have INDEPENDENT dates — Equinor entered
    /// Foretaksregisteret in 1988 and Merverdiavgiftsregisteret in 1989 —
    /// so a single row cannot express both. One row per change lets a
    /// document dated in between carry exactly the påtegninger that
    /// applied then (#81).
    ///
    /// `i_dag` is the fallback for a register the entity is in but has no
    /// date for, and for the "registered in neither" record.
    pub fn registration_timeline(&self, i_dag: NaiveDate) -> Vec<(NaiveDate, bool, bool)> {
        fn date(raw: &Option<String>) -> Option<NaiveDate> {
            NaiveDate::parse_from_str(raw.as_deref()?.trim(), "%Y-%m-%d").ok()
        }
        let mut events: Vec<(NaiveDate, bool)> = Vec::new();
        if self.registered_in_vat_register {
            let registered = date(&self.mva_registration_date)
                .or_else(|| date(&self.mva_registration_date_in_er));
            events.push((registered.unwrap_or(i_dag), true));
        }
        if self.registrert_i_foretaksregisteret {
            events.push((
                date(&self.foretaksregisteret_registration_date).unwrap_or(i_dag),
                false,
            ));
        }
        if events.is_empty() {
            // Registered in neither: still recorded, so the absence of a
            // påtegning is an observation rather than a missing row.
            return vec![(i_dag, false, false)];
        }
        events.sort_by_key(|(d, _)| *d);
        let (mut vat, mut foretak) = (false, false);
        let mut rader: Vec<(NaiveDate, bool, bool)> = Vec::new();
        for (d, is_vat) in events {
            if is_vat {
                vat = true;
            } else {
                foretak = true;
            }
            match rader.last_mut() {
                // Both registers on the same day collapse into one row.
                Some(last) if last.0 == d => *last = (d, vat, foretak),
                _ => rader.push((d, vat, foretak)),
            }
        }
        rader
    }
}

pub struct BrregClient {
    base_url: String,
    http: reqwest::Client,
}

impl BrregClient {
    pub fn from_env() -> Self {
        Self {
            base_url: std::env::var("BRREG_API_URL")
                .unwrap_or_else(|_| "https://data.brreg.no/enhetsregisteret/api".into()),
            http: crate::http(),
        }
    }

    /// Entities whose name matches, best first — the trip form's "type a
    /// company, get its address". Enhetsregisteret leaves `_embedded` out
    /// when nothing matches.
    pub async fn search_by_name(&self, name: &str, size: u8) -> Result<Vec<BrregEntity>> {
        let response = self
            .http
            .get(format!("{}/enheter", self.base_url.trim_end_matches('/')))
            .query(&[("navn", name), ("size", &size.to_string())])
            .header("accept", "application/json")
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .await
            .context("Enhetsregisteret unreachable")?;
        if !response.status().is_success() {
            bail!("Enhetsregisteret returned {}", response.status());
        }
        parse_search(&response.text().await?)
    }

    /// The legal entity's open business units (underenheter), where its
    /// employees can work. shortcut: first 100 only, page when a customer
    /// has more; the form still accepts a typed number.
    pub async fn business_units(&self, parent: &str) -> Result<Vec<BusinessUnit>> {
        let response = self
            .http
            .get(format!(
                "{}/underenheter",
                self.base_url.trim_end_matches('/')
            ))
            .query(&[("overordnetEnhet", parent), ("size", "100")])
            .header("accept", "application/json")
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .await
            .context("Enhetsregisteret unreachable")?;
        if !response.status().is_success() {
            bail!("Enhetsregisteret returned {}", response.status());
        }
        parse_business_units(&response.text().await?)
    }

    /// Looks up an entity; `Ok(None)` when the orgnr is unknown to the
    /// register.
    pub async fn entity(&self, orgnumber: &str) -> Result<Option<BrregEntity>> {
        let url = format!(
            "{}/enheter/{orgnumber}",
            self.base_url.trim_end_matches('/')
        );
        let response = self
            .http
            .get(&url)
            .header("accept", "application/json")
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .context("Enhetsregisteret unreachable")?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            bail!("Enhetsregisteret returned {}", response.status());
        }
        Ok(Some(
            response
                .json()
                .await
                .context("parsing Enhetsregisteret response")?,
        ))
    }

    /// The birth dates of an enkeltpersonforetak's innehaver (rolle INNH)
    /// in Enhetsregisteret's role register: the register carries the date,
    /// never the fødselsnummer. Empty when it names none.
    pub async fn owner_birth_dates(&self, orgnumber: &str) -> Result<Vec<NaiveDate>> {
        let response = self
            .http
            .get(format!(
                "{}/enheter/{orgnumber}/roller",
                self.base_url.trim_end_matches('/')
            ))
            .header("accept", "application/json")
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .context("Enhetsregisteret unreachable")?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !response.status().is_success() {
            bail!("Enhetsregisteret returned {}", response.status());
        }
        parse_owner_birth_dates(&response.text().await?)
    }
}

fn parse_owner_birth_dates(body: &str) -> Result<Vec<NaiveDate>> {
    let roles: serde_json::Value =
        serde_json::from_str(body).context("parsing Enhetsregisteret's roles")?;
    Ok(roles["rollegrupper"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| g["roller"].as_array().into_iter().flatten())
        .filter(|r| r["type"]["kode"] == "INNH" && r["fratraadt"] != true)
        .filter(|r| r["person"]["erDoed"] != true)
        .filter_map(|r| r["person"]["fodselsdato"].as_str()?.parse().ok())
        .collect())
}

#[derive(Debug, Deserialize)]
pub struct BusinessUnit {
    #[serde(rename = "organisasjonsnummer")]
    pub orgnumber: String,
    #[serde(rename = "navn")]
    pub name: String,
    #[serde(rename = "beliggenhetsadresse")]
    pub location: Option<UnitLocation>,
    #[serde(default, rename = "nedleggelsesdato")]
    closed: Option<String>,
    #[serde(default, rename = "slettedato")]
    deleted: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UnitLocation {
    #[serde(rename = "kommune")]
    pub municipality: Option<String>,
}

fn parse_business_units(body: &str) -> Result<Vec<BusinessUnit>> {
    #[derive(Deserialize)]
    struct Page {
        #[serde(default, rename = "_embedded")]
        embedded: Option<Embedded>,
    }
    #[derive(Deserialize)]
    struct Embedded {
        #[serde(rename = "underenheter")]
        units: Vec<BusinessUnit>,
    }
    let page: Page = serde_json::from_str(body).context("parsing Enhetsregisteret units")?;
    let mut units = page.embedded.map(|e| e.units).unwrap_or_default();
    units.retain(|u| u.closed.is_none() && u.deleted.is_none());
    Ok(units)
}

fn parse_search(body: &str) -> Result<Vec<BrregEntity>> {
    #[derive(Deserialize)]
    struct Page {
        #[serde(default, rename = "_embedded")]
        embedded: Option<Embedded>,
    }
    #[derive(Deserialize)]
    struct Embedded {
        #[serde(rename = "enheter")]
        entities: Vec<BrregEntity>,
    }
    let page: Page = serde_json::from_str(body).context("parsing Enhetsregisteret search")?;
    Ok(page.embedded.map(|e| e.entities).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_business_units_are_not_offered() {
        let units = parse_business_units(
            r#"{"_embedded":{"underenheter":[
                {"organisasjonsnummer":"315286913","navn":"OPEN","beliggenhetsadresse":{"kommune":"MELØY"}},
                {"organisasjonsnummer":"315286921","navn":"CLOSED","nedleggelsesdato":"2025-01-01"},
                {"organisasjonsnummer":"315286930","navn":"DELETED","slettedato":"2025-01-01"}
            ]}}"#,
        )
        .unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].orgnumber, "315286913");
        assert_eq!(
            units[0].location.as_ref().unwrap().municipality.as_deref(),
            Some("MELØY")
        );
        assert!(
            parse_business_units(r#"{"page":{"totalElements":0}}"#)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_name_search_reads_hits_and_no_hits() {
        let hits = parse_search(
            r#"{"_embedded":{"enheter":[{"organisasjonsnummer":"999999999","navn":"NORDVIK",
                "forretningsadresse":{"adresse":["Sandarveien 9"],"postnummer":"3215","poststed":"SANDEFJORD"}}]},
                "page":{"totalElements":1}}"#,
        )
        .unwrap();
        assert_eq!(hits[0].name, "NORDVIK");
        assert_eq!(
            hits[0]
                .forretningsadresse
                .as_ref()
                .unwrap()
                .one_line()
                .unwrap(),
            "Sandarveien 9, 3215 SANDEFJORD"
        );
        assert!(
            parse_search(r#"{"page":{"totalElements":0}}"#)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn parses_the_registry_shape() {
        let entity: BrregEntity = serde_json::from_str(
            r#"{
                "organisasjonsnummer": "923609016",
                "navn": "EQUINOR ASA",
                "organisasjonsform": {"kode": "ASA", "beskrivelse": "Allmennaksjeselskap"},
                "naeringskode1": {"kode": "06.100", "beskrivelse": "Utvinning av råolje"},
                "registrertIMvaregisteret": true,
                "registrertIForetaksregisteret": true,
                "forretningsadresse": {
                    "land": "Norge",
                    "landkode": "NO",
                    "postnummer": "3152",
                    "poststed": "TOLVSRØD",
                    "adresse": ["Øvre Bogenvei 67"]
                },
                "konkurs": false,
                "ignored_field": 42
            }"#,
        )
        .unwrap();
        assert_eq!(entity.name, "EQUINOR ASA");
        assert_eq!(entity.organisasjonsform.unwrap().code, "ASA");
        assert!(entity.registered_in_vat_register);
        assert!(entity.registrert_i_foretaksregisteret);
        assert_eq!(
            entity.forretningsadresse.unwrap().one_line().unwrap(),
            "Øvre Bogenvei 67, 3152 TOLVSRØD"
        );
        assert!(entity.deleted_date.is_none());
    }

    #[test]
    fn the_uoppgitt_placeholder_is_no_naeringskode() {
        let unit = entity(
            r#"{"organisasjonsnummer": "1", "navn": "X",
                "naeringskode1": {"kode": "00.000", "beskrivelse": "Uoppgitt"}}"#,
        );
        assert!(unit.naeringskode().is_none());
        let unit = entity(
            r#"{"organisasjonsnummer": "1", "navn": "X",
                "naeringskode1": {"kode": "62.010", "beskrivelse": "Programmering"}}"#,
        );
        assert_eq!(unit.naeringskode().unwrap().code, "62.010");
    }

    fn entity(json: &str) -> BrregEntity {
        serde_json::from_str(json).unwrap()
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    /// The two registers have independent dates, so the timeline has one
    /// row per change — a document dated between them must carry only
    /// the påtegning that applied then (#81).
    #[test]
    fn the_registration_timeline_follows_each_register_own_date() {
        let e = entity(
            r#"{
                "organisasjonsnummer": "923609016", "navn": "EQUINOR ASA",
                "registrertIMvaregisteret": true,
                "registrertIForetaksregisteret": true,
                "registreringsdatoMerverdiavgiftsregisteret": "1989-07-01",
                "registreringsdatoForetaksregisteret": "1988-04-28"
            }"#,
        );
        let rader = e.registration_timeline(d("2026-08-07"));
        assert_eq!(
            rader,
            vec![
                (d("1988-04-28"), false, true),
                (d("1989-07-01"), true, true),
            ]
        );
    }

    /// BRREG's test register has only the second VAT date. Live BRREG has
    /// both, and there the register's own date wins.
    #[test]
    fn the_vat_date_falls_back_to_the_one_the_test_register_has() {
        let only_er = entity(
            r#"{"organisasjonsnummer": "1", "navn": "T AS",
                "registrertIMvaregisteret": true,
                "registreringsdatoMerverdiavgiftsregisteretEnhetsregisteret": "2021-03-17"}"#,
        );
        assert_eq!(
            only_er.registration_timeline(d("2026-11-22")),
            vec![(d("2021-03-17"), true, false)]
        );
        let both = entity(
            r#"{"organisasjonsnummer": "2", "navn": "L AS",
                "registrertIMvaregisteret": true,
                "registreringsdatoMerverdiavgiftsregisteret": "1989-07-01",
                "registreringsdatoMerverdiavgiftsregisteretEnhetsregisteret": "2022-09-20"}"#,
        );
        assert_eq!(
            both.registration_timeline(d("2026-11-22")),
            vec![(d("1989-07-01"), true, false)]
        );
    }

    /// Registered in both on the same day: one row, not two.
    #[test]
    fn same_day_registrations_collapse_into_one_row() {
        let e = entity(
            r#"{
                "organisasjonsnummer": "935115086", "navn": "X AS",
                "registrertIMvaregisteret": true,
                "registrertIForetaksregisteret": true,
                "registreringsdatoMerverdiavgiftsregisteret": "2025-02-26",
                "registreringsdatoForetaksregisteret": "2025-02-26"
            }"#,
        );
        assert_eq!(
            e.registration_timeline(d("2026-08-07")),
            vec![(d("2025-02-26"), true, true)]
        );
    }

    /// Registered in neither is still an OBSERVATION — the row records
    /// that we asked and the answer was no, dated today.
    #[test]
    fn no_registrations_still_yields_a_dated_record() {
        let e = entity(r#"{"organisasjonsnummer": "1", "navn": "ENK"}"#);
        assert_eq!(
            e.registration_timeline(d("2026-08-07")),
            vec![(d("2026-08-07"), false, false)]
        );
    }

    /// In a register but without a date (older records): fall back to
    /// today rather than dropping the registration.
    #[test]
    fn a_registration_without_a_date_falls_back_to_today() {
        let e = entity(
            r#"{"organisasjonsnummer": "1", "navn": "Y AS",
                "registrertIForetaksregisteret": true}"#,
        );
        assert_eq!(
            e.registration_timeline(d("2026-08-07")),
            vec![(d("2026-08-07"), false, true)]
        );
    }

    /// Aksjekapital arrives as a JSON number and must reach the ledger as
    /// integer øre without a float in between.
    #[test]
    fn share_capital_becomes_integer_ore() {
        let e = entity(
            r#"{"organisasjonsnummer": "1", "navn": "Z AS",
                "kapital": {"belop": 30000.0, "antallAksjer": 1000,
                            "type": "Aksjekapital", "valuta": "NOK"}}"#,
        );
        let k = e.capital.unwrap();
        assert_eq!(k.amount_ore(), Some(3_000_000));
        assert_eq!(k.share_count, Some(1000));
    }

    /// Capital in another currency is not comparable to the ledger's øre
    /// and is left absent rather than silently treated as kroner.
    #[test]
    fn foreign_currency_capital_is_not_converted() {
        let e = entity(
            r#"{"organisasjonsnummer": "1", "navn": "Æ AS",
                "kapital": {"belop": 25000.0, "valuta": "EUR"}}"#,
        );
        assert_eq!(e.capital.unwrap().amount_ore(), None);
    }

    /// An entity without a registered address must not become the string
    /// ", " — the salgsdokument would carry a comma where the seller's
    /// address should be.
    #[test]
    fn a_missing_address_is_none_not_an_empty_line() {
        let tom = Address {
            address: vec![String::new()],
            postal_code: None,
            postal_city: None,
        };
        assert!(tom.one_line().is_none());
        let bare_sted = Address {
            address: vec![],
            postal_code: Some("0155".into()),
            postal_city: Some("Oslo".into()),
        };
        assert_eq!(bare_sted.one_line().unwrap(), "0155 Oslo");
    }

    #[test]
    fn reads_the_innehaver_birth_date_from_the_roles() {
        // Enhetsregisteret's shape for an enkeltpersonforetak (synthetic person).
        let body = r#"{"rollegrupper":[{"type":{"kode":"INNH","beskrivelse":"Innehaver"},
            "roller":[{"type":{"kode":"INNH","beskrivelse":"Innehaver"},
            "person":{"fodselsdato":"1985-11-23","navn":{"fornavn":"Ola","etternavn":"Nordmann"},"erDoed":false},
            "fratraadt":false}]},
            {"type":{"kode":"KONT"},"roller":[{"type":{"kode":"KONT"},
            "person":{"fodselsdato":"1970-01-01","erDoed":false},"fratraadt":false}]}]}"#;
        assert_eq!(
            parse_owner_birth_dates(body).unwrap(),
            vec![NaiveDate::from_ymd_opt(1985, 11, 23).unwrap()]
        );
        assert!(
            parse_owner_birth_dates(r#"{"rollegrupper":[]}"#)
                .unwrap()
                .is_empty()
        );
    }
}
