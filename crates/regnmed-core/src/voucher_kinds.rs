//! The plain-language kinds behind the purchase and income wizards (#98,
//! docs/hovedbok.md). A business that keeps its own books knows what it
//! bought or was paid for, not which account and VAT code that is; the
//! wizard asks the first and this table answers the second. The wizard
//! SUGGESTS — the lines are shown before anything is posted, and every
//! choice can be changed — and posts through the ordinary voucher
//! endpoint, so no guard is skipped.
//!
//! Accounts are numbers from Skatteetaten's standard list
//! (`saft::standard_accounts`), so the first use adds them to the
//! company's chart like any other standard account. A VAT code is the
//! one a VAT-registered company would use; the portal drops it for a
//! company that is not registered.

/// One thing a business buys or is paid for.
#[derive(Debug, Clone, Copy)]
pub struct Kind {
    pub slug: &'static str,
    /// What the user picks, in their words.
    pub label: &'static str,
    /// Examples, and the exception the default does not cover.
    pub help: &'static str,
    pub account: &'static str,
    /// None = no VAT on the line (no deduction, or outside the Act).
    pub vat_code: Option<&'static str>,
    /// Where a purchase goes when it is a driftsmiddel: cost at or above
    /// the aktiveringsgrense and a lifetime of three years or more
    /// (sktl. §14-40). The user answers the lifetime question.
    pub asset_account: Option<&'static str>,
}

const fn kind(
    slug: &'static str,
    label: &'static str,
    help: &'static str,
    account: &'static str,
    vat_code: Option<&'static str>,
    asset_account: Option<&'static str>,
) -> Kind {
    Kind {
        slug,
        label,
        help,
        account,
        vat_code,
        asset_account,
    }
}

pub const PURCHASES: &[Kind] = &[
    kind(
        "varer",
        "Varer for videresalg eller råvarer",
        "Det du selger videre eller lager produktene av.",
        "4005",
        Some("1"),
        None,
    ),
    kind(
        "kontor",
        "Kontorrekvisita, telefon og porto",
        "Papir, blekk, mobilabonnement, internett, frimerker.",
        "6995",
        Some("1"),
        None,
    ),
    kind(
        "it",
        "Datautstyr og programvare",
        "PC, skjerm, lisenser og nettjenester.",
        "6350",
        Some("1"),
        Some("1280"),
    ),
    kind(
        "inventar",
        "Inventar, verktøy og maskiner",
        "Møbler, verktøy, maskiner.",
        "6500",
        Some("1"),
        Some("1205"),
    ),
    kind(
        "lokaler",
        "Husleie",
        "Leie av kontor, lager eller butikk. Uten mva, med mindre utleier tar mva.",
        "6300",
        None,
        None,
    ),
    kind(
        "strom",
        "Strøm og oppvarming",
        "Strømregning og fjernvarme for lokalene.",
        "6340",
        Some("1"),
        None,
    ),
    kind(
        "renhold",
        "Renhold, renovasjon og vann",
        "Vaskebyrå, søppeltømming, vann og avløp.",
        "6395",
        Some("1"),
        None,
    ),
    kind(
        "vedlikehold",
        "Reparasjon av utstyr",
        "Service og reparasjon av maskiner og utstyr.",
        "6695",
        Some("1"),
        None,
    ),
    kind(
        "tjenester",
        "Regnskap, advokat og rådgivning",
        "Regnskapsfører, revisor, advokat, konsulent.",
        "6700",
        Some("1"),
        None,
    ),
    kind(
        "underleverandor",
        "Innleid arbeid og underleverandører",
        "Arbeid andre gjør for deg, fakturert til deg.",
        "4500",
        Some("1"),
        None,
    ),
    kind(
        "reklame",
        "Reklame og markedsføring",
        "Annonser, trykksaker, nettsider.",
        "7330",
        Some("1"),
        None,
    ),
    kind(
        "reise",
        "Reise og overnatting",
        "Fly, tog, taxi og hotell har 12 % mva. Mat på reise: velg 15 %.",
        "7165",
        Some("13"),
        None,
    ),
    kind(
        "drivstoff",
        "Drivstoff",
        "Uten mva-fradrag for personbil. Varebil: velg 25 %.",
        "7000",
        None,
        None,
    ),
    kind(
        "representasjon",
        "Kundemiddag og representasjon",
        "Mat og drikke for kunder og forbindelser. Aldri mva-fradrag.",
        "7370",
        None,
        None,
    ),
    kind(
        "forsikring",
        "Forsikring",
        "Forsikring er uten mva.",
        "7500",
        None,
        None,
    ),
    kind(
        "gebyr",
        "Bankgebyr og andre kostnader",
        "Gebyrer og annet uten mva.",
        "7700",
        None,
        None,
    ),
];

