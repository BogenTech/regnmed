//! Faktura/kreditnota as PDF (docs/faktura.md) and the purring document
//! as PDF (docs/purring.md) — pure layout over [`crate::pdf`].
//!
//! The content follows bokføringsforskriften §5-1-1: number and date, the
//! parties (the seller's orgnr with the "MVA" suffix when registered,
//! "Foretaksregisteret" for entities registered there), the nature and
//! extent of what was supplied, the consideration with its forfall, and
//! merverdiavgift specified in NOK per rate. Rendering is deterministic —
//! the PDF stored on the bilag at issue can be reproduced byte for byte.

use chrono::NaiveDate;

use crate::language::Language;
use crate::pdf::{Font, Image, PAGE_HEIGHT, Pdf, text_width};

const MARGIN: f32 = 50.0;
const RIGHT: f32 = 545.0;

#[derive(Debug, Clone)]
pub struct PdfLinje {
    pub description: String,
    /// Tusendeler: 1 stk = 1000.
    pub quantity_milli: i64,
    pub unit_price_ore: i64,
    /// Line discount in basis points (#94); 0 = none. `net_ore` is after it.
    pub discount_bp: i64,
    /// Basis points; None for lines without an mva code.
    pub vat_rate_bp: Option<i64>,
    pub net_ore: i64,
    pub vat_ore: i64,
}

/// The document kinds this layout renders. Faktura and Kreditnota are
/// regnskapsdokumenter (issued, stored, hash-verified); Tilbud and
/// Ordrebekreftelse are the commercial chain BEFORE the invoice (#31) —
/// no KID, no betalingsinformasjon, rendered on demand from editable
/// data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentType {
    Invoice,
    CreditNote,
    Quote,
    Ordrebekreftelse,
    /// Kontantfaktura (bokføringsforskriften §5-3): the ytelse was paid
    /// on delivery. Carries NO KID, NO forfallsdato and no payment
    /// instructions — telling someone to pay what they already paid is
    /// not a detail, it is a wrong document.
    CashInvoice,
}

impl DocumentType {
    fn tittel(self, language: Language) -> &'static str {
        match (self, language) {
            (DocumentType::Invoice, Language::Nb) => "FAKTURA",
            (DocumentType::CreditNote, Language::Nb) => "KREDITNOTA",
            (DocumentType::Quote, Language::Nb) => "TILBUD",
            (DocumentType::Ordrebekreftelse, Language::Nb) => "ORDREBEKREFTELSE",
            (DocumentType::CashInvoice, Language::Nb) => "KONTANTFAKTURA",
            (DocumentType::Invoice, Language::En) => "INVOICE",
            (DocumentType::CreditNote, Language::En) => "CREDIT NOTE",
            (DocumentType::Quote, Language::En) => "QUOTE",
            (DocumentType::Ordrebekreftelse, Language::En) => "ORDER CONFIRMATION",
            (DocumentType::CashInvoice, Language::En) => "CASH INVOICE",
        }
    }

    fn nummerord(self, language: Language) -> &'static str {
        match (self, language) {
            (DocumentType::Invoice | DocumentType::CashInvoice, Language::Nb) => "Fakturanr",
            (DocumentType::CreditNote, Language::Nb) => "Kreditnotanr",
            (DocumentType::Quote, Language::Nb) => "Tilbudsnr",
            (DocumentType::Ordrebekreftelse, Language::Nb) => "Ordrenr",
            (DocumentType::Invoice | DocumentType::CashInvoice, Language::En) => "Invoice no.",
            (DocumentType::CreditNote, Language::En) => "Credit note no.",
            (DocumentType::Quote, Language::En) => "Quote no.",
            (DocumentType::Ordrebekreftelse, Language::En) => "Order no.",
        }
    }
}

/// The fixed words of the layout, one set per language (#92). «MVA»
/// after the orgnr and «Foretaksregisteret» are NOT here: they are the
/// påtegninger bokføringsforskriften §5-1-2 prescribes, and they read
/// the same on an English document.
struct Labels {
    org_no: &'static str,
    date: &'static str,
    due: &'static str,
    paid: &'static str,
    yes: &'static str,
    delivery: &'static str,
    credits_invoice: &'static str,
    delivery_place: &'static str,
    bill_to: &'static str,
    customer_no: &'static str,
    your_ref: &'static str,
    description: &'static str,
    quantity: &'static str,
    price: &'static str,
    discount: &'static str,
    vat: &'static str,
    amount: &'static str,
    net: &'static str,
    vat_on: &'static str,
    to_credit: &'static str,
    to_pay: &'static str,
    total: &'static str,
    prepaid: &'static str,
    all_amounts_in: &'static str,
    equivalent: &'static str,
    payment_information: &'static str,
    account_number: &'static str,
    reference_invoice_number: &'static str,
    pay_by: &'static str,
}

