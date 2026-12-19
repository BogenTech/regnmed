//! The beregnet månedsinntekt in the employer's inntektsmelding for
//! sykepenger to Nav (docs/inntektsmelding.md §6, #184).
//!
//! [`monthly_income`] is folketrygdloven § 8-28 as regnmed's own payroll
//! lines show it: the average of what was REPORTED in the a-melding for
//! the three calendar months before the inntektsdato. "Reported for a
//! month" is the PAYMENT month, the a-melding's `kalendermaaned`
//! (`amelding::render`), and only fastlønn and timelønn count:
//! feriepenger and the trekkfrie godtgjørelser do not (§ 8-29).
//!
//! The statute shortens the period twice, and both are applied here:
//! «I et arbeidsforhold som har vart så kort tid at det ikke er rapportert
//! inntekt til a-ordningen for tre hele kalendermåneder, skal dette
//! kortere tidsrommet legges til grunn», and after a varig lønnsendring
//! «skal tidsrommet etter lønnsendringen legges til grunn». A month counts
//! only when it is WHOLE inside the period that remains, so a month the
//! employee started or got the raise in the middle of is left out. With no
//! whole month left, the agreed monthly salary is used, as nav.no does for
//! a new employer («ut fra lønn og startdato»).
//!
//! The figure is a SUGGESTION: Nav validates the inntektsmelding against
//! a-ordningen, and a person decides.
//!
//! Nav's wire models and the client live in `regnmed-gov::sick_pay`.

use chrono::{Datelike, NaiveDate};

/// What regnmed paid one employee in one payment month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaidMonth {
    pub year: i32,
    pub month: u32,
    /// Fastlønn and timelønn, what § 8-28 counts.
    pub pay_ore: i64,
    /// Feriepenger were paid this month, typically with a ferietrekk in
    /// the salary that § 8-28 does not want either (nav.no: the ordinary
    /// salary is used instead).
    pub holiday_pay: bool,
}

/// What the employee register says about the employment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Employment {
    pub employed_from: NaiveDate,
    /// The start date when there has been no change since (the a-melding
    /// convention, docs/lonn.md).
    pub last_salary_change: Option<NaiveDate>,
    pub agreed_monthly_ore: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Month {
    pub year: i32,
    pub month: u32,
    /// `None` when regnmed paid nothing that month -- shown as such, never
    /// as a silent zero, since the usual reason is that the company used
    /// another system then.
    pub pay_ore: Option<i64>,
    /// Part of the average: whole inside the period after a start date or
    /// a varig lønnsendring.
    pub counted: bool,
    pub holiday_pay: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// The main rule: all three months, divided by three even when a month
    /// had no payroll run in regnmed.
    ThreeMonths,
    /// Fewer whole months, after a start date or a varig lønnsendring.
    ShorterPeriod,
    /// No whole month left: the agreed monthly salary.
    AgreedSalary,
    /// No whole month and no agreed monthly salary (hourly pay): a person
    /// must set the amount.
    None,
}

/// A reason to depart from the three-month average that regnmed can SEE.
/// Nav's codes: `Nyansatt`, `VarigLoennsendring`, `Ferietrekk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Departure {
    NewlyEmployed,
    PermanentPayChange { from: NaiveDate },
    HolidayDeduction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthlyIncome {
    pub income_date: NaiveDate,
    /// The three months, oldest first.
    pub months: [Month; 3],
    pub basis: Basis,
    /// Rounded half away from zero to whole øre; `None` with [`Basis::None`].
    pub average_ore: Option<i64>,
    /// Ferie, permisjon and stillingsprosent changes are not recorded with
    /// dates and are never suggested. A suggested ferietrekk does not
    /// change the amount: that is the person's to adjust.
    pub departures: Vec<Departure>,
}

/// The three calendar months before the month of `income_date`, oldest
/// first.
pub fn reference_months(income_date: NaiveDate) -> [(i32, u32); 3] {
    let back = |n: i32| {
        let m = income_date.year() * 12 + income_date.month0() as i32 - n;
        (m.div_euclid(12), m.rem_euclid(12) as u32 + 1)
    };
    [back(3), back(2), back(1)]
}

fn first_day(year: i32, month: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, 1).expect("a valid month")
}

