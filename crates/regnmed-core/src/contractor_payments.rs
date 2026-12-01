//! Payments to self-employed people without a fixed place of business —
//! Skatteetaten's third-party report «Betalinger til selvstendig
//! næringsdrivende», formerly RF-1321 (docs/selvstendig.md, #363).
//!
//! One delivery is the whole income year for one payer (oppgavegiver):
//! one `oppgave` per recipient with what was paid, and a summary that
//! must agree with them. The format is JSON, the `Melding` of
//! Skatteetaten's OpenAPI 1.0.0 (vendored in docs/selvstendig/), and the
//! rendered document is validated against that schema in the tests.
//!
//! Rendered by hand like the a-melding's JSON: the document is small, its
//! order is fixed, and the bytes stored before sending must be the bytes
//! sent (the idempotency key is only safe with the same body).
//!
//! Amounts are integer øre until [`kroner`]; the schema wants whole kroner.

use crate::{nin, orgnumber};

/// How the recipient is identified: fødselsnummer (or D-nummer) for a
/// person, organisasjonsnummer for an enterprise. The schema takes
/// exactly one of the two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecipientId {
    Nin(String),
    Orgnumber(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    pub id: RecipientId,
    pub name: String,
    /// Invoiced in the income year excluding VAT, net of credit notes,
    /// øre (the field is `betaltBeloep`; skfvf. § 7-10-24 (1) says
    /// invoiced). Zero only in a correction: it withdraws a record an
    /// earlier delivery made (the rettledning's way to delete one).
    pub paid_ore: i64,
}

/// `Kontaktinformasjon`: Skatteetaten asks for it when one sender files for
/// many payers, which is what a system user does. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contact {
    pub name: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub income_year: i32,
    pub payer_orgnumber: String,
    /// `oppgavegiversLeveranseReferanse`: unique per payer, year and form.
    pub reference: String,
    /// `kildesystem`, e.g. «regnmed v0.9.1».
    pub source_system: String,
    pub contact: Contact,
    /// Empty: the payer reports that it has nothing to report
    /// (`leveransetype` `ingenoppgaver`).
    pub recipients: Vec<Recipient>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReportError {
    InvalidOrgnumber(String),
    /// A recipient's fødselsnummer that fails the check digits.
    InvalidNin {
        recipient: String,
    },
    InvalidValue {
        field: &'static str,
        value: String,
    },
    /// A net credit: such a recipient has no oppgave.
    Negative {
        recipient: String,
        ore: i64,
    },
    /// The same person or enterprise twice: one oppgave per recipient.
    Duplicate {
        recipient: String,
    },
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidOrgnumber(o) => write!(f, "«{o}» er ikke et gyldig organisasjonsnummer"),
            Self::InvalidNin { recipient } => {
                write!(f, "fødselsnummeret til «{recipient}» er ikke gyldig")
            }
            Self::InvalidValue { field, value } => {
                write!(f, "«{value}» kan ikke brukes som {field}")
            }
            Self::Negative { recipient, ore } => write!(
                f,
                "«{recipient}» har netto kreditert {ore} øre i året og skal ikke ha noen oppgave"
            ),
            Self::Duplicate { recipient } => write!(
                f,
                "«{recipient}» står to ganger: hver mottaker skal ha én oppgave"
            ),
        }
    }
}

impl std::error::Error for ReportError {}

/// Øre to whole kroner, half away from zero (50 øre rounds up). The
/// schema has no øre, and the amounts are payments that rarely are whole.
pub fn kroner(ore: i64) -> i64 {
    (ore + ore.signum() * 50) / 100
}

/// One supplier's share of one voucher on the supplier ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoucherShare<P> {
    pub voucher: uuid::Uuid,
    pub party: P,
    /// What the supplier invoiced in this voucher, VAT included: positive
    /// for an invoice, negative for a credit note.
    pub gross_ore: i64,
    /// The voucher's VAT (input VAT positive), shared by every supplier in
    /// it in proportion to their gross.
    pub voucher_vat_ore: i64,
}

