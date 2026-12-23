//! The notes to a small company's annual accounts (docs/aarsregnskap.md):
//! a draft written from the books, and the PDF of what the person made of
//! it. The rules are rskl. chapter 7 for små foretak and NRS 8 chapter 8.
//!
//! The draft says only what the books show. What they cannot show is a
//! blank (`BLANK`), and `incomplete` keeps a note with a blank from being
//! filed.
//!
//! The text format is one thing: a line with `|` is a table row, and a row
//! whose first cell is empty is the heading.

use chrono::{Datelike, NaiveDate};

use crate::annual_accounts::kroner;
use crate::fakturapdf::wrap;
use crate::pdf::{Font, PAGE_HEIGHT, PAGE_WIDTH, Pdf, text_width};
use crate::statements::BalanceLine;

pub const BLANK: &str = "[FYLL UT";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub text: String,
}

/// A note the books give no sign of, offered with the question that tells
/// the person whether it is needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Optional {
    pub question: &'static str,
    pub note: Note,
}

#[derive(Debug, Clone)]
pub struct AssetYear {
    pub balance_account: String,
    pub acquired: NaiveDate,
    pub disposed: Option<NaiveDate>,
    pub cost_ore: i64,
    pub lifetime_months: i32,
    /// Depreciation through the balance date, and the year's part of it.
    pub depreciated_ore: i64,
    pub depreciated_this_year_ore: i64,
}

/// The company's holding of its own shares (rskl. § 7-42).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OwnShares {
    pub opening: i64,
    pub acquired: i64,
    pub acquired_for_ore: i64,
    pub disposed: i64,
    pub disposed_for_ore: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Books {
    pub year: i32,
    pub income: Vec<BalanceLine>,
    pub income_last_year: Vec<BalanceLine>,
    pub balance: Vec<BalanceLine>,
    pub balance_last_year: Vec<BalanceLine>,
    /// Anyone employed at any time in the year.
    pub had_employees: bool,
    pub assets: Vec<AssetYear>,
    /// Name and shares at the balance date, largest first.
    pub shareholders: Vec<(String, i64)>,
    pub own_shares: OwnShares,
}

/// The ledger's saldo over an account range, both ends included.
fn sum(lines: &[BalanceLine], from: u32, to: u32) -> i64 {
    lines
        .iter()
        .filter(|l| {
            l.number
                .get(..4)
                .and_then(|n| n.parse().ok())
                .is_some_and(|n: u32| (from..=to).contains(&n))
        })
        .map(|l| l.balance_ore)
        .sum()
}

fn any(lines: &[BalanceLine], ranges: &[(u32, u32)]) -> bool {
    ranges.iter().any(|(from, to)| {
        lines
            .iter()
            .any(|l| l.balance_ore != 0 && sum(std::slice::from_ref(l), *from, *to) != 0)
    })
}

/// "1 234 567", with spaces that do not break across lines.
fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    out
}

fn kr(ore: i64) -> String {
    grouped(kroner(ore))
}

fn percent(part: i64, whole: i64) -> String {
    let hundredths = part as i128 * 10_000 / whole.max(1) as i128;
    format!("{},{:02} %", hundredths / 100, hundredths % 100)
}

fn note(title: &str, text: impl Into<String>) -> Note {
    Note {
        title: title.into(),
        text: text.into(),
    }
}

