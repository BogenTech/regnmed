//! Utgående faktura: pure computation — line amounts, VAT, KID, and the
//! ledger voucher an invoice posts.
//!
//! All in integer øre with half-away-from-zero rounding. A kreditnota is
//! the same computation over negated quantities, so signs flow through
//! naturally.

use chrono::NaiveDate;

use crate::vat::vat_of_base;
use crate::voucher::{EntryDraft, VoucherDraft};
use crate::{LedgerError, Ore};

#[derive(Debug, Clone)]
pub struct InvoiceLineInput {
    pub description: String,
    /// Revenue account the line posts to (e.g. 3000).
    pub account_number: String,
    /// Thousandths: 1 stk = 1000. Negative on kreditnotaer.
    pub quantity_milli: i64,
    pub unit_price_ore: i64,
    /// Line discount in basis points (#94): 1 000 = 10 %. 0 = none.
    pub discount_bp: i64,
    pub vat_code: Option<String>,
    /// Rate valid on the invoice date, resolved by the caller from the
    /// dated rate table. 0 for zero-rate/no-VAT codes.
    pub rate_bp: i64,
    /// Dimensions for the revenue line (docs/dimensjoner.md).
    pub department: Option<String>,
    pub project: Option<String>,
}

#[derive(Debug)]
pub struct ComputedLine {
    /// What the discount took off `quantity × unit price` — same sign as
    /// the line, so a kreditnota gives it back.
    pub discount_ore: i64,
    /// After the discount: what is posted and what VAT is computed on.
    pub net_ore: i64,
    pub vat_ore: i64,
}

#[derive(Debug)]
pub struct ComputedInvoice {
    pub lines: Vec<ComputedLine>,
    pub net_ore: i64,
    pub vat_ore: i64,
    pub gross_ore: i64,
}

/// The discount on a line amount, rounded half away from zero (the same
/// basis-point rounding as VAT, so it is the same function).
pub fn discount_ore(amount_ore: i64, discount_bp: i64) -> i64 {
    vat_of_base(amount_ore, discount_bp)
}

/// `quantity × unit price`, rounded half away from zero.
pub fn line_net_ore(quantity_milli: i64, unit_price_ore: i64) -> i64 {
    let product = i128::from(quantity_milli) * i128::from(unit_price_ore);
    let rounded = (product.abs() + 500) / 1_000;
    i64::try_from(rounded).expect("line amount fits in i64") * product.signum() as i64
}

pub fn compute(lines: &[InvoiceLineInput]) -> ComputedInvoice {
    let computed: Vec<ComputedLine> = lines
        .iter()
        .map(|line| {
            let before = line_net_ore(line.quantity_milli, line.unit_price_ore);
            let discount_ore = discount_ore(before, line.discount_bp);
            let net_ore = before - discount_ore;
            ComputedLine {
                discount_ore,
                net_ore,
                vat_ore: vat_of_base(net_ore, line.rate_bp),
            }
        })
        .collect();
    let net_ore = computed.iter().map(|l| l.net_ore).sum::<i64>();
    let vat_ore = computed.iter().map(|l| l.vat_ore).sum::<i64>();
    ComputedInvoice {
        lines: computed,
        net_ore,
        vat_ore,
        gross_ore: net_ore + vat_ore,
    }
}

/// Norwegian month name (lowercase, as it appears in running text).
/// Public because abonnementsfakturaen (#65) names its period the same
/// way as repeterende faktura.
pub fn month_name(month: u32) -> &'static str {
    [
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
    ][(month as usize) - 1]
}

/// Period interpolation for repeterende faktura (#30): `{måned}` and
/// `{år}` in a template line's description become the generated
/// period's month name and year — "Husleie {måned} {år}" → "Husleie
/// august 2026".
pub fn interpoler_periodetekst(text: &str, date: NaiveDate) -> String {
    use chrono::Datelike;
    text.replace("{måned}", month_name(date.month()))
        .replace("{år}", &date.year().to_string())
}

/// The next generation date for a template interval. Month arithmetic
/// clamps into shorter months (31. jan + 1 måned = 28. feb) — chrono's
/// checked_add_months semantics, documented in docs/faktura.md.
pub fn next_interval_date(date: NaiveDate, interval: &str) -> Option<NaiveDate> {
    let months = match interval {
        "manedlig" => 1,
        "kvartalsvis" => 3,
        "arlig" => 12,
        _ => return None,
    };
    date.checked_add_months(chrono::Months::new(months))
}

