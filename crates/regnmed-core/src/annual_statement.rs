//! The yearly statement to each employee ("sammenstilling",
//! skatteforvaltningsforskriften § 7-13-2; docs/lonn.md «Sammenstillingen
//! til de ansatte», #367).
//!
//! Every figure except the holiday pay basis is READ from stored a-melding
//! bodies -- what Skatteetaten took -- never recomputed from payroll: the
//! statement tells the employee what was reported about them, and a
//! recomputation could differ from what was sent without anyone seeing it.
//! The holiday pay basis is not in the a-melding at all, so the caller
//! supplies it from the payroll lines. Reading the stored JSON lives in
//! `regnmed-db::annual_statement`: core has no JSON parser, by design.

use crate::pdf::{Font, Pdf};

/// One `inntekt` as reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomeLine {
    /// `loennsinntekt.beskrivelse`, e.g. `fastloenn`.
    pub description: String,
    /// `fordel`, e.g. `kontantytelse`.
    pub benefit: String,
    /// `inngaarIGrunnlagForTrekk`. § 7-13-2 (3): the withholdable and the
    /// tax-free part of a benefit are shown apart, so this is part of the key.
    pub withholdable: bool,
    pub amount_ore: i64,
}

/// One `inntektsmottaker` in one stored melding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    /// `arbeidsforholdId`: the employee id (see `amelding::Employment::id`),
    /// the number § 7-13-2 (2) c asks for.
    pub employment_id: String,
    /// `norskIdentifikator` as reported.
    pub nin: String,
    pub income: Vec<IncomeLine>,
    /// Positive whole-krone forskuddstrekk; reported negative (F278-2).
    pub withholding_kr: i64,
    /// (beskrivelse, positive whole kroner).
    pub garnishments: Vec<(String, i64)>,
}

/// One employee's statement for one year.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Statement {
    pub payer_name: String,
    pub payer_orgnumber: String,
    pub payer_address: Option<String>,
    pub year: i32,
    pub employee_name: String,
    pub employment_id: String,
    /// From the reported fødselsnummer. The number itself is never printed:
    /// the payslip's rule -- a document that travels (this one is e-mailed,
    /// and LONNSSLIPP_LES_ALLE downloads everyone's) carries the birth date,
    /// and § 7-13-2 (2) c asks for the ansattnummer, not the fødselsnummer.
    pub birth_date: Option<chrono::NaiveDate>,
    /// Summed per (description, benefit, withholdable), in first-seen order.
    pub income: Vec<IncomeLine>,
    pub withholding_kr: i64,
    pub garnishments: Vec<(String, i64)>,
    /// Ferieloven § 10 (1): pay in the year that earns holiday pay. Not in
    /// the a-melding; from the payroll lines.
    pub holiday_pay_basis_ore: i64,
    /// The kalendermåneder (`YYYY-MM`) the figures come from, ascending.
    pub months: Vec<String>,
}

impl Statement {
    /// SHA-256 of the FIGURES alone -- not the payer's address or the
    /// employee's name today, not the renderer -- so «changed since sent»
    /// means the reported figures changed, which is what obliges a new
    /// statement.
    pub fn figures_digest(&self) -> [u8; 32] {
        let mut c = format!("v1|{}|", self.year);
        for i in &self.income {
            c += &format!(
                "i:{}:{}:{}:{}|",
                i.description, i.benefit, i.withholdable, i.amount_ore
            );
        }
        c += &format!("w:{}|", self.withholding_kr);
        for (d, kr) in &self.garnishments {
            c += &format!("g:{d}:{kr}|");
        }
        c += &format!(
            "h:{}|m:{}",
            self.holiday_pay_basis_ore,
            self.months.join(",")
        );
        crate::hash::sha256(c.as_bytes())
    }

    /// Adds what one melding for `period` reported about this employee.
    pub fn add(&mut self, period: &str, r: &Reported) {
        self.birth_date = crate::nin::birth_date(&r.nin);
        self.employment_id.clone_from(&r.employment_id);
        for i in &r.income {
            match self.income.iter_mut().find(|s| {
                s.description == i.description
                    && s.benefit == i.benefit
                    && s.withholdable == i.withholdable
            }) {
                Some(s) => s.amount_ore += i.amount_ore,
                None => self.income.push(i.clone()),
            }
        }
        self.withholding_kr += r.withholding_kr;
        for (d, kr) in &r.garnishments {
            match self.garnishments.iter_mut().find(|g| &g.0 == d) {
                Some(g) => g.1 += kr,
                None => self.garnishments.push((d.clone(), *kr)),
            }
        }
        if !self.months.iter().any(|m| m == period) {
            self.months.push(period.to_string());
            self.months.sort();
        }
    }
}

