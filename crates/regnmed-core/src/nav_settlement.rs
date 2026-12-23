//! Nav's «Oppgjørsrapport arbeidsgiver – refusjoner fra Nav» (`ref-arbg`,
//! formerly K27) as CSV: what Nav paid the employer and why
//! (docs/inntektsmelding.md §8.4, #490).
//!
//! The format is Nav's, from its generator `RefusjonsRapportGenerator.kt`
//! and the wiki page «CSV-format» (navikt/sokos-oppgjorsrapporter): one
//! line per posting, `;`-separated, CRLF, ISO-8859-1, exactly twelve
//! fields, no header row. The amount is øre as ten digits and a sign
//! character: `'-'` for a negative amount, `' '` otherwise.

use chrono::NaiveDate;

/// Ytelseskode `4`, «Sykepenger»: the only code regnmed claims on 1576.
/// Every other code (feriepenger, foreldrepenger, the
/// arbeidsgiverperiode refunds, `A` «Trekk/Tilbakebetaling") is booked
/// straight to 5800 when Nav pays it.
pub const SICK_PAY: char = '4';

/// One posting in the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Hovedenhet: the employer the report is for.
    pub orgnumber: String,
    /// Underenhet the employee is reported on.
    pub business_unit: String,
    /// Ytelseskode (nav.no/arbeidsgiver/oppgjorsrapport).
    pub code: char,
    pub nin: String,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub bank_account: String,
    pub amount_ore: i64,
}

/// Every line, or the first one that does not have Nav's shape. Never
/// quotes a line: it carries a fødselsnummer and a name.
pub fn parse(csv: &str) -> Result<Vec<Line>, String> {
    csv.split("\r\n")
        .flat_map(|l| l.split('\n'))
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(i, l)| line(l).map_err(|e| format!("linje {} i oppgjørsrapporten: {e}", i + 1)))
        .collect()
}

fn line(l: &str) -> Result<Line, String> {
    let f: Vec<&str> = l.split(';').collect();
    if f.len() != 12 {
        return Err(format!("{} felt, ikke 12", f.len()));
    }
    let digits = |s: &str, n: usize, what: &str| {
        (s.len() == n && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.to_string())
            .ok_or_else(|| format!("{what} er ikke {n} siffer"))
    };
    let code = match f[3].chars().collect::<Vec<_>>()[..] {
        [c] if c.is_ascii_alphanumeric() => c,
        _ => return Err("ytelseskoden er ikke ett tegn".into()),
    };
    Ok(Line {
        orgnumber: digits(f[1], 9, "organisasjonsnummeret")?,
        business_unit: digits(f[2], 9, "bedriftsnummeret")?,
        code,
        nin: digits(f[4], 11, "fødselsnummeret")?,
        from: date(f[5])?,
        bank_account: digits(f[6], 11, "kontonummeret")?,
        to: date(f[8])?,
        amount_ore: amount(f[9])?,
    })
}

fn date(s: &str) -> Result<Option<NaiveDate>, String> {
    if s == "00000000" {
        return Ok(None);
    }
    NaiveDate::parse_from_str(s, "%Y%m%d")
        .map(Some)
        .map_err(|_| "en dato er ikke ÅÅÅÅMMDD".into())
}

fn amount(s: &str) -> Result<i64, String> {
    // `get`, never `split_at`: a decoded byte above 0x7F is two bytes in
    // UTF-8, and slicing inside it would panic on Nav's data.
    let (Some(digits), Some(sign)) = (s.get(..10), s.get(10..)) else {
        return Err("beløpet er ikke ti siffer".into());
    };
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("beløpet er ikke ti siffer".into());
    }
    let ore: i64 = digits.parse().map_err(|_| "beløpet er for stort")?;
    match sign {
        " " => Ok(ore),
        "-" => Ok(-ore),
        _ => Err("beløpet har ikke fortegn («-» eller mellomrom)".into()),
    }
}