const NB: Labels = Labels {
    org_no: "Org.nr",
    date: "Dato",
    due: "Forfall",
    paid: "Betalt",
    yes: "Ja",
    delivery: "Levering",
    credits_invoice: "Krediterer faktura",
    delivery_place: "Leveringssted",
    bill_to: "FAKTURAMOTTAKER",
    customer_no: "Kundenr",
    your_ref: "Deres ref.",
    description: "Beskrivelse",
    quantity: "Antall",
    price: "Pris",
    discount: "Rabatt",
    vat: "Mva",
    amount: "Beløp",
    net: "Netto",
    vat_on: "av",
    to_credit: "Å godskrive",
    to_pay: "Å betale",
    total: "Sum",
    prepaid: "Innbetalt forskudd",
    all_amounts_in: "Alle beløp i",
    equivalent: "Motverdi NOK",
    payment_information: "BETALINGSINFORMASJON",
    account_number: "Kontonummer",
    reference_invoice_number: "Merk betalingen med fakturanummer",
    pay_by: "Betales innen",
};

const EN: Labels = Labels {
    org_no: "Org. no.",
    date: "Date",
    due: "Due date",
    paid: "Paid",
    yes: "Yes",
    delivery: "Delivery",
    credits_invoice: "Credits invoice",
    delivery_place: "Place of delivery",
    bill_to: "BILL TO",
    customer_no: "Customer no.",
    your_ref: "Your ref.",
    description: "Description",
    quantity: "Qty",
    price: "Price",
    discount: "Discount",
    vat: "VAT",
    amount: "Amount",
    net: "Net",
    vat_on: "on",
    to_credit: "To be credited",
    to_pay: "Amount due",
    total: "Total",
    prepaid: "Advance paid",
    all_amounts_in: "All amounts in",
    equivalent: "Equivalent NOK",
    payment_information: "PAYMENT INFORMATION",
    account_number: "Account number",
    reference_invoice_number: "Reference the payment with invoice number",
    pay_by: "Pay by",
};

fn labels(language: Language) -> &'static Labels {
    match language {
        Language::Nb => &NB,
        Language::En => &EN,
    }
}

#[derive(Debug, Clone)]
pub struct InvoicePdfInput {
    pub document_type: DocumentType,
    /// The document's language (#92). Fixed at issue with the rest of
    /// the stored PDF — a later change on the party never rewrites it.
    pub language: Language,
    /// The invoice number of the faktura this one credits.
    pub credits_number: Option<i64>,

    pub seller_name: String,
    pub seller_orgnumber: String,
    pub seller_address: Option<String>,
    pub seller_vat_registered: bool,
    /// "Foretaksregisteret" is added for entities registered there (AS/ASA,
    /// foretaksregisterloven §10-2).
    pub seller_business_registered: bool,
    pub seller_account_number: Option<String>,

    pub buyer_name: String,
    pub buyer_number: String,
    /// The buyer's own reference ("Deres ref."), printed under the
    /// customer number when given (#221).
    pub buyer_reference: Option<String>,
    pub buyer_orgnumber: Option<String>,
    pub buyer_address: Option<String>,

    pub invoice_number: i64,
    pub invoice_date: NaiveDate,
    pub due_date: NaiveDate,
    /// Leveringstidspunkt — bokføringsforskriften §5-1-1 nr. 4 requires
    /// it on every salgsdokument. `None` only for invoices issued
    /// before the field existed (#81): their stored PDF is what it is,
    /// and the document renders without the line rather than inventing
    /// a date it never recorded.
    pub delivery_date: Option<NaiveDate>,
    /// Leveringssted, same hjemmel — "der det er relevant".
    pub delivery_place: Option<String>,
    /// None when the seller has no KID/OCR agreement with the bank: a
    /// KID the payer's bank cannot accept is a false instruction, not a
    /// harmless extra line (#104).
    pub kid: Option<String>,
    /// How a kontantfaktura was settled ("Kort", "Vipps", "Kontant").
    /// Ignored on every other dokumenttype.
    pub payment_method: Option<String>,

