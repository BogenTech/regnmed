//! Migration import, file tier (docs/migration.md, #19).
//!
//! SAF-T moves the hovedbok (crate::saft_import), but it does not carry
//! everything a byrå needs in order to stop using the old system:
//! **contact details** and **open reskontro items** are left behind. All
//! the Norwegian systems (Tripletex, Fiken, Visma eAccounting,
//! PowerOffice, Conta) can export both as CSV/Excel today, without API
//! keys — so the file tier comes first, exactly as for bank
//! (docs/bank.md).
//!
//! The layout is read from the **column headers**, not from a per-vendor
//! profile: the header vocabulary changes more slowly than the product
//! names, and a file we do not understand fails loudly listing the
//! columns we actually saw — never a silent half import.
//!
//! Two sign rules are worth noting:
//! - Open items are read as the **outstanding amount**, with the file's
//!   own sign. A kreditnota in a customer list arrives negative and stays
//!   negative.
//! - Which way the item points in the hovedbok is decided by the party
//!   kind (kunde = debit, leverandør = credit), not by the file: the
//!   exports disagree with each other about signs, but never about who
//!   owes whom.

use std::collections::HashSet;

use chrono::NaiveDate;

use crate::csvutil::{
    find_column, find_column_ranked, next_record, norm, parse_amount, read_header, split_record,
};

#[derive(Debug, PartialEq, Eq)]
pub enum MigrationError {
    Empty,
    /// Carries the headers we saw, so the human can see what we read.
    UnknownLayout(String),
    BadDate(String),
    BadAmount(String),
    /// A price list with VAT included and no price without it.
    OnlyGrossPrice,
    /// Several columns could be the sales price. Carries their headers.
    SeveralPrices(String),
    /// A quoted cell that is still open when the file ends.
    UnclosedQuote {
        line: usize,
    },
    /// A row without the one thing that makes it usable.
    MissingField {
        line: usize,
        field: &'static str,
    },
}

impl std::fmt::Display for MigrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "filen er tom"),
            Self::UnknownLayout(headers) => write!(
                f,
                "forstod ikke kolonnene i filen (kolonner: {headers}) — \
                 eksporter listen med kolonneoverskrifter fra det gamle systemet"
            ),
            Self::BadDate(value) => write!(f, "ugyldig dato '{value}'"),
            Self::BadAmount(value) => write!(f, "ugyldig beløp '{value}'"),
            Self::OnlyGrossPrice => write!(
                f,
                "filen har bare pris inkl. mva, og produktregisteret trenger prisen eks. mva. \
                 Eksporter listen på nytt med pris eks. mva"
            ),
            Self::SeveralPrices(headers) => write!(
                f,
                "flere kolonner kan være salgsprisen eks. mva ({headers}). \
                 Behold bare den ene i filen"
            ),
            Self::UnclosedQuote { line } => write!(
                f,
                "linje {line}: et anførselstegn avsluttes aldri, så resten av filen kan ikke leses"
            ),
            Self::MissingField { line, field } => {
                write!(f, "linje {line}: mangler {field}")
            }
        }
    }
}

impl std::error::Error for MigrationError {}

/// Kunde or leverandør — the same two kinds the reskontro knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyKind {
    Customer,
    Supplier,
}

