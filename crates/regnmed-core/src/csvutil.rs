//! Shared CSV primitives for the layout-detecting importers.
//!
//! Two importers read files that humans exported from someone else's
//! system — bank statements ([`crate::bankcsv`], docs/bank.md) and
//! migration lists ([`crate::migration_csv`], docs/migration.md). Neither
//! keeps per-vendor profiles: the layout is detected from the header
//! row, because header vocabularies drift far less than product names
//! do, and a file we cannot read fails loudly listing the headers we
//! saw. These are the pieces both need — one implementation, so a fix
//! to quoting or to Norwegian number formats reaches both.

use chrono::NaiveDate;

/// One CSV record, which spans several lines when a quoted cell does.
pub(crate) struct Record {
    pub fields: Vec<String>,
    /// Lines of the file it was read from.
    pub lines: usize,
    /// False when the file ended inside a quoted cell.
    pub closed: bool,
}

/// Reads the next record, honoring double quotes (`"a;b"` is one field,
/// `""` inside quotes is an escaped quote). A quote opens a cell only at
/// its start, so the inch mark in `Skjerm 24"` is just text.
pub(crate) fn next_record<'a>(
    lines: &mut impl Iterator<Item = &'a str>,
    delimiter: char,
) -> Option<Record> {
    let mut line = lines.next()?;
    let mut record = Record {
        fields: Vec::new(),
        lines: 1,
        closed: true,
    };
    let mut field = String::new();
    let mut in_quotes = false;
    loop {
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if in_quotes {
                if c == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        in_quotes = false;
                    }
                } else {
                    field.push(c);
                }
            } else if c == '"' && field.trim().is_empty() {
                in_quotes = true;
            } else if c == delimiter {
                record.fields.push(std::mem::take(&mut field));
            } else {
                field.push(c);
            }
        }
        if !in_quotes {
            break;
        }
        let Some(next) = lines.next() else {
            record.closed = false;
            break;
        };
        line = next;
        record.lines += 1;
        field.push('\n');
    }
    record.fields.push(field);
    Some(record)
}

/// One line as a record, for the importers that read line by line.
pub(crate) fn split_record(line: &str, delimiter: char) -> Vec<String> {
    next_record(&mut std::iter::once(line), delimiter).map_or_else(Vec::new, |r| r.fields)
}

pub(crate) fn detect_delimiter(header: &str) -> char {
    for candidate in [';', '\t', ','] {
        if header.contains(candidate) {
            return candidate;
        }
    }
    ';'
}

/// Lowercased, æøå folded, punctuation dropped — so "Beløp NOK",
/// "belop_nok" and "BELOPNOK" all compare equal enough.
pub(crate) fn norm(header: &str) -> String {
    header
        .to_lowercase()
        .replace('ø', "o")
        .replace('æ', "ae")
        .replace('å', "a")
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .collect::<String>()
        .trim()
        .to_string()
}

/// Header-first search: walks the headers looking for any candidate,
/// exact match before containment, skipping anything with an avoided
/// word ("rentedato" must not win the date column).
pub(crate) fn find_column(
    headers: &[String],
    candidates: &[&str],
    avoid: &[&str],
) -> Option<usize> {
    for stage in 0..2 {
        for (i, header) in headers.iter().enumerate() {
            if avoid.iter().any(|a| header.contains(a)) {
                continue;
            }
            let hit = candidates.iter().any(|c| {
                if stage == 0 {
                    header == c
                } else {
                    header.contains(c)
                }
            });
            if hit {
                return Some(i);
            }
        }
    }
    None
}

/// Candidate-first search: the candidate list is a PRIORITY order, so a
/// file carrying both "Beløp" and "Restbeløp" yields the remainder when
/// "restbelop" is listed first. Use this where two plausible columns
/// mean different things.
pub(crate) fn find_column_ranked(
    headers: &[String],
    candidates: &[&str],
    avoid: &[&str],
) -> Option<usize> {
    let allowed = |header: &String| !avoid.iter().any(|a| header.contains(a));
    for candidate in candidates {
        for (i, header) in headers.iter().enumerate() {
            if allowed(header) && header == candidate {
                return Some(i);
            }
        }
    }
    for candidate in candidates {
        for (i, header) in headers.iter().enumerate() {
            if allowed(header) && header.contains(candidate) {
                return Some(i);
            }
        }
    }
    None
}

/// "1 234,56" / "1.234,56" / "-450,00" / "1234.56" → øre. If a comma is
/// present it is the decimal separator (Norwegian exports); otherwise a
/// dot is. Empty is zero — a blank cell is not an error.
pub(crate) fn parse_amount(raw: &str) -> Result<i64, String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{a0}')
        .collect();
    if cleaned.is_empty() {
        return Ok(0);
    }
    let bad = || raw.to_string();
    let normalized = if cleaned.contains(',') {
        cleaned.replace('.', "").replace(',', ".")
    } else {
        cleaned
    };
    let (whole, frac) = match normalized.split_once('.') {
        Some((w, f)) => (w, f),
        None => (normalized.as_str(), ""),
    };
    if frac.len() > 2 || !frac.chars().all(|c| c.is_ascii_digit()) {
        return Err(bad());
    }
    let negative = whole.starts_with('-');
    let whole_digits = whole.trim_start_matches(['-', '+']);
    if whole_digits.is_empty() || !whole_digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(bad());
    }
    let whole: i64 = whole_digits.parse().map_err(|_| bad())?;
    let frac: i64 = format!("{frac:0<2}").parse().map_err(|_| bad())?;
    let ore = whole * 100 + frac;
    Ok(if negative { -ore } else { ore })
}

pub(crate) fn parse_date(raw: &str) -> Result<NaiveDate, String> {
    let raw = raw.trim();
    for format in ["%d.%m.%Y", "%Y-%m-%d", "%d/%m/%Y", "%d.%m.%y"] {
        if let Ok(date) = NaiveDate::parse_from_str(raw, format) {
            return Ok(date);
        }
    }
    Err(raw.to_string())
}

/// Header row + delimiter of a CSV, BOM stripped.
pub(crate) struct CsvHeader {
    pub delimiter: char,
    pub headers: Vec<String>,
    /// The file's line number of the first line after the header.
    pub first_row: usize,
}

pub(crate) fn read_header(text: &str) -> Option<(CsvHeader, std::str::Lines<'_>)> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    let mut first_row = 1;
    let header_line = loop {
        let line = lines.next()?;
        if !line.trim().is_empty() {
            break line;
        }
        first_row += 1;
    };
    let delimiter = detect_delimiter(header_line);
    let record = next_record(
        &mut std::iter::once(header_line).chain(lines.by_ref()),
        delimiter,
    )?;
    let header = CsvHeader {
        delimiter,
        headers: record.fields.iter().map(|h| norm(h)).collect(),
        first_row: first_row + record.lines,
    };
    Some((header, lines))
}

/// One CSV cell, semicolon-separated. A text a spreadsheet would read as a
/// formula (a supplier's line text can say anything) is written as text
/// with a leading apostrophe; our own negative numbers start with '-' too
/// and stay numbers.
pub fn csv_field(raw: &str) -> String {
    let formula = raw.starts_with(['=', '+', '@', '\t', '\r'])
        || raw.strip_prefix('-').is_some_and(|rest| !is_number(rest));
    let raw = if formula {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    if raw.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw
    }
}

/// `1234`, `1234,56` or `1234.56`.
fn is_number(raw: &str) -> bool {
    let (whole, decimals) = raw.split_once([',', '.']).unwrap_or((raw, "0"));
    [whole, decimals]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}