/// Invoiced excluding VAT per supplier: the gross of each voucher less the
/// supplier's share of that voucher's VAT. A voucher almost always has one
/// supplier and its VAT is then exact; several share it pro rata, rounded
/// half away from zero, so their parts may differ from the whole by an øre.
pub fn invoiced_excl_vat<P: Ord + Clone>(shares: &[VoucherShare<P>]) -> Vec<(P, i64)> {
    let mut totals = std::collections::BTreeMap::<uuid::Uuid, i64>::new();
    for s in shares {
        *totals.entry(s.voucher).or_default() += s.gross_ore;
    }
    let mut out = std::collections::BTreeMap::<P, i64>::new();
    for s in shares {
        let total = totals[&s.voucher];
        let vat = if total == 0 {
            0
        } else {
            let n = s.voucher_vat_ore as i128 * s.gross_ore as i128;
            let d = total as i128;
            // Half away from zero.
            ((2 * n + n.signum() * d.abs()) / (2 * d)) as i64
        };
        *out.entry(s.party.clone()).or_default() += s.gross_ore - vat;
    }
    out.into_iter().collect()
}

/// The `Melding` document, ready to send or to file by hand.
pub fn render(d: &Delivery) -> Result<String, ReportError> {
    if !orgnumber::is_valid(&d.payer_orgnumber) {
        return Err(ReportError::InvalidOrgnumber(d.payer_orgnumber.clone()));
    }
    if !(1000..=9999).contains(&d.income_year) {
        return Err(ReportError::InvalidValue {
            field: "inntektsår",
            value: d.income_year.to_string(),
        });
    }
    let bounded = |field: &'static str, value: &str, min: usize, max: usize| {
        let n = value.chars().count();
        if n < min || n > max {
            return Err(ReportError::InvalidValue {
                field,
                value: value.to_string(),
            });
        }
        Ok(())
    };
    bounded("leveransereferanse", &d.reference, 1, 100)?;
    bounded("kildesystem", &d.source_system, 1, 100)?;

    let mut out = String::from("{\"leveranse\":{");
    field(&mut out, "kildesystem", &d.source_system);
    out.push_str(&format!(",\"inntektsaar\":{}", d.income_year));
    out.push(',');
    field(&mut out, "oppgavegiversLeveranseReferanse", &d.reference);
    out.push_str(",\"oppgavegiver\":{");
    field(&mut out, "organisasjonsnummer", &d.payer_orgnumber);
    let c = &d.contact;
    let contact: Vec<(&str, &str, usize)> = [
        ("navn", &c.name, 200),
        ("telefonnummer", &c.phone, 20),
        ("varselEpostadresse", &c.email, 254),
    ]
    .into_iter()
    .filter_map(|(k, v, max)| v.as_deref().filter(|v| !v.is_empty()).map(|v| (k, v, max)))
    .collect();
    if !contact.is_empty() {
        out.push_str(",\"kontaktinformasjon\":{");
        for (i, (k, v, max)) in contact.iter().enumerate() {
            bounded("kontaktinformasjon", v, 1, *max)?;
            if i > 0 {
                out.push(',');
            }
            field(&mut out, k, v);
        }
        out.push('}');
    }
    out.push_str("},");
    let kind = if d.recipients.is_empty() {
        "ingenoppgaver"
    } else {
        "ordinaer"
    };
    field(&mut out, "leveransetype", kind);

    let mut seen: Vec<&RecipientId> = Vec::new();
    let mut sum = 0i64;
    if !d.recipients.is_empty() {
        out.push_str(",\"oppgave\":[");
        for (i, r) in d.recipients.iter().enumerate() {
            if r.paid_ore < 0 {
                return Err(ReportError::Negative {
                    recipient: r.name.clone(),
                    ore: r.paid_ore,
                });
            }
            if seen.contains(&&r.id) {
                return Err(ReportError::Duplicate {
                    recipient: r.name.clone(),
                });
            }
            seen.push(&r.id);
            bounded("navn", &r.name, 1, 200)?;
            let amount = kroner(r.paid_ore);
            sum += amount;
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"oppgaveeier\":{");
            match &r.id {
                RecipientId::Nin(n) => {
                    if !nin::is_valid(n) {
                        return Err(ReportError::InvalidNin {
                            recipient: r.name.clone(),
                        });
                    }
                    field(&mut out, "foedselsnummer", n);
                }
                RecipientId::Orgnumber(o) => {
                    if !orgnumber::is_valid(o) {
                        return Err(ReportError::InvalidOrgnumber(o.clone()));
                    }
                    field(&mut out, "organisasjonsnummer", o);
                }
            }
            out.push(',');
            field(&mut out, "navn", &r.name);
            out.push_str(&format!("}},\"betaltBeloep\":{amount}}}"));
        }
        out.push(']');
    }
    if sum > 999_999_999_999 {
        return Err(ReportError::InvalidValue {
            field: "sumBetaltBeloep",
            value: sum.to_string(),
        });
    }
    out.push_str(&format!(
        ",\"oppgaveoppsummering\":{{\"antallOppgaver\":{},\"sumBetaltBeloep\":{sum}}}}}}}",
        d.recipients.len()
    ));
    Ok(out)
}

