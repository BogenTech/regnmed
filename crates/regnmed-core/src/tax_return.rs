//! Næringsspesifikasjonen til skattemeldingen for AS (#11,
//! docs/skattemelding.md): resultatregnskap and balanseregnskap built
//! from the ledger, rendered as Skatteetaten's XML.
//!
//! Every account is placed through the grouping code list SAF-T already
//! uses (`crate::saft::grouping_for`): Skatteetaten's næringsspesifikasjon
//! list IS that list, its categories are the XSD's sections, and a line's
//! `id` and `type` are the standard account number. Amounts are kroner
//! with two decimals, which the næringsspesifikasjon allows, so øre are
//! carried exactly and nothing is rounded.
//!
//! The schema version follows the income year through [`VERSIONS`], each
//! row with its source. A year without a row fails loudly (#50) instead
//! of guessing at `version = year − 2019`.

use std::collections::BTreeMap;

use crate::saft;
use crate::statements::{BalanceLine, Dividends, class_of, is_allocation};
use crate::xml::Xml;

/// Which schemas govern one income year, and where that was read.
#[derive(Debug)]
pub struct Version {
    pub income_year: i32,
    /// `naeringsspesifikasjon_v{n}_ekstern.xsd`
    pub business_specification: u32,
    /// `skattemeldingUpersonlig_v{n}_ekstern.xsd`
    pub corporate_return: u32,
    pub source: &'static str,
    /// Maksimal skjermingsrente for enkeltpersonforetak, basis points and
    /// where it was read. Skattedirektoratet sets it in January after the
    /// year; until then an enkeltpersonforetak that needs it is refused.
    pub sole_proprietor_shield_rate: Option<(i64, &'static str)>,
}

// One reviewed row per income year (the yearly regelverksrevisjon): vendor
// the XSD under docs/skattemelding/, add the row, and the XSD test below
// validates the renderer against it.
pub const VERSIONS: &[Version] = &[
    Version {
        income_year: 2025,
        business_specification: 6,
        corporate_return: 5,
        source: "Skatteetaten/skattemeldingen, docs/informasjonsmodell/Inntektsår 2025/: \
                 uml_naeringsspesifikasjon_v6.pdf og uml_skattemelding_upersonlige_v5.pdf",
        sole_proprietor_shield_rate: Some((
            460,
            "skatteetaten.no/satser/skjermingsrente-for-aksjer-og-enkeltpersonforetak/?year=2025: \
             «Maksimal skjermingsrente for enkeltpersonforetak settes for inntektsåret 2025 til 4,6 prosent.»",
        )),
    },
    Version {
        income_year: 2026,
        business_specification: 7,
        corporate_return: 6,
        source: "Skatteetatens API-dokumentasjon for skattemeldingen, tabellen «Oversikt over \
                 inntektsår og XSD-versjoner», lest 2026-12-24",
        sole_proprietor_shield_rate: None,
    },
];

pub fn version(income_year: i32) -> Result<&'static Version, String> {
    VERSIONS
        .iter()
        .find(|v| v.income_year == income_year)
        .ok_or_else(|| {
            format!(
                "Skatteetaten har ikke bekreftet hvilken versjon av næringsspesifikasjonen som gjelder inntektsår {income_year}. \
                 regnmed dekker {}.",
                VERSIONS
                    .iter()
                    .map(|v| v.income_year.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// A section of the næringsspesifikasjon: the code-list category, the
/// XSD's wrapper and line element, and whether the reader sees the
/// ledger sign negated (credit balances shown positive).
struct Section {
    category: &'static str,
    heading: &'static str,
    element: &'static str,
    line: &'static str,
    negate: bool,
}

// In the XSD's sequence order within each parent.
const SECTIONS: &[Section] = &[
    Section {
        category: "salgsinntekt",
        heading: "Salgsinntekt",
        element: "salgsinntekt",
        line: "inntekt",
        negate: true,
    },
    Section {
        category: "annenDriftsinntekt",
        heading: "Annen driftsinntekt",
        element: "annenDriftsinntekt",
        line: "inntekt",
        negate: true,
    },
    Section {
        category: "varekostnad",
        heading: "Varekostnad",
        element: "varekostnad",
        line: "kostnad",
        negate: false,
    },
    Section {
        category: "loennskostnad",
        heading: "Lønnskostnad",
        element: "loennskostnad",
        line: "kostnad",
        negate: false,
    },
    Section {
        category: "annenDriftskostnad",
        heading: "Annen driftskostnad",
        element: "annenDriftskostnad",
        line: "kostnad",
        negate: false,
    },
    Section {
        category: "finansinntekt",
        heading: "Finansinntekt",
        element: "finansinntekt",
        line: "inntekt",
        negate: true,
    },
    Section {
        category: "finanskostnad",
        heading: "Finanskostnad",
        element: "finanskostnad",
        line: "kostnad",
        negate: false,
    },
    Section {
        category: "skattekostnad",
        heading: "Skattekostnad",
        element: "skattekostnad",
        line: "kostnad",
        negate: false,
    },
    Section {
        category: "balanseverdiForAnleggsmiddel",
        heading: "Anleggsmidler",
        element: "balanseverdiForAnleggsmiddel",
        line: "balanseverdi",
        negate: false,
    },
    Section {
        category: "balanseverdiForOmloepsmiddel",
        heading: "Omløpsmidler",
        element: "balanseverdiForOmloepsmiddel",
        line: "balanseverdi",
        negate: false,
    },
    Section {
        category: "langsiktigGjeld",
        heading: "Langsiktig gjeld",
        element: "langsiktigGjeld",
        line: "gjeld",
        negate: true,
    },
    Section {
        category: "kortsiktigGjeld",
        heading: "Kortsiktig gjeld",
        element: "kortsiktigGjeld",
        line: "gjeld",
        negate: true,
    },
    Section {
        category: "egenkapital",
        heading: "Egenkapital",
        element: "egenkapital",
        line: "kapital",
        negate: true,
    },
];

// NS 4102 accounts that are not themselves in Skatteetaten's code list,
// placed on the code they belong to. Explicit on purpose: the nearest
// code by number is a fine SAF-T hint and a wrong tax filing (4300
// varekjøp is next to 4295, a change in stock of goods the company
// produced itself). Each range stays inside its class and each target is
// an exact code; `the_mapping_stays_inside_the_code_list` checks both.
// An account in no range is an obstacle, not a guess.
const NS4102: &[(u32, u32, &str)] = &[
    (1200, 1219, "1205"),
    (1230, 1237, "1205"),
    (1250, 1259, "1205"),
    (1270, 1279, "1205"),
    (1281, 1289, "1280"),
    (1400, 1469, "1400"),
    (1502, 1529, "1500"),
    (1571, 1599, "1570"),
    // Forskuddsbetalte kostnader only: påløpte inntekter (1750–) may be
    // 1530 and are left to a person.
    (1700, 1749, "1570"),
    (1901, 1919, "1900"),
    (1921, 1949, "1920"),
    (2051, 2079, "2050"),
    (2401, 2459, "2400"),
    (2601, 2699, "2600"),
    (2700, 2739, "2740"),
    (2771, 2789, "2770"),
    (2930, 2948, "2949"),
    (2991, 2999, "2990"),
    (3009, 3099, "3000"),
    (3101, 3199, "3100"),
    (3201, 3299, "3200"),
    (3901, 3999, "3900"),
    (4000, 4000, "4005"),
    (4009, 4294, "4005"),
    (4296, 4499, "4005"),
    // Not 52xx: a naturalytelse may be 5300, so it is left to a person.
    (5001, 5199, "5000"),
    (5401, 5419, "5400"),
    (5901, 5949, "5900"),
    (6003, 6003, "6000"),
    (6005, 6019, "6000"),
    (6301, 6339, "6300"),
    (6401, 6439, "6400"),
    (6501, 6599, "6500"),
    (6701, 6749, "6700"),
    (6800, 6994, "6995"),
    (7001, 7019, "7000"),
    (7100, 7139, "7155"),
    (7140, 7149, "7165"),
    (7150, 7154, "7155"),
    (7160, 7164, "7165"),
    (7331, 7349, "7330"),
    (7504, 7559, "7500"),
    (7702, 7799, "7700"),
    (8040, 8049, "8050"),
    (8301, 8320, "8300"),
];

/// The grouping an account is filed under, and whether the account is
/// itself the code. Errs when no vendored code list covers the year.
fn placement(account: &str, income_year: i32) -> Result<Option<(saft::Grouping, bool)>, String> {
    if let Some(g) = saft::grouping_for(account, income_year)?.filter(|g| g.exact) {
        return Ok(Some((g, true)));
    }
    let Ok(number) = account.parse::<u32>() else {
        return Ok(None);
    };
    let Some((_, _, code)) = NS4102
        .iter()
        .find(|(from, to, _)| (*from..=*to).contains(&number))
    else {
        return Ok(None);
    };
    Ok(saft::grouping_for(code, income_year)?
        .filter(|g| g.exact)
        .map(|g| (g, false)))
}

fn code_name(code: &str) -> &'static str {
    let number: u32 = code.parse().unwrap_or(0);
    saft::standard_accounts()
        .iter()
        .find(|(n, _)| *n == number)
        .map_or("", |(_, name)| name)
}

/// One line of the næringsspesifikasjon: a standard account number and
/// the ledger accounts summed into it, amount in the reader's sign.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub category: &'static str,
    pub heading: &'static str,
    pub code: &'static str,
    pub accounts: Vec<String>,
    pub amount_ore: i64,
}

#[derive(Debug, Default)]
pub struct BusinessSpecification {
    pub income_year: i32,
    pub lines: Vec<Line>,
    /// Equity per 1.1, reader's sign: the closing equity less the year's
    /// change in the 20xx accounts.
    pub opening_equity_ore: i64,
    /// Aksjekapital and overkurs paid in during the year (2000, 2020).
    pub paid_in_ore: i64,
    pub dividends: Dividends,
    /// Why this cannot be filed as it stands (Norwegian, shown).
    pub obstacles: Vec<String>,
    /// Worth a look, not blocking (Norwegian, shown).
    pub warnings: Vec<String>,
    /// Set for an enkeltpersonforetak ([`BusinessSpecification::for_sole_proprietor`]).
    pub sole_proprietor: Option<SoleProprietor>,
}

/// What an enkeltpersonforetak's næringsspesifikasjon carries beyond an
/// AS's: the owner's private withdrawals and contributions, and the
/// beregnet personinntekt (sktl. § 12-11, Skatte-ABC 2025 E-5-4.2).
/// Amounts in øre, positive.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoleProprietor {
    /// 2060 Privatuttak in the year: the egenkapitalavstemming's privatkonto.
    pub withdrawals_ore: i64,
    /// 2065 Privat innskudd in the year: kontantinnskudd.
    pub contributions_ore: i64,
    /// Finansinntekter except interest on kundefordringer: «tilbakeføring
    /// av visse kapitalinntekter».
    pub capital_income_ore: i64,
    /// Skjermingsgrunnlag per 2025_skjermingsgrunnlagstype, value per 1.1
    /// and 31.12.
    pub shield_basis: Vec<(&'static str, i64, i64)>,
    /// None until the year's rate is set ([`Version`]).
    pub shield_rate_bp: Option<i64>,
}

impl SoleProprietor {
    /// Opening plus closing per type: twice the average, kept whole.
    fn doubled(&self, kind: &str) -> i64 {
        self.shield_basis
            .iter()
            .filter(|(k, _, _)| *k == kind)
            .map(|(_, open, close)| open + close)
            .sum()
    }

    /// Twice sumSkjermingsgrunnlagFoerGjeldsfradrag: the assets less
    /// leverandørgjeld, never below zero (Skatteetaten's kalkyle).
    fn before_debt_doubled(&self) -> i64 {
        (self.doubled("kundefordring") - self.doubled("leverandoergjeld")).max(0)
    }

    fn after_debt_doubled(&self) -> i64 {
        (self.before_debt_doubled() - self.doubled("foretaksgjeld")).max(0)
    }

    pub fn shield_before_debt_ore(&self) -> i64 {
        half_up(self.before_debt_doubled(), 2)
    }

    pub fn shield_after_debt_ore(&self) -> i64 {
        half_up(self.after_debt_doubled(), 2)
    }

    /// The average after gjeldsfradrag times the skjermingsrente, for a
    /// whole year of drift. None when it needs a rate that is not set.
    pub fn shield_deduction_ore(&self) -> Option<i64> {
        let basis = self.after_debt_doubled();
        if basis == 0 {
            return Some(0);
        }
        Some(half_up(basis * self.shield_rate_bp?, 2 * 10_000))
    }

    /// aaretsBeregnedePersoninntektFoerFordelingOgSamordning: the taxable
    /// result less kapitalinntekter and the skjermingsfradrag. Kapital-
    /// kostnader would be added back; `for_sole_proprietor` refuses years
    /// with any.
    pub fn personal_income_ore(&self, taxable_ore: i64) -> Option<i64> {
        Some(taxable_ore - self.capital_income_ore - self.shield_deduction_ore()?)
    }
}

/// `n / d` rounded half away from zero; `d` positive.
fn half_up(n: i64, d: i64) -> i64 {
    let q = (n.abs() * 2 + d) / (2 * d);
    if n < 0 { -q } else { q }
}

fn kr(ore: i64) -> String {
    let sign = if ore < 0 { "-" } else { "" };
    let abs = ore.unsigned_abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

impl BusinessSpecification {
    /// `income`: the income year's saldo per account (classes 3–8 read);
    /// `balance`: every account accumulated through 31.12 (classes 1–2
    /// read, 3–8 checked for an undisposed result). Ledger sign, as
    /// `regnmed-db::balance_lines` gives.
    pub fn from_ledger(
        income_year: i32,
        income: &[BalanceLine],
        balance: &[BalanceLine],
        dividends: &Dividends,
    ) -> BusinessSpecification {
        Self::build(income_year, income, balance, dividends, None)
    }

    /// The same for an enkeltpersonforetak. `late_interest_ore`: the
    /// forsinkelsesrenter on the year's purringer, which are renter på
    /// kundefordringer and stay in personinntekten.
    pub fn for_sole_proprietor(
        income_year: i32,
        income: &[BalanceLine],
        balance: &[BalanceLine],
        late_interest_ore: i64,
    ) -> BusinessSpecification {
        Self::build(
            income_year,
            income,
            balance,
            &Dividends::default(),
            Some(late_interest_ore),
        )
    }

    fn build(
        income_year: i32,
        income: &[BalanceLine],
        balance: &[BalanceLine],
        dividends: &Dividends,
        sole_proprietor: Option<i64>,
    ) -> BusinessSpecification {
        let mut spec = BusinessSpecification {
            income_year,
            dividends: *dividends,
            ..Default::default()
        };
        if let Err(e) = version(income_year) {
            spec.obstacles.push(e);
        }
        // Without a code list for the year no account can be placed; say so
        // once rather than once per account.
        if let Err(e) = saft::code_list_vintage(income_year) {
            spec.obstacles.push(e);
            return spec;
        }
        let mut placed: BTreeMap<(usize, &'static str), Line> = BTreeMap::new();
        let mut take = |line: &BalanceLine, spec: &mut BusinessSpecification| {
            if line.balance_ore == 0 {
                return;
            }
            let shown = kr(line.balance_ore).replace('.', ",");
            let placement = match placement(&line.number, income_year) {
                Ok(p) => p,
                Err(e) => {
                    spec.obstacles.push(e);
                    return;
                }
            };
            let section = placement.and_then(|(g, exact)| {
                SECTIONS
                    .iter()
                    .position(|s| s.category == g.category)
                    .map(|i| (i, g, exact))
            });
            match section {
                Some((i, g, exact)) => {
                    if !exact {
                        spec.warnings.push(format!(
                            "Konto {} {} står ikke i Skatteetatens kodeliste og er ført på {} {}.",
                            line.number,
                            line.name,
                            g.code,
                            code_name(g.code)
                        ));
                    }
                    let s = &SECTIONS[i];
                    let amount = if s.negate {
                        -line.balance_ore
                    } else {
                        line.balance_ore
                    };
                    let entry = placed.entry((i, g.code)).or_insert(Line {
                        category: s.category,
                        heading: s.heading,
                        code: g.code,
                        accounts: Vec::new(),
                        amount_ore: 0,
                    });
                    entry.accounts.push(line.number.clone());
                    entry.amount_ore += amount;
                }
                _ => spec.obstacles.push(format!(
                    "Konto {} {} har saldo {shown} kr i {income_year} og står ikke i Skatteetatens kodeliste for \
                     næringsspesifikasjonen. Flytt beløpet til en konto som står i listen.",
                    line.number, line.name
                )),
            }
        };
        for line in income {
            if matches!(class_of(&line.number), Some(3..=8)) && !is_allocation(&line.number) {
                take(line, &mut spec);
            }
        }
        for line in balance {
            if !matches!(class_of(&line.number), Some(3..=8)) {
                take(line, &mut spec);
            }
        }
        spec.lines = placed.into_values().filter(|l| l.amount_ore != 0).collect();
        for line in &spec.lines {
            if let Some((_, why)) = TAX_DIFFERENCES.iter().find(|(code, _)| *code == line.code) {
                spec.obstacles.push(format!(
                    "Konto {} {} gir {why}. regnmed regner ikke ut skattemessig inntekt for slike år ennå; \
                     lever skattemeldingen på skatteetaten.no.",
                    line.code,
                    code_name(line.code)
                ));
            }
        }
        // The skattemelding's formue og gjeld is read off the balance per
        // 31.12, which only holds where book value is the formuesverdi:
        // money, receivables and debt.
        for line in &spec.lines {
            if let Some(why) = not_at_book_value(line) {
                spec.obstacles.push(format!(
                    "Konto {} {} er {why}. regnmed fyller ikke ut formuen i skattemeldingen for slike poster \
                     ennå; lever skattemeldingen på skatteetaten.no.",
                    line.code,
                    code_name(line.code)
                ));
            }
        }
        // The receivables' tax value is filed as their nominal value
        // (`spesifikasjonAvSkattemessigVerdiPaaFordring`). An avsetning til
        // tap (158x) means a lower value, which sktl. § 14-5 (4) e computes
        // from the losses and credit sales of two years; regnmed does not.
        let allowance: i64 = balance
            .iter()
            .filter(|l| l.number.starts_with("158"))
            .map(|l| l.balance_ore)
            .sum();
        if allowance != 0 {
            spec.obstacles.push(format!(
                "Regnskapet har en avsetning til tap på kundefordringer (158x, {} kr). Den skattemessige \
                 verdien av kundefordringene regnes da etter sktl. § 14-5 (4) e, og det gjør ikke regnmed \
                 ennå; lever skattemeldingen på skatteetaten.no.",
                kr(-allowance).replace('.', ",")
            ));
        }
        // A customer who paid in advance leaves 1500 in credit; that is
        // debt, not a negative fordring, and is refused like the rest.
        if spec.receivables_ore() < 0 {
            spec.obstacles.push(format!(
                "Kundefordringene (1500 og 1530) er negative per 31.12.{income_year} ({} kr), for eksempel \
                 fordi en kunde har betalt på forskudd. Flytt beløpet til gjeld (2900 Forskudd fra kunder) \
                 før skattemeldingen sendes.",
                kr(spec.receivables_ore()).replace('.', ",")
            ));
        }
        if spec.wealth_ore() < 0 || spec.debt_ore() < 0 {
            spec.obstacles.push(format!(
                "Omløpsmidlene ({} kr) eller gjelden ({} kr) er negativ per 31.12.{income_year}, og kan ikke \
                 føres som formue og gjeld i skattemeldingen.",
                kr(spec.wealth_ore()).replace('.', ","),
                kr(spec.debt_ore()).replace('.', ",")
            ));
        }
        // The skattemelding's income is the result before tax, so a year
        // without one cannot be filled in (fill_corporate_return refuses it
        // too); said here so the person learns it before signing in.
        if !spec.lines.is_empty() && spec.income_before_tax_ore() <= 0 {
            spec.obstacles.push(format!(
                "Selskapet har {} kr i resultat før skatt for {income_year}. regnmed fyller bare ut \
                 skattemeldingen for et år med overskudd ennå; lever den på skatteetaten.no.",
                kr(spec.income_before_tax_ore()).replace('.', ",")
            ));
        }
        if spec.lines.is_empty() {
            spec.obstacles
                .push(format!("Hovedboken har ingen saldo for {income_year}."));
        }
        let undisposed: i64 = -balance
            .iter()
            .filter(|l| matches!(class_of(&l.number), Some(3..=8)))
            .map(|l| l.balance_ore)
            .sum::<i64>();
        if undisposed != 0 {
            spec.obstacles.push(format!(
                "{} kr står udisponert per 31.12.{income_year}: regnskapsåret er ikke avsluttet. \
                 Avslutt året under Administrasjon → Periode først.",
                kr(undisposed).replace('.', ",")
            ));
        } else if spec.assets_ore() != spec.equity_and_liabilities_ore() {
            spec.obstacles.push(format!(
                "Balansen for {income_year} går ikke opp: eiendelene er {} kr og egenkapital og gjeld {} kr.",
                kr(spec.assets_ore()).replace('.', ","),
                kr(spec.equity_and_liabilities_ore()).replace('.', ",")
            ));
        }
        // The egenkapitalavstemming names each change by its type. The
        // dividends come with theirs, and the ledger tells two more apart: the year's result, which the closing
        // disposes to 2050, and aksjekapital or overkurs paid in (stiftelse,
        // kapitalforhøyelse). Paid in kind is tinginnskudd, but the assets
        // that come in kind are the ones `not_at_book_value` refuses.
        // The rest would need a type no account carries.
        let moved_in = |numbers: &[&str]| -> i64 {
            -income
                .iter()
                .filter(|l| numbers.iter().any(|n| l.number.starts_with(n)))
                .map(|l| l.balance_ore)
                .sum::<i64>()
        };
        let moved = moved_in(&["20"]);
        spec.opening_equity_ore = spec.sum(&["egenkapital"]) - moved;
        if let Some(late_interest_ore) = sole_proprietor {
            spec.sole_proprietor(income, balance, late_interest_ore, moved, undisposed);
            return spec;
        }
        spec.paid_in_ore = moved_in(&["2000", "2020"]).max(0);
        let other =
            moved - spec.annual_result_ore() - spec.paid_in_ore + spec.dividends.total_ore();
        if other != 0 && undisposed == 0 && !spec.lines.is_empty() {
            spec.obstacles.push(format!(
                "Egenkapitalen endret seg med {} kr i {income_year} utover årets resultat, innbetalt \
                 aksjekapital og registrert utbytte. regnmed fyller ikke ut egenkapitalavstemmingen for \
                 slike endringer ennå; lever skattemeldingen på skatteetaten.no.",
                kr(other).replace('.', ",")
            ));
        }

        spec
    }

    /// An enkeltpersonforetak's equity moves through 2060 and 2065 too,
    /// and the personinntekt is read off the same ledger.
    fn sole_proprietor(
        &mut self,
        income: &[BalanceLine],
        balance: &[BalanceLine],
        late_interest_ore: i64,
        moved: i64,
        undisposed: i64,
    ) {
        let year = self.income_year;
        let in_year = |prefixes: &[&str]| -> i64 {
            income
                .iter()
                .filter(|l| prefixes.iter().any(|p| l.number.starts_with(p)))
                .map(|l| l.balance_ore)
                .sum()
        };
        let closing = |prefixes: &[&str]| -> i64 {
            balance
                .iter()
                .filter(|l| prefixes.iter().any(|p| l.number.starts_with(p)))
                .map(|l| l.balance_ore)
                .sum()
        };
        let withdrawals_ore = in_year(&["2060"]);
        let contributions_ore = -in_year(&["2065"]);
        self.paid_in_ore = contributions_ore;
        let other = moved - self.annual_result_ore() - contributions_ore + withdrawals_ore;
        if (other != 0 || withdrawals_ore < 0 || contributions_ore < 0)
            && undisposed == 0
            && !self.lines.is_empty()
        {
            self.obstacles.push(format!(
                "Egenkapitalen endret seg med {} kr i {year} utover årets resultat, privatuttak (2060) og \
                 privat innskudd (2065). regnmed fyller ikke ut egenkapitalavstemmingen for slike endringer \
                 ennå; lever skattemeldingen på skatteetaten.no.",
                kr(other).replace('.', ",")
            ));
        }
        if self.sum(&["skattekostnad"]) != 0 {
            self.obstacles.push(
                "Et enkeltpersonforetak betaler skatt gjennom innehaverens skattemelding, men regnskapet \
                 har en skattekostnad (83xx). Før den mot privatuttak (2060) først."
                    .into(),
            );
        }
        // Kapitalkostnader go back into personinntekten, except interest on
        // business debt to a finansinstitusjon up to the skjermingsgrunnlag
        // (Skatte-ABC 2025 E-5-4.2). The ledger cannot tell that debt
        // apart, so the year is refused rather than guessed.
        if self.sum(&["finanskostnad"]) != 0 {
            self.obstacles.push(format!(
                "Foretaket har finanskostnader i {year} ({} kr). Rentekostnader på lån fra bank \
                 behandles ulikt annen gjeld når personinntekten beregnes, og regnmed skiller dem \
                 ikke ennå; lever skattemeldingen på skatteetaten.no.",
                kr(self.sum(&["finanskostnad"])).replace('.', ",")
            ));
        }
        let capital_income_ore = self.sum(&["finansinntekt"]) - late_interest_ore;
        // Kundefordringer less tapsavsetning, leverandørgjeld and debt to
        // finansinstitusjoner. Bank deposits are no part of it; varelager
        // and driftsmidler are refused by `not_at_book_value`.
        let shield_basis = [
            ("kundefordring", &["150", "158"][..], 1),
            ("leverandoergjeld", &["24"][..], -1),
            ("foretaksgjeld", &["22", "238"][..], -1),
        ]
        .into_iter()
        .map(|(kind, prefixes, sign)| {
            let close = closing(prefixes) * sign;
            (kind, close - in_year(prefixes) * sign, close)
        })
        .filter(|(_, open, close)| *open != 0 || *close != 0)
        .collect();
        let sole = SoleProprietor {
            withdrawals_ore,
            contributions_ore,
            capital_income_ore,
            shield_basis,
            shield_rate_bp: version(year)
                .ok()
                .and_then(|v| v.sole_proprietor_shield_rate)
                .map(|(bp, _)| bp),
        };
        // An unknown year has its own obstacle already.
        if version(year).is_ok() && sole.shield_deduction_ore().is_none() {
            self.obstacles.push(format!(
                "Skjermingsrenten for enkeltpersonforetak for {year} er ikke lagt inn i regnmed ennå. \
                 Skattedirektoratet fastsetter den i januar {}, og personinntekten kan ikke regnes ut før det.",
                year + 1
            ));
        }
        self.sole_proprietor = Some(sole);
    }

    fn sum(&self, categories: &[&str]) -> i64 {
        self.lines
            .iter()
            .filter(|l| categories.contains(&l.category))
            .map(|l| l.amount_ore)
            .sum()
    }

    pub fn operating_revenue_ore(&self) -> i64 {
        self.sum(&["salgsinntekt", "annenDriftsinntekt"])
    }

    pub fn operating_cost_ore(&self) -> i64 {
        self.sum(&["varekostnad", "loennskostnad", "annenDriftskostnad"])
    }

    /// Positive = overskudd.
    pub fn annual_result_ore(&self) -> i64 {
        self.operating_revenue_ore() - self.operating_cost_ore() + self.sum(&["finansinntekt"])
            - self.sum(&["finanskostnad", "skattekostnad"])
    }

    /// The year's result before tax cost: what the skattemelding's
    /// næringsinntekt is when accounting and tax agree.
    pub fn income_before_tax_ore(&self) -> i64 {
        self.annual_result_ore() + self.sum(&["skattekostnad"])
    }

    /// The formue the skattemelding states: the omløpsmidler, which hold
    /// only money and receivables once `not_at_book_value` has passed.
    /// 17xx is among them: Skatteetaten's code list files it as 1570 andre
    /// kortsiktige fordringer.
    pub fn wealth_ore(&self) -> i64 {
        self.sum(&["balanseverdiForOmloepsmiddel"])
    }

    /// Kundefordringer and opptjente, ikke fakturerte inntekter (1500,
    /// 1530): what `spesifikasjonAvSkattemessigVerdiPaaFordring` states.
    pub fn receivables_ore(&self) -> i64 {
        self.lines
            .iter()
            .filter(|l| {
                l.category == "balanseverdiForOmloepsmiddel" && ["1500", "1530"].contains(&l.code)
            })
            .map(|l| l.amount_ore)
            .sum()
    }

    pub fn closing_equity_ore(&self) -> i64 {
        self.sum(&["egenkapital"])
    }

    /// The gjeld the skattemelding states, credit shown positive. A
    /// dividend accrued at 31.12 is not tax debt: nobody owes it before
    /// the general meeting adopts it the year after.
    pub fn debt_ore(&self) -> i64 {
        self.sum(&["langsiktigGjeld", "kortsiktigGjeld"]) - self.dividends.ordinary_ore
    }

    pub fn assets_ore(&self) -> i64 {
        self.sum(&[
            "balanseverdiForAnleggsmiddel",
            "balanseverdiForOmloepsmiddel",
        ])
    }

    pub fn equity_and_liabilities_ore(&self) -> i64 {
        self.sum(&["langsiktigGjeld", "kortsiktigGjeld", "egenkapital"])
    }
}

/// Why a balance line's book value is not its formuesverdi, or None when
/// it is. Driftsmidler and aksjer carry a verdsettingsrabatt and their own
/// valuation rules (sktl. kap. 4), and an avsetning is no debt.
fn not_at_book_value(line: &Line) -> Option<&'static str> {
    match (line.category, &line.code[..2]) {
        ("balanseverdiForAnleggsmiddel", _) => {
            Some("et anleggsmiddel, som verdsettes etter egne regler i formuen")
        }
        ("balanseverdiForOmloepsmiddel", "14") => {
            Some("varelager, som verdsettes etter egne regler i formuen")
        }
        ("balanseverdiForOmloepsmiddel", "18") => {
            Some("en finansiell investering, som verdsettes etter egne regler i formuen")
        }
        ("langsiktigGjeld" | "kortsiktigGjeld", "21") => {
            Some("en avsetning for forpliktelser, som ikke er gjeld i formuen")
        }
        _ => None,
    }
}

/// Codes on Skatteetaten's list whose amount is not the same in the
/// accounts and in the tax calculation. regnmed fills the skattemelding's
/// income as the result before tax, which is only right without them, so
/// a year carrying one is refused rather than filed with a wrong income.
/// The list follows the code list's own split (7350 representasjon med
/// fradragsrett, 7370 without). Reviewed with the code list each year.
const TAX_DIFFERENCES: &[(&str, &str)] = &[
    (
        "6000",
        "forskjell mellom regnskapsmessige avskrivninger og saldoavskrivninger (sktl. § 14-40 flg.)",
    ),
    (
        "6001",
        "forskjell mellom regnskapsmessige avskrivninger og saldoavskrivninger (sktl. § 14-40 flg.)",
    ),
    (
        "6002",
        "forskjell mellom regnskapsmessige avskrivninger og saldoavskrivninger (sktl. § 14-40 flg.)",
    ),
    (
        "6004",
        "forskjell mellom regnskapsmessige avskrivninger og saldoavskrivninger (sktl. § 14-40 flg.)",
    ),
    ("6050", "en nedskrivning uten fradrag i skatten"),
    ("6051", "en nedskrivning uten fradrag i skatten"),
    ("6052", "en nedskrivning uten fradrag i skatten"),
    ("6053", "en nedskrivning uten fradrag i skatten"),
    ("6054", "en nedskrivning uten fradrag i skatten"),
    ("7370", "representasjon uten fradragsrett (sktl. § 6-21)"),
    ("7440", "gaver uten fradragsrett"),
    ("7490", "kontingenter uten fradragsrett"),
    (
        "7651",
        "tilskudd til forskning med beløpsgrense (sktl. § 6-42)",
    ),
    (
        "7830",
        "tap på fordringer, som skattemessig regnes etter sktl. § 6-2 (2)",
    ),
    (
        "7860",
        "tap på kontrakter, som skattemessig regnes annerledes",
    ),
    (
        "7880",
        "tap ved avgang av driftsmidler, som skattemessig går på gevinst- og tapskonto",
    ),
    (
        "7885",
        "tap på finansielle anleggsmidler, som kan falle inn under fritaksmetoden (sktl. § 2-38)",
    ),
    ("7886", "tap ved overdragelse av petroleumstillatelse"),
    ("7890", "fradrag fra gevinst- og tapskonto"),
    ("7897", "endring i skattemessig tap på fordringer"),
    ("7910", "tømmerkonto"),
    ("7911", "tømmerkonto"),
    ("7912", "jordbrukskonto"),
    ("7913", "jordbrukskonto"),
    (
        "3880",
        "gevinst ved avgang av driftsmidler, som skattemessig går på gevinst- og tapskonto",
    ),
    (
        "3885",
        "gevinst på finansielle anleggsmidler, som kan falle inn under fritaksmetoden (sktl. § 2-38)",
    ),
    ("3886", "gevinst ved overdragelse av petroleumstillatelse"),
    ("3890", "inntekt fra gevinst- og tapskonto"),
    (
        "8005",
        "resultatandel etter egenkapitalmetoden, som ikke er skattepliktig",
    ),
    (
        "8105",
        "resultatandel etter egenkapitalmetoden, som ikke er fradragsberettiget",
    ),
    (
        "8074",
        "gevinst på aksjer, som kan være skattefri etter fritaksmetoden (sktl. § 2-38)",
    ),
    (
        "8174",
        "tap på aksjer, som kan være uten fradrag etter fritaksmetoden (sktl. § 2-38)",
    ),
    (
        "8090",
        "utbytte, som kan være skattefritt etter fritaksmetoden (sktl. § 2-38)",
    ),
    (
        "8091",
        "inntektsføring etter fritaksmetoden (sktl. § 2-38 sjette ledd)",
    ),
    (
        "8115",
        "nedskrivning av finansielle eiendeler uten fradrag i skatten",
    ),
    (
        "8321",
        "utsatt skatt, som betyr forskjeller mellom regnskap og skatt",
    ),
    (
        "8322",
        "utsatt skatt, som betyr forskjeller mellom regnskap og skatt",
    ),
];

/// Skatteetaten's draft skattemelding with the income and the formue og
/// gjeld filled in from the ledger, complete for an AS the obstacles let
/// through. The draft TT02 hands out holds only partsnummer and
/// inntektsaar, and the control refuses it next to a næringsspesifikasjon
/// (`UP_HAR_NÆRINGSSPESIFIKASJON_MANGLER_SKATTEMELDING`, 2026-12-04). The
/// income goes in where the XSD puts it, right after `inntektsaar`, in the
/// shape of Skatteetaten's own example for an AS.
///
/// It also answers that the company is not børsnotert and has no ytelser
/// to report between it and a personal shareholder, so it is called only
/// for a filing where the person stated both
/// (`regnmed-db::tax_return_filing`, `N_MANGLER_OPPLYSNINGER_OM_SELSKAPET`).
pub fn fill_corporate_return(draft: &str, spec: &BusinessSpecification) -> Result<String, String> {
    let v = version(spec.income_year)?;
    let namespace = format!(
        "urn:no:skatteetaten:fastsetting:formueinntekt:skattemelding:upersonlig:ekstern:v{}",
        v.corporate_return
    );
    if !draft.contains(&namespace) {
        return Err(format!(
            "Skatteetaten ga ut en skattemelding i et annet format enn versjon {} for {}.",
            v.corporate_return, spec.income_year
        ));
    }
    // regnmed writes everything after inntektsaar except Skatteetaten's
    // own skattemeldingOpprettet, so a draft holding anything else is not
    // ours to fill.
    let at = draft
        .find("</inntektsaar>")
        .map(|i| i + "</inntektsaar>".len())
        .ok_or("Skattemeldingen fra Skatteetaten mangler inntektsår.")?;
    let end = draft
        .rfind("</skattemelding>")
        .filter(|&end| end >= at)
        .ok_or("Skattemeldingen fra Skatteetaten er ikke hel.")?;
    let rest = draft[at..end].trim();
    let only_created = rest.starts_with("<skattemeldingOpprettet")
        && rest.ends_with("</skattemeldingOpprettet>")
        && rest.matches("</skattemeldingOpprettet>").count() == 1;
    if !rest.is_empty() && !only_created {
        return Err(
            "Skattemeldingen fra Skatteetaten har allerede opplysninger. regnmed overskriver dem ikke; \
             lever skattemeldingen på skatteetaten.no."
                .into(),
        );
    }
    let ore = spec.income_before_tax_ore();
    if ore <= 0 {
        return Err(format!(
            "Selskapet har {} kr i resultat før skatt for {}. regnmed fyller bare ut skattemeldingen for et år \
             med overskudd ennå; lever den på skatteetaten.no.",
            kr(ore).replace('.', ","),
            spec.income_year
        ));
    }
    let (wealth, debt) = (spec.wealth_ore(), spec.debt_ore());
    if wealth < 0 || debt < 0 {
        return Err("Negative omløpsmidler eller gjeld kan ikke føres som formue og gjeld.".into());
    }
    // Whole kroner, half up: the skattemelding's amounts are integers.
    let whole = |ore: i64| (ore + 50) / 100;
    let kroner = whole(ore);
    let income = format!(
        "<inntektOgUnderskudd><inntekt><naeringsinntekt><beloepSomHeltall>{kroner}</beloepSomHeltall>\
         </naeringsinntekt></inntekt><inntektFoerFradragForEventueltAvgittKonsernbidrag>\
         <beloepSomHeltall>{kroner}</beloepSomHeltall></inntektFoerFradragForEventueltAvgittKonsernbidrag>\
         <samletInntekt><beloep><beloepSomHeltall>{kroner}</beloepSomHeltall></beloep></samletInntekt>\
         </inntektOgUnderskudd>"
    );
    // Formue per 31.12, the base Skatteetaten values the shares from. Only
    // money and receivables reach here, which carry no verdsettingsrabatt.
    let mut wealth_xml = String::new();
    if whole(wealth) != 0 {
        wealth_xml += &format!(
            "<formuesobjekt><id>1</id><formuesobjekttype><formuesobjekttype>\
             formuesobjektIkkeOmfattetAvVerdsettingsrabatt</formuesobjekttype></formuesobjekttype>\
             <verdiFoerEventuellVerdsettingsrabatt><beloepSomHeltall>{}</beloepSomHeltall>\
             </verdiFoerEventuellVerdsettingsrabatt></formuesobjekt>",
            whole(wealth)
        );
    }
    if whole(debt) != 0 {
        wealth_xml += &format!(
            "<gjeld><annenGjeld><beloepSomHeltall>{}</beloepSomHeltall></annenGjeld></gjeld>",
            whole(debt)
        );
    }
    // The totals Skatteetaten derives and compares (`manglerSkattemelding`,
    // TT02 2026-12-05), same rounding as the parts they sum.
    let total = |tag: &str, kroner: i64| {
        format!("<{tag}><beloep><beloepSomHeltall>{kroner}</beloepSomHeltall></beloep></{tag}>")
    };
    if whole(wealth) != 0 {
        wealth_xml += &total("samletVerdiFoerEventuellVerdsettingsrabatt", whole(wealth));
    }
    if whole(debt) != 0 {
        wealth_xml += &total("samletGjeld", whole(debt));
    }
    let wealth_xml = if wealth_xml.is_empty() {
        wealth_xml
    } else {
        format!("<formueOgGjeld>{wealth_xml}</formueOgGjeld>")
    };
    let about = "<opplysningOmSkattesubjekt><erBoersnotert>false</erBoersnotert>\
         <harYtelseMellomAksjonaerEllerNaerstaaendeOgSelskapEllerSelskapetsDatterselskap>false\
         </harYtelseMellomAksjonaerEllerNaerstaaendeOgSelskapEllerSelskapetsDatterselskap>\
         </opplysningOmSkattesubjekt>";
    // The value behind the shares is the company's net formue. Below zero
    // is left to Skatteetaten, whose rule for it regnmed has not seen.
    let net = whole(wealth) - whole(debt);
    let shares = if net > 0 {
        format!(
            "<verdsettingAvAksje>{}</verdsettingAvAksje>",
            total("samletVerdiBakAksjeneISelskapet", net)
        )
    } else {
        String::new()
    };
    Ok(format!(
        "{}{income}{wealth_xml}{rest}{about}{shares}{}",
        &draft[..at],
        &draft[end..]
    ))
}

/// What the XML needs beyond the ledger.
pub struct Filing<'a> {
    pub spec: &'a BusinessSpecification,
    /// Skatteetaten's partsnummer for the company, from the skattemelding
    /// Skatteetaten has drafted (it is not the organisasjonsnummer).
    pub party_number: i64,
    /// `regnskapslovensReglerForSmaaForetak` or the alminnelige regler.
    /// The XSD lets it out, Skatteetaten's control does not
    /// (`N_REGELTYPE_AARSREGNSKAP_MANGLER`, TT02 2026-12-04).
    pub small_company: bool,
}

fn amount(x: &mut Xml, tag: &str, ore: i64) {
    x.open(tag);
    x.open("beloep");
    x.leaf("beloep", &kr(ore));
    x.close("beloep");
    x.close(tag);
}

fn section(x: &mut Xml, spec: &BusinessSpecification, category: &str) {
    let s = SECTIONS.iter().find(|s| s.category == category).unwrap();
    let lines: Vec<&Line> = spec
        .lines
        .iter()
        .filter(|l| l.category == category)
        .collect();
    if lines.is_empty() {
        return;
    }
    x.open(s.element);
    for l in lines {
        x.open(s.line);
        // Resultatregnskapsforekomst carries beloep before id; the
        // balance's forekomst puts id first. Both are the XSD's order.
        if s.line == "balanseverdi" || s.line == "gjeld" || s.line == "kapital" {
            x.leaf("id", l.code);
            amount(x, "beloep", l.amount_ore);
        } else {
            amount(x, "beloep", l.amount_ore);
            x.leaf("id", l.code);
        }
        x.open("type");
        x.leaf("resultatOgBalanseregnskapstype", l.code);
        x.close("type");
        x.close(s.line);
    }
    x.close(s.element);
}

fn has(spec: &BusinessSpecification, categories: &[&str]) -> bool {
    spec.lines.iter().any(|l| categories.contains(&l.category))
}

/// An AS's næringsinntekt: the result before tax, with the booked tax
/// cost as the one permanent difference.
fn company_income(x: &mut Xml, v: &Version, spec: &BusinessSpecification, taxable: i64) {
    x.open("beregnetNaeringsinntekt");
    x.open("fordeltBeregnetNaeringsinntektForUpersonligSkattepliktig");
    x.leaf("id", "1");
    amount(x, "fordeltSkattemessigResultat", taxable);
    amount(x, "fordeltSkattemessigResultatEtterKorreksjon", taxable);
    x.close("fordeltBeregnetNaeringsinntektForUpersonligSkattepliktig");
    amount(x, "skattemessigResultat", taxable);
    x.close("beregnetNaeringsinntekt");

    // The tax cost is booked but is no cost in the tax calculation: it
    // goes back in as a permanent difference ({år}_permanentForskjellstype,
    // `N_AVVIK_TILBAKEFØRT_SKATTEKOSTNAD` when it is missing). TAX_DIFFERENCES
    // refuses every other difference, so this is the only one.
    let tax = spec.sum(&["skattekostnad"]);
    if tax != 0 {
        let (kind, sum) = if tax > 0 {
            ("positivSkattekostnad", "sumTilleggINaeringsinntekt")
        } else {
            ("negativSkattekostnad", "sumFradragINaeringsinntekt")
        };
        // v7 split the element by direction, and put the reducing one
        // after the sums.
        let element = match (v.business_specification >= 7, tax > 0) {
            (false, _) => "permanentForskjell",
            (true, true) => "inntektsoekendePermanentForskjell",
            (true, false) => "inntektsreduserendePermanentForskjell",
        };
        let sum_first = element == "inntektsreduserendePermanentForskjell";
        x.open("forskjellMellomRegnskapsmessigOgSkattemessigVerdi");
        if sum_first {
            amount(x, sum, tax.abs());
        }
        x.open(element);
        x.leaf("id", kind);
        x.open("permanentForskjellstype");
        x.leaf("permanentForskjellstype", kind);
        x.close("permanentForskjellstype");
        amount(x, "beloep", tax.abs());
        x.close(element);
        if !sum_first {
            amount(x, sum, tax.abs());
        }
        x.close("forskjellMellomRegnskapsmessigOgSkattemessigVerdi");
    }
}

/// An enkeltpersonforetak's næringsinntekt goes to the owner whole, and
/// the beregnet personinntekt beside it, laid out as Skatteetaten's own
/// example (Naeringspesifikasjon-enk-v3.xml): `n1` and `p1` tie the two.
fn sole_proprietor_income(x: &mut Xml, sole: &SoleProprietor, taxable: i64) -> Result<(), String> {
    // The obstacles stop this earlier, with the reason.
    let missing = "Skjermingsrenten for inntektsåret mangler.";
    let percent = |x: &mut Xml, tag: &str, value: &str| {
        x.open(tag);
        x.leaf("prosent", value);
        x.close(tag);
    };
    let text = |x: &mut Xml, tag: &str, value: &str| {
        x.open(tag);
        x.leaf("tekst", value);
        x.close(tag);
    };
    x.open("beregnetNaeringsinntekt");
    x.open("fordeltBeregnetNaeringsinntektForPersonligSkattepliktigEllerSdf");
    x.leaf("id", "n1");
    text(x, "identifikatorForFordeltBeregnetPersoninntekt", "p1");
    text(x, "identifikatorForFordeltBeregnetNaeringsinntekt", "n1");
    x.open("naeringstype");
    x.leaf("naeringstype", "annenNaering");
    x.close("naeringstype");
    amount(x, "fordeltSkattemessigResultat", taxable);
    amount(x, "fordeltSkattemessigResultatEtterKorreksjon", taxable);
    percent(
        x,
        "andelAvFordeltSkattemessigResultatTilordnetInnehaver",
        "100",
    );
    amount(
        x,
        "fordeltSkattemessigResultatEtterKorreksjonTilordnetInnehaver",
        taxable,
    );
    x.close("fordeltBeregnetNaeringsinntektForPersonligSkattepliktigEllerSdf");
    amount(x, "skattemessigResultat", taxable);
    x.close("beregnetNaeringsinntekt");

    let personal = sole.personal_income_ore(taxable).ok_or(missing)?;
    x.open("beregnetPersoninntekt");
    x.open("fordeltBeregnetPersoninntekt");
    x.leaf("id", "p1");
    text(x, "identifikatorForFordeltBeregnetPersoninntekt", "p1");
    text(x, "identifikatorForFordeltBeregnetNaeringsinntekt", "n1");
    if sole.capital_income_ore != 0 {
        amount(
            x,
            "kapitalinntektTilKorrigeringAvPersoninntekt",
            sole.capital_income_ore,
        );
    }
    if !sole.shield_basis.is_empty() {
        amount(
            x,
            "sumSkjermingsgrunnlagFoerGjeldsfradrag",
            sole.shield_before_debt_ore(),
        );
        amount(
            x,
            "sumSkjermingsgrunnlagEtterGjeldsfradrag",
            sole.shield_after_debt_ore(),
        );
        amount(
            x,
            "skjermingsfradrag",
            sole.shield_deduction_ore().ok_or(missing)?,
        );
        for (kind, open, close) in &sole.shield_basis {
            x.open("spesifikasjonAvSkjermingsgrunnlag");
            x.leaf("id", kind);
            x.open("skjermingsgrunnlagstype");
            x.leaf("skjermingsgrunnlagstype", kind);
            x.close("skjermingsgrunnlagstype");
            amount(x, "inngaaendeVerdi", *open);
            amount(x, "utgaaendeVerdi", *close);
            x.close("spesifikasjonAvSkjermingsgrunnlag");
        }
        // Without a rate the deduction above was 0 at any rate.
        if let Some(bp) = sole.shield_rate_bp {
            let rate = format!("{}.{:02}", bp / 100, bp % 100);
            percent(x, "skjermingsrente", &rate);
        }
    }
    amount(
        x,
        "aaretsBeregnedePersoninntektFoerFordelingOgSamordning",
        personal,
    );
    // The owner stated the business ran all year; Skatteetaten cuts the
    // skjermingsfradrag by the months given here.
    x.open("antallMaanederDrevetIAar");
    x.leaf("heltall", "12");
    x.close("antallMaanederDrevetIAar");
    percent(x, "andelAvPersoninntektTilordnetInnehaver", "100");
    amount(
        x,
        "aaretsBeregnedePersoninntektFoerFordelingOgSamordningTilordnetInnehaver",
        personal,
    );
    x.close("fordeltBeregnetPersoninntekt");
    x.close("beregnetPersoninntekt");
    Ok(())
}

/// The næringsspesifikasjon as UTF-8 XML. Refuses while there are
/// obstacles: a document with an unplaced account is a wrong document.
pub fn render_business_specification(f: &Filing) -> Result<String, String> {
    let spec = f.spec;
    if !spec.obstacles.is_empty() {
        return Err(spec.obstacles.join(" "));
    }
    let v = version(spec.income_year)?;
    let (start, end) = crate::fiscal_year::period(spec.income_year)
        .ok_or_else(|| format!("ugyldig inntektsår {}", spec.income_year))?;
    let mut x = Xml::new();
    x.raw(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x.raw(&format!(
        r#"<naeringsspesifikasjon xmlns="urn:no:skatteetaten:fastsetting:formueinntekt:naeringsspesifikasjon:ekstern:v{}">"#,
        v.business_specification
    ));
    x.depth = 1;
    x.leaf("partsreferanse", &f.party_number.to_string());
    x.leaf("inntektsaar", &spec.income_year.to_string());

    let income_categories = [
        "salgsinntekt",
        "annenDriftsinntekt",
        "varekostnad",
        "loennskostnad",
        "annenDriftskostnad",
        "finansinntekt",
        "finanskostnad",
        "skattekostnad",
    ];
    if has(spec, &income_categories) {
        x.open("resultatregnskap");
        if has(spec, &["salgsinntekt", "annenDriftsinntekt"]) {
            x.open("driftsinntekt");
            amount(&mut x, "sumDriftsinntekt", spec.operating_revenue_ore());
            section(&mut x, spec, "salgsinntekt");
            section(&mut x, spec, "annenDriftsinntekt");
            x.close("driftsinntekt");
        }
        if has(
            spec,
            &["varekostnad", "loennskostnad", "annenDriftskostnad"],
        ) {
            x.open("driftskostnad");
            amount(&mut x, "sumDriftskostnad", spec.operating_cost_ore());
            section(&mut x, spec, "varekostnad");
            section(&mut x, spec, "loennskostnad");
            section(&mut x, spec, "annenDriftskostnad");
            x.close("driftskostnad");
        }
        for (sum, category) in [
            ("sumFinansinntekt", "finansinntekt"),
            ("sumFinanskostnad", "finanskostnad"),
            ("sumSkattekostnad", "skattekostnad"),
        ] {
            if has(spec, &[category]) {
                amount(&mut x, sum, spec.sum(&[category]));
            }
        }
        section(&mut x, spec, "finansinntekt");
        section(&mut x, spec, "finanskostnad");
        section(&mut x, spec, "skattekostnad");
        amount(&mut x, "aarsresultat", spec.annual_result_ore());
        x.close("resultatregnskap");
    }

    if has(
        spec,
        &[
            "balanseverdiForAnleggsmiddel",
            "balanseverdiForOmloepsmiddel",
            "langsiktigGjeld",
            "kortsiktigGjeld",
            "egenkapital",
        ],
    ) {
        x.open("balanseregnskap");
        for (parent, sum, category) in [
            (
                "anleggsmiddel",
                "sumBalanseverdiForAnleggsmiddel",
                "balanseverdiForAnleggsmiddel",
            ),
            (
                "omloepsmiddel",
                "sumBalanseverdiForOmloepsmiddel",
                "balanseverdiForOmloepsmiddel",
            ),
        ] {
            if has(spec, &[category]) {
                x.open(parent);
                amount(&mut x, sum, spec.sum(&[category]));
                section(&mut x, spec, category);
                x.close(parent);
            }
        }
        let debt_and_equity = ["langsiktigGjeld", "kortsiktigGjeld", "egenkapital"];
        if has(spec, &debt_and_equity) {
            x.open("gjeldOgEgenkapital");
            let sum = |x: &mut Xml, tag: &str, category: &'static str| {
                if has(spec, &[category]) {
                    amount(x, tag, spec.sum(&[category]));
                }
            };
            // v7 moved the equity sum after the sections.
            let equity_last = v.business_specification >= 7;
            sum(&mut x, "sumLangsiktigGjeld", "langsiktigGjeld");
            sum(&mut x, "sumKortsiktigGjeld", "kortsiktigGjeld");
            if !equity_last {
                sum(&mut x, "sumEgenkapital", "egenkapital");
            }
            for category in debt_and_equity {
                section(&mut x, spec, category);
            }
            if equity_last {
                sum(&mut x, "sumEgenkapital", "egenkapital");
            }
            x.close("gjeldOgEgenkapital");
        }
        amount(&mut x, "sumBalanseverdiForEiendel", spec.assets_ore());
        amount(
            &mut x,
            "sumGjeldOgEgenkapital",
            spec.equity_and_liabilities_ore(),
        );
        x.close("balanseregnskap");
    }

    // The tax result: the result before tax, which is what the
    // skattemelding's næringsinntekt says (fill_corporate_return). Skatteetaten
    // derives it from the forskjeller below and compares (TT02 2026-12-04:
    // `avvikSkattemelding` 117 000 against 150 000 without them).
    let taxable = spec.income_before_tax_ore();
    if let Some(sole) = &spec.sole_proprietor {
        sole_proprietor_income(&mut x, sole, taxable)?;
    } else {
        company_income(&mut x, v, spec, taxable);
    }

    x.open("virksomhet");
    // An AS is always fully regnskapspliktig (rskl. § 1-2 første ledd nr. 1);
    // an enkeltpersonforetak filed from regnmed is one the owner stated has
    // none (under rskl. § 1-2 første ledd nr. 9's limits).
    let sole = spec.sole_proprietor.is_some();
    x.open("regnskapspliktstype");
    x.leaf(
        "regnskapspliktstype",
        if sole {
            "ingenRegnskapsplikt"
        } else {
            "fullRegnskapsplikt"
        },
    );
    x.close("regnskapspliktstype");
    x.open("regnskapsperiode");
    for (tag, date) in [("start", start), ("slutt", end)] {
        x.open(tag);
        x.leaf("dato", &date.to_string());
        x.close(tag);
    }
    x.close("regnskapsperiode");
    x.open("virksomhetstype");
    x.leaf(
        "virksomhetstype",
        if sole {
            "enkeltpersonforetak"
        } else {
            "oevrigSelskap"
        },
    );
    x.close("virksomhetstype");
    // Without regnskapsplikt there is no årsregnskap to name the rules of.
    if !sole {
        x.open("regeltypeForAarsregnskap");
        x.leaf(
            "regeltypeForAarsregnskap",
            if f.small_company {
                "regnskapslovensReglerForSmaaForetak"
            } else {
                "regnskapslovensAlminneligeRegler"
            },
        );
        x.close("regeltypeForAarsregnskap");
    }
    x.close("virksomhet");
    // Kundefordringer and opptjente, ikke fakturerte inntekter carry their
    // tax value in a specification of their own. Without it Skatteetaten's
    // control leaves the 1500 line out of the omløpsmidler and reports the
    // sums as avvik (TT02 2026-12-19). Shaped like Skatteetaten's own
    // example (2023, «H SDF med to personlige deltakere»): no losses, so
    // the tax value is the nominal value.
    // A negative total is an obstacle in from_ledger, so only > 0 reaches here.
    let receivables = spec.receivables_ore();
    if receivables > 0 {
        x.open("spesifikasjonAvOmloepsmiddel");
        x.open("spesifikasjonAvSkattemessigVerdiPaaFordring");
        amount(
            &mut x,
            "kundefordringOgIkkeFakturertDriftsinntekt",
            receivables,
        );
        amount(&mut x, "konstatertTapPaaKundefordring", 0);
        amount(&mut x, "skattemessigVerdiPaaKundefordring", receivables);
        amount(&mut x, "sumSkattemessigVerdiPaaFordring", receivables);
        x.close("spesifikasjonAvSkattemessigVerdiPaaFordring");
        x.close("spesifikasjonAvOmloepsmiddel");
    }
    // From 1.1 to 31.12 through the paid-in capital, the year's result and
    // the dividends, the only changes from_ledger lets through
    // (`N_EGENKAPITALAVSTEMMING_MANGLER`, TT02 2026-12-05). The sums are
    // written like the other derived totals: TT02 run 6 marked
    // sumTilleggIEgenkapital `manglerNaeringsopplysninger` when it was left out.
    x.open("egenkapitalavstemming");
    amount(&mut x, "inngaaendeEgenkapital", spec.opening_equity_ore);
    let result = spec.annual_result_ore();
    let result_kind = if result > 0 {
        "aaretsOverskudd"
    } else {
        "aaretsUnderskudd"
    };
    let withdrawals = spec
        .sole_proprietor
        .as_ref()
        .map_or(0, |s| s.withdrawals_ore);
    let d = &spec.dividends;
    let adjusted_up = d.adjustment_ore.max(0);
    let adjusted_down = (-d.adjustment_ore).max(0);
    let additions = spec.paid_in_ore + result.max(0) + adjusted_down;
    let deductions = (-result).max(0)
        + withdrawals
        + d.ordinary_ore
        + d.additional_ore
        + d.extraordinary_ore
        + adjusted_up;
    if additions != 0 {
        amount(&mut x, "sumTilleggIEgenkapital", additions);
    }
    if deductions != 0 {
        amount(&mut x, "sumFradragIEgenkapital", deductions);
    }
    for (kind, ore) in [
        ("kontantinnskudd", spec.paid_in_ore),
        (result_kind, result.abs()),
        ("privatkonto", withdrawals),
        ("avsattEllerForventetUtbytte", d.ordinary_ore),
        ("tilleggsutbytte", d.additional_ore),
        ("ekstraordinaertUtbytte", d.extraordinary_ore),
        ("annenPositivEndringIEgenkapital", adjusted_down),
        ("annenNegativEndringIEgenkapital", adjusted_up),
    ] {
        if ore != 0 {
            x.open("egenkapitalendring");
            x.leaf("id", kind);
            x.open("egenkapitalendringstype");
            x.leaf("egenkapitalendringstype", kind);
            x.close("egenkapitalendringstype");
            amount(&mut x, "beloep", ore);
            x.close("egenkapitalendring");
        }
    }
    amount(&mut x, "utgaaendeEgenkapital", spec.closing_equity_ore());
    x.close("egenkapitalavstemming");
    // Revisor's confirmation runs through the Altinn app's own step, which
    // is not built; until it is, nothing is marked for it.
    x.leaf("skalBekreftesAvRevisor", "false");
    x.depth = 0;
    x.raw("</naeringsspesifikasjon>");
    Ok(x.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bl(number: &str, ore: i64) -> BalanceLine {
        BalanceLine {
            number: number.into(),
            name: format!("Konto {number}"),
            balance_ore: ore,
        }
    }

    /// A small AS for 2025, year closed: aksjekapital 30 000, sales
    /// 200 000,50, goods 50 000, wages 60 000, other 10 000, interest
    /// income 1 000, interest cost 500, tax 17 699,61. Result 62 800,89
    /// disposed to 2050 through 8800.
    fn closed_year() -> (Vec<BalanceLine>, Vec<BalanceLine>) {
        let income = vec![
            bl("3000", -20_000_050),
            bl("4000", 5_000_000),
            bl("5000", 6_000_000),
            bl("6300", 1_000_000),
            bl("8040", -100_000),
            bl("8150", 50_000),
            bl("8300", 1_769_961),
            bl("8800", 6_280_089),
        ];
        let mut balance = income.clone();
        // The year's balance movements; the 30 000 aksjekapital and its
        // money were paid in the year before.
        let mut income = income;
        income.extend([
            bl("1920", 10_050_050),
            bl("2050", -6_280_089),
            bl("2500", -1_769_961),
            bl("2400", -2_000_000),
        ]);
        balance.extend([
            bl("1920", 13_050_050),
            bl("2000", -3_000_000),
            bl("2050", -6_280_089),
            bl("2500", -1_769_961),
            bl("2400", -2_000_000),
        ]);
        (income, balance)
    }

    fn spec() -> BusinessSpecification {
        let (income, balance) = closed_year();
        BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default())
    }

    #[test]
    fn places_every_account_on_its_standard_line() {
        let s = spec();
        assert_eq!(s.obstacles, Vec::<String>::new());
        let got: Vec<(&str, i64)> = s.lines.iter().map(|l| (l.code, l.amount_ore)).collect();
        assert_eq!(
            got,
            vec![
                ("3000", 20_000_050),
                ("4005", 5_000_000),
                ("5000", 6_000_000),
                ("6300", 1_000_000),
                ("8050", 100_000),
                ("8150", 50_000),
                ("8300", 1_769_961),
                ("1920", 13_050_050),
                ("2400", 2_000_000),
                ("2500", 1_769_961),
                ("2000", 3_000_000),
                ("2050", 6_280_089),
            ]
        );
        assert_eq!(s.annual_result_ore(), 6_280_089);
        assert_eq!(s.assets_ore(), s.equity_and_liabilities_ore());
        // 4000 and 8040 are not in the code list: placed, and said.
        assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings);
        assert!(s.warnings[0].contains("ført på 4005"), "{:?}", s.warnings);
    }

    #[test]
    fn an_open_year_is_an_obstacle_and_refuses_to_render() {
        let (income, mut balance) = closed_year();
        balance.retain(|l| l.number != "8800");
        balance
            .iter_mut()
            .find(|l| l.number == "2050")
            .unwrap()
            .balance_ore = 0;
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        assert!(s.obstacles[0].contains("udisponert"), "{:?}", s.obstacles);
        assert!(
            render_business_specification(&Filing {
                spec: &s,
                party_number: 1,
                small_company: false
            })
            .is_err()
        );
    }

    #[test]
    fn an_account_outside_the_mapping_is_refused_not_guessed() {
        let (income, mut balance) = closed_year();
        // 2850 is in no range; the nearest code would be a guess.
        balance.push(bl("2850", -100));
        balance.push(bl("1920", 100));
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        assert!(
            s.obstacles.iter().any(|o| o.contains("Konto 2850")),
            "{:?}",
            s.obstacles
        );
    }

    #[test]
    fn the_mapping_stays_inside_the_code_list() {
        for (from, to, code) in NS4102 {
            assert!(from <= to);
            let g = saft::grouping_for(code, 2025).unwrap().unwrap();
            assert!(g.exact, "{code} is not a code");
            assert!(SECTIONS.iter().any(|s| s.category == g.category), "{code}");
            // Exact codes are looked up first, so a range only ever
            // places accounts that are not codes themselves.
            for n in [from, to] {
                assert_eq!(class_of(&n.to_string()), class_of(code), "{from}-{to}");
            }
        }
        // regnmed's own accounts land where they belong.
        for (account, code) in [
            ("4300", "4005"),
            ("6800", "6995"),
            ("7770", "7700"),
            ("2700", "2740"),
            ("2710", "2740"),
            ("2930", "2949"),
            ("2940", "2949"),
            ("2780", "2770"),
            ("5090", "5000"),
            ("5405", "5400"),
            ("6010", "6000"),
            ("1230", "1205"),
            ("3010", "3000"),
            ("3950", "3900"),
        ] {
            let (g, exact) = placement(account, 2025).unwrap().unwrap();
            assert_eq!((g.code, exact), (code, false), "{account}");
        }
    }

    #[test]
    fn an_unconfirmed_year_fails_loudly() {
        let (income, balance) = closed_year();
        let s = BusinessSpecification::from_ledger(2027, &income, &balance, &Dividends::default());
        assert!(
            s.obstacles[0].contains("ikke bekreftet hvilken versjon"),
            "{:?}",
            s.obstacles
        );
        assert!(version(2024).is_err());
    }

    #[test]
    fn an_empty_ledger_is_not_a_clean_one() {
        let s = BusinessSpecification::from_ledger(2025, &[], &[], &Dividends::default());
        assert_eq!(s.obstacles, vec!["Hovedboken har ingen saldo for 2025."]);
    }

    #[test]
    fn a_year_without_a_code_list_is_said_once() {
        let (income, balance) = closed_year();
        let s = BusinessSpecification::from_ledger(2024, &income, &balance, &Dividends::default());
        assert_eq!(s.obstacles.len(), 2, "{:?}", s.obstacles);
        assert!(s.lines.is_empty());
    }

    #[test]
    fn amounts_keep_their_ore() {
        assert_eq!(kr(20_000_050), "200000.50");
        assert_eq!(kr(-5), "-0.05");
        assert_eq!(kr(0), "0.00");
    }

    /// Validates `xml` against the vendored XSD its own namespace names.
    /// Skips without xmllint (CI installs it).
    fn xsd_valid(xml: &str) {
        static FILE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let version = |namespace: &str| {
            let rest = &xml[xml.find(namespace)? + namespace.len()..];
            rest.split('"').next().map(str::to_string)
        };
        let schema = version(":naeringsspesifikasjon:ekstern:")
            .map(|v| format!("naeringsspesifikasjon_{v}"))
            .or_else(|| {
                version(":upersonlig:ekstern:").map(|v| format!("skattemeldingUpersonlig_{v}"))
            })
            .expect("a known namespace");
        let xsd = format!(
            "{}/../../docs/skattemelding/{schema}_ekstern.xsd",
            env!("CARGO_MANIFEST_DIR")
        );
        let path = std::env::temp_dir().join(format!(
            "{schema}-{}-{}.xml",
            std::process::id(),
            FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::write(&path, xml).unwrap();
        let output = std::process::Command::new("xmllint")
            .args(["--noout", "--schema", &xsd])
            .arg(&path)
            .output();
        std::fs::remove_file(&path).ok();
        match output {
            Ok(o) => assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr)),
            Err(_) => eprintln!("xmllint not installed — skipping XSD validation"),
        }
    }

    /// Every registered year validates against its own XSDs, with a tax
    /// cost and with a tax income (which v7 files under different names).
    #[test]
    fn every_year_validates_against_its_official_xsds() {
        let (income, balance) = closed_year();
        // The same year with a tax income of 5 000: the 22 699,61 it
        // moves is result, equity and a tax receivable.
        let tax_income = |lines: &[BalanceLine]| -> Vec<BalanceLine> {
            let mut lines = lines.to_vec();
            for l in &mut lines {
                match l.number.as_str() {
                    "8300" => l.balance_ore = -500_000,
                    "8800" => l.balance_ore += 2_269_961,
                    "2050" => l.balance_ore -= 2_269_961,
                    "1920" => l.balance_ore += 500_000,
                    _ => {}
                }
            }
            lines.retain(|l| l.number != "2500");
            lines
        };
        for v in VERSIONS {
            for (income, balance, kind, direction) in [
                (
                    income.clone(),
                    balance.clone(),
                    "positivSkattekostnad",
                    "inntektsoekendePermanentForskjell",
                ),
                (
                    tax_income(&income),
                    tax_income(&balance),
                    "negativSkattekostnad",
                    "inntektsreduserendePermanentForskjell",
                ),
            ] {
                let s = BusinessSpecification::from_ledger(
                    v.income_year,
                    &income,
                    &balance,
                    &Dividends::default(),
                );
                assert_eq!(s.obstacles, Vec::<String>::new());
                for small_company in [false, true] {
                    let xml = render_business_specification(&Filing {
                        spec: &s,
                        party_number: 3_001_217_497,
                        small_company,
                    })
                    .unwrap();
                    assert!(xml.contains("<id>3000</id>"));
                    assert!(xml.contains("<aarsresultat>"));
                    assert!(xml.contains(&format!("<id>{kind}</id>")), "{xml}");
                    let element = if v.business_specification >= 7 {
                        direction
                    } else {
                        "permanentForskjell"
                    };
                    assert!(xml.contains(&format!("<{element}>")), "{element} in {xml}");
                    xsd_valid(&xml);
                }
                let draft = DRAFT
                    .replace("ekstern:v5", &format!("ekstern:v{}", v.corporate_return))
                    .replace("2025", &v.income_year.to_string());
                xsd_valid(&fill_corporate_return(&draft, &s).unwrap());
            }
        }
    }

    const DRAFT: &str = r#"<?xml version="1.0" encoding="UTF-8"?><skattemelding xmlns="urn:no:skatteetaten:fastsetting:formueinntekt:skattemelding:upersonlig:ekstern:v5"><partsnummer>3001568475</partsnummer><inntektsaar>2025</inntektsaar></skattemelding>"#;

    /// The draft TT02 handed out on 2026-12-04, with the income added in
    /// the XSD's place. Result before tax: 62 800,89 + 17 699,61 tax cost.
    #[test]
    fn fills_the_income_into_the_draft() {
        let s = spec();
        assert_eq!(s.income_before_tax_ore(), 8_050_050);
        let filled = fill_corporate_return(DRAFT, &s).unwrap();
        assert!(
            filled.contains(
                "<inntektsaar>2025</inntektsaar><inntektOgUnderskudd><inntekt><naeringsinntekt>\
             <beloepSomHeltall>80501</beloepSomHeltall>"
            ),
            "{filled}"
        );
        assert!(filled.contains(
            "<samletInntekt><beloep><beloepSomHeltall>80501</beloepSomHeltall></beloep></samletInntekt>"
        ));
        // Bank 130 500,50; tax payable 17 699,61 + other debt 20 000.
        assert!(
            filled.ends_with(
                "</inntektOgUnderskudd><formueOgGjeld><formuesobjekt><id>1</id><formuesobjekttype>\
                 <formuesobjekttype>formuesobjektIkkeOmfattetAvVerdsettingsrabatt</formuesobjekttype>\
                 </formuesobjekttype><verdiFoerEventuellVerdsettingsrabatt><beloepSomHeltall>130501\
                 </beloepSomHeltall></verdiFoerEventuellVerdsettingsrabatt></formuesobjekt><gjeld>\
                 <annenGjeld><beloepSomHeltall>37700</beloepSomHeltall></annenGjeld></gjeld>\
                 <samletVerdiFoerEventuellVerdsettingsrabatt><beloep><beloepSomHeltall>130501\
                 </beloepSomHeltall></beloep></samletVerdiFoerEventuellVerdsettingsrabatt><samletGjeld>\
                 <beloep><beloepSomHeltall>37700</beloepSomHeltall></beloep></samletGjeld></formueOgGjeld>\
                 <opplysningOmSkattesubjekt><erBoersnotert>false</erBoersnotert>\
                 <harYtelseMellomAksjonaerEllerNaerstaaendeOgSelskapEllerSelskapetsDatterselskap>false\
                 </harYtelseMellomAksjonaerEllerNaerstaaendeOgSelskapEllerSelskapetsDatterselskap>\
                 </opplysningOmSkattesubjekt><verdsettingAvAksje><samletVerdiBakAksjeneISelskapet><beloep>\
                 <beloepSomHeltall>92801</beloepSomHeltall></beloep></samletVerdiBakAksjeneISelskapet>\
                 </verdsettingAvAksje></skattemelding>"
            ),
            "{filled}"
        );
        // Skatteetaten's own stamp stays, in its place before the answers.
        let stamped = DRAFT.replace(
            "</skattemelding>",
            "<skattemeldingOpprettet><opprettetDato>2026-12-05T10:00:00Z</opprettetDato>\
             </skattemeldingOpprettet></skattemelding>",
        );
        let stamped = fill_corporate_return(&stamped, &s).unwrap();
        assert!(
            stamped.contains("</formueOgGjeld><skattemeldingOpprettet>"),
            "{stamped}"
        );
        xsd_valid(&filled);
        xsd_valid(&stamped);
    }

    #[test]
    fn an_income_regnmed_cannot_compute_is_refused() {
        // A loss year.
        let loss = BusinessSpecification::from_ledger(
            2025,
            &[
                bl("3000", -100_000),
                bl("6300", 200_000),
                bl("8800", -100_000),
            ],
            &[bl("1920", -100_000), bl("2050", 100_000)],
            &Dividends::default(),
        );
        assert!(
            loss.obstacles.iter().any(|o| o.contains("overskudd")),
            "{:?}",
            loss.obstacles
        );
        assert!(
            fill_corporate_return(DRAFT, &loss)
                .unwrap_err()
                .contains("overskudd")
        );
        // A draft that already carries income is not overwritten.
        let carried = DRAFT.replace("</inntektsaar>", "</inntektsaar><inntektOgUnderskudd/>");
        assert!(
            fill_corporate_return(&carried, &spec())
                .unwrap_err()
                .contains("allerede")
        );
        for held in [
            "<formueOgGjeld/>",
            "<opplysningOmSkattesubjekt/>",
            "<verdsettingAvAksje/>",
        ] {
            let held = DRAFT.replace("</skattemelding>", &format!("{held}</skattemelding>"));
            assert!(
                fill_corporate_return(&held, &spec())
                    .unwrap_err()
                    .contains("allerede"),
                "{held}"
            );
        }
        // Another schema version.
        let v4 = DRAFT.replace("ekstern:v5", "ekstern:v4");
        assert!(fill_corporate_return(&v4, &spec()).is_err());
    }

    /// A dividend moves equity by something other than the year's result,
    /// which the egenkapitalavstemming would have to name: refused.
    #[test]
    fn an_equity_change_beyond_the_result_is_an_obstacle() {
        let (mut income, mut balance) = closed_year();
        for lines in [&mut income, &mut balance] {
            lines.push(bl("2800", -2_000_000));
            for l in lines.iter_mut().filter(|l| l.number == "2050") {
                l.balance_ore += 2_000_000;
            }
        }
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        assert_eq!(s.obstacles.len(), 1, "{:?}", s.obstacles);
        assert!(s.obstacles[0].contains("20000,00 kr"), "{:?}", s.obstacles);
        assert_eq!(spec().opening_equity_ore, 3_000_000);
        // Aksjekapital paid in during the year is kontantinnskudd, and the
        // 1.1 equity is what was there before it.
        let (mut income, balance) = closed_year();
        income.extend([bl("1920", 3_000_000), bl("2000", -3_000_000)]);
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        assert_eq!(s.obstacles, Vec::<String>::new());
        assert_eq!((s.opening_equity_ore, s.paid_in_ore), (0, 3_000_000));
        let xml = render_business_specification(&Filing {
            spec: &s,
            party_number: 1,
            small_company: true,
        })
        .unwrap();
        assert!(xml.contains("<id>kontantinnskudd</id>"), "{xml}");
        // The sums are the paid-in capital and the result together.
        assert!(
            xml.contains(
                "<sumTilleggIEgenkapital>\n      <beloep>\n        <beloep>92800.89</beloep>"
            ),
            "{xml}"
        );
        assert!(!xml.contains("sumFradragIEgenkapital"), "{xml}");
        xsd_valid(&xml);
        // A tax cost above the profit leaves a deficit after tax: a
        // deduction, and nothing is added.
        let income = vec![
            bl("3000", -1_000_000),
            bl("8300", 1_200_000),
            bl("8800", -200_000),
        ];
        let mut balance = income.clone();
        balance.extend([
            bl("1920", 4_000_000),
            bl("2000", -3_000_000),
            bl("2050", 200_000),
            bl("2500", -1_200_000),
        ]);
        let mut moved = income;
        moved.extend([
            bl("1920", 1_000_000),
            bl("2050", 200_000),
            bl("2500", -1_200_000),
        ]);
        let s = BusinessSpecification::from_ledger(2025, &moved, &balance, &Dividends::default());
        assert_eq!(s.obstacles, Vec::<String>::new());
        let xml = render_business_specification(&Filing {
            spec: &s,
            party_number: 1,
            small_company: true,
        })
        .unwrap();
        assert!(
            xml.contains(
                "<sumFradragIEgenkapital>\n      <beloep>\n        <beloep>2000.00</beloep>"
            ),
            "{xml}"
        );
        assert!(!xml.contains("sumTilleggIEgenkapital"), "{xml}");
        assert!(xml.contains("<id>aaretsUnderskudd</id>"), "{xml}");
        xsd_valid(&xml);
    }

    /// A proposed dividend is named in the egenkapitalavstemming and left
    /// out of the tax debt; the same movement without a kind is refused.
    #[test]
    fn a_dividend_is_reconciled_and_is_not_tax_debt() {
        let (mut income, mut balance) = closed_year();
        for lines in [&mut income, &mut balance] {
            lines.push(bl("2050", 1_000_000));
            lines.push(bl("2800", -1_000_000));
        }
        let unnamed =
            BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        assert!(
            unnamed
                .obstacles
                .iter()
                .any(|o| o.contains("Egenkapitalen")),
            "{:?}",
            unnamed.obstacles
        );

        let dividends = Dividends {
            ordinary_ore: 1_000_000,
            ..Default::default()
        };
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &dividends);
        assert_eq!(s.obstacles, Vec::<String>::new());
        assert_eq!(
            s.debt_ore(),
            spec().debt_ore(),
            "avsatt utbytte er ikke gjeld"
        );
        let xml = render_business_specification(&Filing {
            spec: &s,
            party_number: 1,
            small_company: true,
        })
        .unwrap();
        assert!(
            xml.contains("<id>avsattEllerForventetUtbytte</id>"),
            "{xml}"
        );
        assert!(
            xml.contains(
                "<sumFradragIEgenkapital>\n      <beloep>\n        <beloep>10000.00</beloep>"
            ),
            "{xml}"
        );
    }

    /// The formue is the book value only for money, receivables and debt;
    /// anything valued by its own rules stops the filing.
    #[test]
    fn a_balance_not_at_formuesverdi_is_an_obstacle() {
        let (income, mut balance) = closed_year();
        balance.retain(|l| l.number != "1920");
        balance.extend([
            bl("1250", 2_000_000),
            bl("1460", 1_000_000),
            bl("1810", 3_000_000),
            bl("1500", 7_050_050),
            bl("2120", -500_000),
            bl("2990", 500_000),
        ]);
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        let all = s.obstacles.join(" ");
        assert_eq!(s.obstacles.len(), 4, "{all}");
        for why in [
            "anleggsmiddel",
            "varelager",
            "finansiell investering",
            "avsetning",
        ] {
            assert!(all.contains(why), "{why}: {all}");
        }
        // Receivables pass.
        assert!(!all.contains("Konto 1500"), "{all}");
    }

    /// An avsetning til tap lowers the receivables' tax value by a formula
    /// regnmed does not compute (sktl. § 14-5 (4) e).
    #[test]
    fn a_loss_allowance_on_receivables_is_an_obstacle() {
        let (income, mut balance) = closed_year();
        balance.extend([bl("1500", 1_000_000), bl("1580", -100_000)]);
        for l in balance.iter_mut().filter(|l| l.number == "1920") {
            l.balance_ore -= 900_000;
        }
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        assert_eq!(s.obstacles.len(), 1, "{:?}", s.obstacles);
        assert!(s.obstacles[0].contains("§ 14-5 (4) e"), "{:?}", s.obstacles);
    }

    /// A customer's prepayment leaves the receivables in credit, which
    /// cannot be filed as a fordring's tax value.
    #[test]
    fn negative_receivables_are_an_obstacle() {
        let (income, mut balance) = closed_year();
        balance.push(bl("1500", -50_000));
        for l in balance.iter_mut().filter(|l| l.number == "1920") {
            l.balance_ore += 50_000;
        }
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        assert_eq!(s.obstacles.len(), 1, "{:?}", s.obstacles);
        assert!(
            s.obstacles[0].contains("Kundefordringene"),
            "{:?}",
            s.obstacles
        );
    }

    /// Depreciation is the commonest accounting/tax difference: the year is
    /// refused with the reason, not filed with the accounting result.
    #[test]
    fn a_tax_difference_is_an_obstacle() {
        let (mut income, mut balance) = closed_year();
        for lines in [&mut income, &mut balance] {
            lines.push(bl("6010", 100_000));
            lines.push(bl("7370", 50_000));
            for l in lines.iter_mut().filter(|l| l.number == "8800") {
                l.balance_ore -= 150_000;
            }
        }
        balance.push(bl("1920", -150_000));
        for lines in [&mut income, &mut balance] {
            lines
                .iter_mut()
                .filter(|l| l.number == "2050")
                .for_each(|l| l.balance_ore += 150_000);
        }
        let s = BusinessSpecification::from_ledger(2025, &income, &balance, &Dividends::default());
        let all = s.obstacles.join(" ");
        assert!(
            all.contains("Konto 6000") && all.contains("saldoavskrivninger"),
            "{all}"
        );
        assert!(
            all.contains("Konto 7370") && all.contains("§ 6-21"),
            "{all}"
        );
        assert_eq!(s.obstacles.len(), 2, "{all}");
    }

    /// The rendering is pinned: the same ledger gives the same bytes.
    #[test]
    fn golden_document() {
        let xml = render_business_specification(&Filing {
            spec: &spec(),
            party_number: 1,
            small_company: true,
        })
        .unwrap();
        let golden = include_str!("tax_return/golden_2025.xml");
        assert_eq!(xml, golden);
    }

    /// An enkeltpersonforetak's 2025, year closed (kroner): sales 400 000,
    /// costs 50 000, bank interest 1 000 and 200 forsinkelsesrente from a
    /// purring; result 351 200 to 2050. The owner took out 200 000 (2060)
    /// and put in 10 000 (2065). Kundefordringer 20 000 → 40 000,
    /// leverandørgjeld 5 000 → 15 000, equity 50 000 on 1.1.
    fn sole_proprietor_year() -> (Vec<BalanceLine>, Vec<BalanceLine>) {
        let kr = |n: i64| n * 100;
        let results = vec![
            bl("3000", kr(-400_000)),
            bl("6300", kr(50_000)),
            bl("8040", kr(-1_000)),
            bl("8050", kr(-200)),
            bl("8800", kr(351_200)),
        ];
        let mut income = results.clone();
        income.extend([
            bl("1500", kr(20_000)),
            bl("1920", kr(151_200)),
            bl("2400", kr(-10_000)),
            bl("2050", kr(-351_200)),
            bl("2060", kr(200_000)),
            bl("2065", kr(-10_000)),
        ]);
        let mut balance = results;
        balance.extend([
            bl("1500", kr(40_000)),
            bl("1920", kr(186_200)),
            bl("2400", kr(-15_000)),
            bl("2050", kr(-401_200)),
            bl("2060", kr(200_000)),
            bl("2065", kr(-10_000)),
        ]);
        (income, balance)
    }

    fn sole_proprietor() -> BusinessSpecification {
        let (income, balance) = sole_proprietor_year();
        BusinessSpecification::for_sole_proprietor(2025, &income, &balance, 200_00)
    }

    #[test]
    fn a_sole_proprietor_gets_personinntekt_and_privatkonto() {
        let s = sole_proprietor();
        assert_eq!(s.obstacles, Vec::<String>::new());
        assert_eq!(s.income_before_tax_ore(), 351_200_00);
        assert_eq!(
            (s.opening_equity_ore, s.paid_in_ore),
            (50_000_00, 10_000_00)
        );
        let sole = s.sole_proprietor.as_ref().unwrap();
        assert_eq!(sole.withdrawals_ore, 200_000_00);
        // The forsinkelsesrente is interest on a kundefordring and stays.
        assert_eq!(sole.capital_income_ore, 1_000_00);
        // Average kundefordringer 30 000 less average leverandørgjeld
        // 10 000, at 4,6 %.
        assert_eq!(sole.shield_before_debt_ore(), 20_000_00);
        assert_eq!(sole.shield_deduction_ore(), Some(920_00));
        assert_eq!(
            sole.personal_income_ore(s.income_before_tax_ore()),
            Some(349_280_00)
        );

        let xml = render_business_specification(&Filing {
            spec: &s,
            party_number: 22_257_666,
            small_company: false,
        })
        .unwrap();
        for wanted in [
            "<virksomhetstype>enkeltpersonforetak</virksomhetstype>",
            "<regnskapspliktstype>ingenRegnskapsplikt</regnskapspliktstype>",
            "<id>privatkonto</id>",
            "<id>kontantinnskudd</id>",
            "<skjermingsrente>\n",
            "<prosent>4.60</prosent>",
            "<beloep>349280.00</beloep>",
            "<antallMaanederDrevetIAar>\n",
        ] {
            assert!(xml.contains(wanted), "{wanted} missing in {xml}");
        }
        // Kundefordringer 40 000 at nominal value, in their own
        // specification (TT02 dropped the 1500 line without it).
        let flat: String = xml.split_whitespace().collect();
        for wanted in [
            "<kundefordringOgIkkeFakturertDriftsinntekt><beloep><beloep>40000.00</beloep>",
            "<skattemessigVerdiPaaKundefordring><beloep><beloep>40000.00</beloep>",
            "<sumSkattemessigVerdiPaaFordring><beloep><beloep>40000.00</beloep>",
        ] {
            assert!(flat.contains(wanted), "{wanted} missing in {xml}");
        }
        for unwanted in [
            "regeltypeForAarsregnskap",
            "ForUpersonligSkattepliktig",
            "permanentForskjell",
        ] {
            assert!(!xml.contains(unwanted), "{unwanted} in {xml}");
        }
        xsd_valid(&xml);
    }

    #[test]
    fn a_sole_proprietor_with_finance_costs_is_refused() {
        let (mut income, mut balance) = sole_proprietor_year();
        for lines in [&mut income, &mut balance] {
            lines.push(bl("8150", 500_00));
            lines.push(bl("6300", -500_00));
        }
        let s = BusinessSpecification::for_sole_proprietor(2025, &income, &balance, 200_00);
        assert!(
            s.obstacles.iter().any(|o| o.contains("finanskostnader")),
            "{:?}",
            s.obstacles
        );
    }

    /// The skjermingsrente is set in January after the year. Until then a
    /// foretak whose skjermingsgrunnlag needs it is refused, never given 0.
    #[test]
    fn a_missing_shield_rate_is_an_obstacle_not_zero() {
        let (income, balance) = sole_proprietor_year();
        let s = BusinessSpecification::for_sole_proprietor(2026, &income, &balance, 200_00);
        assert_eq!(s.obstacles.len(), 1, "{:?}", s.obstacles);
        assert!(
            s.obstacles[0].contains("Skjermingsrenten") && s.obstacles[0].contains("januar 2027"),
            "{:?}",
            s.obstacles
        );
        let mut sole = s.sole_proprietor.clone().unwrap();
        assert_eq!(sole.shield_deduction_ore(), None);
        assert_eq!(sole.personal_income_ore(351_200_00), None);
        // With the rate in place the v7 document is complete.
        sole.shield_rate_bp = Some(460);
        let rated = BusinessSpecification {
            obstacles: Vec::new(),
            sole_proprietor: Some(sole.clone()),
            ..s
        };
        let xml = render_business_specification(&Filing {
            spec: &rated,
            party_number: 22_257_666,
            small_company: false,
        })
        .unwrap();
        xsd_valid(&xml);
        // Nothing to shield, nothing to look up.
        sole.shield_basis.clear();
        sole.shield_rate_bp = None;
        assert_eq!(sole.personal_income_ore(351_200_00), Some(350_200_00));
    }

    /// Debt as large as the receivables leaves a deduction of 0 at any
    /// rate, so the year is filed without one.
    #[test]
    fn a_shield_basis_eaten_by_debt_needs_no_rate() {
        let (mut income, mut balance) = sole_proprietor_year();
        for lines in [&mut income, &mut balance] {
            lines.push(bl("2400", -100_000_00));
            lines.push(bl("1920", 100_000_00));
        }
        let s = BusinessSpecification::for_sole_proprietor(2026, &income, &balance, 200_00);
        assert_eq!(s.obstacles, Vec::<String>::new());
        let sole = s.sole_proprietor.as_ref().unwrap();
        assert!(!sole.shield_basis.is_empty());
        assert_eq!(sole.shield_deduction_ore(), Some(0));
        let xml = render_business_specification(&Filing {
            spec: &s,
            party_number: 22_257_666,
            small_company: false,
        })
        .unwrap();
        assert!(!xml.contains("skjermingsrente"), "{xml}");
        xsd_valid(&xml);
    }
}
