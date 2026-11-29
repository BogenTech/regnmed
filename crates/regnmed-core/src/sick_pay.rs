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

/// Half away from zero, as everywhere in payroll.
fn div_round(n: i64, d: i64) -> i64 {
    let (q, r) = (n / d, n % d);
    if 2 * r.abs() >= d { q + n.signum() } else { q }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