fn principles(b: &Books) -> Note {
    let mut parts = vec![
        "Årsregnskapet er satt opp i samsvar med regnskapsloven og god regnskapsskikk for små foretak.",
        "Salgsinntekter inntektsføres når varen eller tjenesten er levert. Kostnader føres i samme periode som inntekten de hører til.",
        "Eiendeler til varig eie eller bruk er anleggsmidler. Andre eiendeler er omløpsmidler. Gjeld som forfaller innen ett år, er kortsiktig.",
    ];
    if any(&b.balance, &[(1000, 1069), (1080, 1299)]) {
        parts.push("Anleggsmidler vurderes til anskaffelseskost. De som har begrenset levetid, avskrives lineært over forventet økonomisk levetid. De skrives ned ved verdifall som ikke er forbigående.");
    }
    if any(&b.balance, &[(1400, 1499)]) {
        parts.push("Varer vurderes til det laveste av anskaffelseskost og virkelig verdi.");
    }
    if any(&b.balance, &[(1500, 1599)]) {
        parts.push("Fordringer føres til pålydende etter fradrag for forventet tap.");
    }
    if any(&b.income, &[(8060, 8060), (8160, 8160)]) {
        parts.push("Fordringer og gjeld i utenlandsk valuta er regnet om til norske kroner med kursen ved årets slutt.");
    }
    if any(&b.income, &[(8300, 8399)]) {
        parts.push(if any(&b.balance, &[(1070, 1079), (2120, 2129)]) {
            "Skattekostnaden består av betalbar skatt og endring i utsatt skatt."
        } else {
            "Skattekostnaden består av betalbar skatt på årets resultat."
        });
    }
    note("Regnskapsprinsipper", parts.join("\n\n"))
}

/// § 7-38 (the split) and § 7-43 (the årsverk, always given).
fn payroll(b: &Books) -> Note {
    let split = |lines: &[BalanceLine]| {
        let total = kroner(sum(lines, 5000, 5999));
        let contribution = kroner(sum(lines, 5400, 5419));
        let pension = kroner(sum(lines, 5420, 5429) + sum(lines, 5940, 5959));
        let wages = kroner(sum(lines, 5000, 5399) + sum(lines, 5800, 5899));
        // The last line takes the rounding, so the total is the form's.
        let other = total - contribution - pension - wages;
        [wages, contribution, pension, other, total]
    };
    let this_year = split(&b.income);
    let last_year = split(&b.income_last_year);
    let mut text = String::new();
    if this_year != [0; 5] || last_year != [0; 5] {
        text += &format!(" | {} | {}\n", b.year, b.year - 1);
        for (i, label) in [
            "Lønninger",
            "Folketrygdavgift",
            "Pensjonskostnader",
            "Andre ytelser",
            "Sum lønnskostnader",
        ]
        .iter()
        .enumerate()
        {
            text += &format!(
                "{label} | {} | {}\n",
                grouped(this_year[i]),
                grouped(last_year[i])
            );
        }
        text.push('\n');
    }
    text += &if b.had_employees || this_year[4] != 0 {
        format!("Selskapet har sysselsatt {BLANK}: antall] årsverk i regnskapsåret.")
    } else {
        "Selskapet har ikke hatt ansatte i regnskapsåret.".into()
    };
    note("Lønnskostnader og årsverk", text)
}