    /// Dokumentvaluta (docs/valuta.md). None = NOK. When set, every
    /// beløp on the document is in this currency and the totals block
    /// states it together with the NOK motverdi.
    pub currency: Option<String>,
    /// NOK gross actually posted, shown as motverdi on valuta invoices.
    pub motverdi_nok_ore: Option<i64>,
    /// Forskudd already paid that this invoice takes back (#90): the
    /// totals show the gross, the advance, and only the rest as due.
    pub prepaid_ore: i64,
    /// The seller's logo as stored at upload (#93). The PDF is stored at
    /// issue, so a later logo never touches an issued document.
    pub logo: Option<Image>,
    /// Free text under the totals: terms, delivery conditions, a
    /// thank-you (#93). Whatever the user left in the form.
    pub text: Option<String>,

    pub linjer: Vec<PdfLinje>,
}

/// The box the logo is fitted into, aspect kept, at the top left.
const LOGO_TOP: f32 = 22.0;
const LOGO_MAX_WIDTH: f32 = 160.0;
const LOGO_MAX_HEIGHT: f32 = 40.0;
/// How far the seller block moves down to make room for a logo.
const LOGO_SHIFT: f32 = 16.0;

/// Breaks `text` into lines no wider than `width` at 9 pt, at spaces;
/// a word longer than a line stands alone rather than being split.
pub(crate) fn wrap(text: &str, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        let words = paragraph
            .split(|c: char| c.is_whitespace() && c != '\u{a0}')
            .filter(|w| !w.is_empty());
        for word in words {
            let candidate = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if !line.is_empty() && text_width(Font::Regular, 9.0, &candidate) > width {
                lines.push(std::mem::replace(&mut line, word.to_string()));
            } else {
                line = candidate;
            }
        }
        lines.push(line);
    }
    lines
}

fn quantity(milli: i64, language: Language) -> String {
    if milli % 1000 == 0 {
        format!("{}", milli / 1000)
    } else {
        let decimal = if language == Language::En { '.' } else { ',' };
        format!(
            "{}{decimal}{}",
            milli / 1000,
            format!("{:03}", (milli % 1000).abs()).trim_end_matches('0')
        )
    }
}

/// Orgnr grouped 3-3-3 as customary: "999888777" → "999 888 777".
fn orgnumber_display(orgnumber: &str) -> String {
    if orgnumber.len() == 9 {
        format!(
            "{} {} {}",
            &orgnumber[..3],
            &orgnumber[3..6],
            &orgnumber[6..]
        )
    } else {
        orgnumber.to_string()
    }
}

