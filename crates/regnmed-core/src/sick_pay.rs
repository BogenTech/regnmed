//! The beregnet månedsinntekt in the employer's inntektsmelding for
//! sykepenger to Nav (docs/inntektsmelding.md, #184).
//!
//! [`monthly_income`] is folketrygdloven § 8-28 as regnmed's own payroll
//! lines show it: the average of what was REPORTED in the a-melding for
//! the three calendar months before the inntektsdato, divided by three
//! even when a month is empty. "Reported for a month" is the PAYMENT
//! month, the a-melding's `kalendermaaned` (`amelding::render`), and only
//! fastlønn and timelønn count: feriepenger and the trekkfrie
//! godtgjørelser do not (Nav's LPS wiki, «Inntekt»). The figure is a
//! SUGGESTION; Nav validates the inntektsmelding against a-ordningen, and
//! a person decides.
//!
//! Nav's wire models and the client live in `regnmed-gov::sick_pay`.

use chrono::{Datelike, NaiveDate};

/// What regnmed paid one employee in one payment month, counting only
/// what § 8-28 counts (fastlønn and timelønn).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaidMonth {
    pub year: i32,
    pub month: u32,
    pub pay_ore: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Month {
    pub year: i32,
    pub month: u32,
    /// `None` when regnmed paid nothing that month -- shown as such, never
    /// as a silent zero, since the usual reason is that the company used
    /// another system then.
    pub pay_ore: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthlyIncome {
    pub income_date: NaiveDate,
    /// The three months, oldest first.
    pub months: [Month; 3],
    /// Sum / 3, rounded half away from zero to whole øre.
    pub average_ore: i64,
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

/// § 8-28 second paragraph from regnmed's own payroll lines.
pub fn monthly_income(income_date: NaiveDate, paid: &[PaidMonth]) -> MonthlyIncome {
    let months = reference_months(income_date).map(|(year, month)| {
        let mut lines = paid
            .iter()
            .filter(|p| p.year == year && p.month == month)
            .peekable();
        let pay_ore = lines
            .peek()
            .is_some()
            .then(|| lines.map(|p| p.pay_ore).sum());
        Month {
            year,
            month,
            pay_ore,
        }
    });
    let sum: i64 = months.iter().filter_map(|m| m.pay_ore).sum();
    MonthlyIncome {
        income_date,
        months,
        average_ore: div_round(sum, 3),
    }
}

/// Half away from zero, as everywhere in payroll.
fn div_round(n: i64, d: i64) -> i64 {
    let (q, r) = (n / d, n % d);
    if 2 * r.abs() >= d { q + n.signum() } else { q }
}

/// A reason to depart from the three-month average (§ 8-28 third
/// paragraph) that regnmed can SEE in the employee register. Nav's codes
/// for them are `Nyansatt` and `VarigLoennsendring`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Departure {
    /// Started after the first day of the period.
    NewlyEmployed,
    /// A recorded varig lønnsendring between the start of the period and
    /// the inntektsdato.
    PermanentPayChange { from: NaiveDate },
}

/// Ferie, permisjon and stillingsprosent changes are not recorded with
/// dates, so they are never suggested. A suggestion only -- the amount is
/// still the person's to adjust.
pub fn suggested_departures(
    income_date: NaiveDate,
    employed_from: NaiveDate,
    last_salary_change: Option<NaiveDate>,
) -> Vec<Departure> {
    let (y, m) = reference_months(income_date)[0];
    let period_start = NaiveDate::from_ymd_opt(y, m, 1).expect("a valid month");
    let mut reasons = Vec::new();
    if employed_from > period_start {
        reasons.push(Departure::NewlyEmployed);
    }
    if let Some(from) = last_salary_change.filter(|d| *d > period_start && *d <= income_date) {
        reasons.push(Departure::PermanentPayChange { from });
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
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
    fn the_average_divides_by_three_even_when_a_month_is_missing() {
        let paid = [
            PaidMonth {
                year: 2026,
                month: 7,
                pay_ore: 4_500_000,
            },
            PaidMonth {
                year: 2026,
                month: 9,
                pay_ore: 5_000_000,
            },
            // The month of the inntektsdato itself is outside the period.
            PaidMonth {
                year: 2026,
                month: 10,
                pay_ore: 9_999_999,
            },
            PaidMonth {
                year: 2026,
                month: 9,
                pay_ore: 1,
            },
        ];
        let income = monthly_income(d("2026-10-01"), &paid);
        assert_eq!(income.months[0].pay_ore, Some(4_500_000));
        assert_eq!(income.months[1].pay_ore, None);
        assert_eq!(income.months[2].pay_ore, Some(5_000_001));
        // 9 500 001 / 3 = 3 166 667
        assert_eq!(income.average_ore, 3_166_667);
        assert_eq!(div_round(2, 3), 1);
        assert_eq!(div_round(1, 3), 0);
        assert_eq!(div_round(-2, 3), -1);
        assert_eq!(monthly_income(d("2026-10-01"), &[]).average_ore, 0);
    }

    #[test]
    fn departures_are_suggested_from_the_register_only() {
        let date = d("2026-10-01");
        assert_eq!(suggested_departures(date, d("2020-01-01"), None), vec![]);
        assert_eq!(
            suggested_departures(date, d("2026-08-15"), None),
            vec![Departure::NewlyEmployed]
        );
        // Started on the first day of the period: three full months.
        assert_eq!(suggested_departures(date, d("2026-07-01"), None), vec![]);
        assert_eq!(
            suggested_departures(date, d("2020-01-01"), Some(d("2026-09-01"))),
            vec![Departure::PermanentPayChange {
                from: d("2026-09-01")
            }]
        );
        // Before the period, or after the inntektsdato: no bearing.
        assert_eq!(
            suggested_departures(date, d("2020-01-01"), Some(d("2026-06-01"))),
            vec![]
        );
        assert_eq!(
            suggested_departures(date, d("2020-01-01"), Some(d("2026-10-02"))),
            vec![]
        );
    }
}