/// The KID layout the company's bank agreement prescribes: total length
/// (4–25, check character included) and check scheme. `length: None` is
/// regnmed's own default — the number padded to at least 8 digits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KidFormat {
    pub length: Option<u8>,
    pub mod11: bool,
}

/// KID for an invoice: the number zero-padded, plus a check character —
/// unique per company since invoice numbers are. None when the number
/// does not fit the agreed length.
pub fn invoice_kid(invoice_no: i64, format: KidFormat) -> Option<String> {
    let base = match format.length {
        None => format!("{invoice_no:08}"),
        Some(length) => {
            let width = usize::from(length).checked_sub(1)?;
            let base = format!("{invoice_no:0width$}");
            if base.len() > width {
                return None;
            }
            base
        }
    };
    crate::kid::with_check(&base, format.mod11)
}

/// The ledger posting for an invoice: debit the receivable (with the
/// customer), credit each revenue line (with its VAT code), credit the
/// summed VAT. Kreditnotaer negate every amount, flipping debit/credit.
#[allow(clippy::too_many_arguments)]
pub fn build_voucher(
    journal_code: &str,
    invoice_date: NaiveDate,
    invoice_no: i64,
    credit_note: bool,
    party_no: &str,
    receivable_account: &str,
    vat_account: &str,
    lines: &[InvoiceLineInput],
    computed: &ComputedInvoice,
) -> Result<VoucherDraft, LedgerError> {
    let label = if credit_note { "Kreditnota" } else { "Faktura" };
    let mut entries = vec![EntryDraft {
        account_number: receivable_account.to_string(),
        amount: Ore(computed.gross_ore),
        vat_code: None,
        description: None,
        party_no: Some(party_no.to_string()),
        department: None,
        project: None,
        currency: None,
    }];
    for (line, amounts) in lines.iter().zip(&computed.lines) {
        entries.push(EntryDraft {
            account_number: line.account_number.clone(),
            amount: Ore(-amounts.net_ore),
            vat_code: line.vat_code.clone(),
            description: Some(line.description.clone()),
            party_no: None,
            department: line.department.clone(),
            project: line.project.clone(),
            currency: None,
        });
    }
    if computed.vat_ore != 0 {
        entries.push(EntryDraft {
            account_number: vat_account.to_string(),
            amount: Ore(-computed.vat_ore),
            vat_code: None,
            description: None,
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }
    let draft = VoucherDraft {
        journal_code: journal_code.to_string(),
        voucher_date: invoice_date,
        description: format!("{label} {invoice_no}"),
        reverses: None,
        entries,
    };
    draft.validate()?;
    Ok(draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines() -> Vec<InvoiceLineInput> {
        vec![
            InvoiceLineInput {
                description: "Konsulentbistand".into(),
                account_number: "3000".into(),
                quantity_milli: 2_500, // 2,5 timer
                unit_price_ore: 4_000_00,
                discount_bp: 0,
                vat_code: Some("3".into()),
                rate_bp: 2500,
                department: Some("100".into()),
                project: Some("P42".into()),
            },
            InvoiceLineInput {
                description: "Bøker".into(),
                account_number: "3100".into(),
                quantity_milli: 1_000,
                unit_price_ore: 500_00,
                discount_bp: 0,
                vat_code: Some("5".into()),
                rate_bp: 0,
                department: None,
                project: None,
            },
        ]
    }

    #[test]
    fn computes_lines_vat_and_totals() {
        let computed = compute(&lines());
        assert_eq!(computed.lines[0].net_ore, 10_000_00, "2,5 × 4000 kr");
        assert_eq!(computed.lines[0].vat_ore, 2_500_00);
        assert_eq!(computed.lines[1].net_ore, 500_00);
        assert_eq!(computed.lines[1].vat_ore, 0, "zero-rate code");
        assert_eq!(computed.gross_ore, 13_000_00);
    }

    #[test]
    fn a_discount_comes_off_before_vat_and_flips_on_a_credit_note() {
        let mut lines = lines();
        lines[0].discount_bp = 1_250; // 12,5 % av 10 000 kr
        lines[1].discount_bp = 333; // 3,33 % av 500 kr = 16,65 kr
        let computed = compute(&lines);
        assert_eq!(computed.lines[0].discount_ore, 1_250_00);
        assert_eq!(computed.lines[0].net_ore, 8_750_00);
        assert_eq!(
            computed.lines[0].vat_ore, 2_187_50,
            "VAT on the discounted amount"
        );
        assert_eq!(computed.lines[1].discount_ore, 16_65);
        assert_eq!(computed.lines[1].net_ore, 483_35);
        assert_eq!(computed.net_ore, 8_750_00 + 483_35);

        // Half away from zero, and a kreditnota mirrors it to the øre.
        assert_eq!(discount_ore(1_05, 5_000), 53);
        assert_eq!(discount_ore(-1_05, 5_000), -53);
        for line in &mut lines {
            line.quantity_milli = -line.quantity_milli;
        }
        let credit = compute(&lines);
        assert_eq!(credit.lines[1].discount_ore, -16_65);
        assert_eq!(credit.net_ore, -computed.net_ore);
        assert_eq!(credit.vat_ore, -computed.vat_ore);
    }

    #[test]
    fn quantity_rounding_is_half_away_from_zero() {
        assert_eq!(line_net_ore(1_000, 100), 100);
        assert_eq!(line_net_ore(333, 100), 33, "0,333 × 1 kr → 33 øre");
        assert_eq!(line_net_ore(335, 100), 34, "33,5 øre rounds up");
        assert_eq!(line_net_ore(-335, 100), -34);
    }

    #[test]
    fn periodetekst_interpolates_norwegian_months() {
        let august = NaiveDate::from_ymd_opt(2026, 8, 1).unwrap();
        assert_eq!(
            interpoler_periodetekst("Husleie {måned} {år}", august),
            "Husleie august 2026"
        );
        assert_eq!(
            interpoler_periodetekst("Serviceavtale", august),
            "Serviceavtale",
            "no placeholders, no change"
        );
        let januar = NaiveDate::from_ymd_opt(2027, 1, 15).unwrap();
        assert_eq!(
            interpoler_periodetekst("{måned}/{måned} {år}", januar),
            "januar/januar 2027"
        );
    }

    #[test]
    fn interval_advance_clamps_into_short_months() {
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(
            next_interval_date(date(2026, 1, 31), "manedlig"),
            Some(date(2026, 2, 28))
        );
        assert_eq!(
            next_interval_date(date(2026, 11, 30), "kvartalsvis"),
            Some(date(2027, 2, 28))
        );
        assert_eq!(
            next_interval_date(date(2026, 7, 1), "arlig"),
            Some(date(2027, 7, 1))
        );
        assert_eq!(next_interval_date(date(2026, 1, 1), "ukentlig"), None);
    }

    #[test]
    fn kid_is_mod10_valid_and_deterministic() {
        let default = KidFormat::default();
        let kid = invoice_kid(1, default).unwrap();
        assert_eq!(kid, "000000018", "unchanged from before formats existed");
        assert!(crate::kid::is_valid_mod10(&kid));
        assert_ne!(invoice_kid(2, default), Some(kid));
    }

    #[test]
    fn kid_follows_the_agreed_length_and_scheme() {
        let six_mod11 = KidFormat {
            length: Some(6),
            mod11: true,
        };
        let kid = invoice_kid(42, six_mod11).unwrap();
        assert_eq!(kid.len(), 6);
        assert!(kid.starts_with("00042"));
        assert!(crate::kid::is_valid(&kid));
        assert_eq!(invoice_kid(99_999, six_mod11).map(|k| k.len()), Some(6));
        assert_eq!(invoice_kid(100_000, six_mod11), None, "does not fit");
    }

    #[test]
    fn voucher_balances_and_carries_the_party() {
        let computed = compute(&lines());
        let draft = build_voucher(
            "GL",
            NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(),
            1,
            false,
            "10000",
            "1500",
            "2700",
            &lines(),
            &computed,
        )
        .unwrap();
        assert_eq!(draft.description, "Faktura 1");
        assert_eq!(draft.entries.len(), 4);
        assert_eq!(draft.entries[0].amount, Ore(13_000_00));
        assert_eq!(draft.entries[0].party_no.as_deref(), Some("10000"));
        let sum: i64 = draft.entries.iter().map(|e| e.amount.0).sum();
        assert_eq!(sum, 0, "double entry holds");
    }

    #[test]
    fn credit_note_flips_all_signs() {
        let negated: Vec<InvoiceLineInput> = lines()
            .into_iter()
            .map(|mut line| {
                line.quantity_milli = -line.quantity_milli;
                line
            })
            .collect();
        let computed = compute(&negated);
        assert_eq!(computed.gross_ore, -13_000_00);
        let draft = build_voucher(
            "GL",
            NaiveDate::from_ymd_opt(2026, 2, 10).unwrap(),
            2,
            true,
            "10000",
            "1500",
            "2700",
            &negated,
            &computed,
        )
        .unwrap();
        assert_eq!(draft.description, "Kreditnota 2");
        assert_eq!(
            draft.entries[0].amount,
            Ore(-13_000_00),
            "credit the customer"
        );
    }
}