pub fn render_invoice_pdf(input: &InvoicePdfInput) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let lang = input.language;
    let l = labels(lang);
    let kr = |ore: i64| lang.grouped_amount(ore);
    let percent = |bp: i64| lang.percent(bp);
    let tittel = input.document_type.tittel(lang);
    let credit_note = input.document_type == DocumentType::CreditNote;

    // Logo, then the seller block under it, top left.
    let shift = match &input.logo {
        Some(logo) => {
            let scale =
                (LOGO_MAX_WIDTH / logo.width as f32).min(LOGO_MAX_HEIGHT / logo.height as f32);
            let (w, h) = (logo.width as f32 * scale, logo.height as f32 * scale);
            pdf.image(logo, MARGIN, LOGO_TOP, w, h);
            LOGO_SHIFT
        }
        None => 0.0,
    };
    pdf.text(MARGIN, 60.0 + shift, 13.0, Font::Bold, &input.seller_name);
    let mut y = 76.0 + shift;
    if let Some(address) = &input.seller_address {
        pdf.text(MARGIN, y, 9.0, Font::Regular, address);
        y += 12.0;
    }
    let mut orglinje = format!(
        "{} {}",
        l.org_no,
        orgnumber_display(&input.seller_orgnumber)
    );
    if input.seller_vat_registered {
        orglinje.push_str(" MVA");
    }
    pdf.text(MARGIN, y, 9.0, Font::Regular, &orglinje);
    if input.seller_business_registered {
        pdf.text(MARGIN, y + 12.0, 9.0, Font::Regular, "Foretaksregisteret");
    }

    // Title + document facts, top right.
    pdf.text_right(RIGHT, 60.0, 16.0, Font::Bold, tittel);
    let mut facts: Vec<(String, String)> = vec![
        (
            input.document_type.nummerord(lang).into(),
            input.invoice_number.to_string(),
        ),
        (l.date.into(), input.invoice_date.to_string()),
    ];
    if input.document_type == DocumentType::Invoice {
        facts.push((l.due.into(), input.due_date.to_string()));
    }
    // A kontantfaktura says what settled it, where a faktura says when
    // it falls due. §5-3 wants the salgsdokument to show that the
    // ytelse is paid.
    if input.document_type == DocumentType::CashInvoice {
        facts.push((
            l.paid.into(),
            input.payment_method.clone().unwrap_or_else(|| l.yes.into()),
        ));
    }
    // Leveringstidspunkt is mandatory on the salgsdokument, so it sits
    // with the other document facts rather than in a footnote. On a
    // kreditnota it points at the ORIGINAL delivery — the one being
    // credited — not at the day the correction was written.
    if let Some(levering) = input.delivery_date {
        facts.push((l.delivery.into(), levering.to_string()));
    }
    if let Some(number) = input.credits_number {
        facts.push((l.credits_invoice.into(), number.to_string()));
    }
    let mut fy = 82.0;
    for (label, value) in &facts {
        pdf.text_right(RIGHT - 70.0, fy, 9.0, Font::Regular, label);
        pdf.text_right(RIGHT, fy, 9.0, Font::Bold, value);
        fy += 12.0;
    }
    // Leveringsstedet er fri tekst og hører ikke hjemme i faktablokken:
    // den gir verdien 70 pt før etiketten, nok til en dato og ikke til
    // en adresse, så en adresse ville lagt seg OVER etiketten. Det er
    // en hel linje i stedet, høyrejustert som resten.
    if let Some(sted) = &input.delivery_place {
        pdf.text_right(
            RIGHT,
            fy,
            9.0,
            Font::Regular,
            &format!("{}: {sted}", l.delivery_place),
        );
    }

    // Buyer block.
    pdf.text(MARGIN, 130.0, 8.0, Font::Bold, l.bill_to);
    pdf.text(MARGIN, 144.0, 11.0, Font::Regular, &input.buyer_name);
    let mut ky = 158.0;
    if let Some(address) = &input.buyer_address {
        pdf.text(MARGIN, ky, 9.0, Font::Regular, address);
        ky += 12.0;
    }
    if let Some(orgnumber) = &input.buyer_orgnumber {
        pdf.text(
            MARGIN,
            ky,
            9.0,
            Font::Regular,
            &format!("{} {}", l.org_no, orgnumber_display(orgnumber)),
        );
        ky += 12.0;
    }
    pdf.text(
        MARGIN,
        ky,
        9.0,
        Font::Regular,
        &format!("{} {}", l.customer_no, input.buyer_number),
    );
    if let Some(reference) = &input.buyer_reference {
        pdf.text(
            MARGIN,
            ky + 12.0,
            9.0,
            Font::Regular,
            &format!("{} {reference}", l.your_ref),
        );
    }

    // Line table. Columns: description | quantity | price | VAT | amount,
    // plus a discount column after the price when any line has one
    // (bokføringsforskriften §5-1-1 nr. 5: the agreed price reduction
    // shows on the document, not only the net amount — #94).
    let discounted = input.linjer.iter().any(|l| l.discount_bp != 0);
    let (col_quantity, col_price, col_discount, col_vat) = if discounted {
        (300.0, 370.0, 420.0, 465.0)
    } else {
        (330.0, 405.0, 0.0, 460.0)
    };
    let table_top = 210.0;
    let mut ly = table_top;
    let header = |pdf: &mut Pdf, y: f32| {
        pdf.text(MARGIN, y, 8.0, Font::Bold, l.description);
        pdf.text_right(col_quantity, y, 8.0, Font::Bold, l.quantity);
        pdf.text_right(col_price, y, 8.0, Font::Bold, l.price);
        if discounted {
            pdf.text_right(col_discount, y, 8.0, Font::Bold, l.discount);
        }
        pdf.text_right(col_vat, y, 8.0, Font::Bold, l.vat);
        pdf.text_right(RIGHT, y, 8.0, Font::Bold, l.amount);
        pdf.rule(MARGIN, RIGHT, y + 5.0, 0.7);
    };
    header(&mut pdf, ly);
    ly += 20.0;
    for linje in &input.linjer {
        if ly > PAGE_HEIGHT - 160.0 {
            pdf.next_page();
            ly = 60.0;
            header(&mut pdf, ly);
            ly += 20.0;
        }
        pdf.text(MARGIN, ly, 9.0, Font::Regular, &linje.description);
        pdf.text_right(
            col_quantity,
            ly,
            9.0,
            Font::Regular,
            &quantity(linje.quantity_milli, lang),
        );
        pdf.text_right(col_price, ly, 9.0, Font::Regular, &kr(linje.unit_price_ore));
        if linje.discount_bp != 0 {
            pdf.text_right(
                col_discount,
                ly,
                9.0,
                Font::Regular,
                &percent(linje.discount_bp),
            );
        }
        if let Some(bp) = linje.vat_rate_bp {
            pdf.text_right(col_vat, ly, 9.0, Font::Regular, &percent(bp));
        }
        pdf.text_right(RIGHT, ly, 9.0, Font::Regular, &kr(linje.net_ore));
        ly += 15.0;
    }
    pdf.rule(MARGIN, RIGHT, ly - 5.0, 0.7);
    ly += 8.0;

    // Totals + mva spesifisert i NOK per sats (§5-1-1 nr. 6).
    let net: i64 = input.linjer.iter().map(|l| l.net_ore).sum();
    let vat: i64 = input.linjer.iter().map(|l| l.vat_ore).sum();
    let gross = net + vat;
    pdf.text_right(RIGHT - 110.0, ly, 9.0, Font::Regular, l.net);
    pdf.text_right(RIGHT, ly, 9.0, Font::Regular, &kr(net));
    ly += 14.0;
    let mut rates: Vec<i64> = input.linjer.iter().filter_map(|l| l.vat_rate_bp).collect();
    rates.sort_unstable();
    rates.dedup();
    for rate in rates {
        let basis: i64 = input
            .linjer
            .iter()
            .filter(|l| l.vat_rate_bp == Some(rate))
            .map(|l| l.net_ore)
            .sum();
        let avgift: i64 = input
            .linjer
            .iter()
            .filter(|l| l.vat_rate_bp == Some(rate))
            .map(|l| l.vat_ore)
            .sum();
        pdf.text_right(
            RIGHT - 110.0,
            ly,
            9.0,
            Font::Regular,
            &format!("{} {} {} {}", l.vat, percent(rate), l.vat_on, kr(basis)),
        );
        pdf.text_right(RIGHT, ly, 9.0, Font::Regular, &kr(avgift));
        ly += 14.0;
    }
    pdf.rule(RIGHT - 220.0, RIGHT, ly - 4.0, 0.7);
    ly += 6.0;
    if input.prepaid_ore != 0 {
        pdf.text_right(RIGHT - 110.0, ly, 9.0, Font::Regular, l.total);
        pdf.text_right(RIGHT, ly, 9.0, Font::Regular, &kr(gross));
        ly += 14.0;
        pdf.text_right(RIGHT - 110.0, ly, 9.0, Font::Regular, l.prepaid);
        pdf.text_right(RIGHT, ly, 9.0, Font::Regular, &kr(-input.prepaid_ore));
        ly += 16.0;
    }
    let betales = if credit_note { l.to_credit } else { l.to_pay };
    pdf.text_right(RIGHT - 110.0, ly, 11.0, Font::Bold, betales);
    pdf.text_right(RIGHT, ly, 11.0, Font::Bold, &kr(gross - input.prepaid_ore));
    if let Some(currency) = &input.currency {
        ly += 14.0;
        let note = match input.motverdi_nok_ore {
            Some(nok) => format!(
                "{} {currency}. {} {}",
                l.all_amounts_in,
                l.equivalent,
                kr(nok)
            ),
            None => format!("{} {currency}", l.all_amounts_in),
        };
        pdf.text_right(RIGHT, ly, 8.0, Font::Regular, &note);
    }

    // Payment block at a fixed distance below the totals.
    // Betalingsinformasjon only on an actual faktura — tilbud/ordre are
    // not payable and kreditnotaer are settlements.
    if input.document_type == DocumentType::Invoice {
        ly += 30.0;
        pdf.rule(MARGIN, RIGHT, ly, 0.7);
        ly += 16.0;
        pdf.text(MARGIN, ly, 8.0, Font::Bold, l.payment_information);
        ly += 14.0;
        if let Some(account) = &input.seller_account_number {
            pdf.text(
                MARGIN,
                ly,
                9.0,
                Font::Regular,
                &format!("{}: {account}", l.account_number),
            );
            ly += 13.0;
        }
        // With a KID the payer has a machine-readable reference. Without
        // one they need to be TOLD what to write, or the payment arrives
        // with an empty message and someone has to guess which claim it
        // settles (#104).
        match &input.kid {
            Some(kid) => {
                pdf.text(MARGIN, ly, 9.0, Font::Regular, &format!("KID: {kid}"));
            }
            None => {
                pdf.text(
                    MARGIN,
                    ly,
                    9.0,
                    Font::Regular,
                    &format!("{} {}", l.reference_invoice_number, input.invoice_number),
                );
            }
        }
        ly += 13.0;
        pdf.text(
            MARGIN,
            ly,
            9.0,
            Font::Regular,
            &format!("{} {} — {}", l.pay_by, input.due_date, kr(gross)),
        );
    }

    if let Some(text) = input
        .text
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        ly += 30.0;
        for line in wrap(text, RIGHT - MARGIN) {
            if ly > PAGE_HEIGHT - 50.0 {
                pdf.next_page();
                ly = 60.0;
            }
            pdf.text(MARGIN, ly, 9.0, Font::Regular, &line);
            ly += 12.0;
        }
    }
    pdf.finish()
}

