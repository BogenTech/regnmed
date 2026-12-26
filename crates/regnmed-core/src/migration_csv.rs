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
    find_column, find_column_ranked, norm, parse_amount, read_header, split_record,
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
/// (6) and export (52) are all 0 % and go in different return lines.
fn sales_vat_code(raw: &str) -> Option<&'static str> {
    const CODES: [&str; 9] = ["3", "31", "32", "33", "5", "51", "52", "6", "7"];
    let number: String = raw
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, ',' | '.'))
        .collect();
    let number = number.trim_end_matches(['.', ',']).replace(',', ".");
    if !number.is_empty() {
        if !raw.contains('%')
            && let Some(code) = CODES.into_iter().find(|c| *c == number)
        {
            return Some(code);
        }
        return match number.trim_end_matches('0').trim_end_matches('.') {
            "25" => Some("3"),
            "15" => Some("31"),
            "12" => Some("33"),
            "11.11" => Some("32"),
            _ => None,
        };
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

/// Produkter (#73). Returns the usable rows and one warning per row that
/// was left out. A price is never guessed: a blank one is not 0 kr, and a
/// file that only has prices including VAT is refused.
//
// shortcut: a quoted text with a line break is split into two lines, both
// reported as warnings; read whole records when a real export needs it.
pub fn parse_products(text: &str) -> Result<(Vec<ImportedProduct>, Vec<String>), MigrationError> {
    let (header, lines) = read_header(text).ok_or(MigrationError::Empty)?;
    let h = &header.headers;
    let unknown = || MigrationError::UnknownLayout(h.join(", "));

    let number_col = find_column_ranked(
        h,
        &[
            "varenr",
            "varenummer",
            "produktnr",
            "produktnummer",
            "artikkelnr",
            "artikkelnummer",
            "product number",
            "productnumber",
            "varekode",
            "produktkode",
            "sku",
            "nummer",
            "number",
            "nr",
        ],
        &[
            "ean",
            "gtin",
            "konto",
            "account",
            "leverandor",
            "supplier",
            "gruppe",
            "mva",
            "vat",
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
    const PRICES: [&str; 11] = [
        "pris eks",
        "priseks",
        "pris uten",
        "price ex",
        "priceex",
        "salgspris",
        "utsalgspris",
        "enhetspris",
        "unit price",
        "pris",
        "price",
    ];
    const NOT_SALES: [&str; 12] = [
        "kost",
        "cost",
        "innkjop",
        "innpris",
        "purchase",
        "leverandor",
        "supplier",
        "rabatt",
        "discount",
        "gruppe",
        "liste",
        "group",
    ];
    let net = [&NOT_SALES[..], &["ink", "incl", "med mva"]].concat();
    let price_col =
        find_column_ranked(h, &PRICES, &net).ok_or_else(|| {
            match find_column_ranked(h, &PRICES, &NOT_SALES) {
                Some(_) => MigrationError::OnlyGrossPrice,
                None => unknown(),
            }
        })?;
    let vat_col = find_column_ranked(
        h,
        &["mvakode", "mva kode", "vat code", "mva", "vat", "avgift"],
        &[
            "pris",
            "price",
            "belop",
            "amount",
            "kost",
            "innkjop",
            "inngaende",
            "purchase",
        ],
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
        &[
            "kost", "cost", "innkjop", "purchase", "lager", "navn", "name",
        ],
    );
    let stocked_col = find_column_ranked(
        h,
        &["lagerfort", "lagervare", "stock item", "stockitem"],
        &[],
    );

    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    for (i, line) in lines.enumerate() {
        let fields = split_record(line, header.delimiter);
        if fields.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let line = i + 2;
        let mut skip = |why: String| warnings.push(format!("linje {line}: {why}, hoppet over"));
        let number = cell(&fields, Some(number_col));
        let name = cell(&fields, Some(name_col));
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
        let vat = cell(&fields, vat_col);
        let vat_code = sales_vat_code(&vat);
        if vat_code.is_none() && !vat.is_empty() {
            skip(format!(
                "{number} {name} har mva «{vat}», som ikke er en utgående mva-kode \
                 (3 = 25 %, 31 = 15 %, 33 = 12 %, 5 = fritatt, 6 = utenfor, 52 = utførsel)"
            ));
            continue;
        }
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
            stocked: some_nonempty(cell(&fields, stocked_col)).map(|s| {
                matches!(
                    s.to_lowercase().as_str(),
                    "ja" | "j" | "x" | "1" | "true" | "yes" | "sann"
                )
            }),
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
}
