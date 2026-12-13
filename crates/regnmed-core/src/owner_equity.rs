//! Private withdrawals, deposits and the equity statement of a sole
//! proprietor (ENK, #97, docs/enk.md).
//!
//! The owner of an ENK gets no salary: money and goods taken out are
//! equity, not cost. Money moves straight between the bank and equity.
//! Goods and services are different, because the business is treated as
//! if it had sold them: the market value is income (sktl. § 5-2) and,
//! when the withdrawal is taxable, output VAT is due on it (mval.
//! §§ 3-21, 3-22 and 4-9). Whether it is taxable depends on facts only
//! the owner knows, so the code is always an answer, never a default.

use crate::Ore;
use crate::payslip::kr;
use crate::statements::{ALLOCATION_ACCOUNT, BalanceLine, balance_sheet, result};
use crate::vat::vat_of_base;
use crate::voucher::EntryDraft;

/// `company.orgform` for a sole proprietor, as Enhetsregisteret spells it.
pub const ORG_FORM: &str = "ENK";

pub const EQUITY_ACCOUNT: (&str, &str) = ("2050", "Egenkapital");
pub const WITHDRAWAL_ACCOUNT: (&str, &str) = ("2060", "Privatuttak");
pub const DEPOSIT_ACCOUNT: (&str, &str) = ("2065", "Privat innskudd");
pub const OUTPUT_VAT_ACCOUNT: (&str, &str) = ("2700", "Utgående merverdiavgift");

/// Skatteetaten's accounts 3000, 3100 and 3200 are named «Salg og uttak»
/// with, at zero rate and outside the VAT Act.
const TAXABLE_INCOME: (&str, &str) = ("3000", "Salg og uttak med mva-plikt");
const ZERO_RATED_INCOME: (&str, &str) = ("3100", "Salg og uttak med 0 prosent mva");
const OUTSIDE_VAT_INCOME: (&str, &str) = ("3200", "Salg og uttak utenfor mva-loven");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    MoneyWithdrawal,
    GoodsWithdrawal,
    ServiceWithdrawal,
    Deposit,
}

impl Kind {
    pub const ALL: [Kind; 4] = [
        Kind::MoneyWithdrawal,
        Kind::GoodsWithdrawal,
        Kind::ServiceWithdrawal,
        Kind::Deposit,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Kind::MoneyWithdrawal => "uttak_penger",
            Kind::GoodsWithdrawal => "uttak_varer",
            Kind::ServiceWithdrawal => "uttak_tjenester",
            Kind::Deposit => "innskudd",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.slug() == s)
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::MoneyWithdrawal => "Privatuttak",
            Kind::GoodsWithdrawal => "Uttak av varer",
            Kind::ServiceWithdrawal => "Uttak av tjenester",
            Kind::Deposit => "Privat innskudd",
        }
    }

    pub fn is_in_kind(self) -> bool {
        matches!(self, Kind::GoodsWithdrawal | Kind::ServiceWithdrawal)
    }
}

/// The income account for a withdrawal in kind under `vat_code`, or
/// `None` when the code is not one a withdrawal can carry.
pub fn income_account(vat_code: Option<&str>) -> Option<(&'static str, &'static str)> {
    match vat_code {
        Some("3" | "31" | "32" | "33") => Some(TAXABLE_INCOME),
        Some("5") => Some(ZERO_RATED_INCOME),
        None | Some("6") => Some(OUTSIDE_VAT_INCOME),
        _ => None,
    }
}

fn entry(account: &str, amount_ore: i64, vat_code: Option<&str>) -> EntryDraft {
    EntryDraft {
        account_number: account.to_string(),
        amount: Ore(amount_ore),
        vat_code: vat_code.map(str::to_string),
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    }
}

/// Money between the business and its owner: equity against the bank.
pub fn money_entries(deposit: bool, amount_ore: i64, money_account: &str) -> Vec<EntryDraft> {
    if deposit {
        vec![
            entry(money_account, amount_ore, None),
            entry(DEPOSIT_ACCOUNT.0, -amount_ore, None),
        ]
    } else {
        vec![
            entry(WITHDRAWAL_ACCOUNT.0, amount_ore, None),
            entry(money_account, -amount_ore, None),
        ]
    }
}

/// Goods or services at market value: the owner is charged the value
/// with its VAT, the value is income, the VAT is owed.
///
/// The line on the owner states the market value, because the
/// documentation has to (bokføringsforskriften § 5-8) and the
/// specification of withdrawals reads this line (§ 3-1 nr. 5).
pub fn in_kind_entries(
    what: &str,
    value_ore: i64,
    income_account: &str,
    vat_code: Option<&str>,
    rate_bp: i64,
) -> Vec<EntryDraft> {
    let vat = vat_of_base(value_ore, rate_bp);
    let mut owner = entry(WITHDRAWAL_ACCOUNT.0, value_ore + vat, None);
    owner.description = Some(format!(
        "{what}. Virkelig verdi {} kr, mva {} kr",
        kr(value_ore),
        kr(vat)
    ));
    let mut entries = vec![owner, entry(income_account, -value_ore, vat_code)];
    if vat != 0 {
        entries.push(entry(OUTPUT_VAT_ACCOUNT.0, -vat, None));
    }
    entries
}

/// Opening equity + result − withdrawals + deposits + other = closing.
/// Every number reads positive the way its label says.
#[derive(Debug, PartialEq, Eq)]
pub struct EquityStatement {
    pub opening_ore: i64,
    pub result_ore: i64,
    pub withdrawals_ore: i64,
    pub deposits_ore: i64,
    /// Equity moved by anything else: an opening balance, a correction
    /// straight on an equity account. Shown, never folded into another
    /// line.
    pub other_ore: i64,
    pub closing_ore: i64,
}