pub fn monthly_income(
    income_date: NaiveDate,
    employment: Employment,
    paid: &[PaidMonth],
) -> MonthlyIncome {
    let reference = reference_months(income_date);
    let period_start = first_day(reference[0].0, reference[0].1);
    let mut departures = Vec::new();
    if employment.employed_from > period_start {
        departures.push(Departure::NewlyEmployed);
    }
    // Recorded as the start date when nothing has changed since: that is
    // no change at all.
    let change = employment
        .last_salary_change
        .filter(|d| *d > period_start && *d <= income_date && *d > employment.employed_from);
    if let Some(from) = change {
        departures.push(Departure::PermanentPayChange { from });
    }
    let counted_from = change.map_or(employment.employed_from, |c| {
        c.max(employment.employed_from)
    });

    let months = reference.map(|(year, month)| {
        let mut lines = paid
            .iter()
            .filter(|p| p.year == year && p.month == month)
            .peekable();
        let any = lines.peek().is_some();
        let (pay, holiday_pay) = lines.fold((0, false), |(sum, h), p| {
            (sum + p.pay_ore, h || p.holiday_pay)
        });
        Month {
            year,
            month,
            pay_ore: any.then_some(pay),
            counted: first_day(year, month) >= counted_from,
            holiday_pay,
        }
    });
    if months.iter().any(|m| m.counted && m.holiday_pay) {
        departures.push(Departure::HolidayDeduction);
    }

    let counted = months.iter().filter(|m| m.counted).count() as i64;
    let sum: i64 = months
        .iter()
        .filter(|m| m.counted)
        .filter_map(|m| m.pay_ore)
        .sum();
    let (basis, average_ore) = match (counted, employment.agreed_monthly_ore) {
        (3, _) => (Basis::ThreeMonths, Some(div_round(sum, 3))),
        (0, Some(agreed)) => (Basis::AgreedSalary, Some(agreed)),
        (0, None) => (Basis::None, None),
        (n, _) => (Basis::ShorterPeriod, Some(div_round(sum, n))),
    };
    MonthlyIncome {
        income_date,
        months,
        basis,
        average_ore,
        departures,
    }
}

/// The arbeidsgiverperiode is 16 calendar days (folketrygdloven § 8-19).
pub const EMPLOYER_PERIOD_DAYS: i64 = 16;

/// A SUGGESTED arbeidsgiverperiode from the forespørsel's egenmelding and
/// sykmelding periods: their first 16 calendar days, oldest first. Days
/// absent count across a gap of fewer than 16 days at work (§ 8-19
/// third paragraph: «Når arbeidstakeren har vært arbeidsfør i mindre enn
/// 16 kalenderdager mellom to fraværsperioder, skal fraværsdagene i den
/// nye perioden regnes med»); a gap of 16 days or more starts a new count.
/// A person confirms the result: Nav only asks for it, and the employer
/// knows about absences regnmed does not.
pub fn employer_period(periods: &[(NaiveDate, NaiveDate)]) -> Vec<(NaiveDate, NaiveDate)> {
    let mut sorted: Vec<_> = periods.iter().copied().filter(|(f, t)| f <= t).collect();
    sorted.sort();
    let mut merged: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    for (from, to) in sorted {
        match merged.last_mut() {
            Some(last) if from <= last.1 + chrono::Days::new(1) => last.1 = last.1.max(to),
            _ => merged.push((from, to)),
        }
    }
    let mut out: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    let mut counted = 0;
    for (from, to) in merged {
        // 16 or more days at work in between (from - last - 1) start a new count.
        if let Some(&(_, last)) = out.last()
            && (from - last).num_days() > EMPLOYER_PERIOD_DAYS
        {
            out.clear();
            counted = 0;
        }
        let days = (to - from).num_days() + 1;
        let take = days.min(EMPLOYER_PERIOD_DAYS - counted);
        out.push((from, from + chrono::Days::new(take as u64 - 1)));
        counted += take;
        if counted == EMPLOYER_PERIOD_DAYS {
            break;
        }
    }
    out
}