/// Nav's decimal-string kroner (`"1000.00"`, the metadata's `belop`) as
/// øre, exactly: never through a float.
pub fn kroner_to_ore(s: &str) -> Option<i64> {
    let (neg, s) = s.strip_prefix('-').map_or((false, s), |r| (true, r));
    let (kr, ore) = s.split_once('.').unwrap_or((s, "00"));
    let valid = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    if !valid(kr) || !valid(ore) || ore.len() > 2 {
        return None;
    }
    let ore: i64 = format!("{ore:0<2}").parse().ok()?;
    let v = kr.parse::<i64>().ok()?.checked_mul(100)?.checked_add(ore)?;
    Some(if neg { -v } else { v })
}

/// A report's money as (sykepenger, everything else): the sykepenger are
/// what can settle a refund claim on 1576, the rest is refund recognised
/// when Nav pays (5800).
pub fn split(lines: &[Line]) -> (i64, i64) {
    lines.iter().fold((0, 0), |(sick, rest), l| {
        if l.code == SICK_PAY {
            (sick + l.amount_ore, rest)
        } else {
            (sick, rest + l.amount_ore)
        }
    })
}

/// What the report takes off the avgiftsgrunnlag (folketrygdloven § 23-2
/// fifth ledd): the lønn and feriepenger refunded under §§ 8-20, 8-21 and
/// 22-3, which is every ytelse on Nav's list except `8` «Reisetilskudd»
/// (§ 8-14 refunds travel, not pay). `A` «Trekk/tilbakebetaling» counts
/// with its sign: only what was actually refunded is exempt. A code the
/// list does not have is left out, so the deduction is never too big for a
/// reason regnmed cannot name.
pub fn contribution_basis(lines: &[Line]) -> i64 {
    lines
        .iter()
        .filter(|l| l.code != '8' && code_name(l.code).is_some())
        .map(|l| l.amount_ore)
        .sum()
}

/// Nav's name for a ytelseskode (nav.no/arbeidsgiver/oppgjorsrapport,
/// updated 10.11.2026), or None for a code the list does not have.
pub fn code_name(code: char) -> Option<&'static str> {
    Some(match code {
        '1' => "Foreldrepenger ved adopsjon",
        '2' => "Foreldrepenger ved fødsel",
        '3' => "Svangerskapspenger",
        '4' => "Sykepenger",
        '5' => "Forsikret i arbeidsgiverperioden",
        '6' => "Stort sykefravær",
        '7' => "Gravide",
        '8' => "Reisetilskudd",
        '9' => "Pleiepenger",
        'A' => "Trekk/tilbakebetaling",
        'Z' => "Omsorgspenger",
        'Y' => "Opplæringspenger",
        'E' | 'F' | 'G' | 'H' | 'I' | 'J' | 'K' | 'M' => "Feriepenger",
        _ => return None,
    })
}