pub const INCOME: &[Kind] = &[
    kind(
        "salg",
        "Salg av varer og tjenester",
        "Kontantsalg, Vipps, nettbutikk. 25 % mva.",
        "3000",
        Some("3"),
        None,
    ),
    kind(
        "salg_mat",
        "Salg av mat og drikke",
        "Næringsmidler, ikke servering. 15 % mva.",
        "3000",
        Some("31"),
        None,
    ),
    kind(
        "salg_lav",
        "Persontransport, overnatting, kultur",
        "Billetter, rom, kino og arrangementer. 12 % mva.",
        "3000",
        Some("33"),
        None,
    ),
    kind(
        "salg_fritatt",
        "Salg fritatt for mva",
        "Bøker, aviser og annet med 0 % mva.",
        "3100",
        Some("5"),
        None,
    ),
    kind(
        "salg_utenfor",
        "Salg utenfor mva-loven",
        "Helsetjenester, undervisning, utleie av eiendom.",
        "3200",
        Some("6"),
        None,
    ),
    kind(
        "tilskudd",
        "Tilskudd og refusjoner",
        "Offentlige tilskudd og refusjoner, f.eks. fra NAV.",
        "3400",
        None,
        None,
    ),
    kind(
        "renter",
        "Renteinntekter",
        "Renter på bankinnskudd.",
        "8050",
        None,
        None,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vat::{Direction, direction};
    use std::collections::HashSet;

    fn standard(number: &str) -> bool {
        let n: u32 = number.parse().unwrap();
        crate::saft::standard_accounts()
            .iter()
            .any(|(nr, _)| *nr == n)
    }

    #[test]
    fn every_account_is_a_standard_account() {
        for k in PURCHASES.iter().chain(INCOME) {
            assert!(
                standard(k.account),
                "{}: {} is not standard",
                k.slug,
                k.account
            );
            if let Some(a) = k.asset_account {
                assert!(standard(a), "{}: {a} is not standard", k.slug);
                assert!(
                    a.starts_with('1'),
                    "{}: {a} is not a balance-sheet asset",
                    k.slug
                );
            }
        }
    }

    #[test]
    fn purchases_deduct_and_income_charges() {
        for k in PURCHASES {
            assert!(
                k.account.as_bytes()[0] >= b'4',
                "{}: not a cost account",
                k.slug
            );
            if let Some(c) = k.vat_code {
                assert_eq!(direction(c), Direction::Input, "{}: {c}", k.slug);
            }
        }
        for k in INCOME {
            assert!(k.asset_account.is_none(), "{}", k.slug);
            if let Some(c) = k.vat_code {
                assert!(
                    direction(c) == Direction::Output || matches!(c, "5" | "6"),
                    "{}: {c}",
                    k.slug
                );
            }
        }
    }

    #[test]
    fn slugs_are_unique() {
        let all: Vec<_> = PURCHASES.iter().chain(INCOME).map(|k| k.slug).collect();
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
    }
}