fn field(out: &mut String, key: &str, value: &str) {
    out.push('"');
    out.push_str(key);
    out.push_str("\":\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

// --- The recipient's copy ----------------------------------------------------

/// What one recipient's copy says (skatteforvaltningsloven § 7-14 (3)):
/// every field is read from the stored delivery, never recomputed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyInput {
    pub payer_name: String,
    pub payer_orgnumber: String,
    pub payer_address: Option<String>,
    pub income_year: i32,
    pub recipient_name: String,
    /// The identifier as reported. A fødselsnummer is printed in full: it
    /// is what the recipient is checking, and this copy goes to them alone.
    pub recipient_id: RecipientId,
    /// `betaltBeloep` as delivered, whole kroner. 0 is a withdrawal.
    pub amount_kr: i64,
}

/// The copy as PDF, like the payslip: deterministic, nothing stored.
pub fn render_copy(c: &CopyInput) -> Vec<u8> {
    use crate::pdf::{Font, Pdf};
    const MARGIN: f32 = 50.0;
    const RIGHT: f32 = 545.0;
    let mut pdf = Pdf::new();

    pdf.text(MARGIN, 60.0, 13.0, Font::Bold, &c.payer_name);
    let mut y = 76.0;
    if let Some(address) = &c.payer_address {
        pdf.text(MARGIN, y, 9.0, Font::Regular, address);
        y += 12.0;
    }
    pdf.text(
        MARGIN,
        y,
        9.0,
        Font::Regular,
        &format!("Org.nr {}", c.payer_orgnumber),
    );
    pdf.text_right(RIGHT, 60.0, 16.0, Font::Bold, "ÅRSOPPGAVE");
    pdf.text_right(
        RIGHT,
        82.0,
        9.0,
        Font::Regular,
        &format!("Inntektsåret {}", c.income_year),
    );

    pdf.text(MARGIN, 130.0, 8.0, Font::Bold, "MOTTAKER");
    pdf.text(MARGIN, 144.0, 11.0, Font::Regular, &c.recipient_name);
    let id = match &c.recipient_id {
        RecipientId::Orgnumber(o) => format!("Org.nr {o}"),
        // A D-nummer adds 4 to the first digit.
        RecipientId::Nin(n) if n.starts_with(['4', '5', '6', '7']) => format!("D-nummer {n}"),
        RecipientId::Nin(n) => format!("Fødselsnummer {n}"),
    };
    pdf.text(MARGIN, 158.0, 9.0, Font::Regular, &id);

    let mut ly = 210.0;
    pdf.text(
        MARGIN,
        ly,
        11.0,
        Font::Bold,
        "Betalinger til selvstendig næringsdrivende",
    );
    ly += 8.0;
    pdf.rule(MARGIN, RIGHT, ly, 0.7);
    ly += 18.0;
    pdf.text(
        MARGIN,
        ly,
        10.0,
        Font::Regular,
        &format!("Fakturert i {} eksklusive merverdiavgift", c.income_year),
    );
    let amount = crate::payslip::kr(c.amount_kr * 100);
    let amount = amount.trim_end_matches(",00");
    pdf.text_right(RIGHT, ly, 10.0, Font::Bold, &format!("{amount} kr"));
    ly += 30.0;

    // No payer name inside the sentences: a long one would run off the page.
    let mut lines = vec![
        "Dette er kopien av det oppdragsgiveren over har rapportert om deg.".to_string(),
        "Det samme er sendt Skatteetaten (skatteforvaltningsloven § 7-14 tredje ledd).".to_string(),
    ];
    if c.amount_kr == 0 {
        lines.push(String::new());
        lines.push(
            "Beløpet 0 kr trekker tilbake en oppgave som er rapportert om deg tidligere"
                .to_string(),
        );
        lines.push(format!("for inntektsåret {}.", c.income_year));
    }
    lines.push(String::new());
    lines.push("Er noe feil, ta kontakt med oppdragsgiveren.".to_string());
    for l in &lines {
        pdf.text(MARGIN, ly, 9.0, Font::Regular, l);
        ly += 13.0;
    }
    pdf.finish()
}

/// One deviation (`avvik`) in Skatteetaten's feedback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Deviation {
    pub code: String,
    pub text: String,
    /// `veiledning`: what to do about it.
    pub guidance: String,
    /// `alvorlighetsgrad`: `avvist` or a warning.
    pub severity: String,
}

