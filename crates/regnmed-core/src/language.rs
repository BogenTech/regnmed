//! The language a sales document is written in (#92): the invoice PDF,
//! its reminders and the mails that carry them. Bokmål is the default;
//! English is for customers who cannot read Norwegian — the recipient
//! must be able to read what they are paying for.
//!
//! No i18n framework: two languages, the strings live next to the
//! layout that uses them, one copy each. The portal's own UI language
//! is a separate, per-user preference and does not belong here.

use crate::Ore;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    Nb,
    En,
}

impl Language {
    /// The stored value (`party.language`, `invoice.language`).
    pub fn code(self) -> &'static str {
        match self {
            Language::Nb => "nb",
            Language::En => "en",
        }
    }

    pub fn parse(code: &str) -> Option<Language> {
        match code {
            "nb" => Some(Language::Nb),
            "en" => Some(Language::En),
            _ => None,
        }
    }

    /// An amount with two decimals and no grouping: `1234,50` in bokmål,
    /// `1234.50` in English.
    pub fn amount(self, ore: i64) -> String {
        let nb = Ore(ore).to_string();
        match self {
            Language::Nb => nb,
            Language::En => nb.replace(',', "."),
        }
    }

    /// An amount with thousands grouping: `1 234 567,89` in bokmål,
    /// `1,234,567.89` in English.
    pub fn grouped_amount(self, ore: i64) -> String {
        let (group, decimal) = match self {
            Language::Nb => (' ', ','),
            Language::En => (',', '.'),
        };
        let sign = if ore < 0 { "-" } else { "" };
        let abs = ore.unsigned_abs();
        let digits = (abs / 100).to_string();
        let mut grouped = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                grouped.push(group);
            }
            grouped.push(c);
        }
        format!("{sign}{grouped}{decimal}{:02}", abs % 100)
    }

    /// A rate in basis points: `25 %` / `11,11 %` in bokmål, `25%` /
    /// `11.11%` in English.
    pub fn percent(self, bp: i64) -> String {
        let (decimal, space) = match self {
            Language::Nb => (',', " "),
            Language::En => ('.', ""),
        };
        if bp % 100 == 0 {
            format!("{}{space}%", bp / 100)
        } else {
            format!("{}{decimal}{:02}{space}%", bp / 100, bp % 100)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_unknown_is_refused() {
        for l in [Language::Nb, Language::En] {
            assert_eq!(Language::parse(l.code()), Some(l));
        }
        assert_eq!(Language::parse("de"), None);
        assert_eq!(Language::default(), Language::Nb);
    }

    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(Language::Nb.grouped_amount(123_456_789), "1 234 567,89");
        assert_eq!(Language::En.grouped_amount(123_456_789), "1,234,567.89");
        assert_eq!(Language::En.grouped_amount(-5), "-0.05");
        assert_eq!(Language::Nb.amount(123_450), "1234,50");
        assert_eq!(Language::En.amount(123_450), "1234.50");
        assert_eq!(Language::Nb.percent(2500), "25 %");
        assert_eq!(Language::En.percent(1111), "11.11%");
    }
}