/// The reported code in words; an unknown code is printed as reported.
fn label(code: &str) -> &str {
    match code {
        "fastloenn" => "Fastlønn",
        "timeloenn" => "Timelønn",
        "feriepenger" => "Feriepenger",
        "kilometergodtgjoerelseBil" => "Kilometergodtgjørelse bil",
        "kilometergodtgjoerelsePassasjertillegg" => "Passasjertillegg",
        "kilometergodtgjoerelseAndreFremkomstmidler" => {
            "Kilometergodtgjørelse andre fremkomstmidler"
        }
        "reiseKostMedOvernattingPaaHotell" => "Diett med overnatting på hotell",
        "reiseKostMedOvernattingPaaHybelUtenKokEllerPensjonatEllerBrakke" => {
            "Diett med overnatting på hybel uten kok, pensjonat eller brakke"
        }
        "reiseKostMedOvernattingPaaHybelMedKokEllerPrivat" => {
            "Diett med overnatting på hybel med kok eller privat"
        }
        "reiseKostUtenOvernatting" => "Diett uten overnatting",
        "reiseNattillegg" => "Nattillegg",
        "reiseKost" => "Kostgodtgjørelse (trekkpliktig)",
        "reiseAnnet" => "Reisegodtgjørelse (trekkpliktig)",
        "utleggstrekkSamordnet" => "Utleggstrekk, samordnet",
        "utleggstrekkSkatt" => "Utleggstrekk for skatt",
        other => other,
    }
}

const MONTHS: [&str; 12] = [
    "januar",
    "februar",
    "mars",
    "april",
    "mai",
    "juni",
    "juli",
    "august",
    "september",
    "oktober",
    "november",
    "desember",
];

fn kr_whole(kr: i64) -> String {
    let s = crate::payslip::kr(kr * 100);
    format!("{} kr", s.trim_end_matches(",00"))
}