/// § 7-39: cost, additions and disposals, accumulated and the year's
/// depreciation, for the sum of the group.
fn fixed_assets(b: &Books, title: &str, ranges: &[(u32, u32)]) -> Option<Note> {
    let booked: i64 = ranges.iter().map(|(f, t)| sum(&b.balance, *f, *t)).sum();
    let in_group = |a: &&AssetYear| {
        a.balance_account
            .get(..4)
            .and_then(|n| n.parse().ok())
            .is_some_and(|n: u32| ranges.iter().any(|(f, t)| (*f..=*t).contains(&n)))
    };
    let (mut opening, mut added, mut disposed, mut depreciated, mut this_year) = (0, 0, 0, 0, 0);
    let mut lifetimes = Vec::new();
    let mut long_goodwill = false;
    for a in b.assets.iter().filter(in_group) {
        if a.acquired.year() > b.year || a.disposed.is_some_and(|d| d.year() < b.year) {
            continue;
        }
        if a.acquired.year() == b.year {
            added += a.cost_ore;
        } else {
            opening += a.cost_ore;
        }
        this_year += a.depreciated_this_year_ore;
        lifetimes.push(a.lifetime_months);
        long_goodwill |= a.lifetime_months > 60
            && a.balance_account
                .get(..4)
                .is_some_and(|n| ("1080"..="1099").contains(&n));
        if a.disposed.is_some_and(|d| d.year() == b.year) {
            disposed += a.cost_ore;
        } else {
            depreciated += a.depreciated_ore;
        }
    }
    if booked == 0 && lifetimes.is_empty() {
        return None;
    }
    if lifetimes.is_empty() {
        return Some(note(
            title,
            format!(
                "Balanseført verdi 31.12.{} | {}\n\n{BLANK}: anskaffelseskost, tilgang, avgang, samlede avskrivninger og årets avskrivninger. Anleggsregisteret er tomt.]",
                b.year,
                kr(booked)
            ),
        ));
    }
    let value = opening + added - disposed - depreciated;
    let mut text = format!(
        " | {}\nAnskaffelseskost 1.1. | {}\nTilgang i året | {}\nAvgang i året | {}\nAnskaffelseskost 31.12. | {}\nSamlede avskrivninger 31.12. | {}\nBalanseført verdi 31.12. | {}\nÅrets avskrivninger | {}\n\n",
        b.year,
        kr(opening),
        kr(added),
        kr(-disposed),
        kr(opening + added - disposed),
        kr(-depreciated),
        kr(value),
        kr(this_year),
    );
    if value != booked {
        text += &format!(
            "{BLANK}: anleggsregisteret viser {} kr, men balansen viser {} kr. Rett tabellen, og ta med nedskrivninger hvis det er årsaken.]\n\n",
            kr(value),
            kr(booked)
        );
    }
    let years = |months: i32| {
        if months % 12 == 0 {
            format!("{} år", months / 12)
        } else {
            format!("{months} måneder")
        }
    };
    let (low, high) = (
        lifetimes.iter().min().copied().unwrap_or_default(),
        lifetimes.iter().max().copied().unwrap_or_default(),
    );
    text += &if low == high {
        format!("Avskrives lineært over {}.", years(low))
    } else {
        format!("Avskrives lineært over {} til {}.", years(low), years(high))
    };
    // § 7-39, as NRS 8 § 4.3.1.3.2 reads it.
    if long_goodwill {
        text += &format!(
            " Goodwill avskrives over mer enn fem år fordi {BLANK}: begrunnelsen for avskrivningsplanen]."
        );
    }
    Some(note(title, text))
}

fn shares(b: &Books) -> Option<Note> {
    let total: i64 = b.shareholders.iter().map(|(_, n)| n).sum();
    if total <= 0 {
        return None;
    }
    let capital = -sum(&b.balance, 2000, 2009);
    let mut text = format!(
        "Aksjekapitalen er {} kr, fordelt på {} aksjer",
        // Shares without a saldo on 2000: the capital stands elsewhere.
        if capital > 0 {
            kr(capital)
        } else {
            format!("{BLANK}: aksjekapital]")
        },
        grouped(total)
    );
    if capital > 0 && capital % total == 0 {
        let nominal = capital / total;
        text += &format!(
            " med pålydende {}{} kr",
            grouped(nominal / 100),
            match nominal % 100 {
                0 => String::new(),
                rest => format!(",{rest:02}"),
            }
        );
    }
    text += ".\n\n | Aksjer | Eierandel\n";
    const SHOWN: usize = 20;
    for (name, n) in b.shareholders.iter().filter(|(_, n)| *n > 0).take(SHOWN) {
        // The bar is ours: a name with one would become another column.
        text += &format!(
            "{} | {} | {}\n",
            name.replace('|', "/"),
            grouped(*n),
            percent(*n, total)
        );
    }
    let rest: i64 = b
        .shareholders
        .iter()
        .filter(|(_, n)| *n > 0)
        .skip(SHOWN)
        .map(|(_, n)| n)
        .sum();
    if rest > 0 {
        text += &format!("Øvrige | {} | {}\n", grouped(rest), percent(rest, total));
    }
    Some(note("Aksjekapital og aksjonærer", text.trim_end()))
}