/// A record (`oppgave`) Skatteetaten rejected or warned about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordDeviations {
    pub name: String,
    /// `oppgaveeier/identifikator`: an orgnr or a fødselsnummer.
    pub id: String,
    pub deviations: Vec<Deviation>,
}

/// The deviation list of a feedback document (`tilbakemelding`, the XML
/// next to the PDF in Dialogporten).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Feedback {
    /// `leveransestatus`, e.g. `godkjent` or `avvist`.
    pub status: String,
    /// `leveranseavvik`: about the delivery as a whole.
    pub delivery: Vec<Deviation>,
    pub rejected: Vec<RecordDeviations>,
    pub warned: Vec<RecordDeviations>,
}

/// Reads the deviation list out of Skatteetaten's feedback XML
/// (`leveransetilbakemelding:v2`). Only what a person must act on is
/// kept; `verdiavvik` is left out, since it can repeat a fødselsnummer.
pub fn parse_feedback(xml: &str) -> Result<Feedback, String> {
    use quick_xml::Reader;
    use quick_xml::events::Event;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut path: Vec<String> = Vec::new();
    let mut feedback = Feedback::default();
    let mut deviation = Deviation::default();
    let mut record = RecordDeviations::default();
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(start) => {
                let local = String::from_utf8_lossy(start.local_name().as_ref()).into_owned();
                match local.as_str() {
                    "avvik" => deviation = Deviation::default(),
                    "oppgave" => record = RecordDeviations::default(),
                    _ => {}
                }
                path.push(local);
            }
            Event::Text(text) => {
                let value = text.unescape().map_err(|e| e.to_string())?.into_owned();
                let parent = path.len().checked_sub(2).map(|i| path[i].as_str());
                match (parent, path.last().map(String::as_str)) {
                    (Some("leveranseoppsummering"), Some("leveransestatus")) => {
                        feedback.status = value
                    }
                    (Some("avvik"), Some("avvikskode")) => deviation.code = value,
                    (Some("avvik"), Some("avvikstekst")) => deviation.text = value,
                    (Some("avvik"), Some("veiledning")) => deviation.guidance = value,
                    (Some("avvik"), Some("alvorlighetsgrad")) => deviation.severity = value,
                    (Some("oppgaveeier"), Some("identifikator")) => record.id = value,
                    (Some("oppgaveeier"), Some("navn")) => record.name = value,
                    _ => {}
                }
            }
            Event::End(_) => {
                let local = path.pop().unwrap_or_default();
                let parent = path.last().map(String::as_str);
                match (local.as_str(), parent) {
                    ("avvik", Some("leveranseavvik")) => {
                        feedback.delivery.push(std::mem::take(&mut deviation))
                    }
                    ("avvik", Some("oppgave")) => {
                        record.deviations.push(std::mem::take(&mut deviation))
                    }
                    ("oppgave", Some("avvisteOppgaver")) => {
                        feedback.rejected.push(std::mem::take(&mut record))
                    }
                    ("oppgave", Some("oppgaverMedVarsel")) => {
                        feedback.warned.push(std::mem::take(&mut record))
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if feedback.status.is_empty() {
        return Err("ikke en tilbakemelding fra Skatteetaten (mangler leveransestatus)".into());
    }
    Ok(feedback)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = include_str!(
        "../../../docs/selvstendig/innrapportering-betalinger-naeringsdrivende-api-1.0.0.json"
    );

    /// Validates against Skatteetaten's published schema (`Melding` in the
    /// vendored OpenAPI 1.0.0) with a real JSON Schema validator.
    fn validate(json: &str) -> Result<serde_json::Value, String> {
        let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut schemas = boon::Schemas::new();
        let mut compiler = boon::Compiler::new();
        // OpenAPI 3.0's schema objects are draft-4 JSON Schema.
        compiler.set_default_draft(boon::Draft::V4);
        compiler
            .add_resource("urn:ske", serde_json::from_str(SCHEMA).unwrap())
            .unwrap();
        let id = compiler
            .compile("urn:ske#/components/schemas/Melding", &mut schemas)
            .unwrap();
        schemas.validate(&value, id).map_err(|e| format!("{e:#}"))?;
        Ok(value)
    }

    fn delivery() -> Delivery {
        Delivery {
            income_year: 2026,
            payer_orgnumber: "311032240".into(),
            reference: "0193b2a4-7c1e-7d3a-9e2f-3b1c5d7e9f01".into(),
            source_system: "regnmed test".into(),
            contact: Contact {
                name: Some("Kari \"Regnskap\" Nordmann".into()),
                phone: None,
                email: Some("post@example.no".into()),
            },
            recipients: vec![
                Recipient {
                    // Skatteetaten's own synthetic test number.
                    id: RecipientId::Nin("26829398612".into()),
                    name: "Ola Snekker".into(),
                    paid_ore: 7_500_049,
                },
                Recipient {
                    id: RecipientId::Orgnumber("974760673".into()),
                    name: "Bedriften A/S".into(),
                    paid_ore: 250_050,
                },
            ],
        }
    }

    #[test]
    fn the_report_is_valid_against_skatteetatens_schema() {
        let v = validate(&render(&delivery()).unwrap()).unwrap();
        let l = &v["leveranse"];
        assert_eq!(l["leveransetype"], "ordinaer");
        assert_eq!(
            l["oppgave"][0]["oppgaveeier"]["foedselsnummer"],
            "26829398612"
        );
        assert_eq!(l["oppgave"][0]["betaltBeloep"], 75_000);
        assert_eq!(
            l["oppgave"][1]["oppgaveeier"]["organisasjonsnummer"],
            "974760673"
        );
        assert_eq!(l["oppgave"][1]["betaltBeloep"], 2_501);
        // The summary is the sum of what is reported, after rounding.
        assert_eq!(
            l["oppgaveoppsummering"],
            serde_json::json!({"antallOppgaver": 2, "sumBetaltBeloep": 77_501})
        );
        assert_eq!(
            l["oppgavegiver"]["kontaktinformasjon"]["navn"],
            "Kari \"Regnskap\" Nordmann"
        );
    }

    #[test]
    fn nothing_paid_is_a_nil_report_valid_against_the_schema() {
        let mut d = delivery();
        d.recipients.clear();
        d.contact = Contact::default();
        let v = validate(&render(&d).unwrap()).unwrap();
        assert_eq!(v["leveranse"]["leveransetype"], "ingenoppgaver");
        assert!(v["leveranse"].get("oppgave").is_none());
        assert!(
            v["leveranse"]["oppgavegiver"]
                .get("kontaktinformasjon")
                .is_none()
        );
        assert_eq!(v["leveranse"]["oppgaveoppsummering"]["antallOppgaver"], 0);
    }

    /// The validator is not a rubber stamp: the schema's own constraints
    /// reject what Skatteetaten would.
    #[test]
    fn the_schema_check_rejects_what_skatteetaten_would() {
        let ok = render(&delivery()).unwrap();
        for (from, to) in [
            ("\"ordinaer\"", "\"vanlig\""),
            ("\"betaltBeloep\":75000", "\"betaltBeloep\":-1"),
            (
                "\"foedselsnummer\":\"26829398612\"",
                "\"foedselsnummer\":\"26829398612\",\"organisasjonsnummer\":\"974760673\"",
            ),
            ("\"inntektsaar\":2026,", ""),
        ] {
            assert!(ok.contains(from), "{from}");
            assert!(validate(&ok.replacen(from, to, 1)).is_err(), "{to}");
        }
    }

    #[test]
    fn what_the_schema_or_skatteetaten_would_refuse_is_refused_here() {
        let mut d = delivery();
        d.recipients[0].id = RecipientId::Nin("26829398613".into());
        assert_eq!(
            render(&d),
            Err(ReportError::InvalidNin {
                recipient: "Ola Snekker".into()
            })
        );
        let mut d = delivery();
        d.recipients[1].paid_ore = -1;
        assert!(matches!(render(&d), Err(ReportError::Negative { .. })));
        // Zero withdraws an earlier record, and the schema allows it.
        d.recipients[1].paid_ore = 0;
        validate(&render(&d).unwrap()).unwrap();
        let mut d = delivery();
        d.recipients[1].id = d.recipients[0].id.clone();
        assert!(matches!(render(&d), Err(ReportError::Duplicate { .. })));
        let mut d = delivery();
        d.payer_orgnumber = "311032241".into();
        assert!(matches!(render(&d), Err(ReportError::InvalidOrgnumber(_))));
        let mut d = delivery();
        d.recipients[0].name = "x".repeat(201);
        assert!(matches!(render(&d), Err(ReportError::InvalidValue { .. })));
    }

    #[test]
    fn vat_comes_off_each_voucher_and_credit_notes_net() {
        let v = |n: u128| uuid::Uuid::from_u128(n);
        let share = |voucher, party: &'static str, gross, vat| VoucherShare {
            voucher: v(voucher),
            party,
            gross_ore: gross,
            voucher_vat_ore: vat,
        };
        let rows = [
            // 10 000 + 25 % VAT.
            share(1, "snekker", 1_250_000, 250_000),
            // A supplier outside the VAT register: nothing to take off.
            share(2, "maler", 400_000, 0),
            // Credit note for 2 000 + VAT.
            share(3, "snekker", -250_000, -50_000),
            // Two suppliers in one voucher share its VAT pro rata.
            share(4, "maler", 100, 10),
            share(4, "rorlegger", 200, 10),
        ];
        assert_eq!(
            invoiced_excl_vat(&rows),
            vec![("maler", 400_097), ("rorlegger", 193), ("snekker", 800_000)]
        );
    }

    #[test]
    fn kroner_round_half_away_from_zero() {
        assert_eq!(kroner(149), 1);
        assert_eq!(kroner(150), 2);
        assert_eq!(kroner(100), 1);
        assert_eq!(kroner(49), 0);
        assert_eq!(kroner(-150), -2);
    }

    fn copy(id: RecipientId, amount_kr: i64) -> CopyInput {
        CopyInput {
            payer_name: "Oppdrag AS".into(),
            payer_orgnumber: "923609016".into(),
            payer_address: Some("Storgata 1, 0155 OSLO".into()),
            income_year: 2026,
            recipient_name: "Ola Snekker".into(),
            recipient_id: id,
            amount_kr,
        }
    }

    fn pdf_text(c: &CopyInput) -> String {
        String::from_utf8_lossy(&render_copy(c)).to_string()
    }

    /// § 7-14 (3): payer, recipient, year, the amount and that the same
    /// went to Skatteetaten.
    #[test]
    fn the_copy_says_what_was_reported_and_to_whom() {
        let c = copy(RecipientId::Nin("26829398612".into()), 12_001);
        let bytes = render_copy(&c);
        assert!(bytes.starts_with(b"%PDF-1.4") && bytes.ends_with(b"%%EOF\n"));
        assert_eq!(bytes, render_copy(&c), "deterministic");
        let text = pdf_text(&c);
        for needle in [
            "Oppdrag AS",
            "923609016",
            "Ola Snekker",
            "Inntekts",
            "2026",
            "12 001 kr",
            "26829398612",
            "sendt Skatteetaten",
            "7-14",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        assert!(!text.contains("trekker tilbake"), "{text}");
        let org = pdf_text(&copy(RecipientId::Orgnumber("974760673".into()), 5));
        assert!(org.contains("Org.nr 974760673") && !org.contains("dselsnummer"));
        let d = pdf_text(&copy(RecipientId::Nin("41018012345".into()), 5));
        assert!(d.contains("D-nummer 41018012345"), "{d}");
    }

    #[test]
    fn a_withdrawn_record_says_so() {
        let text = pdf_text(&copy(RecipientId::Orgnumber("974760673".into()), 0));
        assert!(
            text.contains("0 kr") && text.contains("trekker tilbake"),
            "{text}"
        );
    }

    /// The rejection Skatteetaten sent in TT02 for BENA27118 (2026-12-01),
    /// vendored as it came: one unidentified recipient rejected the whole
    /// delivery.
    #[test]
    fn a_rejection_names_the_record_and_the_reason() {
        let xml = include_str!("../../../docs/selvstendig/avvist-tilbakemelding-eksempel.xml");
        let f = parse_feedback(xml).unwrap();
        assert_eq!(f.status, "avvist");
        let codes: Vec<_> = f.delivery.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, ["MAGNET-000043", "MAGNET-000022"]);
        assert_eq!(f.rejected.len(), 1);
        let r = &f.rejected[0];
        assert_eq!(
            (r.name.as_str(), r.id.as_str()),
            ("UIDENTIFISERT TEST ENK", "319999906")
        );
        assert_eq!(r.deviations.len(), 1);
        assert_eq!(r.deviations[0].code, "MAGNET-000018");
        assert_eq!(r.deviations[0].text, "Oppgaveeier kan ikke identifiseres");
        assert!(r.deviations[0].guidance.starts_with("Vi gjenkjenner ikke"));
        assert_eq!(r.deviations[0].severity, "avvist");
        assert!(f.warned.is_empty());
    }

    #[test]
    fn something_else_is_not_feedback() {
        assert!(parse_feedback("<annet/>").is_err());
        assert!(parse_feedback("ikke xml <").is_err());
    }
}