/// A stored plain-text document (purring/inkassovarsel) as PDF: Courier
/// line by line, so the columns in the text document keep their
/// alignment.
pub fn render_tekst_pdf(document: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let mut y = 60.0;
    for line in document.lines() {
        if y > PAGE_HEIGHT - 60.0 {
            pdf.next_page();
            y = 60.0;
        }
        if !line.is_empty() {
            pdf.text(MARGIN, y, 9.0, Font::Mono, line);
        }
        y += 12.5;
    }
    pdf.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    pub(super) fn input() -> InvoicePdfInput {
        InvoicePdfInput {
            document_type: DocumentType::Invoice,
            language: Language::Nb,
            credits_number: None,
            seller_name: "Demo & Sønn AS".into(),
            seller_orgnumber: "999888777".into(),
            seller_address: Some("Storgata 1, 0155 Oslo".into()),
            seller_vat_registered: true,
            seller_business_registered: true,
            seller_account_number: Some("1234.56.78903".into()),
            buyer_name: "Kunde & Co AS".into(),
            buyer_number: "10000".into(),
            buyer_reference: None,
            buyer_orgnumber: Some("911111111".into()),
            buyer_address: None,
            invoice_number: 7,
            invoice_date: NaiveDate::from_ymd_opt(2026, 7, 24).unwrap(),
            due_date: NaiveDate::from_ymd_opt(2026, 8, 7).unwrap(),
            delivery_date: NaiveDate::from_ymd_opt(2026, 7, 20),
            delivery_place: None,
            kid: Some("000000071".into()),
            payment_method: None,
            linjer: vec![
                PdfLinje {
                    description: "Konsulentbistand".into(),
                    quantity_milli: 2500,
                    unit_price_ore: 4_000_00,
                    discount_bp: 0,
                    vat_rate_bp: Some(2500),
                    net_ore: 10_000_00,
                    vat_ore: 2_500_00,
                },
                PdfLinje {
                    description: "Bøker".into(),
                    quantity_milli: 1000,
                    unit_price_ore: 500_00,
                    discount_bp: 0,
                    vat_rate_bp: None,
                    net_ore: 500_00,
                    vat_ore: 0,
                },
            ],
            currency: None,
            motverdi_nok_ore: None,
            prepaid_ore: 0,
            logo: None,
            text: None,
        }
    }

    #[test]
    fn a_logo_sits_above_the_seller_and_the_text_under_the_totals() {
        let mut i = input();
        // 400 × 100 px: width-bound, so 160 × 40 pt.
        i.logo = Some(Image {
            width: 400,
            height: 100,
            components: 3,
            filter: crate::pdf::ImageFilter::Dct,
            data: vec![0xFF, 0xD8],
        });
        i.text = Some(format!(
            "Leveringsbetingelser: {}\nTakk for handelen!",
            "ord ".repeat(40)
        ));
        let pdf = render_invoice_pdf(&i);
        let text = String::from_utf8_lossy(&pdf).to_string();
        // Top 22 pt, 40 pt tall: bottom edge at 842 - 22 - 40 = 780.
        assert!(
            text.contains("q 160.00 0 0 40.00 50.00 780.00 cm /Im1 Do Q"),
            "{text}"
        );
        // The seller name moved down 16 pt: baseline 842 - 76 = 766.
        assert!(
            text.contains("/F2 13.00 Tf 50.00 766.00 Td (Demo & S"),
            "{text}"
        );
        // Wrapped onto more than one line, and the second paragraph kept.
        assert!(text.matches("ord ord").count() >= 2);
        assert!(text.contains("(Takk for handelen!)"));

        let plain = String::from_utf8_lossy(&render_invoice_pdf(&input())).to_string();
        assert!(!plain.contains("/XObject"));
        assert!(plain.contains("/F2 13.00 Tf 50.00 782.00 Td (Demo & S"));
    }

    #[test]
    fn a_discount_gets_its_own_column_only_when_a_line_has_one() {
        let plain = render_invoice_pdf(&input());
        assert!(find(&plain, b"Rabatt").is_none());
        let mut i = input();
        i.linjer[0].discount_bp = 1_000;
        i.linjer[0].net_ore = 9_000_00;
        i.linjer[0].vat_ore = 2_250_00;
        let pdf = render_invoice_pdf(&i);
        assert!(find(&pdf, b"Rabatt").is_some());
        assert!(find(&pdf, b"10 %").is_some(), "the rate is printed");
        assert!(
            find(&pdf, b"4 000,00").is_some(),
            "the price before the discount"
        );
        assert!(find(&pdf, b"9 000,00").is_some(), "the amount after it");
    }

    #[test]
    fn the_buyers_reference_is_printed_only_when_given() {
        assert!(find(&render_invoice_pdf(&input()), b"Deres ref.").is_none());
        let mut i = input();
        i.buyer_reference = Some("PO-4711".into());
        assert!(find(&render_invoice_pdf(&i), b"Deres ref. PO-4711").is_some());
    }

    #[test]
    fn invoice_carries_the_lovpalagte_contents() {
        let bytes = render_invoice_pdf(&input());
        for expected in [
            &b"FAKTURA"[..],
            b"Org.nr 999 888 777 MVA",
            b"Foretaksregisteret",
            b"Kunde & Co AS",
            b"Org.nr 911 111 111",
            b"Kundenr 10000",
            b"Konsulentbistand",
            b"2,5",
            b"25 %",
            b"10 000,00",
            b"Mva 25 % av 10 000,00",
            b"2 500,00",
            b"13 000,00",
            b"KID: 000000071",
            b"Kontonummer: 1234.56.78903",
            b"Betales innen 2026-08-07",
            // §5-1-1 nr. 4: leveringstidspunktet, som ikke er det
            // samme som fakturadatoen (her levert 20., fakturert 24.).
            b"Levering",
            b"2026-07-20",
        ] {
            assert!(
                find(&bytes, expected).is_some(),
                "missing {:?}",
                String::from_utf8_lossy(expected)
            );
        }
        assert_eq!(bytes, render_invoice_pdf(&input()), "deterministic");
    }

    /// Leveringsstedet er fri tekst av ukjent lengde. Faktablokken gir
    /// verdien 70 pt før etiketten — nok til en dato, ikke til en
    /// adresse — så stedet skrives som ÉN linje. Testen fester at det
    /// er én sammenhengende tekststreng: to separate strenger ville
    /// vært den overlappende varianten som ble funnet i nettleseren.
    #[test]
    fn the_delivery_place_is_one_line_not_a_label_value_pair() {
        let mut i = input();
        i.delivery_place = Some("Lagerveien 3, 0666 Oslo".into());
        let bytes = render_invoice_pdf(&i);
        assert!(find(&bytes, b"Leveringssted: Lagerveien 3, 0666 Oslo").is_some());
        // Etiketten skal ikke også stå alene et sted — da ville den
        // ligget i faktablokken, der adressen kolliderer med den.
        assert!(find(&bytes, b"(Leveringssted) Tj").is_none());
    }

    #[test]
    fn credit_note_flips_title_and_drops_payment_block() {
        let mut i = input();
        i.document_type = DocumentType::CreditNote;
        i.credits_number = Some(7);
        for linje in &mut i.linjer {
            linje.quantity_milli = -linje.quantity_milli;
            linje.net_ore = -linje.net_ore;
            linje.vat_ore = -linje.vat_ore;
        }
        let bytes = render_invoice_pdf(&i);
        assert!(find(&bytes, b"KREDITNOTA").is_some());
        assert!(find(&bytes, b"Krediterer faktura").is_some());
        assert!(
            find(&bytes, b"-13 000,00").is_some(),
            "signs shown honestly"
        );
        assert!(find(&bytes, b"BETALINGSINFORMASJON").is_none());
        assert!(find(&bytes, b"KID:").is_none());
    }

    #[test]
    fn long_invoices_paginate_with_repeated_header() {
        let mut i = input();
        let linje = i.linjer[0].clone();
        i.linjer = (0..60).map(|_| linje.clone()).collect();
        let bytes = render_invoice_pdf(&i);
        assert!(find(&bytes, b"/Count 2").is_some(), "two pages");
    }

    #[test]
    fn tekst_pdf_wraps_the_stored_document() {
        let text = "PURRING\n=======\n\nKID:            000000071\n";
        let bytes = render_tekst_pdf(text);
        assert!(find(&bytes, b"PURRING").is_some());
        assert!(find(&bytes, b"/BaseFont /Courier").is_some());
        assert_eq!(bytes, render_tekst_pdf(text), "deterministic");
        let many: String = (0..130).map(|i| format!("linje {i}\n")).collect();
        assert!(
            find(&render_tekst_pdf(&many), b"/Count 3").is_some(),
            "paginates"
        );
    }

    #[test]
    fn formatting_helpers() {
        let nb = Language::Nb;
        assert_eq!(nb.grouped_amount(123_456_789), "1 234 567,89");
        assert_eq!(nb.grouped_amount(-50), "-0,50");
        assert_eq!(nb.grouped_amount(100_00), "100,00");
        assert_eq!(quantity(2500, nb), "2,5");
        assert_eq!(quantity(1000, nb), "1");
        assert_eq!(quantity(333, nb), "0,333");
        assert_eq!(quantity(2500, Language::En), "2.5");
        assert_eq!(nb.percent(2500), "25 %");
        assert_eq!(nb.percent(1150), "11,50 %");
    }

    /// #90: the advance is shown, and only the rest is due.
    #[test]
    fn an_advance_is_deducted_from_what_is_due() {
        let mut i = input();
        i.prepaid_ore = 3_000_00;
        let bytes = render_invoice_pdf(&i);
        for expected in [
            &b"Sum"[..],
            b"13 000,00",
            b"Innbetalt forskudd",
            b"-3 000,00",
            b"10 000,00",
        ] {
            assert!(
                find(&bytes, expected).is_some(),
                "missing {:?}",
                String::from_utf8_lossy(expected)
            );
        }
        assert!(find(&render_invoice_pdf(&input()), b"Innbetalt forskudd").is_none());
    }

    /// #92: an English document carries English words and English
    /// numbers, while the §5-1-2 påtegninger stay as the law writes them.
    #[test]
    fn an_english_invoice_reads_in_english() {
        let mut i = input();
        i.language = Language::En;
        i.buyer_reference = Some("PO-4711".into());
        let bytes = render_invoice_pdf(&i);
        for expected in [
            &b"INVOICE"[..],
            b"Invoice no.",
            b"Due date",
            b"BILL TO",
            b"Customer no. 10000",
            b"Your ref. PO-4711",
            b"Org. no. 999 888 777 MVA",
            b"Foretaksregisteret",
            b"VAT 25% on 10,000.00",
            b"13,000.00",
            b"2.5",
            b"Amount due",
            b"PAYMENT INFORMATION",
            b"Account number: 1234.56.78903",
            b"KID: 000000071",
            b"Pay by 2026-08-07",
        ] {
            assert!(
                find(&bytes, expected).is_some(),
                "missing {:?}",
                String::from_utf8_lossy(expected)
            );
        }
        for norwegian in [&b"FAKTURA"[..], b"Forfall", b"Kundenr", b"Betales innen"] {
            assert!(
                find(&bytes, norwegian).is_none(),
                "{:?} on an English invoice",
                String::from_utf8_lossy(norwegian)
            );
        }
        let mut c = i.clone();
        c.document_type = DocumentType::CreditNote;
        c.credits_number = Some(7);
        let bytes = render_invoice_pdf(&c);
        assert!(find(&bytes, b"CREDIT NOTE").is_some());
        assert!(find(&bytes, b"Credits invoice").is_some());
    }
}

