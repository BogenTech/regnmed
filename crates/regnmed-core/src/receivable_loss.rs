//! Tap på krav (#83): how a lost receivable splits into the loss and the
//! VAT correction mval. § 4-7 allows.
//!
//! The correction is reported as a DEDUCTION on the input code that
//! mirrors the output code the sale was taxed on — Skatteetaten's rule
//! R038 accepts `tapPåKrav` only on codes 1, 11, 12 and 13. What is
//! written off is what is still open, spread over the invoice's VAT
//! groups in proportion to their gross, so a part-paid invoice loses
//! VAT in the same mix it was sold in.

use crate::vat::split_gross;

/// FMVA § 4-7-1 (1): the four grounds on which a claim counts as finally
/// lost. Stored on the write-off; it is the documentation a bokettersyn
/// asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ground {
    /// a. Tvangsinndrivelse eller inkasso har vært forgjeves.
    CollectionFailed,
    /// b. Kundefordring ikke innfridd seks måneder etter forfall, tross
    ///    minst tre purringer og slik aktivitet forholdene tilsier.
    UnpaidAfterReminders,
    /// c. Gjeldsmegling, konkurs, likvidasjon eller avvikling gjør det
    ///    klart at boet ikke gir dekning.
    Insolvency,
    /// d. Ellers helt klart at fordringen ikke kan oppfylles.
    OtherwiseClear,
}

impl Ground {
    pub const ALL: [Ground; 4] = [
        Ground::CollectionFailed,
        Ground::UnpaidAfterReminders,
        Ground::Insolvency,
        Ground::OtherwiseClear,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Ground::CollectionFailed => "collection_failed",
            Ground::UnpaidAfterReminders => "unpaid_after_reminders",
            Ground::Insolvency => "insolvency",
            Ground::OtherwiseClear => "otherwise_clear",
        }
    }

    pub fn parse(s: &str) -> Option<Ground> {
        Ground::ALL.into_iter().find(|g| g.as_str() == s)
    }

    /// What the user reads: the ground with its paragraph.
    pub fn description(self) -> &'static str {
        match self {
            Ground::CollectionFailed => {
                "Tvangsinndrivelse eller inkasso har vært forgjeves (FMVA § 4-7-1 første ledd bokstav a)"
            }
            Ground::UnpaidAfterReminders => {
                "Ikke betalt seks måneder etter forfall tross minst tre purringer (FMVA § 4-7-1 første ledd bokstav b)"
            }
            Ground::Insolvency => {
                "Gjeldsmegling, konkurs, likvidasjon eller avvikling gir ikke dekning (FMVA § 4-7-1 første ledd bokstav c)"
            }
            Ground::OtherwiseClear => {
                "Ellers helt klart at kravet ikke kan bli betalt (FMVA § 4-7-1 første ledd bokstav d)"
            }
        }
    }
}

/// The input code a loss on a sale taxed under `output_code` is deducted
/// on; `None` when the sale carried no output VAT to correct.
pub fn deduction_code(output_code: &str) -> Option<&'static str> {
    match output_code {
        "3" => Some("1"),
        "31" => Some("11"),
        "32" => Some("12"),
        "33" => Some("13"),
        _ => None,
    }
}

/// One line of a write-off: `basis_ore` goes to the loss account under
/// `deduction_code` (none: a loss without VAT), `vat_ore` to input VAT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LossPart {
    pub deduction_code: Option<&'static str>,
    pub basis_ore: i64,
    pub vat_ore: i64,
}

/// Spreads `amount_ore` over the weights in proportion, by largest
/// remainder, so the parts sum to the amount exactly.
fn allocate(amount_ore: i64, weights: &[i64]) -> Vec<i64> {
    let total: i128 = weights.iter().map(|w| i128::from(*w)).sum();
    if total == 0 {
        return vec![0; weights.len()];
    }
    let mut parts: Vec<(i64, i128)> = weights
        .iter()
        .map(|w| {
            let exact = i128::from(amount_ore) * i128::from(*w);
            ((exact / total) as i64, exact % total)
        })
        .collect();
    let mut left = amount_ore - parts.iter().map(|p| p.0).sum::<i64>();
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by(|a, b| parts[*b].1.cmp(&parts[*a].1));
    for i in order {
        if left == 0 {
            break;
        }
        parts[i].0 += 1;
        left -= 1;
    }
    parts.into_iter().map(|p| p.0).collect()
}

