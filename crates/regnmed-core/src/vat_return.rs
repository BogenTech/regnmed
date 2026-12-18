//! Mva-melding (skattemelding for merverdiavgift): builds the XML that
//! Skatteetaten's validation and submission APIs accept, from the same
//! spesifikasjon lines the mva-report shows.
//!
//! Format: `mvaMeldingDto` per Skatteetaten's published XSD (vendored in
//! `docs/mva-melding/`). Pure and deterministic, like the SAF-T renderer.
//!
//! Sign and unit conventions differ from the ledger and are converted
//! here, in one place:
//! - The ledger is signed øre, positive = debit (so output tax is
//!   negative, deductible inngående positive).
//! - The melding is **whole kroner**, signed by effect on the amount
//!   payable: utgående positive, fradrag negative. Both grunnlag and
//!   tax therefore negate on the way in, and øre round half away from
//!   zero to kroner.
//!
//! Per Skatteetaten's rules: utgående and omsetning codes report
//! grunnlag + sats + merverdiavgift; inngående (fradrag) codes report
//! only merverdiavgift; code 0 is not reported at all.
//!
//! Reverse charge and import (#82) are TWO-SIDED where the code says the
//! deduction right is full — the buyer computes the tax under
//! mval. §11-1 (2) and deducts it under (3), so the purchase costs
//! nothing. `fastsatt_kr` therefore sums each line's net effect
//! (`mva_kr + fradrag_kr`), not just the computed side. Which codes
//! carry the deduction is not our judgement; it is stated per code in
//! Skatteetaten's own code list, quoted in `mva::direction`.

use crate::vat::{Direction, Period, PeriodScheme, SpecLine, direction};
use crate::xml::{Xml, escape, rate};

/// Skatteetaten's `mvaSpesifikasjon` code for tap på krav (R038).
pub const LOSS_ON_CLAIMS: &str = "tapPåKrav";

pub const NAMESPACE: &str =
    "no:skatteetaten:fastsetting:avgift:mva:skattemeldingformerverdiavgift:v1.0";

#[derive(Debug)]
pub struct VatReturn {
    pub orgnumber: String,
    pub period: Period,
    /// The company's terminordning (docs/mva.md, #51): decides which
    /// skattleggingsperiode element the XML carries.
    pub scheme: PeriodScheme,
    /// Reference into our own system, echoed back in feedback
    /// (regnskapssystemsreferanse).
    pub reference: String,
    pub system_version: String,
    pub lines: Vec<MeldingLine>,
    /// Sum of all line VAT amounts, melding signs, whole kroner.
    pub assessed_kr: i64,
}

#[derive(Debug)]
pub struct MeldingLine {
    pub code: String,
    /// `mvaSpesifikasjon` (`tapPåKrav`, #83), straight from the spec line.
    pub specification: Option<String>,
    pub description: String,
    pub basis_kr: Option<i64>,
    pub rate_bp: Option<i64>,
    /// The code's own booked tax, melding signs.
    pub vat_kr: i64,
    /// The deduction the SAME code carries (reverse charge / import with
    /// full deduction right); 0 for every other code. Signed opposite
    /// `mva_kr`, so the pair sums to the line's net effect.
    pub deduction_kr: i64,
}

/// Whole kroner from øre, rounded half away from zero.
fn kroner(ore: i64) -> i64 {
    ((ore.unsigned_abs() + 50) / 100) as i64 * ore.signum()
}