impl PartyKind {
    pub fn parse(raw: &str) -> Option<Self> {
        let n = raw.trim().to_lowercase();
        if n.starts_with("kunde") || n.starts_with("customer") || n == "debitor" {
            Some(Self::Customer)
        } else if n.starts_with("lever") || n.starts_with("supplier") || n == "kreditor" {
            Some(Self::Supplier)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Customer => "kunde",
            Self::Supplier => "leverandor",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactRow {
    pub kind: PartyKind,
    /// The old system's customer/supplier number, when the export has
    /// one — the most reliable key back to the source.
    pub number: Option<String>,
    pub name: String,
    pub orgnumber: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub bank_account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenItemRow {
    /// Number if the export has one, otherwise the name — resolution
    /// against the party register happens in regnmed-db.
    pub party: String,
    pub party_name: Option<String>,
    pub document: Option<String>,
    pub kid: Option<String>,
    pub date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    /// Outstanding amount with the file's own sign.
    pub amount_ore: i64,
}

fn cell(fields: &[String], index: Option<usize>) -> String {
    index
        .and_then(|i| fields.get(i))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn some_nonempty(value: String) -> Option<String> {
    let value = value.trim().to_string();
    if value.is_empty() { None } else { Some(value) }
}

/// Kontakter (kunder eller leverandører). `default_kind` is what the
/// human said the file is; a `type`-column in the file wins per row —
/// some systems export one combined contact list.
pub fn parse_contacts(
    text: &str,
    default_kind: PartyKind,
) -> Result<Vec<ContactRow>, MigrationError> {
    let (header, lines) = read_header(text).ok_or(MigrationError::Empty)?;
    let h = &header.headers;

    let name_col = find_column_ranked(
        h,
        &[
            "navn",
            "kundenavn",
            "leverandornavn",
            "firmanavn",
            "name",
            "customer",
            "supplier",
        ],
        &["kontaktperson", "contact person"],
    );
    let number_col = find_column_ranked(
        h,
        &[
            "kundenr",
            "kundenummer",
            "leverandornr",
            "leverandornummer",
            "kundeleverandornr",
            "nummer",
            "number",
            "nr",
        ],
        &[
            "orgnr",
            "organisasjonsnummer",
            "kontonr",
            "kontonummer",
            "postnr",
            "postnummer",
        ],
    );
    let orgnumber_col = find_column_ranked(
        h,
        &["orgnr", "organisasjonsnummer", "org nr", "vat", "vatnumber"],
        &[],
    );
    let email_col = find_column_ranked(h, &["epost", "e post", "email", "e mail"], &[]);
    let address_col = find_column_ranked(
        h,
        &["adresse", "gateadresse", "postadresse", "address"],
        &["epost", "e post", "email"],
    );
    // Most exports split the address; an invoice needs all of it (§5-1-2).
    let postal_code_col = find_column_ranked(
        h,
        &["postnr", "postnummer", "postal code", "postcode", "zip"],
        &["levering"],
    );
    let city_col = find_column_ranked(h, &["poststed", "sted", "city"], &["levering"]);
    let account_col = find_column_ranked(
        h,
        &[
            "kontonummer",
            "bankkonto",
            "bankkontonummer",
            "bank account",
        ],
        &["kundenr", "leverandornr"],
    );
    let type_col = find_column(h, &["type", "kundeleverandor", "parttype"], &[]);

    let name_col = name_col.ok_or_else(|| MigrationError::UnknownLayout(h.join(", ")))?;

    let mut rader = Vec::new();
    for (i, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_record(line, header.delimiter);
        let name = cell(&fields, Some(name_col));
        if name.is_empty() {
            continue;
        }
        let kind = some_nonempty(cell(&fields, type_col))
            .and_then(|t| PartyKind::parse(&t))
            .unwrap_or(default_kind);
        rader.push(ContactRow {
            kind,
            number: some_nonempty(cell(&fields, number_col)),
            name,
            orgnumber: some_nonempty(
                cell(&fields, orgnumber_col)
                    .chars()
                    .filter(|c| c.is_ascii_digit())
                    .collect(),
            ),
            email: some_nonempty(cell(&fields, email_col)),
            address: {
                let place = [cell(&fields, postal_code_col), cell(&fields, city_col)]
                    .into_iter()
                    .filter(|p| !p.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                let street = cell(&fields, address_col);
                // Some exports carry the full address AND the split columns.
                let has_place = !place.is_empty() && street.contains(&place);
                some_nonempty(
                    match (street.trim().is_empty(), place.is_empty() || has_place) {
                        (false, false) => format!("{}, {place}", street.trim()),
                        (true, _) => place,
                        (false, true) => street,
                    },
                )
            },
            bank_account: some_nonempty(cell(&fields, account_col)),
        });
        let _ = i;
    }
    Ok(rader)
}

/// Åpne poster. The amount column is chosen by PRIORITY: a file with
/// both "Beløp" (invoice total) and "Restbeløp" (outstanding) must
/// yield the remainder — importing gross amounts as open items would
/// overstate the reskontro silently, which is exactly the kind of
/// quiet wrongness this system refuses.
pub fn parse_open_items(text: &str) -> Result<Vec<OpenItemRow>, MigrationError> {
    let (header, lines) = read_header(text).ok_or(MigrationError::Empty)?;
    let h = &header.headers;

    let amount_col = find_column_ranked(
        h,
        &[
            "restbelop",
            "restsum",
            "utestaende",
            "apent belop",
            "gjenstar",
            "saldo",
            "belop",
            "amount",
            "sum",
        ],
        &["valuta", "mva", "vat"],
    );
    let part_col = find_column_ranked(
        h,
        &[
            "kundenr",
            "kundenummer",
            "leverandornr",
            "leverandornummer",
            "partsnr",
            "kontonr",
        ],
        &["fakturanr", "bilagsnr", "orgnr"],
    );
    let name_col = find_column_ranked(
        h,
        &["navn", "kundenavn", "leverandornavn", "name", "motpart"],
        &["kontaktperson"],
    );
    let document_col = find_column_ranked(
        h,
        &[
            "fakturanr",
            "fakturanummer",
            "bilagsnr",
            "bilagsnummer",
            "dokumentnr",
            "invoice",
            "invoice no",
        ],
        &[],
    );
    let kid_col = find_column_ranked(h, &["kid"], &[]);
    let date_col = find_column_ranked(
        h,
        &["fakturadato", "bilagsdato", "dato", "date"],
        &["forfall", "due", "betalt"],
    );
    let forfall_col = find_column_ranked(h, &["forfallsdato", "forfall", "due date", "due"], &[]);

    let amount_col = amount_col.ok_or_else(|| MigrationError::UnknownLayout(h.join(", ")))?;
    if part_col.is_none() && name_col.is_none() {
        return Err(MigrationError::UnknownLayout(h.join(", ")));
    }

    let mut rader = Vec::new();
    for (i, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let line_no = i + 2; // header is line 1
        let fields = split_record(line, header.delimiter);
        let amount_raw = cell(&fields, Some(amount_col));
        if amount_raw.is_empty() {
            continue;
        }
        let amount_ore =
            crate::csvutil::parse_amount(&amount_raw).map_err(MigrationError::BadAmount)?;
        if amount_ore == 0 {
            // A settled item is not an open item.
            continue;
        }
        let number = some_nonempty(cell(&fields, part_col));
        let name = some_nonempty(cell(&fields, name_col));
        let party =
            number
                .clone()
                .or_else(|| name.clone())
                .ok_or(MigrationError::MissingField {
                    line: line_no,
                    field: "kunde/leverandør",
                })?;
        let parse_day = |raw: String| -> Result<Option<NaiveDate>, MigrationError> {
            match some_nonempty(raw) {
                None => Ok(None),
                Some(value) => crate::csvutil::parse_date(&value)
                    .map(Some)
                    .map_err(MigrationError::BadDate),
            }
        };
        rader.push(OpenItemRow {
            party,
            party_name: name,
            document: some_nonempty(cell(&fields, document_col)),
            kid: some_nonempty(
                cell(&fields, kid_col)
                    .chars()
                    .filter(|c| c.is_ascii_digit())
                    .collect(),
            ),
            date: parse_day(cell(&fields, date_col))?,
            due_date: parse_day(cell(&fields, forfall_col))?,
            amount_ore,
        });
    }
    Ok(rader)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedProduct {
    /// Line in the file, for the warnings regnmed-db adds.
    pub line: usize,
    pub number: String,
    pub name: String,
    /// Without VAT, as the register stores it.
    pub sales_price_ore: i64,
    /// `None` where the file says nothing: an update then keeps the
    /// register's own value.
    pub vat_code: Option<String>,
    pub account: Option<String>,
    pub stocked: Option<bool>,
}

/// The sales VAT code a cell means: a standard code, a rate or the rate's
/// name. A zero rate is refused, not guessed: exempt (5), outside the act
/// (6) and export (52) are all 0 % and go in different return lines. A cell
/// with both, "3 (25 %)", must agree with itself: another system's own
/// numbering can say "5 (25 %)".
fn sales_vat_code(raw: &str) -> Option<&'static str> {
    const CODES: [(&str, &str); 9] = [
        ("3", "25"),
        ("31", "15"),
        ("32", "11.11"),
        ("33", "12"),
        ("5", "0"),
        ("51", "0"),
        ("52", "0"),
        ("6", "0"),
        ("7", "0"),
    ];
    let numeric = |c: char| c.is_ascii_digit() || matches!(c, ',' | '.');
    let plain = |number: &str| {
        let number = number.trim_matches(['.', ',']).replace(',', ".");
        match number.contains('.') {
            true => number.trim_end_matches('0').trim_end_matches('.').into(),
            false => number,
        }
    };
    let leading = plain(raw.split(|c| !numeric(c)).next().unwrap_or_default());
    if !leading.is_empty() {
        let stated_rate = raw
            .split_once('%')
            .and_then(|(before, _)| before.trim_end().rsplit(|c| !numeric(c)).next())
            .map(plain);
        if let Some((code, rate)) = CODES.into_iter().find(|(code, _)| *code == leading) {
            return stated_rate.is_none_or(|r| r == rate).then_some(code);
        }
        return CODES
            .into_iter()
            .find(|(_, rate)| *rate == leading && leading != "0")
            .map(|(code, _)| code);
    }
    let word = norm(raw);
    if word.contains("inngaende") || word.contains("direct") {
        return None;
    }
    [
        ("hoy", "3"),
        ("high", "3"),
        ("middels", "31"),
        ("medium", "31"),
        ("lav", "33"),
        ("low", "33"),
        ("utenfor", "6"),
        ("outside", "6"),
    ]
    .into_iter()
    .find(|(w, _)| word.contains(w))
    .map(|(_, code)| code)
}

/// What a header says about the sales price, `None` when it is something
/// else. The name in front of the VAT words must be one we know: "contains
/// pris" also takes the price unit, the campaign price and the cost.
fn sales_price_column(header: &str) -> Option<PriceColumn> {
    const NET: [&str; 10] = [
        "eks", "excl", "ex vat", "exvat", "ex mva", "exmva", "uten", "without", "umva", "u mva",
    ];
    const GROSS: [&str; 7] = [
        "ink", "incl", "med mva", "med moms", "mmva", "m mva", "with vat",
    ];
    let first = |words: &[&str]| words.iter().filter_map(|w| header.find(w)).min();
    let (net, gross) = (first(&NET), first(&GROSS));
    let end = net.into_iter().chain(gross).min().unwrap_or(header.len());
    let foreign = ["eur", "usd", "sek", "dkk", "gbp"];
    if header.split(' ').any(|w| foreign.contains(&w)) {
        return None;
    }
    let name = header[..end]
        .split(' ')
        .filter(|w| !["", "nok", "kr", "kroner", "per", "pr", "stk"].contains(w))
        .collect::<String>();
    // A retail price is with VAT by definition, unless the header says not.
    let retail = [
        "utsalgspris",
        "bruttopris",
        "prisbrutto",
        "veiledendepris",
        "veilpris",
        "grossprice",
        "retailprice",
    ]
    .contains(&name.as_str());
    let known = [
        "pris",
        "salgspris",
        "utpris",
        "enhetspris",
        "stykkpris",
        "nettopris",
        "prisnetto",
        "price",
        "salesprice",
        "sellingprice",
        "unitprice",
        "netprice",
        "listprice",
    ]
    .contains(&name.as_str());
    match (net, gross) {
        _ if !retail && !known => None,
        (_, Some(_)) => Some(PriceColumn::Gross),
        (Some(_), None) => Some(PriceColumn::Net),
        (None, None) if retail => Some(PriceColumn::Gross),
        (None, None) => Some(PriceColumn::Unsaid),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PriceColumn {
    Net,
    /// "Pris" alone, taken as without VAT when no column says it is.
    Unsaid,
    Gross,
}

/// The first header that is one of `names`, spaces ignored ("Vare nr" is
/// "Varenr"), else the first that contains one of `parts`.
fn named_column(
    headers: &[String],
    names: &[&str],
    parts: &[&str],
    avoid: &[&str],
) -> Option<usize> {
    let headers: Vec<String> = headers.iter().map(|h| h.replace(' ', "")).collect();
    names
        .iter()
        .find_map(|name| headers.iter().position(|h| h == name))
        .or_else(|| {
            headers.iter().position(|h| {
                parts.iter().any(|p| h.contains(p)) && !avoid.iter().any(|a| h.contains(a))
            })
        })
}

/// Produkter (#73). Returns the usable rows and one warning per row that
/// was left out. A price is never guessed: a blank one is not 0 kr, and a
/// file that only has prices including VAT is refused.
pub fn parse_products(text: &str) -> Result<(Vec<ImportedProduct>, Vec<String>), MigrationError> {
    let (header, mut lines) = read_header(text).ok_or(MigrationError::Empty)?;
    let h = &header.headers;
    let unknown = || MigrationError::UnknownLayout(h.join(", "));

    const NUMBERS: [&str; 13] = [
        "varenr",
        "varenummer",
        "produktnr",
        "produktnummer",
        "artikkelnr",
        "artikkelnummer",
        "productnumber",
        "productno",
        "itemnumber",
        "itemno",
        "varekode",
        "produktkode",
        "productcode",
    ];
    // The number is permanent, so a bare "nummer" must be the whole
    // header: "Serienummer" and "Tolltariffnummer" contain it too.
    let number_col = named_column(
        h,
        &[&NUMBERS[..], &["sku", "nummer", "number", "nr", "no"]].concat(),
        &NUMBERS,
        &[
            "leverandor",
            "supplier",
            "produsent",
            "manufacturer",
            "gruppe",
            "group",
            "ean",
            "gtin",
        ],
    )
    .ok_or_else(unknown)?;
    let name_col = find_column_ranked(
        h,
        &[
            "varenavn",
            "produktnavn",
            "artikkelnavn",
            "product name",
            "productname",
            "navn",
            "name",
            "varetekst",
            "beskrivelse",
            "description",
        ],
        &[
            "leverandor",
            "supplier",
            "gruppe",
            "group",
            "kategori",
            "category",
            "enhet",
            "unit",
            "konto",
            "account",
        ],
    )
    .ok_or_else(unknown)?;
    let prices = |kind| {
        (0..h.len())
            .filter(|i| sales_price_column(&h[*i]) == Some(kind))
            .collect::<Vec<_>>()
    };
    let price_col = match (
        &prices(PriceColumn::Net)[..],
        &prices(PriceColumn::Unsaid)[..],
    ) {
        ([one], _) | ([], [one]) => *one,
        ([], []) if prices(PriceColumn::Gross).is_empty() => return Err(unknown()),
        ([], []) => return Err(MigrationError::OnlyGrossPrice),
        ([], several) | (several, _) => {
            let headers: Vec<&str> = several.iter().map(|i| h[*i].as_str()).collect();
            return Err(MigrationError::SeveralPrices(headers.join(", ")));
        }
    };
    // Not every header with "mva" in it: "Omsetning eks. mva" is an amount.
    let vat_col = named_column(
        h,
        &["mva", "vat", "moms", "avgift", "utgaendemva", "mvautgaende"],
        &[
            "mvakode",
            "mvasats",
            "mvatype",
            "mvaprosent",
            "mvaklasse",
            "momskode",
            "vatcode",
            "vatrate",
            "vattype",
            "avgiftskode",
            "avgiftssats",
        ],
        &["kjop", "inngaende", "purchase", "belop", "amount"],
    );
    let account_col = find_column_ranked(
        h,
        &[
            "inntektskonto",
            "salgskonto",
            "income account",
            "konto",
            "account",
        ],
        &["kost", "cost", "kjop", "purchase", "lager", "navn", "name"],
    );
    let stocked_col = find_column_ranked(
        h,
        &["lagerfort", "lagervare", "stock item", "stockitem"],
        &["antall", "verdi", "quantity", "value"],
    );
    let currency_col = named_column(
        h,
        &["valuta", "currency"],
        &["valutakode", "currencycode"],
        &[],
    );

    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    let mut next_line = header.first_row;
    while let Some(record) = next_record(&mut lines, header.delimiter) {
        let line = next_line;
        next_line += record.lines;
        if !record.closed {
            return Err(MigrationError::UnclosedQuote { line });
        }
        let fields = record.fields;
        if fields.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        // A row over several lines names them all, so nothing a stray
        // quote pulled in goes unmentioned.
        let place = match record.lines {
            1 => format!("linje {line}"),
            _ => format!("linje {line}–{}", next_line - 1),
        };
        let mut skip = |why: String| warnings.push(format!("{place}: {why}, hoppet over"));
        let number = cell(&fields, Some(number_col));
        // A line break inside the cell is not part of the name.
        let name = cell(&fields, Some(name_col))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if number.is_empty() || name.is_empty() {
            let field = if number.is_empty() { "nummer" } else { "navn" };
            skip(format!("mangler {field}"));
            continue;
        }
        let price = cell(&fields, Some(price_col));
        let sales_price_ore = match parse_amount(&price) {
            Ok(_) if price.is_empty() => {
                skip(format!("{number} {name} mangler salgspris"));
                continue;
            }
            Ok(ore) => ore,
            Err(_) => {
                skip(format!("{number} {name} har ugyldig pris «{price}»"));
                continue;
            }
        };
        let currency = cell(&fields, currency_col);
        if !["", "nok", "kr"].contains(&norm(&currency).as_str()) {
            skip(format!(
                "{number} {name} har pris i «{currency}», og registeret er i kroner"
            ));
            continue;
        }
        let vat = cell(&fields, vat_col);
        let vat_code = sales_vat_code(&vat);
        if vat_code.is_none() && !vat.is_empty() {
            skip(format!(
                "{number} {name} har mva «{vat}», som ikke er en utgående mva-kode \
                 (3 = 25 %, 31 = 15 %, 33 = 12 %, 5 = fritatt, 6 = utenfor, 52 = utførsel)"
            ));
            continue;
        }
        let stocked = cell(&fields, stocked_col);
        let stocked = match stocked.to_lowercase().as_str() {
            "" => None,
            "ja" | "j" | "x" | "1" | "true" | "yes" | "y" | "sann" => Some(true),
            "nei" | "n" | "0" | "false" | "no" | "usann" => Some(false),
            _ => {
                skip(format!(
                    "{number} {name} har lagerført «{stocked}», som verken er ja eller nei"
                ));
                continue;
            }
        };
        if !seen.insert(number.clone()) {
            skip(format!("nummeret {number} står flere ganger i filen"));
            continue;
        }
        rows.push(ImportedProduct {
            line,
            number,
            name,
            sales_price_ore,
            vat_code: vat_code.map(str::to_string),
            // "3000 Salgsinntekt" is the account and its name.
            account: some_nonempty(cell(&fields, account_col))
                .and_then(|a| a.split_whitespace().next().map(str::to_string)),
            stocked,
        });
    }
    Ok((rows, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tripletex_style_customer_list() {
        // Semicolon, Norwegian headers, quoted name with the delimiter.
        let csv = "Kundenr;Navn;Organisasjonsnummer;E-post;Adresse;Kontonummer\n\
                   10001;\"Hansen; Berg AS\";915933149;post@hansen.no;Storgata 1;8601.11.17947\n\
                   10002;Lille Bakeri;;;;\n";
        let rader = parse_contacts(csv, PartyKind::Customer).unwrap();
        assert_eq!(rader.len(), 2);
        assert_eq!(
            rader[0].name, "Hansen; Berg AS",
            "sitat beskytter skilletegn"
        );
        assert_eq!(rader[0].number.as_deref(), Some("10001"));
        assert_eq!(rader[0].orgnumber.as_deref(), Some("915933149"));
        assert_eq!(rader[0].bank_account.as_deref(), Some("8601.11.17947"));
        assert_eq!(rader[0].kind, PartyKind::Customer);
        assert_eq!(
            rader[1].orgnumber, None,
            "empty fields become None, not empty strings"
        );
    }

    #[test]
    fn a_split_address_is_joined_into_one() {
        let csv = "Kundenummer;Navn;Adresse;Postnummer;Poststed\n\
                   10001;Fjordkafé AS;Bryggen 1;5003;Bergen\n\
                   10002;Bare Sted AS;;0150;Oslo\n\
                   10003;Uten AS;;;\n";
        let rader = parse_contacts(csv, PartyKind::Customer).unwrap();
        assert_eq!(rader[0].address.as_deref(), Some("Bryggen 1, 5003 Bergen"));
        assert_eq!(
            rader[0].number.as_deref(),
            Some("10001"),
            "not the postnummer"
        );
        assert_eq!(rader[1].address.as_deref(), Some("0150 Oslo"));
        assert_eq!(rader[2].address, None);

        let full = "Navn;Adresse;Postnummer;Poststed;Leveringspostnr\n\
                    A AS;Bryggen 1, 5003 Bergen;5003;Bergen;0150\n";
        let rader = parse_contacts(full, PartyKind::Customer).unwrap();
        assert_eq!(
            rader[0].address.as_deref(),
            Some("Bryggen 1, 5003 Bergen"),
            "no duplicate, and not the delivery postnr"
        );
    }

    #[test]
    fn an_english_export_with_a_type_column_beats_the_default_kind() {
        let csv = "Number,Name,Type,Email\n\
                   S-1,Supplier AS,Supplier,post@supplier.no\n\
                   C-1,Customer AS,Customer,post@customer.no\n";
        let rader = parse_contacts(csv, PartyKind::Customer).unwrap();
        assert_eq!(rader[0].kind, PartyKind::Supplier, "typekolonnen bestemmer");
        assert_eq!(rader[1].kind, PartyKind::Customer);
        assert_eq!(rader[0].email.as_deref(), Some("post@supplier.no"));
    }

    #[test]
    fn a_contact_list_without_a_name_column_fails_loudly() {
        let csv = "Kundenr;Saldo\n10001;500,00\n";
        let error = parse_contacts(csv, PartyKind::Customer).unwrap_err();
        match error {
            MigrationError::UnknownLayout(headers) => {
                assert!(
                    headers.contains("kundenr"),
                    "feilen viser kolonnene: {headers}"
                );
            }
            other => panic!("forventet UnknownLayout, fikk {other:?}"),
        }
    }

    #[test]
    fn remaining_amount_beats_the_invoice_total() {
        // The trap: importing "Beløp" would overstate the reskontro.
        let csv = "Kundenr;Navn;Fakturanr;Fakturadato;Forfallsdato;Beløp;Restbeløp;KID\n\
                   10001;Hansen AS;F-100;15.01.2026;29.01.2026;12 500,00;2 500,00;1234567897\n";
        let rader = parse_open_items(csv).unwrap();
        assert_eq!(rader.len(), 1);
        assert_eq!(
            rader[0].amount_ore, 2_500_00,
            "the outstanding amount, not the invoice total"
        );
        assert_eq!(rader[0].party, "10001");
        assert_eq!(rader[0].party_name.as_deref(), Some("Hansen AS"));
        assert_eq!(rader[0].document.as_deref(), Some("F-100"));
        assert_eq!(rader[0].kid.as_deref(), Some("1234567897"));
        assert_eq!(
            rader[0].date,
            Some(NaiveDate::from_ymd_opt(2026, 1, 15).unwrap())
        );
        assert_eq!(
            rader[0].due_date,
            Some(NaiveDate::from_ymd_opt(2026, 1, 29).unwrap())
        );
    }

    #[test]
    fn a_credit_note_keeps_its_negative_sign() {
        let csv = "Navn;Fakturanr;Restbeløp\n\
                   Hansen AS;F-101;-1 000,00\n\
                   Hansen AS;F-102;0,00\n";
        let rader = parse_open_items(csv).unwrap();
        assert_eq!(rader.len(), 1, "settled items are not open items");
        assert_eq!(rader[0].amount_ore, -1_000_00);
        assert_eq!(rader[0].party, "Hansen AS", "navn når nummer mangler");
    }

    #[test]
    fn open_items_without_an_amount_column_fail_loudly() {
        let csv = "Kundenr;Navn;Fakturanr\n10001;Hansen AS;F-100\n";
        let error = parse_open_items(csv).unwrap_err();
        assert!(matches!(error, MigrationError::UnknownLayout(_)));
        assert!(error.to_string().contains("fakturanr"));
    }

    #[test]
    fn tabs_and_iso_dates_work_too() {
        let csv = "Leverandørnr\tNavn\tBilagsnr\tDato\tSaldo\n\
                   L-9\tGrossisten AS\tI-77\t2026-02-01\t-4500.50\n";
        let rader = parse_open_items(csv).unwrap();
        assert_eq!(rader[0].party, "L-9");
        assert_eq!(rader[0].amount_ore, -4_500_50);
        assert_eq!(
            rader[0].date,
            Some(NaiveDate::from_ymd_opt(2026, 2, 1).unwrap())
        );
    }

    #[test]
    fn the_due_date_does_not_steal_the_invoice_date_column() {
        let csv = "Navn;Forfallsdato;Fakturadato;Restbeløp\n\
                   Hansen AS;29.01.2026;15.01.2026;100,00\n";
        let rader = parse_open_items(csv).unwrap();
        assert_eq!(
            rader[0].date,
            Some(NaiveDate::from_ymd_opt(2026, 1, 15).unwrap()),
            "fakturadato, selv om forfall står først"
        );
        assert_eq!(
            rader[0].due_date,
            Some(NaiveDate::from_ymd_opt(2026, 1, 29).unwrap())
        );
    }

    #[test]
    fn a_product_list_takes_the_sales_price_without_vat() {
        // Both traps at once: the cost price and the price with VAT.
        let csv = "Varenr.;EAN-nummer;Varenavn;Kostpris eks. mva;Pris inkl. mva;Pris eks. mva;Mva-kode;Inntektskonto;Lagerført\n\
                   10;7038010000000;\"Kaffe; mørk\";60,00;115,00;100,00;31;3010 Salg mat;Ja\n\
                   T-1;;Konsulenttime;;1 875,00;1 500,00;25 %;;Nei\n\
                   ;;;;;;;;\n";
        let (rows, warnings) = parse_products(csv).unwrap();
        assert_eq!(warnings, Vec::<String>::new());
        assert_eq!(
            rows,
            [
                ImportedProduct {
                    line: 2,
                    number: "10".into(),
                    name: "Kaffe; mørk".into(),
                    sales_price_ore: 100_00,
                    vat_code: Some("31".into()),
                    account: Some("3010".into()),
                    stocked: Some(true),
                },
                ImportedProduct {
                    line: 3,
                    number: "T-1".into(),
                    name: "Konsulenttime".into(),
                    sales_price_ore: 1_500_00,
                    vat_code: Some("3".into()),
                    account: None,
                    stocked: Some(false),
                },
            ]
        );
    }

    #[test]
    fn a_product_row_we_cannot_read_is_named_and_left_out() {
        let csv = "Number,Name,Unit price,VAT\n\
                   1,Uten pris,,HIGH\n\
                   2,Rar pris,ti kroner,HIGH\n\
                   3,Nullsats,10.00,0\n\
                   ,Uten nummer,10.00,HIGH\n\
                   4,God,10.00,LOW\n\
                   4,Dublett,20.00,LOW\n\
                   5,Uten mva,10.00,\n";
        let (rows, warnings) = parse_products(csv).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| (r.name.as_str(), r.vat_code.as_deref()))
                .collect::<Vec<_>>(),
            [("God", Some("33")), ("Uten mva", None)]
        );
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert!(warnings[0].starts_with("linje 2: 1 Uten pris mangler salgspris"));
        assert!(warnings[2].contains("«0»"), "a zero rate is never guessed");
    }

    #[test]
    fn sales_vat_codes_from_codes_rates_and_names() {
        for (raw, code) in [
            ("3", Some("3")),
            ("3: Utgående avgift, høy sats", Some("3")),
            ("25,00", Some("3")),
            ("15.0 %", Some("31")),
            ("12%", Some("33")),
            ("11,11 %", Some("32")),
            ("52", Some("52")),
            ("Middels sats", Some("31")),
            ("OUTSIDE", Some("6")),
            // Not a sales code, or not one meaning.
            ("1", None),
            ("3 (25 %)", Some("3")),
            ("3 - Utgående avgift 25%", Some("3")),
            ("31: 15,0 %", Some("31")),
            ("5 (0 %)", Some("5")),
            // Another system's own numbering, not our 5 (exempt).
            ("5 (25 %)", None),
            ("6 %", None),
            ("0 %", None),
            ("Fritatt", None),
            ("Inngående avgift, høy sats", None),
        ] {
            assert_eq!(sales_vat_code(raw), code, "{raw}");
        }
    }

    #[test]
    fn a_product_list_without_a_net_price_is_refused() {
        assert_eq!(
            parse_products("Varenr;Navn;Pris inkl. mva\n1;Kaffe;125,00\n"),
            Err(MigrationError::OnlyGrossPrice)
        );
        assert!(matches!(
            parse_products("Varenr;Navn;Kostpris\n1;Kaffe;60,00\n"),
            Err(MigrationError::UnknownLayout(_))
        ));
    }

    /// The one product of a file with these headers and this row.
    fn one(headers: &str, row: &str) -> ImportedProduct {
        let (rows, warnings) = parse_products(&format!("{headers}\n{row}\n")).unwrap();
        assert_eq!(warnings, Vec::<String>::new(), "{headers}");
        assert_eq!(rows.len(), 1, "{headers}");
        rows.into_iter().next().unwrap()
    }

    #[test]
    fn the_price_column_is_the_net_sales_price_or_the_file_is_refused() {
        for (headers, row) in [
            ("Varenr;Navn;Pris m/mva;Pris u/mva", "1;Kaffe;125;100"),
            ("Varenr;Navn;Utsalgspris;Pris", "1;Kaffe;125;100"),
            (
                "Varenr;Navn;Price with VAT;Price ex. VAT",
                "1;Kaffe;125;100",
            ),
            ("Varenr;Navn;Prisenhet;Pris NOK", "1;Kaffe;1;100"),
            ("Varenr;Navn;Kampanjepris;Pris pr. stk", "1;Kaffe;80;100"),
            ("Varenr;Navn;Pris;Salgspris ekskl. mva", "1;Kaffe;125;100"),
            ("Varenr;Navn;Utsalgspris eks. mva", "1;Kaffe;100"),
            (
                "number;name;priceIncludingVat;priceExcludingVat",
                "1;Kaffe;125;100",
            ),
        ] {
            assert_eq!(one(headers, row).sales_price_ore, 100_00, "{headers}");
        }
        for gross in ["Pris m/mva", "Utsalgspris", "Bruttopris", "Price with VAT"] {
            assert_eq!(
                parse_products(&format!("Varenr;Navn;{gross}\n1;Kaffe;125\n")),
                Err(MigrationError::OnlyGrossPrice),
                "{gross}"
            );
        }
        for other in ["Prisenhet", "Kampanjepris", "Pris eks. mva (EUR)"] {
            assert!(
                matches!(
                    parse_products(&format!("Varenr;Navn;{other}\n1;Kaffe;125\n")),
                    Err(MigrationError::UnknownLayout(_))
                ),
                "{other}"
            );
        }
        assert_eq!(
            parse_products("Varenr;Navn;Pris;Salgspris\n1;Kaffe;100;125\n"),
            Err(MigrationError::SeveralPrices("pris, salgspris".into()))
        );
    }

    #[test]
    fn a_column_is_not_taken_for_a_word_it_only_contains() {
        let vare_nr = one("Vare nr;Navn;Serienummer;Pris", "10;Kaffe;SN1;100");
        assert_eq!(vare_nr.number, "10", "the number can never be changed");
        assert!(parse_products("Serienummer;Navn;Pris\nSN1;Kaffe;100\n").is_err());

        let margin = "Varenr;Navn;Pris eks. mva;Dekningsbidrag eks. mva";
        assert_eq!(one(margin, "1;Te;50;5").vat_code, None);
        let coded = "Varenr;Navn;Pris;Omsetning eks. mva;Mva-kode (salg)";
        assert_eq!(one(coded, "1;Te;50;5;31").vat_code.as_deref(), Some("31"));

        let purchase = "Varenr;Navn;Pris;Varekjøpskonto";
        assert_eq!(one(purchase, "1;Te;50;4300").account, None);
    }

    #[test]
    fn an_unknown_stocked_value_or_currency_leaves_the_row_out() {
        let csv = "Varenr;Navn;Pris;Lagervare;Valuta\n\
                   1;Kaffe;100;Y;NOK\n\
                   2;Kurs;100;nei;\n\
                   3;Te;100;kanskje;NOK\n\
                   4;Lisens;100;nei;EUR\n";
        let (rows, warnings) = parse_products(csv).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.stocked).collect::<Vec<_>>(),
            [Some(true), Some(false)]
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].starts_with("linje 4: 3 Te har lagerført «kanskje»"));
        assert!(warnings[1].starts_with("linje 5: 4 Lisens har pris i «EUR»"));
    }

    #[test]
    fn a_cell_with_a_line_break_is_one_record() {
        // The second line looks like a product of its own.
        let csv = "Varenr;Navn;Pris;Beskrivelse\n\
                   1;Kaffe;10;\"God\nog;varm;200;x\"\n\
                   2;\"Te\ngrønn\";20;\n\
                   3;Skjerm 24\";30;\n\
                   4;Uten pris;;\n\
                   5;\"Åpen;40;\n\
                   6;Saft;\"50\";\n";
        let (rows, warnings) = parse_products(csv).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| (r.line, r.name.as_str()))
                .collect::<Vec<_>>(),
            [(2, "Kaffe"), (4, "Te grønn"), (6, "Skjerm 24\"")]
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].starts_with("linje 7: 4 Uten pris"));
        // The stray quote took line 9 with it, and the warning says so.
        assert!(warnings[1].starts_with("linje 8–9: 5 "), "{warnings:?}");

        assert_eq!(
            parse_products("Varenr;Navn;Pris\n1;Kaffe;10\n2;\"Te;20\n3;Saft;30\n"),
            Err(MigrationError::UnclosedQuote { line: 3 })
        );
        // A header broken over two lines keeps its "inkl. mva".
        assert_eq!(
            parse_products("Varenr;Navn;\"Pris\ninkl. mva\"\n1;Kaffe;125\n"),
            Err(MigrationError::OnlyGrossPrice)
        );
    }
}