/// Nav's own check on `arbeidsgiverTlf` (navikt/hag-domene-inntektsmelding,
/// `ValidateUtils.kt`): 8–15 digits, or 10–17 digits after a `+` or `00`
/// prefix (the prefix's zeros counted). Spaces are not digits; strip them
/// first with [`normalize_phone`].
pub fn is_valid_phone(phone: &str) -> bool {
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(rest) = phone.strip_prefix('+') {
        all_digits(rest) && (10..=17).contains(&rest.len())
    } else if phone.starts_with("00") {
        all_digits(phone) && (10..=17).contains(&phone.len())
    } else {
        all_digits(phone) && (8..=15).contains(&phone.len())
    }
}

/// "22 22 22 22" -> "22222222": what is stored and sent.
pub fn normalize_phone(phone: &str) -> String {
    phone.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Nav's pattern for `kontaktinformasjon`: `^[.A-Za-zæøåÆØÅ0-9, _-]{2,64}$`
/// (learned from a 400 in test: «André» was refused). Folds accented
/// Latin letters to their base letter, drops anything else, and gives
/// None when fewer than two characters are left -- the field is optional,
/// and a name is better missing than refused.
pub fn contact_name(name: &str) -> Option<String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || "æøåÆØÅ., _-".contains(c);
    let fold = |c: char| -> &'static str {
        match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'ā' | 'ă' | 'ą' => "a",
            'ç' | 'ć' | 'č' => "c",
            'ď' | 'đ' | 'ð' => "d",
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => "i",
            'ł' | 'ľ' | 'ĺ' => "l",
            'ñ' | 'ń' | 'ň' | 'ŋ' => "n",
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ō' | 'ő' => "o",
            'ŕ' | 'ř' => "r",
            'ś' | 'š' | 'ş' => "s",
            'ß' => "ss",
            'ť' | 'ţ' | 'ŧ' => "t",
            'þ' => "th",
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => "u",
            'ý' | 'ÿ' => "y",
            'ź' | 'ż' | 'ž' => "z",
            _ => "",
        }
    };
    let mut out = String::new();
    for c in name.chars() {
        if allowed(c) {
            out.push(c);
        } else if c.is_uppercase() {
            let lower = c.to_lowercase().next().unwrap_or(c);
            let base = if allowed(lower) {
                lower.to_string()
            } else {
                fold(lower).into()
            };
            out.push_str(&base.to_uppercase());
        } else if c.is_whitespace() {
            out.push(' ');
        } else {
            out.push_str(fold(c));
        }
    }
    let out: String = out
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(64)
        .collect();
    let out = out.trim_end().to_string();
    (out.chars().count() >= 2).then_some(out)
}

/// Nav pays sykepenger for five days a week (folketrygdloven § 8-11) at
/// 1/260 of the yearly basis (§ 8-28 fifth paragraph's «årlig inntekt»
/// divided by 260), and never above 6G a year (§ 8-10).
pub const PAY_DAYS_PER_YEAR: i64 = 260;