/// Builds the melding from spesifikasjon lines (ledger signs, øre).
/// Code 0 has no place in the melding and is skipped.
pub fn build(
    orgnumber: &str,
    period: Period,
    scheme: PeriodScheme,
    reference: &str,
    system_version: &str,
    spes: &[SpecLine],
) -> VatReturn {
    let mut lines = Vec::new();
    for line in spes {
        if line.code == "0" {
            continue;
        }
        // Ledger → melding: negate (payable-positive) and round to kroner.
        let vat_kr = kroner(-line.tax_ore);
        let basis_kr = kroner(-line.basis_ore);
        let code_direction = direction(&line.code);
        // Cost markers are not tax calculations, and using them is not
        // even mandatory — the import's tax is reported under 81/14.
        // Skipped like code 0 rather than emitted with a zeroed amount:
        // a line carrying a 25 % sats invites the recipient to compute
        // the very tax we already reported elsewhere.
        if code_direction == Direction::CostMarker {
            continue;
        }
        let (basis, rate) = match code_direction {
            // Fradrag lines carry only the deducted amount.
            Direction::Input => (None, None),
            // Everything else reports grunnlag + sats.
            Direction::Output
            | Direction::None
            | Direction::CostMarker
            | Direction::ReverseChargeDeductible
            | Direction::ReverseChargeNonDeductible => (Some(basis_kr), Some(line.rate_bp)),
        };
        lines.push(MeldingLine {
            code: line.code.clone(),
            specification: line.specification.clone(),
            description: line.description.clone(),
            basis_kr: basis,
            rate_bp: rate,
            vat_kr,
            // The deduction the same code carries. Kept beside the line
            // rather than folded into `mva_kr`, because the two are
            // different statements: `merverdiavgift` is the code's OWN
            // booked tax (the XSD calls it «Bokført beløp for
            // merverdiavgift»), while the fastsatte total is the net
            // effect on what is payable.
            deduction_kr: match code_direction {
                Direction::ReverseChargeDeductible => -vat_kr,
                _ => 0,
            },
        });
    }
    // §11-1 (2)/(3): the buyer computing reverse-charge or import tax
    // ALSO deducts it when the deduction right is full. Summing only the
    // computed side billed every such customer 25 % of a basis they owed
    // nothing on.
    let assessed_kr = lines.iter().map(|l| l.vat_kr + l.deduction_kr).sum();
    VatReturn {
        orgnumber: orgnumber.to_string(),
        period,
        scheme,
        reference: reference.to_string(),
        system_version: system_version.to_string(),
        lines,
        assessed_kr,
    }
}

/// The XSD's two-month period names, indexed by period number.
fn periode_name(period: Period) -> &'static str {
    match period.number {
        1 => "januar-februar",
        2 => "mars-april",
        3 => "mai-juni",
        4 => "juli-august",
        5 => "september-oktober",
        _ => "november-desember",
    }
}

/// `skattleggingsperiode`, the same in the melding and its envelope.
fn write_period(x: &mut Xml, period: Period, scheme: PeriodScheme) {
    x.open("skattleggingsperiode");
    x.open("periode");
    match scheme {
        PeriodScheme::ToManeder => x.leaf("skattleggingsperiodeToMaaneder", periode_name(period)),
        // Both yearly ordninger are skattleggingsperiodeAar in the
        // schema; primærnæring shows in `meldingskategori` instead.
        PeriodScheme::Yearly | PeriodScheme::PrimaryIndustry => {
            x.leaf("skattleggingsperiodeAar", "aarlig")
        }
    }
    x.close("periode");
    x.leaf("aar", &period.year.to_string());
    x.close("skattleggingsperiode");
}

/// `meldingskategori`, in the melding and its envelope. Skatteetaten checks it
/// against the VAT register (R047/R048), so a primærnæring company sending
/// `alminnelig` is refused.
fn category(scheme: PeriodScheme) -> &'static str {
    match scheme {
        PeriodScheme::PrimaryIndustry => "primaernaering",
        PeriodScheme::ToManeder | PeriodScheme::Yearly => "alminnelig",
    }
}

/// Puts the person Altinn says signed in into every `opprettetAv`. The API
/// renders the envelope before anyone has asked Altinn, with the account name.
pub fn name_envelope_signer(envelope: &str, signer: &str) -> String {
    const OPEN: &str = "<opprettetAv>";
    const CLOSE: &str = "</opprettetAv>";
    let mut out = String::with_capacity(envelope.len());
    let mut rest = envelope;
    while let Some(start) = rest.find(OPEN) {
        let value = start + OPEN.len();
        let Some(len) = rest[value..].find(CLOSE) else {
            break;
        };
        out.push_str(&rest[..value]);
        out.push_str(&escape(signer));
        rest = &rest[value + len..];
    }
    out.push_str(rest);
    out
}

