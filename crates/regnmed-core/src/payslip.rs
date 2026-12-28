//! The payslip as PDF (docs/lonn.md, #46).
//!
//! Rendered with the same hand-rolled, deterministic PDF writer as the
//! faktura (`regnmed-core::pdf`) — the same reasoning: a document we are
//! answerable for, without an engine that behaves in ways we cannot see.
//!
//! **The slip is not stored.** Unlike the faktura, where the PDF *is* the
//! sales document and is therefore posted as an attachment, the payslip
//! is derived from the payroll line — and the lines are insert-only. The
//! same line yields the same slip forever, so it renders on request
//! rather than storing yet another copy of personal data.
//!
//! The slip shows the **birth date, not the fødselsnummer**, as
//! everywhere else in the system. Employees know their own number; a file
//! that goes astray need not carry it.

use crate::money::Ore;
use crate::pdf::{Font, Pdf};

const MARGIN: f32 = 50.0;
const RIGHT: f32 = 545.0;

const MANEDER: [&str; 12] = [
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

/// One line on the slip: a pay element or a deduction.
#[derive(Debug, Clone)]
pub struct PayslipLine {
    pub text: String,
    /// Positive adds to what is paid, negative is a deduction.
    pub amount_ore: i64,
}

#[derive(Debug, Clone)]
pub struct PayslipInput {
    pub employer_name: String,
    pub employer_orgnumber: String,
    pub employer_address: Option<String>,
    pub employee_name: String,
    pub employee_position: Option<String>,
    /// Aksjeloven-style restraint: the date identifies, the number is
    /// not needed on a document that travels.
    pub employee_birth_date: Option<chrono::NaiveDate>,
    pub year: i32,
    pub month: u32,
    pub paid_date: chrono::NaiveDate,
    pub lines: Vec<PayslipLine>,
    /// Sum of every pay line — what "bruttolønn" means to the person
    /// reading the slip, feriepenger included.
    pub gross_ore: i64,
    /// What withholding was actually computed on. Lower than brutto
    /// exactly when trekkfrie feriepenger were paid, which is why the
    /// slip can explain the difference instead of leaving the employee
    /// to wonder.
    pub withholding_basis_ore: i64,
    pub withholding_ore: i64,
    /// How the run computed the trekk («35,00 %», «tabell 8000»,
    /// «frikort»), stored with the line since migration 0080. None for
    /// older lines: the slip then names no method, since the employee's
    /// card today may not be the one the line was run with.
    pub withholding_method: Option<String>,
    /// December's half withholding was applied.
    pub half_withholding: bool,
    /// The run was undone; the slip only shows what it once said.
    pub reversed: bool,
    /// Kjøregodtgjørelse within the trekkfri rate: paid with the pay but
    /// not pay, so it sits between the trekk and the total. The taxable
    /// excess is an ordinary line in `lines`.
    pub tax_free_allowance_ore: i64,
    /// Trekkpålegg withheld, one line per order with its text (negative
    /// amounts). Arbeidsmiljøloven § 14-15 (4): the employee gets a
    /// written statement of every deduction.
    pub deductions: Vec<PayslipLine>,
    pub net_ore: i64,
    /// Feriepenger earned this month — money the employee has coming,
    /// not money paid now, so it is stated apart from the total.
    pub holiday_pay_accrual_ore: i64,
    pub holiday_pay_bp: i64,
    /// What the 6 G cap took off this month's accrual (ferieloven § 10 nr. 3).
    pub holiday_pay_cap_cut_ore: i64,
    /// Year to date, through this run.
    pub year_to_date_gross_ore: i64,
    pub year_to_date_withholding_ore: i64,
    pub ytd_holiday_pay_ore: i64,
}

pub(crate) fn kr(ore: i64) -> String {
    let raw = Ore(ore).to_string();
    let (heltall, rest) = raw.split_once(',').expect("Ore always has decimals");
    let (sign, digits) = heltall
        .strip_prefix('-')
        .map_or(("", heltall), |d| ("-", d));
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(' ');
        }
        grouped.push(c);
    }
    format!("{sign}{grouped},{rest}")
}

fn percent(bp: i64) -> String {
    let hele = bp / 100;
    let desimal = bp % 100;
    if desimal == 0 {
        format!("{hele} %")
    } else {
        format!("{hele},{desimal:02} %").replace(",00 %", " %")
    }
}