/// Total equity on a date: the 20xx accounts and the result not yet
/// moved to them.
fn equity_ore(accumulated: &[BalanceLine]) -> i64 {
    let booked: i64 = accumulated
        .iter()
        .filter(|l| l.number.starts_with("20"))
        .map(|l| l.balance_ore)
        .sum();
    balance_sheet(accumulated).undistributed_result_ore - booked
}

/// `opening` and `closing` are accumulated from day one, `period` is the
/// movement between them. The statement is built from the movements, and
/// `closing` is read separately, so the two can be held against each
/// other.
pub fn statement(
    opening: &[BalanceLine],
    period: &[BalanceLine],
    closing: &[BalanceLine],
) -> EquityStatement {
    let moved = |number: &str| -> i64 {
        period
            .iter()
            .filter(|l| l.number == number)
            .map(|l| l.balance_ore)
            .sum()
    };
    // 8800 moves the result into equity; the two cancel over a closing.
    let other: i64 = period
        .iter()
        .filter(|l| l.number.starts_with("20") || l.number == ALLOCATION_ACCOUNT)
        .filter(|l| l.number != WITHDRAWAL_ACCOUNT.0 && l.number != DEPOSIT_ACCOUNT.0)
        .map(|l| l.balance_ore)
        .sum();
    EquityStatement {
        opening_ore: equity_ore(opening),
        result_ore: result(period).annual_result_ore,
        withdrawals_ore: moved(WITHDRAWAL_ACCOUNT.0),
        deposits_ore: -moved(DEPOSIT_ACCOUNT.0),
        other_ore: -other,
        closing_ore: equity_ore(closing),
    }
}

impl EquityStatement {
    /// Zero over a complete ledger.
    pub fn difference_ore(&self) -> i64 {
        self.closing_ore
            - (self.opening_ore + self.result_ore - self.withdrawals_ore
                + self.deposits_ore
                + self.other_ore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(list: &[(&str, i64)]) -> Vec<BalanceLine> {
        list.iter()
            .map(|(number, balance_ore)| BalanceLine {
                number: (*number).into(),
                name: String::new(),
                balance_ore: *balance_ore,
            })
            .collect()
    }

    fn amounts(entries: &[EntryDraft]) -> Vec<(&str, i64, Option<&str>)> {
        entries
            .iter()
            .map(|e| (e.account_number.as_str(), e.amount.0, e.vat_code.as_deref()))
            .collect()
    }

    #[test]
    fn money_never_touches_the_result() {
        assert_eq!(
            amounts(&money_entries(false, 5_000_00, "1920")),
            [("2060", 5_000_00, None), ("1920", -5_000_00, None)]
        );
        assert_eq!(
            amounts(&money_entries(true, 5_000_00, "1920")),
            [("1920", 5_000_00, None), ("2065", -5_000_00, None)]
        );
    }

    #[test]
    fn goods_are_income_and_the_owner_carries_the_vat() {
        let e = in_kind_entries("Uttak av varer: lampe", 1_000_01, "3000", Some("3"), 2_500);
        assert_eq!(
            amounts(&e),
            [
                ("2060", 1_250_01, None),
                ("3000", -1_000_01, Some("3")),
                ("2700", -250_00, None)
            ]
        );
        assert_eq!(e.iter().map(|l| l.amount.0).sum::<i64>(), 0);
        assert_eq!(
            e[0].description.as_deref(),
            Some("Uttak av varer: lampe. Virkelig verdi 1 000,01 kr, mva 250,00 kr")
        );
        // No VAT, no VAT line.
        assert_eq!(
            amounts(&in_kind_entries("Uttak", 800_00, "3200", Some("6"), 0)),
            [("2060", 800_00, None), ("3200", -800_00, Some("6"))]
        );
    }

    #[test]
    fn a_withdrawal_only_carries_the_codes_meant_for_one() {
        for code in [
            None,
            Some("3"),
            Some("31"),
            Some("33"),
            Some("5"),
            Some("6"),
        ] {
            assert!(income_account(code).is_some(), "{code:?}");
        }
        for code in ["0", "1", "11", "52", "81", "86", ""] {
            assert!(income_account(Some(code)).is_none(), "{code}");
        }
    }

    #[test]
    fn the_statement_adds_up_before_and_after_the_year_is_closed() {
        let opening = lines(&[("1920", 100_000_00), ("2050", -100_000_00)]);
        // Sale 60 000, rent 20 000, 15 000 out, 5 000 in, 1 000 correction.
        let open_year = lines(&[
            ("1920", 31_000_00),
            ("2050", -1_000_00),
            ("2060", 15_000_00),
            ("2065", -5_000_00),
            ("3000", -60_000_00),
            ("6300", 20_000_00),
        ]);
        let add = |extra: &[BalanceLine]| [&opening[..], extra].concat();
        let s = statement(&opening, &open_year, &add(&open_year));
        assert_eq!(
            s,
            EquityStatement {
                opening_ore: 100_000_00,
                result_ore: 40_000_00,
                withdrawals_ore: 15_000_00,
                deposits_ore: 5_000_00,
                other_ore: 1_000_00,
                closing_ore: 131_000_00,
            }
        );
        assert_eq!(s.difference_ore(), 0);

        // The closing moves the result to 2050 and changes nothing here.
        let mut closed_year = open_year.clone();
        closed_year.extend(lines(&[("8800", 40_000_00), ("2050", -40_000_00)]));
        assert_eq!(
            statement(&opening, &closed_year, &add(&closed_year)),
            s,
            "a closed year reads the same"
        );
    }
}