/// § 7-42. Mandatory when there is a holding or a trade, and never said
/// when there is none.
fn own_shares(b: &Books) -> Option<Note> {
    let o = b.own_shares;
    if o == OwnShares::default() {
        return any(&b.balance, &[(2010, 2019)]).then(|| {
            note(
                "Egne aksjer",
                format!("{BLANK}: antall egne aksjer, pålydende og andel av aksjekapitalen, og kjøp og salg i året med antall, vederlag og bakgrunn.]"),
            )
        });
    }
    let total: i64 = b.shareholders.iter().map(|(_, n)| n).sum();
    let closing = o.opening + o.acquired - o.disposed;
    let mut text = format!(
        " | Aksjer | Andel av kapitalen | Vederlag\nBeholdning 1.1. | {} | {} | \n",
        grouped(o.opening),
        percent(o.opening, total)
    );
    for (label, n, ore) in [
        ("Kjøpt i året", o.acquired, o.acquired_for_ore),
        ("Solgt i året", o.disposed, o.disposed_for_ore),
    ] {
        if n != 0 {
            text += &format!(
                "{label} | {} | {} | {}\n",
                grouped(n),
                percent(n, total),
                kr(ore)
            );
        }
    }
    text += &format!(
        "Beholdning 31.12. | {} | {} | \n\nPålydende per aksje er {BLANK}: pålydende] kr.",
        grouped(closing),
        percent(closing, total)
    );
    if o.acquired != 0 {
        text += &format!(" Aksjene ble kjøpt fordi {BLANK}: bakgrunnen for kjøpet].");
    }
    Some(note("Egne aksjer", text))
}

fn compared(b: &Books, rows: &[(&str, &[(u32, u32)], i64)]) -> String {
    let mut text = format!(" | 31.12.{} | 31.12.{}\n", b.year, b.year - 1);
    for (label, ranges, sign) in rows {
        let total =
            |lines: &[BalanceLine]| ranges.iter().map(|(f, t)| sum(lines, *f, *t)).sum::<i64>();
        text += &format!(
            "{label} | {} | {}\n",
            kr(sign * total(&b.balance)),
            kr(sign * total(&b.balance_last_year))
        );
    }
    text
}

// 1330-1339 is shares in associated companies, not a receivable.
const GROUP_RECEIVABLES: &[(u32, u32)] = &[(1320, 1329), (1340, 1349), (1501, 1509), (1560, 1564)];
const GROUP_DEBT: &[(u32, u32)] = &[(2260, 2269), (2460, 2469), (2920, 2929)];
const LEADER_LOANS: &[(u32, u32)] = &[(1370, 1379), (1565, 1569)];
const LONG_TERM_DEBT: &[(u32, u32)] = &[(2200, 2299)];