/// The refund claim per calendar month, keyed by the month's first day:
/// what the employer may expect back from Nav for the sick days the
/// inntektsmelding claims refund for (docs/inntektsmelding.md §8, #490).
///
/// A day counts when it is a weekday inside a sykmelding period, after the
/// arbeidsgiverperiode and no later than `through`. Its amount is the
/// refund in effect that day (`monthly_ore`, then each change from its
/// date; 0 stops it) × 12 / 260, capped at 6G / 260. Each month is rounded
/// once, half away from zero. An ESTIMATE in Skattedirektoratet's sense
/// («beløpet må kunne fastslås med rimelig sikkerhet»): sykmeldingsgrad is
/// not in the forespørsel, so a graded sick leave is claimed in full, and
/// Nav's oppgjørsrapport settles the difference.
///
/// `basic_amount_on` is G on a day; a day without it is an error, never a
/// claim without the cap.
pub fn refund_claims(
    sick_leave: &[(NaiveDate, NaiveDate)],
    employer_period: &[(NaiveDate, NaiveDate)],
    monthly_ore: i64,
    changes: &[(NaiveDate, i64)],
    basic_amount_on: impl Fn(NaiveDate) -> Option<i64>,
    through: NaiveDate,
) -> Result<std::collections::BTreeMap<NaiveDate, i64>, String> {
    let employer_end = employer_period.iter().map(|&(_, to)| to).max();
    let mut changes = changes.to_vec();
    changes.sort();
    let mut sorted: Vec<_> = sick_leave.iter().copied().filter(|(f, t)| f <= t).collect();
    sorted.sort();
    // Twelfths of a krone-øre per day, summed per month before one division.
    let mut sums: std::collections::BTreeMap<NaiveDate, i64> = Default::default();
    let mut next = NaiveDate::MIN;
    for (from, to) in sorted {
        let mut day = from.max(next);
        while day <= to.min(through) {
            let weekday = day.weekday().num_days_from_monday() < 5;
            if weekday && employer_end.is_none_or(|end| day > end) {
                let amount = changes
                    .iter()
                    .rev()
                    .find(|(f, _)| *f <= day)
                    .map_or(monthly_ore, |&(_, a)| a);
                let g = basic_amount_on(day)
                    .ok_or_else(|| format!("grunnbeløpet mangler for {day}"))?;
                let month = day.with_day(1).expect("day 1 exists");
                *sums.entry(month).or_default() += (amount * 12).min(6 * g);
            }
            day = day.succ_opt().expect("a next day");
        }
        next = next.max(to.succ_opt().expect("a next day"));
    }
    Ok(sums
        .into_iter()
        .map(|(m, yearly)| (m, div_round(yearly, PAY_DAYS_PER_YEAR)))
        .filter(|&(_, ore)| ore != 0)
        .collect())
}