#[cfg(test)]
mod cash_tests {
    use super::*;

    fn input(document_type: DocumentType) -> InvoicePdfInput {
        let mut i = super::tests::input();
        i.document_type = document_type;
        i.payment_method = Some("Kort".into());
        i
    }

    /// §5-3: a kontantfaktura documents a ytelse already paid. Telling
    /// the buyer where to transfer money — and by when — is not a
    /// cosmetic slip; it is a demand for a second payment.
    #[test]
    fn a_cash_invoice_carries_no_kid_and_no_due_date() {
        let pdf = render_invoice_pdf(&input(DocumentType::CashInvoice));
        let text = String::from_utf8_lossy(&pdf).to_string();
        assert!(text.contains("KONTANTFAKTURA"), "tittelen");
        assert!(text.contains("Betalt"), "at den er gjort opp");
        assert!(text.contains("Kort"), "og med hva");
        for forbudt in ["KID", "BETALINGSINFORMASJON", "Betales innen", "Forfall"] {
            assert!(
                !text.contains(forbudt),
                "«{forbudt}» hører ikke hjemme på en kontantfaktura"
            );
        }
        // An ordinary faktura still carries all of it — the guard is the
        // dokumenttype, not a global removal.
        let vanlig =
            String::from_utf8_lossy(&render_invoice_pdf(&input(DocumentType::Invoice))).to_string();
        assert!(vanlig.contains("KID"));
        assert!(vanlig.contains("Betales innen"));
    }
}