/// The draft and the notes to consider, in the order of the statement
/// lines (rskl. § 7-1).
pub fn suggest(b: &Books) -> (Vec<Note>, Vec<Optional>) {
    let mut draft = vec![principles(b)];
    let mut optional = Vec::new();
    let mut either = |needed: bool, draft: &mut Vec<Note>, question, note| {
        if needed {
            draft.push(note);
        } else {
            optional.push(Optional { question, note });
        }
    };
    // Classes 3-8 are part of it until the year is closed.
    let equity = -(sum(&b.balance, 2000, 2099) + sum(&b.balance, 3000, 8999));
    either(
        equity < 0,
        &mut draft,
        "Er det usikkert om driften kan fortsette?",
        note(
            "Fortsatt drift",
            format!(
                "Årsregnskapet er satt opp under forutsetning om fortsatt drift. {BLANK}: hva som er usikkert, og hva styret bygger vurderingen på.]"
            ),
        ),
    );
    draft.push(payroll(b));
    draft.extend(fixed_assets(
        b,
        "Immaterielle eiendeler",
        &[(1000, 1069), (1080, 1099)],
    ));
    draft.extend(fixed_assets(b, "Varige driftsmidler", &[(1100, 1299)]));
    either(
        any(&b.balance, LEADER_LOANS),
        &mut draft,
        "Har selskapet lånt penger til, eller stilt sikkerhet for, styremedlemmer eller daglig leder?",
        note(
            "Lån og sikkerhet til ledende personer",
            format!(
                "{}\n{BLANK}: hvem lånene gjelder, rentesats, hovedvilkår, tilbakebetalt og ettergitt beløp, og sikkerhet selskapet har stilt.]",
                compared(b, &[("Lån til ledende personer", LEADER_LOANS, 1)])
            ),
        ),
    );
    either(
        any(&b.balance, &[(1320, 1329), (1340, 1349), (1390, 1399)]),
        &mut draft,
        "Har selskapet fordringer som forfaller mer enn ett år etter årets slutt?",
        note(
            "Fordringer med forfall senere enn ett år",
            format!("Fordringer som forfaller mer enn ett år etter årets slutt | {BLANK}: beløp]"),
        ),
    );
    draft.extend(shares(b));
    draft.extend(own_shares(b));
    either(
        any(&b.balance, LONG_TERM_DEBT),
        &mut draft,
        "Har selskapet gjeld som forfaller om mer enn fem år, eller gjeld med pant?",
        note(
            "Langsiktig gjeld og pant",
            format!(
                "{}\nGjeld som forfaller mer enn fem år etter årets slutt | {BLANK}: beløp]\nGjeld sikret med pant | {BLANK}: beløp]\nBalanseført verdi av pantsatte eiendeler | {BLANK}: beløp]",
                compared(b, &[("Langsiktig gjeld", LONG_TERM_DEBT, -1)])
            ),
        ),
    );
    let mut group = GROUP_RECEIVABLES.to_vec();
    group.extend(GROUP_DEBT);
    either(
        any(&b.balance, &group) || any(&b.balance_last_year, &group),
        &mut draft,
        "Er selskapet del av et konsern?",
        note(
            "Konsern",
            format!(
                "{}\nMorselskapet som lager konsernregnskap, er {BLANK}: navn og forretningskontor].",
                compared(
                    b,
                    &[
                        (
                            "Fordringer på selskaper i samme konsern",
                            GROUP_RECEIVABLES,
                            1
                        ),
                        ("Gjeld til selskaper i samme konsern", GROUP_DEBT, -1),
                    ]
                )
            ),
        ),
    );
    either(
        false,
        &mut draft,
        "Har selskapet gitt garantier som ikke er bokført?",
        note(
            "Garantier",
            format!("Garantiforpliktelser som ikke er bokført | {BLANK}: beløp]"),
        ),
    );
    (draft, optional)
}

/// The titles that still have a blank to fill in.
pub fn incomplete(notes: &[Note]) -> Vec<&str> {
    notes
        .iter()
        .filter(|n| n.text.contains(BLANK) || n.title.contains(BLANK))
        .map(|n| n.title.as_str())
        .collect()
}

/// Why the notes cannot be kept, in words for the person.
pub fn check(notes: &[Note]) -> Result<(), String> {
    if notes.is_empty() {
        return Err("Det må være minst én note.".into());
    }
    if notes.len() > 60 || notes.iter().any(|n| n.text.len() > 20_000) {
        return Err("Notene er for lange. Legg ved en egen PDF i stedet.".into());
    }
    for (i, n) in notes.iter().enumerate() {
        if n.title.trim().is_empty() || n.text.trim().is_empty() {
            return Err(format!("Note {} mangler tittel eller tekst.", i + 1));
        }
        if n.title.chars().count() > 80 {
            return Err(format!("Tittelen på note {} er for lang.", i + 1));
        }
        if let Some(c) = crate::pdf::unencodable(&n.title).or(crate::pdf::unencodable(&n.text)) {
            return Err(format!(
                "Tegnet «{c}» i note {} kan ikke skrives i PDF-en. Bruk et annet.",
                i + 1
            ));
        }
        for cells in n.text.lines().map(cells).filter(|c| c.len() > 1) {
            let width = column_width(cells.len() - 1) - CELL_GAP;
            let too_wide = |w: &&str| text_width(Font::Bold, 9.0, w) > width;
            // Between spaces `wrap` breaks at, as it does.
            if let Some(word) = cells[1..]
                .iter()
                .flat_map(|c| c.split(|c: char| c.is_whitespace() && c != '\u{a0}'))
                .find(too_wide)
            {
                return Err(format!(
                    "«{word}» i note {} er for langt for en tabell. Skriv det som vanlig tekst, uten |.",
                    i + 1
                ));
            }
        }
    }
    Ok(())
}

