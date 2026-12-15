//! Justering av inngående mva for kapitalvarer (mval. kap. 9,
//! docs/anlegg.md, #86), pure side. Every amount is derived from the
//! register — the VAT at acquisition, the deduction share then, and the
//! share recorded for each later year — never stored.
//!
//! The rules, from the statute:
//! - a capital good is a driftsmiddel whose input VAT is at least
//!   50 000 kr, or fast eiendom whose building work carried at least
//!   100 000 kr in input VAT (§ 9-1 (2));
//! - the period is five financial years for a driftsmiddel and ten for
//!   fast eiendom, counting the year of acquisition or completion (§ 9-4);
//! - each year a fifth (tenth) of the VAT is adjusted by the change in
//!   the deduction percentage against the start of the period (§ 9-5 (1)
//!   and (2)), and not at all when the change is under ten percentage
//!   points (§ 9-5 (3));
//! - on transfer or cessation the rest of the period, the event year
//!   included, is adjusted at once (§ 9-5 (2));
//! - for a driftsmiddel sold with VAT, the adjustment cannot exceed 25 %
//!   of the consideration excluding VAT (§ 9-2 (2)).
//!
//! Positive amounts increase the input VAT (more deduction), negative
//! amounts reduce it — the ledger sign of the 2710 line.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// § 9-1 (2) a: maskiner, inventar og andre driftsmidler.
    Movable,
    /// § 9-1 (2) b: fast eiendom, ny-, på- eller ombygging.
    Property,
}

impl Kind {
    pub fn from_slug(slug: &str) -> Option<Kind> {
        match slug {
            "driftsmiddel" => Some(Kind::Movable),
            "fast_eiendom" => Some(Kind::Property),
            _ => None,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Kind::Movable => "driftsmiddel",
            Kind::Property => "fast_eiendom",
        }
    }

    /// § 9-4: years in the adjustment period.
    pub fn period_years(self) -> i32 {
        match self {
            Kind::Movable => 5,
            Kind::Property => 10,
        }
    }

    /// § 9-1 (2): the least input VAT that makes it a capital good.
    pub fn threshold_ore(self) -> i64 {
        match self {
            Kind::Movable => 50_000_00,
            Kind::Property => 100_000_00,
        }
    }
}

/// § 9-5 (3): changes under ten percentage points are not adjusted.
pub const THRESHOLD_BP: i32 = 1_000;

#[derive(Debug, Clone, Copy)]
pub struct CapitalGood {
    pub kind: Kind,
    /// The financial year of acquisition or completion: year 1.
    pub first_year: i32,
    /// Total input VAT on the acquisition (FMVA § 9-1-2 (1) d).
    pub total_vat_ore: i64,
    /// Deduction share at the start of the period, basis points.
    pub initial_bp: i32,
}

impl CapitalGood {
    pub fn last_year(&self) -> i32 {
        self.first_year + self.kind.period_years() - 1
    }

    pub fn in_period(&self, year: i32) -> bool {
        (self.first_year..=self.last_year()).contains(&year)
    }

    /// FMVA § 9-1-2 (1) e: the VAT deducted at acquisition.
    pub fn deducted_ore(&self) -> i64 {
        round(self.total_vat_ore as i128 * self.initial_bp as i128, 10_000)
    }

    /// The adjustment for `years` financial years at deduction share
    /// `bp`: one year is the annual adjustment, the rest of the period a
    /// samlet justering. Zero under the ten-point threshold. Rounded once,
    /// half away from zero, so a samlet justering is not the sum of
    /// separately rounded years.
    pub fn adjustment_ore(&self, bp: i32, years: i32) -> i64 {
        let change = bp - self.initial_bp;
        if change.abs() < THRESHOLD_BP {
            return 0;
        }
        round(
            self.total_vat_ore as i128 * change as i128 * years as i128,
            self.kind.period_years() as i128 * 10_000,
        )
    }

    /// Years left of the period from `year`, that year included (§ 9-5
    /// (2) third sentence). Zero after the period.
    pub fn remaining_years(&self, year: i32) -> i32 {
        (self.last_year() - year.max(self.first_year) + 1).max(0)
    }
}

/// § 9-2 (2): a driftsmiddel sold with VAT is adjusted as fully
/// deductible from then on, but by no more than 25 % of the
/// consideration excluding VAT.
pub fn sale_cap_ore(consideration_ex_vat_ore: i64) -> i64 {
    round(consideration_ex_vat_ore as i128 * 25, 100)
}

fn round(numerator: i128, denominator: i128) -> i64 {
    let half = denominator / 2;
    let q = if numerator >= 0 {
        (numerator + half) / denominator
    } else {
        (numerator - half) / denominator
    };
    q as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> CapitalGood {
        // 400 000 kr ex VAT, 100 000 kr VAT, 60 % deductible in 2026.
        CapitalGood {
            kind: Kind::Movable,
            first_year: 2026,
            total_vat_ore: 100_000_00,
            initial_bp: 6_000,
        }
    }

    #[test]
    fn a_fifth_per_year_times_the_change() {
        let m = machine();
        assert_eq!(m.last_year(), 2030);
        assert_eq!(m.deducted_ore(), 60_000_00);
        // 100 % in a later year: 1/5 × 100 000 × 40 % = 8 000 kr more.
        assert_eq!(m.adjustment_ore(10_000, 1), 8_000_00);
        // 20 %: 1/5 × 100 000 × −40 % = 8 000 kr back.
        assert_eq!(m.adjustment_ore(2_000, 1), -8_000_00);
    }

    #[test]
    fn under_ten_points_is_not_adjusted() {
        let m = machine();
        assert_eq!(m.adjustment_ore(6_999, 1), 0);
        assert_eq!(m.adjustment_ore(5_001, 1), 0);
        // Exactly ten points is adjusted.
        assert_eq!(m.adjustment_ore(7_000, 1), 2_000_00);
        assert_eq!(m.adjustment_ore(5_000, 1), -2_000_00);
    }

    #[test]
    fn samlet_justering_covers_the_rest_of_the_period() {
        let m = machine();
        // Transferred in 2028: 2028, 2029 and 2030 remain.
        assert_eq!(m.remaining_years(2028), 3);
        assert_eq!(m.remaining_years(2031), 0);
        assert_eq!(m.remaining_years(2025), 5);
        // Ceases at 0 %: 3/5 × 100 000 × −60 % = −36 000 kr.
        assert_eq!(m.adjustment_ore(0, 3), -36_000_00);
    }

    #[test]
    fn property_runs_ten_years_and_rounds_once() {
        let p = CapitalGood {
            kind: Kind::Property,
            first_year: 2026,
            total_vat_ore: 333_333_33,
            initial_bp: 10_000,
        };
        assert_eq!(p.last_year(), 2035);
        // Sold out of scope in 2029: seven years at 0 %.
        // 333 333,33 × 7/10 = 233 333,331 -> 233 333,33.
        assert_eq!(p.adjustment_ore(0, 7), -233_333_33);
        // One year rounds on its own: 33 333,333 -> 33 333,33.
        assert_eq!(p.adjustment_ore(0, 1), -33_333_33);
    }

    #[test]
    fn thresholds_and_sale_cap() {
        assert_eq!(Kind::Movable.threshold_ore(), 50_000_00);
        assert_eq!(Kind::Property.threshold_ore(), 100_000_00);
        assert_eq!(sale_cap_ore(10_000_00), 2_500_00);
        assert_eq!(Kind::from_slug("fast_eiendom"), Some(Kind::Property));
        assert_eq!(Kind::from_slug("bil"), None);
    }
}