/// Splits a lost (or recovered) `amount_ore` over the invoice's groups —
/// `(output code or None, gross øre)` — into loss parts, each VAT part at
/// `rate_bp(deduction code)`. Zero parts are left out; the parts always
/// sum to `amount_ore`.
pub fn split(
    amount_ore: i64,
    groups: &[(Option<String>, i64)],
    rate_bp: impl Fn(&str) -> i64,
) -> Vec<LossPart> {
    let weights: Vec<i64> = groups.iter().map(|g| g.1).collect();
    groups
        .iter()
        .zip(allocate(amount_ore, &weights))
        .filter(|(_, part)| *part != 0)
        .map(
            |((code, _), part)| match code.as_deref().and_then(deduction_code) {
                Some(deduction) => {
                    let (basis_ore, vat_ore) = split_gross(part, rate_bp(deduction));
                    LossPart {
                        deduction_code: Some(deduction),
                        basis_ore,
                        vat_ore,
                    }
                }
                None => LossPart {
                    deduction_code: None,
                    basis_ore: part,
                    vat_ore: 0,
                },
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rates(code: &str) -> i64 {
        match code {
            "1" => 2500,
            "11" => 1500,
            _ => panic!("unexpected code {code}"),
        }
    }

    #[test]
    fn a_whole_invoice_at_25_percent_splits_into_loss_and_deduction() {
        let parts = split(12_500_00, &[(Some("3".into()), 12_500_00)], rates);
        assert_eq!(
            parts,
            vec![LossPart {
                deduction_code: Some("1"),
                basis_ore: 10_000_00,
                vat_ore: 2_500_00
            }]
        );
    }

    #[test]
    fn a_part_paid_mixed_invoice_loses_vat_in_the_mix_it_was_sold_in() {
        // 1 250 kr at 25 %, 1 150 kr at 15 %, 100 kr without VAT; 1 000 kr paid.
        let groups = [
            (Some("3".into()), 1_250_00),
            (Some("31".into()), 1_150_00),
            (None, 100_00),
        ];
        let parts = split(1_500_00, &groups, rates);
        assert_eq!(
            parts.iter().map(|p| p.basis_ore + p.vat_ore).sum::<i64>(),
            1_500_00
        );
        assert_eq!(parts[0].deduction_code, Some("1"));
        assert_eq!(parts[0].basis_ore + parts[0].vat_ore, 750_00);
        assert_eq!(parts[0].vat_ore, 150_00);
        assert_eq!(parts[1].deduction_code, Some("11"));
        assert_eq!(parts[1].basis_ore + parts[1].vat_ore, 690_00);
        assert_eq!(parts[1].vat_ore, 90_00);
        assert_eq!(
            parts[2],
            LossPart {
                deduction_code: None,
                basis_ore: 60_00,
                vat_ore: 0
            }
        );
    }

    #[test]
    fn odd_øre_land_on_the_largest_remainder_and_the_sum_is_exact() {
        let groups = [
            (Some("3".into()), 1),
            (Some("3".into()), 1),
            (Some("3".into()), 1),
        ];
        let parts = split(2, &groups, rates);
        assert_eq!(
            parts.iter().map(|p| p.basis_ore + p.vat_ore).sum::<i64>(),
            2
        );
        assert_eq!(parts.len(), 2, "a zero part is left out");
    }

    #[test]
    fn exempt_and_zero_rated_sales_have_nothing_to_correct() {
        assert_eq!(deduction_code("5"), None);
        assert_eq!(deduction_code("6"), None);
        assert_eq!(deduction_code("1"), None, "an input code is no sale");
        assert_eq!(deduction_code("32"), Some("12"));
        assert_eq!(deduction_code("33"), Some("13"));
    }

    #[test]
    fn grounds_round_trip() {
        for g in Ground::ALL {
            assert_eq!(Ground::parse(g.as_str()), Some(g));
        }
        assert_eq!(Ground::parse("b"), None);
    }
}