/// Half away from zero, as everywhere in payroll.
fn div_round(n: i64, d: i64) -> i64 {
    let (q, r) = (n / d, n % d);
    if 2 * r.abs() >= d { q + n.signum() } else { q }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: i64 = 13_654_900;

    #[test]
    fn a_refund_claim_counts_weekdays_after_the_employer_period() {
        // Sick 2026-10-05 (Mon) to 2026-11-15, employer period 16 days to
        // 10-20. Weekdays 10-21..10-30 = 8, 11-02..11-13 = 10.
        let claims = refund_claims(
            &[(d("2026-10-05"), d("2026-11-15"))],
            &[(d("2026-10-05"), d("2026-10-20"))],
            5_200_000,
            &[],
            |_| Some(G),
            d("2026-11-30"),
        )
        .unwrap();
        // 52 000 kr × 12 / 260 = 2 400 kr a day.
        assert_eq!(claims[&d("2026-10-01")], 8 * 240_000);
        assert_eq!(claims[&d("2026-11-01")], 10 * 240_000);
        assert_eq!(claims.len(), 2);
    }

    #[test]
    fn a_refund_claim_stops_at_through_and_follows_changes() {
        let claims = refund_claims(
            &[(d("2026-10-01"), d("2026-12-31"))],
            &[],
            5_200_000,
            // Halved from November, stopped from 11-16.
            &[(d("2026-11-16"), 0), (d("2026-11-01"), 2_600_000)],
            |_| Some(G),
            d("2026-11-30"),
        )
        .unwrap();
        // October: 22 weekdays in full. November: 11-02..11-13 = 10 at half.
        assert_eq!(claims[&d("2026-10-01")], 22 * 240_000);
        assert_eq!(claims[&d("2026-11-01")], 10 * 120_000);
        assert!(!claims.contains_key(&d("2026-12-01")));
    }

    #[test]
    fn a_refund_claim_is_capped_at_six_g_and_needs_g() {
        let claims = refund_claims(
            &[(d("2026-10-01"), d("2026-10-31"))],
            &[],
            10_000_000,
            &[],
            |_| Some(G),
            d("2026-10-31"),
        )
        .unwrap();
        // 6G / 260 a day, 22 weekdays, rounded once.
        assert_eq!(claims[&d("2026-10-01")], div_round(22 * 6 * G, 260));
        let missing = refund_claims(
            &[(d("2026-10-01"), d("2026-10-31"))],
            &[],
            5_200_000,
            &[],
            |_| None,
            d("2026-10-31"),
        );
        assert!(missing.unwrap_err().contains("grunnbeløpet"));
    }

    #[test]
    fn overlapping_sick_leave_is_not_claimed_twice() {
        let once = refund_claims(
            &[(d("2026-10-01"), d("2026-10-31"))],
            &[],
            5_200_000,
            &[],
            |_| Some(G),
            d("2026-10-31"),
        )
        .unwrap();
        let twice = refund_claims(
            &[
                (d("2026-10-01"), d("2026-10-20")),
                (d("2026-10-10"), d("2026-10-31")),
            ],
            &[],
            5_200_000,
            &[],
            |_| Some(G),
            d("2026-10-31"),
        )
        .unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn a_contact_name_fits_navs_pattern() {
        assert_eq!(
            contact_name("André Biseth").as_deref(),
            Some("Andre Biseth")
        );
        assert_eq!(contact_name("Kari Lønn").as_deref(), Some("Kari Lønn"));
        assert_eq!(
            contact_name("ÉMILE Öberg-Weiß").as_deref(),
            Some("EMILE Oberg-Weiss")
        );
        assert_eq!(
            contact_name("  Ola   (regnskap)  Nordmann ").as_deref(),
            Some("Ola regnskap Nordmann")
        );
        assert_eq!(contact_name("Áŋŋá İnger").as_deref(), Some("Anna Inger"));
        assert_eq!(contact_name("李"), None);
        assert_eq!(contact_name("A"), None);
        assert_eq!(contact_name(&"x".repeat(80)).map(|s| s.len()), Some(64));
    }

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn paid(month: u32, pay_ore: i64) -> PaidMonth {
        PaidMonth {
            year: 2026,
            month,
            pay_ore,
            holiday_pay: false,
        }
    }

    fn since(start: &str) -> Employment {
        Employment {
            employed_from: d(start),
            // The a-melding convention: the start date until a raise.
            last_salary_change: Some(d(start)),
            agreed_monthly_ore: Some(4_500_000),
        }
    }

    #[test]
    fn the_reference_months_are_the_three_before_the_month() {
        assert_eq!(
            reference_months(d("2026-04-15")),
            [(2026, 1), (2026, 2), (2026, 3)]
        );
        assert_eq!(
            reference_months(d("2026-02-01")),
            [(2025, 11), (2025, 12), (2026, 1)]
        );
    }

    #[test]
    fn the_main_rule_divides_by_three_even_when_a_month_is_missing() {
        let lines = [
            paid(7, 4_500_000),
            paid(9, 5_000_000),
            // The month of the inntektsdato itself is outside the period.
            paid(10, 9_999_999),
            paid(9, 1),
        ];
        let income = monthly_income(d("2026-10-01"), since("2020-01-01"), &lines);
        assert_eq!(income.basis, Basis::ThreeMonths);
        assert_eq!(income.months[0].pay_ore, Some(4_500_000));
        assert_eq!(income.months[1].pay_ore, None);
        assert_eq!(income.months[2].pay_ore, Some(5_000_001));
        // 9 500 001 / 3 = 3 166 667
        assert_eq!(income.average_ore, Some(3_166_667));
        assert_eq!(income.departures, vec![]);
        assert_eq!(div_round(2, 3), 1);
        assert_eq!(div_round(1, 3), 0);
        assert_eq!(div_round(-2, 3), -1);
    }

    #[test]
    fn a_new_hire_is_averaged_over_the_whole_months_worked() {
        // Started 15 August: August is not whole, September is.
        let lines = [paid(8, 2_200_000), paid(9, 4_500_000)];
        let income = monthly_income(d("2026-10-01"), since("2026-08-15"), &lines);
        assert_eq!(income.basis, Basis::ShorterPeriod);
        assert_eq!(income.months.map(|m| m.counted), [false, false, true]);
        assert_eq!(income.average_ore, Some(4_500_000));
        // The start date stored as the last change is no change.
        assert_eq!(income.departures, vec![Departure::NewlyEmployed]);

        // Started on the first day of the period: the main rule.
        let income = monthly_income(d("2026-10-01"), since("2026-07-01"), &lines);
        assert_eq!(income.basis, Basis::ThreeMonths);
        assert_eq!(income.departures, vec![]);
    }

    #[test]
    fn without_a_whole_month_the_agreed_salary_is_used() {
        let lines = [paid(9, 1_000_000)];
        let income = monthly_income(d("2026-10-01"), since("2026-09-20"), &lines);
        assert_eq!(income.basis, Basis::AgreedSalary);
        assert_eq!(income.average_ore, Some(4_500_000));

        let hourly = Employment {
            agreed_monthly_ore: None,
            ..since("2026-09-20")
        };
        let income = monthly_income(d("2026-10-01"), hourly, &lines);
        assert_eq!(income.basis, Basis::None);
        assert_eq!(income.average_ore, None);
    }

    #[test]
    fn after_a_permanent_pay_change_only_the_months_after_it_count() {
        let raise = Employment {
            last_salary_change: Some(d("2026-08-01")),
            ..since("2020-01-01")
        };
        let lines = [paid(7, 4_000_000), paid(8, 5_000_000), paid(9, 5_000_000)];
        let income = monthly_income(d("2026-10-01"), raise, &lines);
        assert_eq!(income.basis, Basis::ShorterPeriod);
        assert_eq!(income.average_ore, Some(5_000_000));
        assert_eq!(
            income.departures,
            vec![Departure::PermanentPayChange {
                from: d("2026-08-01")
            }]
        );
        // Before the period, or after the inntektsdato: no bearing.
        for date in ["2026-06-01", "2026-10-02"] {
            let other = Employment {
                last_salary_change: Some(d(date)),
                ..raise
            };
            let income = monthly_income(d("2026-10-01"), other, &lines);
            assert_eq!(income.basis, Basis::ThreeMonths, "{date}");
            assert_eq!(income.departures, vec![], "{date}");
        }
    }

    #[test]
    fn a_month_with_holiday_pay_is_marked_and_ferietrekk_suggested() {
        let lines = [
            paid(7, 4_500_000),
            PaidMonth {
                holiday_pay: true,
                ..paid(8, 2_000_000)
            },
            paid(9, 4_500_000),
        ];
        let income = monthly_income(d("2026-10-01"), since("2020-01-01"), &lines);
        assert!(income.months[1].holiday_pay);
        assert_eq!(income.departures, vec![Departure::HolidayDeduction]);
        // Suggested, never applied: the person sets the ordinary salary.
        assert_eq!(income.average_ore, Some(3_666_667));
    }
    #[test]
    fn the_employer_period_is_the_first_sixteen_days_of_absence() {
        let p = |a: &str, b: &str| (d(a), d(b));
        // One long sykmelding: its first 16 days (the live case, 2026-12-16).
        assert_eq!(
            employer_period(&[p("2026-11-16", "2026-12-06")]),
            vec![p("2026-11-16", "2026-12-01")]
        );
        // Egenmelding first, then sykmelding right after: one run of days.
        assert_eq!(
            employer_period(&[p("2026-11-16", "2026-12-06"), p("2026-11-13", "2026-11-15")]),
            vec![p("2026-11-13", "2026-11-28")]
        );
        // A short gap at work: both periods count, the gap does not.
        assert_eq!(
            employer_period(&[p("2026-10-01", "2026-10-05"), p("2026-10-10", "2026-10-31")]),
            vec![p("2026-10-01", "2026-10-05"), p("2026-10-10", "2026-10-20")]
        );
        // Sixteen days at work start the count again.
        assert_eq!(
            employer_period(&[p("2026-09-01", "2026-09-03"), p("2026-09-20", "2026-10-31")]),
            vec![p("2026-09-20", "2026-10-05")]
        );
        // Fewer than 16 days of absence in all: all of them.
        assert_eq!(
            employer_period(&[p("2026-11-02", "2026-11-04")]),
            vec![p("2026-11-02", "2026-11-04")]
        );
        assert!(employer_period(&[]).is_empty());
    }

    #[test]
    fn phone_numbers_follow_navs_rule() {
        for ok in ["22222222", "+4722222222", "004722222222", "123456789012345"] {
            assert!(is_valid_phone(ok), "{ok}");
        }
        for bad in [
            "2222222",
            "1234567890123456",
            "+47222222",
            "22 22 22 22",
            "",
            "+",
            "abcdefgh",
        ] {
            assert!(!is_valid_phone(bad), "{bad}");
        }
        assert_eq!(normalize_phone(" 22 22 22 22 "), "22222222");
    }
}