/// The statement as PDF, like the payslip: deterministic, nothing stored.
pub fn render_pdf(s: &Statement) -> Vec<u8> {
    const MARGIN: f32 = 50.0;
    const RIGHT: f32 = 545.0;
    const MID: f32 = 420.0;
    const BOTTOM: f32 = 780.0;
    let mut pdf = Pdf::new();

    pdf.text(MARGIN, 60.0, 13.0, Font::Bold, &s.payer_name);
    let mut y = 76.0;
    if let Some(address) = &s.payer_address {
        pdf.text(MARGIN, y, 9.0, Font::Regular, address);
        y += 12.0;
    }
    pdf.text(
        MARGIN,
        y,
        9.0,
        Font::Regular,
        &format!("Org.nr {}", s.payer_orgnumber),
    );
    pdf.text_right(RIGHT, 60.0, 16.0, Font::Bold, "SAMMENSTILLING");
    pdf.text_right(
        RIGHT,
        82.0,
        9.0,
        Font::Regular,
        &format!("Inntektsåret {}", s.year),
    );

    pdf.text(MARGIN, 130.0, 8.0, Font::Bold, "INNTEKTSMOTTAKER");
    pdf.text(MARGIN, 144.0, 11.0, Font::Regular, &s.employee_name);
    if let Some(born) = s.birth_date {
        pdf.text(
            MARGIN,
            158.0,
            9.0,
            Font::Regular,
            &format!("Født {}", born.format("%d.%m.%Y")),
        );
    }
    pdf.text(
        MARGIN,
        170.0,
        9.0,
        Font::Regular,
        &format!("Ansattnummer {}", s.employment_id),
    );

    let mut ly = 210.0;
    let heading = |pdf: &mut Pdf, ly: &mut f32, t: &str| {
        // A heading near the bottom moves to the next page with its rows.
        if *ly > BOTTOM - 40.0 {
            pdf.next_page();
            *ly = 60.0;
        }
        pdf.text(MARGIN, *ly, 11.0, Font::Bold, t);
        *ly += 8.0;
        pdf.rule(MARGIN, RIGHT, *ly, 0.7);
        *ly += 16.0;
    };
    let row = |pdf: &mut Pdf, ly: &mut f32, t: &str, mid: &str, amount: &str| {
        if *ly > BOTTOM {
            pdf.next_page();
            *ly = 60.0;
        }
        pdf.text(MARGIN, *ly, 10.0, Font::Regular, t);
        pdf.text(MID, *ly, 9.0, Font::Regular, mid);
        pdf.text_right(RIGHT, *ly, 10.0, Font::Regular, amount);
        *ly += 15.0;
    };

    heading(&mut pdf, &mut ly, "Inntekter rapportert i a-meldingene");
    pdf.text(MID, ly - 4.0, 7.0, Font::Bold, "TREKKPLIKTIG");
    ly += 8.0;
    for i in &s.income {
        let amount = format!("{} kr", crate::payslip::kr(i.amount_ore));
        let withholdable = if i.withholdable { "Ja" } else { "Nei" };
        row(
            &mut pdf,
            &mut ly,
            label(&i.description),
            withholdable,
            &amount,
        );
    }
    if s.income.is_empty() {
        row(&mut pdf, &mut ly, "Ingen inntekt rapportert", "", "");
    }
    ly += 14.0;

    heading(&mut pdf, &mut ly, "Trekk rapportert i a-meldingene");
    row(
        &mut pdf,
        &mut ly,
        "Forskuddstrekk",
        "",
        &kr_whole(s.withholding_kr),
    );
    for (d, kr) in &s.garnishments {
        row(&mut pdf, &mut ly, label(d), "", &kr_whole(*kr));
    }
    ly += 14.0;

    heading(&mut pdf, &mut ly, "Feriepengegrunnlag");
    row(
        &mut pdf,
        &mut ly,
        &format!("Opptjent i {} (ferieloven § 10 første ledd)", s.year),
        "",
        &format!("{} kr", crate::payslip::kr(s.holiday_pay_basis_ore)),
    );
    ly += 20.0;

    let months: Vec<&str> = s
        .months
        .iter()
        .filter_map(|m| m.get(5..7)?.parse::<usize>().ok())
        .filter_map(|m| MONTHS.get(m.wrapping_sub(1)).copied())
        .collect();
    // No payer name inside the sentences: a long one would run off the page.
    let lines = [
        "Dette er en sammenstilling av det arbeidsgiveren over har rapportert om deg".to_string(),
        format!(
            "i a-meldingene for {}. Opplysningene er sendt Skatteetaten",
            s.year
        ),
        "(skatteforvaltningsforskriften § 7-13-2).".to_string(),
        String::new(),
        format!("Måneder med opplysninger: {}.", months.join(", ")),
        "Feriepengegrunnlaget rapporteres ikke i a-meldingen; det er hentet fra lønnskjøringene."
            .to_string(),
        String::new(),
        "Sammenlign med skattemeldingen. Er noe feil, ta kontakt med arbeidsgiveren.".to_string(),
    ];
    for l in &lines {
        if ly > BOTTOM {
            pdf.next_page();
            ly = 60.0;
        }
        pdf.text(MARGIN, ly, 9.0, Font::Regular, l);
        ly += 13.0;
    }
    pdf.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(description: &str, withholdable: bool, amount_ore: i64) -> IncomeLine {
        IncomeLine {
            description: description.into(),
            benefit: "kontantytelse".into(),
            withholdable,
            amount_ore,
        }
    }

    fn reported(income: Vec<IncomeLine>) -> Reported {
        Reported {
            employment_id: "3f1c2a9e-7b4d-4e8a-9c0f-1a2b3c4d5e6f".into(),
            nin: "26829398612".into(),
            income,
            withholding_kr: 14_000,
            garnishments: vec![("utleggstrekkSkatt".into(), 1_000)],
        }
    }

    /// Two meldinger summed per type, the trekkpliktig and trekkfrie
    /// part of one benefit kept apart (§ 7-13-2 (3)).
    #[test]
    fn the_statement_sums_per_type_and_keeps_the_withholdable_part_apart() {
        let mut s = Statement {
            year: 2026,
            ..Default::default()
        };
        s.add(
            "2026-04",
            &reported(vec![line("fastloenn", true, 4_000_000)]),
        );
        s.add(
            "2026-03",
            &reported(vec![
                line("fastloenn", true, 4_000_050),
                line("kilometergodtgjoerelseBil", false, 35_000),
                line("kilometergodtgjoerelseBil", true, 1_000),
            ]),
        );
        assert_eq!(s.birth_date, chrono::NaiveDate::from_ymd_opt(1993, 2, 26));
        assert_eq!(s.months, ["2026-03", "2026-04"]);
        assert_eq!(s.withholding_kr, 28_000);
        assert_eq!(s.garnishments, [("utleggstrekkSkatt".to_string(), 2_000)]);
        let got: Vec<_> = s
            .income
            .iter()
            .map(|i| (i.description.as_str(), i.withholdable, i.amount_ore))
            .collect();
        assert_eq!(
            got,
            [
                ("fastloenn", true, 8_000_050),
                ("kilometergodtgjoerelseBil", false, 35_000),
                ("kilometergodtgjoerelseBil", true, 1_000),
            ]
        );

        let pdf = render_pdf(&s);
        let text = String::from_utf8_lossy(&pdf);
        assert!(!text.contains("26829398612"), "never the fødselsnummer");
        assert!(
            text.contains(" 26.02.1993"),
            "the birth date (ø is WinAnsi, not UTF-8)"
        );
        assert!(text.contains("80 000,50 kr"));
        assert_eq!(pdf, render_pdf(&s), "deterministic");

        // The digest follows the figures, not the letterhead.
        let digest = s.figures_digest();
        let mut moved = s.clone();
        moved.payer_address = Some("Ny gate 1".into());
        moved.employee_name = "Kari Nytt-Navn".into();
        assert_eq!(moved.figures_digest(), digest);
        moved.withholding_kr += 1;
        assert_ne!(moved.figures_digest(), digest);
    }
}