/// The voucher's documentation of a report: what Nav paid, per
/// ytelseskode, and the SHA-256 of Nav's own file -- with no name and no
/// fødselsnummer. Which employee was paid sykepenger is health data, and
/// a voucher is readable by anyone with BILAG_LES; the report itself stays
/// behind the sick-pay right (docs/inntektsmelding.md §8.4).
pub fn summary(
    id: i64,
    paid_on: NaiveDate,
    lines: &[Line],
    claim_ore: i64,
    sha256_hex: &str,
) -> String {
    use crate::money::Ore;
    let mut codes: Vec<(char, usize, i64)> = Vec::new();
    for l in lines {
        match codes.iter_mut().find(|(c, _, _)| *c == l.code) {
            Some(e) => (e.1, e.2) = (e.1 + 1, e.2 + l.amount_ore),
            None => codes.push((l.code, 1, l.amount_ore)),
        }
    }
    codes.sort_by_key(|&(c, _, _)| c);
    let total: i64 = lines.iter().map(|l| l.amount_ore).sum();
    let mut out = format!(
        "Oppgjørsrapport fra Nav (ref-arbg) {id}\r\nUtbetalt: {}\r\nSum: {} kr\r\n\r\nPer ytelseskode:\r\n",
        paid_on.format("%d.%m.%Y"),
        Ore(total)
    );
    for (code, count, ore) in codes {
        out += &format!(
            "  {code} {}: {count} linje(r), {} kr\r\n",
            code_name(code).unwrap_or("ukjent kode"),
            Ore(ore)
        );
    }
    out += &format!(
        "\r\nMot refusjonskrav (1576): {} kr\r\nRefusjon (5800): {} kr\r\n\r\nSHA-256 av Navs rapport: {sha256_hex}\r\nRapporten med navn og fødselsnummer ligger under Lønn → Sykepenger.\r\n",
        Ore(claim_ore),
        Ore(total - claim_ore)
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Nav's own example from the wiki page «CSV-format», plus one line
    // with code 4 and empty dates.
    const REPORT: &str = "0220;983887457;987654321;S;12345678901;20251001;12345678901;HANSEN KARI             ;20251031;0000025000 ;0000000000 ;00000000\r\n\
        0220;983887457;987654321;F;23456789012;20251101;12345678901;OLSEN OLE               ;20251130;0000015000-;0000000000 ;00000000\r\n\
        8020;983887457;987654321;4;34567890123;00000000;12345678901;SJØ ÅSE                  ;00000000;0001846154 ;0000000000 ;20261231\r\n";

    #[test]
    fn navs_example_parses() {
        let lines = parse(REPORT).unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].amount_ore, 25_000);
        assert_eq!(lines[1].amount_ore, -15_000);
        assert_eq!(lines[0].from, NaiveDate::from_ymd_opt(2025, 10, 1));
        assert_eq!(lines[2].code, '4');
        assert_eq!(lines[2].from, None);
        assert_eq!(lines[2].orgnumber, "983887457");
        assert_eq!(lines[2].business_unit, "987654321");
    }

    #[test]
    fn an_amount_with_a_wide_character_is_refused_not_a_panic() {
        assert!(amount("000000000\u{d8} ").is_err());
        assert!(amount("\u{d8}").is_err());
        assert_eq!(amount("0000000123-"), Ok(-123));
    }

    #[test]
    fn the_summary_names_no_one() {
        let lines = parse(REPORT).unwrap();
        let text = summary(
            42,
            NaiveDate::from_ymd_opt(2025, 11, 17).unwrap(),
            &lines,
            1_846_154,
            "ab",
        );
        assert!(
            text.contains("4 Sykepenger: 1 linje(r), 18461,54 kr"),
            "{text}"
        );
        assert!(text.contains("SHA-256 av Navs rapport: ab"), "{text}");
        for l in &lines {
            assert!(!text.contains(&l.nin), "{text}");
        }
        for name in ["HANSEN", "OLSEN", "SJØ"] {
            assert!(!text.contains(name), "{text}");
        }
    }

    #[test]
    fn sick_pay_is_split_from_the_rest() {
        let lines = parse(REPORT).unwrap();
        assert_eq!(split(&lines), (1_846_154, 10_000));
    }

    #[test]
    fn refunded_pay_counts_for_the_contribution_and_travel_does_not() {
        let mut lines = parse(REPORT).unwrap();
        // 'S' is in Nav's CSV example and not in its list of codes.
        assert_eq!(contribution_basis(&lines), 1_846_154 - 15_000);
        lines[0].code = '8';
        assert_eq!(contribution_basis(&lines), 1_846_154 - 15_000);
        lines[0].code = 'A';
        lines[0].amount_ore = -100_000;
        assert_eq!(contribution_basis(&lines), 1_846_154 - 115_000);
    }

    #[test]
    fn a_broken_line_is_refused_without_quoting_it() {
        let err = parse("0220;983887457;987654321;4;12345678901;20251001;12345678901;HANSEN KARI;20251031;0000025000+;0000000000 ;00000000").unwrap_err();
        assert!(err.contains("fortegn") && !err.contains("HANSEN"), "{err}");
        assert!(parse("a;b;c").unwrap_err().contains("3 felt"));
    }

    #[test]
    fn kroner_strings_are_exact() {
        assert_eq!(kroner_to_ore("1000.00"), Some(100_000));
        assert_eq!(kroner_to_ore("9093.5"), Some(909_350));
        assert_eq!(kroner_to_ore("-9908.00"), Some(-990_800));
        assert_eq!(kroner_to_ore("12"), Some(1_200));
        assert_eq!(kroner_to_ore("1.234"), None);
        assert_eq!(kroner_to_ore("1e3"), None);
    }
}