/// Between a cell and the column to its left. Wide enough that a bold
/// heading, a little wider than the regular text `wrap` measures, fits.
const CELL_GAP: f32 = 10.0;

fn cells(line: &str) -> Vec<&str> {
    line.split('|').map(str::trim).collect()
}

fn column_width(columns: usize) -> f32 {
    (110.0_f32).min((RIGHT - MARGIN) * 0.7 / columns as f32)
}

const MARGIN: f32 = 56.0;
const RIGHT: f32 = PAGE_WIDTH - MARGIN;
const LEADING: f32 = 13.0;

pub fn render_pdf(company: &str, orgnumber: &str, year: i32, notes: &[Note]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.text(
        MARGIN,
        64.0,
        15.0,
        Font::Bold,
        &format!("Noter til årsregnskapet {year}"),
    );
    pdf.text(
        MARGIN,
        82.0,
        9.0,
        Font::Regular,
        &format!("{company}, organisasjonsnummer {orgnumber}. Beløp i hele kroner."),
    );
    let mut y = 114.0;
    // Moves to a new page when `lines` more do not fit.
    let room = |pdf: &mut Pdf, y: &mut f32, lines: usize| {
        if *y + (lines as f32 - 1.0) * LEADING > PAGE_HEIGHT - 60.0 {
            pdf.next_page();
            *y = 60.0;
        }
    };
    for (i, n) in notes.iter().enumerate() {
        // The heading stays with the first lines of its note.
        room(&mut pdf, &mut y, 4);
        pdf.text(
            MARGIN,
            y,
            11.0,
            Font::Bold,
            &format!("Note {}  {}", i + 1, n.title.trim()),
        );
        y += LEADING + 4.0;
        for line in n.text.trim().lines() {
            if line.trim().is_empty() {
                y += LEADING / 2.0;
                continue;
            }
            let cells = cells(line);
            if cells.len() == 1 {
                for part in wrap(line, RIGHT - MARGIN) {
                    room(&mut pdf, &mut y, 1);
                    pdf.text(MARGIN, y, 9.0, Font::Regular, &part);
                    y += LEADING;
                }
                continue;
            }
            let columns = cells.len() - 1;
            let width = column_width(columns);
            let label = wrap(cells[0], RIGHT - MARGIN - columns as f32 * width - 6.0);
            let values: Vec<_> = cells[1..]
                .iter()
                .map(|cell| wrap(cell, width - CELL_GAP))
                .collect();
            let height = values.iter().map(Vec::len).fold(label.len(), usize::max);
            room(&mut pdf, &mut y, height.max(1));
            let font = if cells[0].is_empty() {
                Font::Bold
            } else {
                Font::Regular
            };
            for (c, value) in values.iter().enumerate() {
                let right = RIGHT - (columns - 1 - c) as f32 * width;
                for (l, part) in value.iter().enumerate() {
                    pdf.text_right(right, y + l as f32 * LEADING, 9.0, font, part);
                }
            }
            for (l, part) in label.iter().enumerate() {
                pdf.text(MARGIN, y + l as f32 * LEADING, 9.0, font, part);
            }
            y += height.max(1) as f32 * LEADING;
        }
        y += LEADING;
    }
    pdf.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(number: &str, kr: i64) -> BalanceLine {
        BalanceLine {
            number: number.into(),
            name: number.into(),
            balance_ore: kr * 100,
        }
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn find<'a>(notes: &'a [Note], title: &str) -> &'a str {
        &notes
            .iter()
            .find(|n| n.title == title)
            .unwrap_or_else(|| panic!("no «{title}» in {notes:?}"))
            .text
    }

    fn books() -> Books {
        Books {
            year: 2025,
            income: vec![
                line("5000", 500_000),
                line("5400", 70_500),
                line("5405", 7_000),
                line("5420", 10_000),
                line("5900", 2_500),
            ],
            balance: vec![
                line("1200", 80_000),
                line("2000", -30_000),
                line("2050", -50_000),
            ],
            had_employees: true,
            assets: vec![
                AssetYear {
                    balance_account: "1200".into(),
                    acquired: day(2024, 1, 1),
                    disposed: None,
                    cost_ore: 100_000_00,
                    lifetime_months: 60,
                    depreciated_ore: 40_000_00,
                    depreciated_this_year_ore: 20_000_00,
                },
                AssetYear {
                    balance_account: "1200".into(),
                    acquired: day(2025, 7, 1),
                    disposed: None,
                    cost_ore: 24_000_00,
                    lifetime_months: 36,
                    depreciated_ore: 4_000_00,
                    depreciated_this_year_ore: 4_000_00,
                },
                AssetYear {
                    balance_account: "1200".into(),
                    acquired: day(2023, 1, 1),
                    disposed: Some(day(2025, 3, 1)),
                    cost_ore: 50_000_00,
                    lifetime_months: 60,
                    depreciated_ore: 21_000_00,
                    depreciated_this_year_ore: 1_000_00,
                },
            ],
            shareholders: vec![("Kari Nordmann".into(), 60), ("Ola Nordmann".into(), 40)],
            ..Books::default()
        }
    }

    #[test]
    fn the_draft_carries_the_books_figures() {
        let (draft, optional) = suggest(&books());
        let titles: Vec<_> = draft.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Regnskapsprinsipper",
                "Lønnskostnader og årsverk",
                "Varige driftsmidler",
                "Aksjekapital og aksjonærer"
            ]
        );
        assert_eq!(
            optional.len(),
            6,
            "what the books show no sign of is offered: {optional:?}"
        );
        let pay = find(&draft, "Lønnskostnader og årsverk").replace('\u{a0}', " ");
        assert!(pay.contains("Lønninger | 500 000 | 0"), "{pay}");
        assert!(pay.contains("Folketrygdavgift | 77 500 | 0"), "{pay}");
        assert!(pay.contains("Pensjonskostnader | 10 000 | 0"), "{pay}");
        assert!(pay.contains("Andre ytelser | 2 500 | 0"), "{pay}");
        assert!(pay.contains("Sum lønnskostnader | 590 000 | 0"), "{pay}");
        let assets = find(&draft, "Varige driftsmidler").replace('\u{a0}', " ");
        assert!(
            assets.contains("Anskaffelseskost 1.1. | 150 000"),
            "{assets}"
        );
        assert!(assets.contains("Tilgang i året | 24 000"), "{assets}");
        assert!(assets.contains("Avgang i året | -50 000"), "{assets}");
        assert!(
            assets.contains("Balanseført verdi 31.12. | 80 000"),
            "{assets}"
        );
        assert!(assets.contains("Årets avskrivninger | 25 000"), "{assets}");
        assert!(assets.contains("3 år til 5 år"), "{assets}");
        let shares = find(&draft, "Aksjekapital og aksjonærer").replace('\u{a0}', " ");
        assert!(
            shares.contains("100 aksjer med pålydende 300 kr"),
            "{shares}"
        );
        assert!(shares.contains("Kari Nordmann | 60 | 60,00 %"), "{shares}");
        // Only the årsverk is left to fill in.
        assert_eq!(incomplete(&draft), ["Lønnskostnader og årsverk"]);
    }

    #[test]
    fn what_the_books_cannot_answer_is_a_blank() {
        let mut b = books();
        b.balance[0].balance_ore += 5_000_00;
        b.balance.push(line("2220", -200_000));
        b.balance.push(line("1370", 30_000));
        b.balance.push(line("2050", -1));
        b.own_shares = OwnShares {
            acquired: 10,
            acquired_for_ore: 5_000_00,
            ..OwnShares::default()
        };
        let (draft, optional) = suggest(&b);
        assert_eq!(
            incomplete(&draft),
            [
                "Lønnskostnader og årsverk",
                "Varige driftsmidler",
                "Lån og sikkerhet til ledende personer",
                "Egne aksjer",
                "Langsiktig gjeld og pant"
            ]
        );
        assert_eq!(optional.len(), 4);
        let own = find(&draft, "Egne aksjer").replace('\u{a0}', " ");
        assert!(own.contains("Kjøpt i året | 10 | 10,00 % | 5 000"), "{own}");
    }

    #[test]
    fn negative_equity_and_no_employees_are_said() {
        let b = Books {
            year: 2025,
            shareholders: vec![("Kari Nordmann".into(), 100)],
            balance: vec![line("2020", -30_000), line("2080", 45_000)],
            ..Books::default()
        };
        let (draft, _) = suggest(&b);
        assert!(incomplete(&draft).contains(&"Fortsatt drift"));
        assert!(incomplete(&draft).contains(&"Aksjekapital og aksjonærer"));
        assert_eq!(
            find(&draft, "Lønnskostnader og årsverk"),
            "Selskapet har ikke hatt ansatte i regnskapsåret."
        );
    }

    #[test]
    fn an_associated_company_is_no_group_receivable() {
        let mut b = books();
        b.balance.push(line("1332", 500_000));
        let titles =
            |b: &Books| -> Vec<String> { suggest(b).0.into_iter().map(|n| n.title).collect() };
        assert_eq!(titles(&b), titles(&books()));
        b.balance.push(line("1320", 10_000));
        let (draft, _) = suggest(&b);
        let group = find(&draft, "Konsern").replace('\u{a0}', " ");
        assert!(group.contains("samme konsern | 10 000 | 0"), "{group}");
    }

    #[test]
    fn goodwill_over_five_years_asks_for_the_reason() {
        let mut b = books();
        let mut goodwill = b.assets[0].clone();
        goodwill.balance_account = "1080".into();
        b.balance.push(line("1080", 60_000));
        b.assets.push(goodwill);
        let title = "Immaterielle eiendeler";
        assert!(!incomplete(&suggest(&b).0).contains(&title), "five years");
        b.assets[3].lifetime_months = 120;
        assert!(incomplete(&suggest(&b).0).contains(&title), "ten years");
    }

    #[test]
    fn table_cells_wrap_and_a_word_too_long_is_refused() {
        let row = |cell: &str| {
            vec![note(
                "Lån",
                format!("Lån | {cell} | 5,3 % rente, avdrag hvert kvartal\nNeste | 1 | 2"),
            )]
        };
        let notes = row("Ola Nordmann, styreleder i selskapet");
        assert_eq!(check(&notes), Ok(()));
        let pdf = render_pdf("Fjell AS", "999888777", 2025, &notes);
        let text = crate::pdftext::extract(&pdf).expect("readable text");
        assert!(!text.contains("Nordmann, styreleder i selskapet"), "{text}");
        assert!(text.contains("Ola Nordmann,"), "{text}");
        let error = check(&row(&"x".repeat(40))).unwrap_err();
        assert!(error.contains("for langt"), "{error}");
        assert!(check(&[note("Fri tekst", "x".repeat(40))]).is_ok());
    }

    #[test]
    fn the_pdf_reads_back_and_paginates() {
        let (draft, _) = suggest(&books());
        assert!(check(&draft).is_ok());
        let pdf = render_pdf("Fjell AS", "999888777", 2025, &draft);
        assert_eq!(pdf, render_pdf("Fjell AS", "999888777", 2025, &draft));
        let text = crate::pdftext::extract(&pdf).expect("readable text");
        for expected in [
            "Noter til årsregnskapet 2025",
            "Note 3  Varige driftsmidler",
            "Kari Nordmann",
        ] {
            assert!(text.contains(expected), "missing {expected}: {text}");
        }
        let long = vec![note("Lang", "En linje til\n".repeat(200))];
        let pages = String::from_utf8_lossy(&render_pdf("A", "1", 2025, &long))
            .matches("/Type /Page ")
            .count();
        assert!(pages > 1, "{pages}");
        assert!(check(&[note("Navn", "Łukasz")]).unwrap_err().contains('Ł'));
        assert!(check(&[note("", "tekst")]).is_err());
    }
}