/// Renders the payslip. Deterministic: same input, same bytes.
pub fn render_payslip(input: &PayslipInput) -> Vec<u8> {
    let mut pdf = Pdf::new();

    // Employer, top left.
    pdf.text(MARGIN, 60.0, 13.0, Font::Bold, &input.employer_name);
    let mut y = 76.0;
    if let Some(address) = &input.employer_address {
        pdf.text(MARGIN, y, 9.0, Font::Regular, address);
        y += 12.0;
    }
    pdf.text(
        MARGIN,
        y,
        9.0,
        Font::Regular,
        &format!("Org.nr {}", input.employer_orgnumber),
    );

    // Title and period, top right.
    let title = if input.reversed {
        "TILBAKEFØRT LØNNSSLIPP"
    } else {
        "LØNNSSLIPP"
    };
    pdf.text_right(RIGHT, 60.0, 16.0, Font::Bold, title);
    let month_label = MANEDER
        .get((input.month as usize).saturating_sub(1))
        .copied()
        .unwrap_or("");
    let facts = [
        ("Periode", format!("{month_label} {}", input.year)),
        ("Utbetalt", input.paid_date.to_string()),
    ];
    let mut fy = 82.0;
    for (label, value) in &facts {
        pdf.text_right(RIGHT - 70.0, fy, 9.0, Font::Regular, label);
        pdf.text_right(RIGHT, fy, 9.0, Font::Bold, value);
        fy += 12.0;
    }

    // Employee.
    pdf.text(MARGIN, 130.0, 8.0, Font::Bold, "ARBEIDSTAKER");
    pdf.text(MARGIN, 144.0, 11.0, Font::Regular, &input.employee_name);
    let mut ay = 158.0;
    if let Some(stilling) = &input.employee_position {
        pdf.text(MARGIN, ay, 9.0, Font::Regular, stilling);
        ay += 12.0;
    }
    if let Some(fodt) = input.employee_birth_date {
        pdf.text(MARGIN, ay, 9.0, Font::Regular, &format!("Født {fodt}"));
    }

    // Pay elements and deductions.
    let mut ly = 210.0;
    pdf.text(MARGIN, ly, 8.0, Font::Bold, "BESKRIVELSE");
    pdf.text_right(RIGHT, ly, 8.0, Font::Bold, "BELØP");
    ly += 6.0;
    pdf.rule(MARGIN, RIGHT, ly, 0.7);
    ly += 16.0;

    for line in &input.lines {
        pdf.text(MARGIN, ly, 10.0, Font::Regular, &line.text);
        pdf.text_right(RIGHT, ly, 10.0, Font::Regular, &kr(line.amount_ore));
        ly += 15.0;
    }

    ly += 4.0;
    pdf.rule(MARGIN, RIGHT, ly, 0.5);
    ly += 16.0;
    pdf.text(MARGIN, ly, 10.0, Font::Bold, "Bruttolønn");
    pdf.text_right(RIGHT, ly, 10.0, Font::Bold, &kr(input.gross_ore));
    ly += 18.0;

    // The withholding with its own explanation — the employee should
    // be able to see WHY it came out the way it did.
    let mut trekktekst = String::from("Forskuddstrekk");
    match &input.withholding_method {
        Some(method) => trekktekst.push_str(&format!(
            " ({method}, grunnlag {})",
            kr(input.withholding_basis_ore)
        )),
        None => trekktekst.push_str(&format!(" (grunnlag {})", kr(input.withholding_basis_ore))),
    }
    pdf.text(MARGIN, ly, 10.0, Font::Regular, &trekktekst);
    pdf.text_right(RIGHT, ly, 10.0, Font::Regular, &kr(-input.withholding_ore));
    ly += 14.0;
    if input.half_withholding {
        pdf.text(
            MARGIN,
            ly,
            8.0,
            Font::Regular,
            "Halvt forskuddstrekk i desember.",
        );
        ly += 12.0;
    }
    if input.gross_ore != input.withholding_basis_ore {
        // A slip is re-rendered from its line, so one with all holiday pay
        // exempt must keep the wording it was issued with.
        let exempt_holiday_pay = input.gross_ore - input.withholding_basis_ore;
        let holiday_pay: i64 = input
            .lines
            .iter()
            .filter(|l| l.text == "Feriepenger")
            .map(|l| l.amount_ore)
            .sum();
        pdf.text(
            MARGIN,
            ly,
            8.0,
            Font::Regular,
            &if exempt_holiday_pay == holiday_pay {
                "Feriepenger utbetales uten forskuddstrekk.".to_string()
            } else {
                format!(
                    "Feriepenger uten forskuddstrekk: {} kr.",
                    kr(exempt_holiday_pay)
                )
            },
        );
        ly += 12.0;
    }

    if input.tax_free_allowance_ore != 0 {
        pdf.text(
            MARGIN,
            ly,
            10.0,
            Font::Regular,
            "Trekkfri kjøregodtgjørelse",
        );
        pdf.text_right(
            RIGHT,
            ly,
            10.0,
            Font::Regular,
            &kr(input.tax_free_allowance_ore),
        );
        ly += 14.0;
    }

    for d in &input.deductions {
        pdf.text(MARGIN, ly, 10.0, Font::Regular, &d.text);
        pdf.text_right(RIGHT, ly, 10.0, Font::Regular, &kr(d.amount_ore));
        ly += 14.0;
    }

    ly += 6.0;
    pdf.rule(MARGIN, RIGHT, ly, 1.2);
    ly += 18.0;
    pdf.text(MARGIN, ly, 12.0, Font::Bold, "Til utbetaling");
    pdf.text_right(RIGHT, ly, 12.0, Font::Bold, &kr(input.net_ore));

    // Earned, not paid: kept clearly outside the total.
    ly += 34.0;
    pdf.text(MARGIN, ly, 8.0, Font::Bold, "OPPTJENT DENNE MÅNEDEN");
    ly += 14.0;
    pdf.text(
        MARGIN,
        ly,
        9.0,
        Font::Regular,
        &if input.holiday_pay_cap_cut_ore == 0 {
            format!(
                "Feriepenger ({} av bruttolønn) — utbetales neste år",
                percent(input.holiday_pay_bp)
            )
        } else if input.holiday_pay_cap_cut_ore < 0 {
            format!(
                "Feriepenger ({}, rettet for hele opptjeningsåret) — utbetales neste år",
                percent(input.holiday_pay_bp)
            )
        } else {
            format!(
                "Feriepenger ({}, tillegget på 2,3 poeng bare opp til 6G) — utbetales neste år",
                percent(input.holiday_pay_bp)
            )
        },
    );
    pdf.text_right(
        RIGHT,
        ly,
        9.0,
        Font::Regular,
        &kr(input.holiday_pay_accrual_ore),
    );

    // Year to date.
    ly += 30.0;
    pdf.text(
        MARGIN,
        ly,
        8.0,
        Font::Bold,
        // The figures below count by payment year, not the pay month's.
        &format!("HITTIL I {}", input.paid_date.format("%Y")),
    );
    ly += 14.0;
    for (text, amount) in [
        ("Bruttolønn", input.year_to_date_gross_ore),
        ("Forskuddstrekk", input.year_to_date_withholding_ore),
        ("Feriepenger opptjent", input.ytd_holiday_pay_ore),
    ] {
        pdf.text(MARGIN, ly, 9.0, Font::Regular, text);
        pdf.text_right(RIGHT, ly, 9.0, Font::Regular, &kr(amount));
        ly += 13.0;
    }

    pdf.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn input() -> PayslipInput {
        PayslipInput {
            employer_name: "Testselskap AS".into(),
            employer_orgnumber: "923 609 016".into(),
            employer_address: Some("Storgata 1, 0155 OSLO".into()),
            employee_name: "Kari Utvikler".into(),
            employee_position: Some("Utvikler".into()),
            employee_birth_date: Some(date(1993, 2, 26)),
            year: 2026,
            month: 3,
            paid_date: date(2026, 3, 25),
            lines: vec![PayslipLine {
                text: "Fastlønn".into(),
                amount_ore: 5_000_000,
            }],
            gross_ore: 5_000_000,
            withholding_basis_ore: 5_000_000,
            withholding_ore: 1_750_000,
            withholding_method: Some("35,00 %".into()),
            half_withholding: false,
            reversed: false,
            tax_free_allowance_ore: 0,
            deductions: Vec::new(),
            net_ore: 3_250_000,
            holiday_pay_accrual_ore: 510_000,
            holiday_pay_bp: 1020,
            holiday_pay_cap_cut_ore: 0,
            year_to_date_gross_ore: 15_000_000,
            year_to_date_withholding_ore: 5_250_000,
            ytd_holiday_pay_ore: 1_530_000,
        }
    }

    #[test]
    fn renders_a_wellformed_pdf() {
        let bytes = render_payslip(&input());
        assert!(bytes.starts_with(b"%PDF-1.4"), "PDF header");
        assert!(bytes.ends_with(b"%%EOF\n"), "PDF trailer");
        assert!(bytes.windows(9).any(|w| w == b"startxref"), "xref table");
        // Small enough to mail without thinking about it.
        assert!(bytes.len() < 8_000, "{} bytes", bytes.len());
    }

    /// The employee sees their own trekkpålegg (docs/trekkpalegg.md §2 step 4).
    #[test]
    fn the_slip_lists_each_garnishment() {
        let mut slip = input();
        slip.deductions.push(PayslipLine {
            text: "Utleggstrekk, samordnet trekk (KID 6487719756, versjon 2)".into(),
            amount_ore: -400_000,
        });
        slip.net_ore = 2_850_000;
        let text = String::from_utf8_lossy(&render_payslip(&slip)).to_string();
        assert!(text.contains("KID 6487719756, versjon 2"), "{text}");
        assert!(text.contains("-4 000,00"), "{text}");
    }

    #[test]
    fn is_deterministic() {
        assert_eq!(render_payslip(&input()), render_payslip(&input()));
    }

    /// The employee should be able to see why the withholding came out
    /// as it did, and why the feriepenger were not withheld from.
    #[test]
    fn the_slip_explains_the_withholding() {
        let text = String::from_utf8_lossy(&render_payslip(&input())).to_string();
        assert!(text.contains("Forskuddstrekk"), "{text}");
        assert!(text.contains("35,00 %"), "trekksatsen skal stå");

        let mut june = input();
        june.month = 6;
        // Brutto is everything paid out; the trekkgrunnlag is only the
        // ordinary pay.
        june.gross_ore = 7_000_000;
        june.withholding_basis_ore = 3_000_000;
        june.withholding_ore = 1_050_000;
        june.lines.push(PayslipLine {
            text: "Feriepenger".into(),
            amount_ore: 4_000_000,
        });
        june.net_ore = 5_950_000;
        let text = String::from_utf8_lossy(&render_payslip(&june)).to_string();
        assert!(
            text.contains("uten forskuddstrekk"),
            "feriepengenes trekkfrihet skal forklares"
        );

        // The over-60 supplement is withheld, so only the rest is exempt.
        june.withholding_basis_ore = 3_920_000;
        let text = String::from_utf8_lossy(&render_payslip(&june)).to_string();
        assert!(
            text.contains("Feriepenger uten forskuddstrekk: 30") && text.contains("800,00 kr"),
            "{text}"
        );

        let mut desember = input();
        desember.month = 12;
        desember.half_withholding = true;
        let text = String::from_utf8_lossy(&render_payslip(&desember)).to_string();
        assert!(text.contains("Halvt forskuddstrekk"), "{text}");
    }

    #[test]
    fn a_reversed_runs_slip_says_so() {
        let mut i = input();
        i.reversed = true;
        let text = String::from_utf8_lossy(&render_payslip(&i)).to_string();
        assert!(text.contains("TILBAKEF"), "{text}");
    }

    #[test]
    fn the_year_to_date_heading_names_the_payment_year() {
        let mut december = input();
        december.month = 12;
        december.paid_date = date(2027, 1, 15);
        let text = String::from_utf8_lossy(&render_payslip(&december)).to_string();
        assert!(text.contains("HITTIL I 2027"), "{text}");
        assert!(text.contains("2026"), "the pay period stays: {text}");
    }

    /// The fødselsnummer must never end up in a document that travels.
    #[test]
    fn the_slip_shows_the_birth_date_not_the_nin() {
        let text = String::from_utf8_lossy(&render_payslip(&input())).to_string();
        assert!(text.contains("1993-02-26"));
        assert!(!text.contains("26829398612"));
    }

    #[test]
    fn the_slip_names_the_stored_method_and_no_guess_without_one() {
        let text = String::from_utf8_lossy(&render_payslip(&input())).to_string();
        assert!(text.contains("35,00 %, grunnlag"), "{text}");
        // A line from before migration 0080: no method rather than the
        // employee's card of today, which may not be the one it ran with.
        let mut old = input();
        old.withholding_method = None;
        let text = String::from_utf8_lossy(&render_payslip(&old)).to_string();
        assert!(text.contains(r"Forskuddstrekk \(grunnlag"), "{text}");
        assert!(
            !text.contains("frikort") && !text.contains("35,00 %"),
            "{text}"
        );
    }

    #[test]
    fn amounts_and_percentages_are_formatted_norwegian_style() {
        assert_eq!(kr(5_000_000), "50 000,00");
        assert_eq!(kr(-1_750_000), "-17 500,00");
        assert_eq!(kr(123_455), "1 234,55");
        assert_eq!(percent(3500), "35 %");
        assert_eq!(percent(1020), "10,20 %");
        assert_eq!(percent(1250), "12,50 %");
    }
}