/// The `mvaMeldingInnsending` envelope Altinn wants beside the melding.
/// Without a namespace, as in every example Skatteetaten publishes. The
/// app demands `instansstatus` although the XSD calls it optional.
pub fn render_envelope(
    orgnumber: &str,
    period: Period,
    scheme: PeriodScheme,
    filed_by: &str,
) -> String {
    let mut x = Xml::new();
    x.raw(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x.raw("<mvaMeldingInnsending>");
    x.depth = 1;
    x.open("norskIdentifikator");
    x.leaf("organisasjonsnummer", orgnumber);
    x.close("norskIdentifikator");
    write_period(&mut x, period, scheme);
    x.leaf("meldingskategori", category(scheme));
    x.leaf("innsendingstype", "komplett");
    x.leaf("instansstatus", "ny");
    x.leaf("opprettetAv", filed_by);
    x.open("vedlegg");
    x.leaf("vedleggstype", "mva-melding");
    x.leaf("kildegruppe", "sluttbrukersystem");
    x.leaf("opprettetAv", filed_by);
    x.open("vedleggsfil");
    x.leaf("filnavn", "mva-melding");
    x.leaf("filekstensjon", "xml");
    x.leaf("filinnhold", "Mva-melding");
    x.close("vedleggsfil");
    x.close("vedlegg");
    x.depth = 0;
    x.raw("</mvaMeldingInnsending>");
    x.out
}

pub fn render(message: &VatReturn) -> String {
    let mut x = Xml::new();
    x.raw(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x.raw(&format!(r#"<mvaMeldingDto xmlns="{NAMESPACE}">"#));
    x.depth = 1;

    x.open("innsending");
    x.leaf("regnskapssystemsreferanse", &message.reference);
    x.open("regnskapssystem");
    x.leaf("systemnavn", "regnmed");
    x.leaf("systemversjon", &message.system_version);
    x.close("regnskapssystem");
    x.close("innsending");

    x.open("skattegrunnlagOgBeregnetSkatt");
    write_period(&mut x, message.period, message.scheme);
    x.leaf("fastsattMerverdiavgift", &message.assessed_kr.to_string());
    for line in &message.lines {
        x.open("mvaSpesifikasjonslinje");
        x.leaf("mvaKode", &line.code);
        if let Some(spec) = &line.specification {
            x.leaf("spesifikasjon", spec);
        }
        x.leaf("mvaKodeRegnskapsystem", &line.description);
        if let Some(basis) = line.basis_kr {
            x.leaf("grunnlag", &basis.to_string());
        }
        if let Some(bp) = line.rate_bp {
            x.leaf("sats", &rate(bp));
        }
        x.leaf("merverdiavgift", &line.vat_kr.to_string());
        // A loss line is a deduction, so negative. Positive means later
        // payments on written-off claims outweigh this period's losses,
        // which R021 accepts only with a merknad (free text is the valid
        // one for tapPåKrav in Skatteetaten's merknadTilsvarendeMvaKode).
        if line.specification.as_deref() == Some(LOSS_ON_CLAIMS) && line.vat_kr > 0 {
            x.open("merknad");
            x.leaf(
                "beskrivelse",
                "Innbetaling på krav som tidligere er tapsført (mval. § 4-7)",
            );
            x.close("merknad");
        }
        x.close("mvaSpesifikasjonslinje");
        // The deduction a two-sided code carries is its own line under the same
        // code, without grunnlag and sats (Skatteetaten's mvakode81/86 examples;
        // R065). Without it the lines do not sum to fastsatt (R018) and the
        // validation asks for the deduction in the same term.
        if line.deduction_kr != 0 {
            x.open("mvaSpesifikasjonslinje");
            x.leaf("mvaKode", &line.code);
            x.leaf(
                "mvaKodeRegnskapsystem",
                &format!("Fradrag: {}", line.description),
            );
            x.leaf("merverdiavgift", &line.deduction_kr.to_string());
            x.close("mvaSpesifikasjonslinje");
        }
    }
    x.close("skattegrunnlagOgBeregnetSkatt");

    x.empty("betalingsinformasjon");
    x.open("skattepliktig");
    x.leaf("organisasjonsnummer", &message.orgnumber);
    x.close("skattepliktig");
    x.leaf("meldingskategori", category(message.scheme));

    x.depth = 0;
    x.raw("</mvaMeldingDto>");
    x.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spes() -> Vec<SpecLine> {
        vec![
            SpecLine {
                code: "1".into(),
                description: "Inngående mva, alminnelig sats".into(),
                rate_bp: 2500,
                basis_ore: 8_000_00,
                tax_ore: 2_000_00,
                specification: None,
            },
            SpecLine {
                code: "3".into(),
                description: "Utgående mva, alminnelig sats".into(),
                rate_bp: 2500,
                basis_ore: -10_000_49, // odd øre to prove rounding
                tax_ore: -2_500_12,
                specification: None,
            },
            SpecLine {
                code: "0".into(),
                description: "Ingen mva-behandling".into(),
                rate_bp: 0,
                basis_ore: 5_000_00,
                tax_ore: 0,
                specification: None,
            },
        ]
    }

    fn message() -> VatReturn {
        build(
            "999888777",
            Period::new(2026, 1).unwrap(),
            PeriodScheme::ToManeder,
            "regnmed-2026-1",
            "0.1.0",
            &spes(),
        )
    }

    /// Valid against Skatteetaten's XSD once the namespace its examples
    /// leave out is put back. Skips without xmllint.
    #[test]
    fn the_envelope_validates_against_the_official_xsd() {
        let m = message();
        let rendered = render_envelope(&m.orgnumber, m.period, m.scheme, "Konto <Navn>");
        let xml = name_envelope_signer(&rendered, "Kari <Nordmann>");
        assert_eq!(
            xml.matches("<opprettetAv>Kari &lt;Nordmann&gt;</opprettetAv>")
                .count(),
            2
        );
        assert!(!xml.contains("Konto"));
        let qualified = xml.replace(
            "<mvaMeldingInnsending>",
            r#"<mvaMeldingInnsending xmlns="no:skatteetaten:fastsetting:avgift:mva:mvameldinginnsending:v1.0">"#,
        );
        let path = std::env::temp_dir().join(format!("envelope-{}.xml", std::process::id()));
        std::fs::write(&path, qualified).unwrap();
        let xsd = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/mva-melding/mvameldinginnsending.v1.0.xsd"
        );
        let output = std::process::Command::new("xmllint")
            .args(["--noout", "--schema", xsd])
            .arg(&path)
            .output();
        std::fs::remove_file(&path).ok();
        match output {
            Ok(o) => assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr)),
            Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
        }
    }

    #[test]
    fn converts_signs_units_and_skips_code_0() {
        let m = message();
        assert_eq!(m.lines.len(), 2, "code 0 is not reported");

        let output_line = m.lines.iter().find(|l| l.code == "3").unwrap();
        assert_eq!(
            output_line.vat_kr, 2500,
            "utgående: ledger credit → payable positive, kroner"
        );
        assert_eq!(
            output_line.basis_kr,
            Some(10_000),
            "10000,49 rounds to 10000"
        );
        assert_eq!(output_line.rate_bp, Some(2500));

        let inn = m.lines.iter().find(|l| l.code == "1").unwrap();
        assert_eq!(inn.vat_kr, -2000, "fradrag is negative in the melding");
        assert_eq!(inn.basis_kr, None, "inngående lines carry no grunnlag");
        assert_eq!(inn.rate_bp, None);

        assert_eq!(m.assessed_kr, 500, "fastsatt = sum of line effects");
    }

    /// Reverse charge, computed by hand.
    ///
    /// A norwegian business buys a fjernleverbar tjeneste from abroad for
    /// 100 000 kr and has FULL deduction right (code 86). Under
    /// mval. §11-1 (2) it computes 25 000 kr output tax — and under (3)
    /// it deducts the same 25 000. Nothing is owed on the purchase, so
    /// the melding must fastsette 0, not 25 000.
    ///
    /// The same purchase WITHOUT deduction right is code 87, and there
    /// the 25 000 really is payable. The two cases differ by one
    /// character in the code, which is exactly why the old single-sided
    /// treatment was invisible: it produced a plausible number.
    #[test]
    fn reverse_charge_with_full_deduction_is_a_wash() {
        let purchase = |code: &str| {
            vec![SpecLine {
                code: code.into(),
                description: "Tjenester kjøpt fra utlandet".into(),
                rate_bp: 2500,
                // As `vat_specification` states a reverse-charge line: in
                // the OUTPUT convention, basis and tax both credit (the
                // purchase is a debit in the ledger; the spec flips it).
                basis_ore: -100_000_00,
                tax_ore: -25_000_00,
                specification: None,
            }]
        };
        let message = |code: &str| {
            build(
                "999888777",
                Period::new(2026, 1).unwrap(),
                PeriodScheme::ToManeder,
                "r",
                "0.1.0",
                &purchase(code),
            )
        };

        let med = message("86");
        assert_eq!(med.lines[0].basis_kr, Some(100_000), "grunnlaget positivt");
        assert_eq!(med.lines[0].vat_kr, 25_000, "beregnet utgående avgift");
        assert_eq!(med.lines[0].deduction_kr, -25_000, "og fradraget for den");
        assert_eq!(
            med.assessed_kr, 0,
            "full fradragsrett: kjøpet skal ikke koste avgift"
        );
        // Rendered as Skatteetaten's mvakode86 example: the computed line with
        // grunnlag and sats, then the deduction under the same code without
        // them, so the lines sum to fastsatt (R018). TT02 refused the melding
        // with only the first line.
        let xml = render(&med);
        let lines: Vec<&str> = xml
            .split("<mvaSpesifikasjonslinje>")
            .skip(1)
            .map(|l| l.split("</mvaSpesifikasjonslinje>").next().unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "{xml}");
        assert!(lines[0].contains("<grunnlag>100000</grunnlag>"));
        assert!(lines[0].contains("<merverdiavgift>25000</merverdiavgift>"));
        assert!(lines[1].contains("<mvaKode>86</mvaKode>"));
        assert!(lines[1].contains("<merverdiavgift>-25000</merverdiavgift>"));
        assert!(!lines[1].contains("<grunnlag>") && !lines[1].contains("<sats>"));
        assert!(xml.contains("<fastsattMerverdiavgift>0</fastsattMerverdiavgift>"));
        let file = std::env::temp_dir().join(format!("mvakode86-{}.xml", std::process::id()));
        std::fs::write(&file, &xml).unwrap();
        let xsd = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/mva-melding/skattemeldingformerverdiavgift.v1.0.xsd"
        );
        let output = std::process::Command::new("xmllint")
            .args(["--noout", "--schema", xsd])
            .arg(&file)
            .output();
        std::fs::remove_file(&file).ok();
        match output {
            Ok(o) => assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr)),
            Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
        }
        assert_eq!(
            render(&message("87"))
                .matches("<mvaSpesifikasjonslinje>")
                .count(),
            1,
            "uten fradragsrett er det bare den beregnede linjen"
        );

        let without = message("87");
        assert_eq!(
            without.lines[0].deduction_kr, 0,
            "ingen fradragsrett, intet fradrag"
        );
        assert_eq!(
            without.assessed_kr, 25_000,
            "uten fradragsrett skal avgiften betales i sin helhet"
        );

        // The cost markers calculate nothing: the tax on an import is
        // computed under 81/14, so letting 21 generate it too would
        // charge the same import twice.
        let markor = message("21");
        assert!(markor.lines.is_empty(), "kode 21 er en kostnadsmarkør");
        assert_eq!(markor.assessed_kr, 0, "og beregner ingen avgift");
    }

    #[test]
    fn kroner_rounds_half_away_from_zero() {
        assert_eq!(kroner(50), 1);
        assert_eq!(kroner(49), 0);
        assert_eq!(kroner(-50), -1);
        assert_eq!(kroner(-2_500_12), -2500);
    }

    #[test]
    fn renders_expected_structure() {
        let xml = render(&message());
        for expected in [
            r#"<mvaMeldingDto xmlns="no:skatteetaten:fastsetting:avgift:mva:skattemeldingformerverdiavgift:v1.0">"#,
            "<regnskapssystemsreferanse>regnmed-2026-1</regnskapssystemsreferanse>",
            "<systemnavn>regnmed</systemnavn>",
            "<skattleggingsperiodeToMaaneder>januar-februar</skattleggingsperiodeToMaaneder>",
            "<aar>2026</aar>",
            "<fastsattMerverdiavgift>500</fastsattMerverdiavgift>",
            "<grunnlag>10000</grunnlag>",
            "<sats>25</sats>",
            "<merverdiavgift>2500</merverdiavgift>",
            "<merverdiavgift>-2000</merverdiavgift>",
            "<betalingsinformasjon/>",
            "<organisasjonsnummer>999888777</organisasjonsnummer>",
            "<meldingskategori>alminnelig</meldingskategori>",
        ] {
            assert!(xml.contains(expected), "missing {expected} in:\n{xml}");
        }
        assert_eq!(xml, render(&message()), "deterministic");
    }

    /// Validates the rendered melding against Skatteetaten's official XSD.
    /// Skips when xmllint is unavailable.
    #[test]
    fn validates_against_official_xsd() {
        let xsd = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/mva-melding/skattemeldingformerverdiavgift.v1.0.xsd"
        );
        let dir = std::env::temp_dir().join("regnmed-mvamelding-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("melding.xml");
        std::fs::write(&file, render(&message())).unwrap();

        let output = match std::process::Command::new("xmllint")
            .args(["--noout", "--schema", xsd])
            .arg(&file)
            .output()
        {
            Ok(output) => output,
            Err(_) => {
                eprintln!("xmllint not installed — skipping XSD validation");
                return;
            }
        };
        assert!(
            output.status.success(),
            "XSD validation failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Årstermin (and primærnæring) render skattleggingsperiodeAar —
    /// and the result stays schema-valid. Skips without xmllint.
    #[test]
    fn yearly_period_renders_skattleggingsperiode_aar() {
        let mut message = message();
        message.scheme = PeriodScheme::Yearly;
        message.period = Period {
            year: 2026,
            number: 1,
        };
        let xml = render(&message);
        assert!(xml.contains("<skattleggingsperiodeAar>aarlig</skattleggingsperiodeAar>"));
        assert!(!xml.contains("skattleggingsperiodeToMaaneder"));

        let dir = std::env::temp_dir().join("regnmed-mvamelding-aar-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("melding.xml");
        std::fs::write(&file, &xml).unwrap();
        let xsd = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/mva-melding/skattemeldingformerverdiavgift.v1.0.xsd"
        );
        match std::process::Command::new("xmllint")
            .args(["--noout", "--schema", xsd])
            .arg(&file)
            .output()
        {
            Ok(output) => assert!(
                output.status.success(),
                "XSD validation failed:\n{}",
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
        }
    }

    /// Skatteetaten refuses a meldingskategori the VAT register does not hold
    /// (R047/R048): primærnæring says so in the melding AND the envelope, the
    /// other ordninger stay `alminnelig`. Both files stay schema-valid.
    #[test]
    fn primary_industry_is_its_own_message_category() {
        let mut message = message();
        message.period = Period {
            year: 2026,
            number: 1,
        };
        for (scheme, want) in [
            (PeriodScheme::ToManeder, "alminnelig"),
            (PeriodScheme::Yearly, "alminnelig"),
            (PeriodScheme::PrimaryIndustry, "primaernaering"),
        ] {
            message.scheme = scheme;
            let tag = format!("<meldingskategori>{want}</meldingskategori>");
            let melding = render(&message);
            let envelope = render_envelope(&message.orgnumber, message.period, scheme, "Kari");
            assert_eq!(melding.matches(&tag).count(), 1, "{scheme:?}: {melding}");
            assert_eq!(envelope.matches(&tag).count(), 1, "{scheme:?}: {envelope}");
        }

        let dir = std::env::temp_dir().join(format!(
            "regnmed-mvamelding-primaer-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // Altinn wants the envelope without a namespace; the XSD has one.
        let envelope = render_envelope(
            &message.orgnumber,
            message.period,
            PeriodScheme::PrimaryIndustry,
            "Kari",
        )
        .replace(
            "<mvaMeldingInnsending>",
            r#"<mvaMeldingInnsending xmlns="no:skatteetaten:fastsetting:avgift:mva:mvameldinginnsending:v1.0">"#,
        );
        for (xml, xsd) in [
            (render(&message), "skattemeldingformerverdiavgift.v1.0.xsd"),
            (envelope, "mvameldinginnsending.v1.0.xsd"),
        ] {
            let file = dir.join(xsd.replace(".xsd", ".xml"));
            std::fs::write(&file, &xml).unwrap();
            let xsd = format!(
                "{}/../../docs/mva-melding/{xsd}",
                env!("CARGO_MANIFEST_DIR")
            );
            match std::process::Command::new("xmllint")
                .args(["--noout", "--schema", &xsd])
                .arg(&file)
                .output()
            {
                Ok(output) => assert!(
                    output.status.success(),
                    "XSD validation failed:\n{}",
                    String::from_utf8_lossy(&output.stderr)
                ),
                Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
            }
        }
    }

    /// Tap på krav (#83) is its own line on the deduction code, marked
    /// `tapPåKrav` right after `mvaKode` as the XSD orders it, and a
    /// period where recoveries outweigh losses carries the merknad R021
    /// demands. Both stay schema-valid. Skips the XSD part without xmllint.
    #[test]
    fn loss_on_claims_is_its_own_specified_deduction_line() {
        let loss = |tax_ore: i64| SpecLine {
            code: "1".into(),
            description: "Inngående mva, alminnelig sats".into(),
            rate_bp: 2500,
            basis_ore: tax_ore * 4,
            tax_ore,
            specification: Some(LOSS_ON_CLAIMS.into()),
        };
        let with = |line: SpecLine| {
            let mut lines = spes();
            lines.push(line);
            build(
                "999888777",
                Period::new(2026, 1).unwrap(),
                PeriodScheme::ToManeder,
                "regnmed-2026-1",
                "0.1.0",
                &lines,
            )
        };
        let written_off = with(loss(500_00));
        assert_eq!(written_off.assessed_kr, message().assessed_kr - 500);
        let xml = render(&written_off);
        assert!(
            xml.contains("<mvaKode>1</mvaKode>\n      <spesifikasjon>tapPåKrav</spesifikasjon>"),
            "{xml}"
        );
        assert_eq!(xml.matches("<mvaKode>1</mvaKode>").count(), 2);
        assert!(
            !xml.contains("<merknad>"),
            "a deduction has the ordinary sign"
        );

        let recovered = render(&with(loss(-200_00)));
        assert!(recovered.contains("<merknad>"), "{recovered}");

        let xsd = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/mva-melding/skattemeldingformerverdiavgift.v1.0.xsd"
        );
        let dir = std::env::temp_dir().join("regnmed-mvamelding-tap-test");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, xml) in [("tap.xml", &xml), ("innbetalt.xml", &recovered)] {
            let file = dir.join(name);
            std::fs::write(&file, xml).unwrap();
            match std::process::Command::new("xmllint")
                .args(["--noout", "--schema", xsd])
                .arg(&file)
                .output()
            {
                Ok(out) => assert!(
                    out.status.success(),
                    "XSD validation failed:\n{}",
                    String::from_utf8_lossy(&out.stderr)
                ),
                Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
            }
        }
    }

    /// A capital goods adjustment (#86) is code 1 with `justering` and the
    /// amount only (R040, and no grunnlag or sats on an input line), and a
    /// positive one needs no merknad (R054 exempts it). Schema-valid.
    #[test]
    fn capital_goods_adjustment_is_a_justering_line() {
        let line = SpecLine {
            code: "1".into(),
            description: "Justering av inngående mva for kapitalvarer".into(),
            rate_bp: 0,
            basis_ore: 0,
            tax_ore: -8_000_00,
            specification: Some("justering".into()),
        };
        let mut lines = spes();
        lines.push(line);
        let built = build(
            "999888777",
            Period::new(2025, 6).unwrap(),
            PeriodScheme::ToManeder,
            "regnmed-2025-6",
            "0.1.0",
            &lines,
        );
        assert_eq!(built.assessed_kr, message().assessed_kr + 8_000);
        let xml = render(&built);
        assert!(
            xml.contains("<mvaKode>1</mvaKode>\n      <spesifikasjon>justering</spesifikasjon>"),
            "{xml}"
        );
        let block = xml
            .split("<spesifikasjon>justering</spesifikasjon>")
            .nth(1)
            .unwrap();
        let block = block.split("</mvaSpesifikasjonslinje>").next().unwrap();
        assert!(
            !block.contains("<grunnlag>")
                && !block.contains("<sats>")
                && !block.contains("<merknad>"),
            "{block}"
        );

        let xsd = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/mva-melding/skattemeldingformerverdiavgift.v1.0.xsd"
        );
        let dir = std::env::temp_dir().join("regnmed-mvamelding-justering-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("justering.xml");
        std::fs::write(&file, &xml).unwrap();
        match std::process::Command::new("xmllint")
            .args(["--noout", "--schema", xsd])
            .arg(&file)
            .output()
        {
            Ok(out) => assert!(
                out.status.success(),
                "XSD validation failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ),
            Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
        }
    }
}
