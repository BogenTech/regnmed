//! Occupational pension: who has to have a scheme (docs/lonn.md
//! «Tjenestepensjon»). The provider and the premium's avgift are reported
//! by [`crate::amelding`].

/// One person working in the company.
#[derive(Debug, Clone, Copy)]
pub struct Position {
    /// Stillingsprosent, in basis points.
    pub percent_bp: i64,
    /// Owns shares in the company.
    pub owner: bool,
}

/// OTP-loven § 1 first ledd: the company has a) two people in at least 75 %,
/// b) one employee without ownership in at least 75 %, or c) people in at
/// least 20 % who together do at least two årsverk.
pub fn scheme_required(positions: &[Position]) -> bool {
    let mut full = positions.iter().filter(|p| p.percent_bp >= 7_500);
    let years: i64 = positions
        .iter()
        .map(|p| p.percent_bp)
        .filter(|p| *p >= 2_000)
        .sum();
    full.clone().count() >= 2 || full.any(|p| !p.owner) || years >= 20_000
}

#[cfg(test)]
mod tests {
    use super::*;

    fn required(positions: &[(i64, bool)]) -> bool {
        let positions: Vec<_> = positions
            .iter()
            .map(|&(percent, owner)| Position {
                percent_bp: percent * 100,
                owner,
            })
            .collect();
        scheme_required(&positions)
    }

    /// Skatteetaten's own examples for each of the three conditions.
    #[test]
    fn the_three_conditions_of_the_otp_act() {
        assert!(!required(&[]));
        // a) Two owners in full time, and not in half time.
        assert!(required(&[(75, true), (75, true), (20, false)]));
        assert!(!required(&[(50, true), (50, true), (50, false)]));
        // b) One employee without ownership; the owner alone is not enough.
        assert!(required(&[(100, false)]));
        assert!(!required(&[(100, true), (50, false)]));
        assert!(required(&[(75, false)]) && !required(&[(74, false)]));
        // c) Two årsverk, where positions under 20 % do not count.
        let mut many = vec![(20, false); 5];
        many.extend([(50, false); 4]);
        many.extend([(10, false); 2]);
        assert!(required(&many));
        assert!(!required(&[(20, false); 8]));
        assert!(!required(&[(19, false); 20]));
    }
}
