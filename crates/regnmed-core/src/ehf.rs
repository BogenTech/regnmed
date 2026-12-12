//! EHF / PEPPOL BIS Billing 3.0 — outgoing faktura and kreditnota
//! (docs/ehf.md, #14).
//!
//! EHF is UBL 2.1 with a PEPPOL profile: mandatory towards the public
//! sector, expected in B2B. The document is rendered **hand-rolled and
//! deterministically**, like SAF-T, the mva-melding and pain.001 — the
//! same reasoning: outgoing XML is a format we are answerable for, and a
//! generator we write ourselves has no hidden behavior. The schema
//! (UBL 2.1, vendored in docs/ehf/) is validated in tests and in CI.
//!
//! The element order is UBL's own sequence — the XSD accepts no other.
//! Amounts are integer øre right up to the closing two-decimal
//! formatting; no float is ever involved.
//!
//! **Honest limitation:** XSD validation proves the document is
//! well-formed UBL, not that it satisfies every PEPPOL BIS business rule
//! (those are Schematron, and are run by the access point on submission).
//! See docs/ehf.md.

use chrono::NaiveDate;

/// Norwegian orgnr as a PEPPOL participant id: ISO 6523 ICD 0192.
pub const SCHEME_ORGNUMBER: &str = "0192";

const CUSTOMIZATION_ID: &str =
    "urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0";
const PROFILE_ID: &str = "urn:fdc:peppol.eu:2017:poacc:billing:01:1.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentType {
    Invoice,
    CreditNote,
}

impl DocumentType {
    fn root(self) -> &'static str {
        match self {
            Self::Invoice => "Invoice",
            Self::CreditNote => "CreditNote",
        }
    }

    fn namespace(self) -> &'static str {
        match self {
            Self::Invoice => "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2",
            Self::CreditNote => "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2",
        }
    }

    /// UNCL1001: 380 commercial invoice, 381 credit note.
    fn type_code(self) -> &'static str {
        match self {
            Self::Invoice => "380",
            Self::CreditNote => "381",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EhfPart {
    pub name: String,
    pub orgnumber: String,
    /// Street address; EHF requires an address with a country code.
    pub address: Option<String>,
    pub postal_code: Option<String>,
    pub postal_city: Option<String>,
    /// ISO 3166-1 alpha-2; "NO" when unknown.
    pub land: String,
    /// Registered in Merverdiavgiftsregisteret (yields PartyTaxScheme).
    pub vat_registered: bool,
    /// Registered in Foretaksregisteret, which the seller must state on the
    /// document (Peppol rule NO-R-002).
    pub business_registered: bool,
    pub email: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EhfLinje {
    pub description: String,
    /// Thousandths: 1 unit = 1000.
    pub quantity_milli: i64,
    /// UN/ECE Rec 20 unit code; "EA" (each) by default.
    pub unit: String,
    pub unit_price_ore: i64,
    /// Line discount in basis points (#94); 0 = none. `net_ore` is after it.
    pub discount_bp: i64,
    pub net_ore: i64,
    /// Basis points; None = no mva code on the line.
    pub vat_rate_bp: Option<i64>,
    pub vat_ore: i64,
}

#[derive(Debug, Clone)]
pub struct EhfDocument {
    pub document_type: DocumentType,
    pub invoice_number: String,
    /// The invoice number a kreditnota credits.
    pub krediterer: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    /// ISO 4217; "NOK" domestically.
    pub currency: String,
    /// Buyer's reference (EN 16931 BT-10) — many public recipients
    /// reject invoices without it, so we send what we have.
    pub buyer_reference: Option<String>,
    pub seller: EhfPart,
    pub buyer: EhfPart,
    /// Leveringstidspunkt (EN 16931 BT-72). Mandatory on the Norwegian
    /// salgsdokument (bokføringsforskriften §5-1-1 nr. 4); `None` only
    /// for invoices issued before regnmed recorded it (#81).
    pub delivery_date: Option<NaiveDate>,
    /// Leveringssted (BT-71 / BG-15) as a single free-text line — we
    /// have no structured deliver-to address to split.
    pub delivery_place: Option<String>,
    pub account_number: Option<String>,
    pub kid: Option<String>,
    /// Forskudd the invoice takes back (#90): BT-113 PrepaidAmount, and
    /// PayableAmount is the rest (BR-CO-16).
    pub prepaid_ore: i64,
    pub linjer: Vec<EhfLinje>,
}

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Basis points → "25.00".
fn percent(bp: i64) -> String {
    let negative = bp < 0;
    let abs = bp.abs();
    format!(
        "{}{}.{:02}",
        if negative { "-" } else { "" },
        abs / 100,
        abs % 100
    )
}

/// Thousandths → "2.000".
fn quantity(milli: i64) -> String {
    let negative = milli < 0;
    let abs = milli.abs();
    format!(
        "{}{}.{:03}",
        if negative { "-" } else { "" },
        abs / 1000,
        abs % 1000
    )
}

/// BT-120 for a seller outside the VAT register (category O).
const NOT_VAT_REGISTERED: &str = "Selger er ikke merverdiavgiftsregistrert";

/// EN 16931 tax category (UNCL5305). A seller outside the VAT register → O,
/// standard rate → S, zero rate → Z. Z requires a seller VAT identifier
/// (BR-Z-02), so it can never be used for an unregistered seller. Exemption
/// (E) and reverse charge (AE) require a reason and are not derived
/// automatically — see docs/ehf.md.
fn tax_category(seller_vat_registered: bool, vat_rate_bp: Option<i64>) -> (&'static str, i64) {
    if !seller_vat_registered {
        return ("O", 0);
    }
    match vat_rate_bp {
        Some(bp) if bp > 0 => ("S", bp),
        _ => ("Z", 0),
    }
}

struct Writer {
    out: String,
    depth: usize,
}

impl Writer {
    fn new() -> Self {
        Self {
            out: String::new(),
            depth: 0,
        }
    }

    fn indent(&mut self) {
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }

    fn open(&mut self, tag: &str) {
        self.indent();
        self.out.push('<');
        self.out.push_str(tag);
        self.out.push_str(">\n");
        self.depth += 1;
    }

    fn close(&mut self, tag: &str) {
        self.depth -= 1;
        self.indent();
        self.out.push_str("</");
        self.out.push_str(tag);
        self.out.push_str(">\n");
    }

    fn leaf(&mut self, tag: &str, value: &str) {
        self.indent();
        self.out.push_str(&format!(
            "<{tag}>{}</{}>\n",
            esc(value),
            tag.split(' ').next().unwrap()
        ));
    }

    fn leaf_attr(&mut self, tag: &str, attrs: &str, value: &str) {
        self.indent();
        self.out
            .push_str(&format!("<{tag} {attrs}>{}</{tag}>\n", esc(value)));
    }
}

fn write_party(w: &mut Writer, wrapper: &str, part: &EhfPart) {
    w.open(wrapper);
    w.open("cac:Party");
    w.leaf_attr(
        "cbc:EndpointID",
        &format!("schemeID=\"{SCHEME_ORGNUMBER}\""),
        &part.orgnumber,
    );
    w.open("cac:PartyIdentification");
    w.leaf_attr(
        "cbc:ID",
        &format!("schemeID=\"{SCHEME_ORGNUMBER}\""),
        &part.orgnumber,
    );
    w.close("cac:PartyIdentification");
    w.open("cac:PartyName");
    w.leaf("cbc:Name", &part.name);
    w.close("cac:PartyName");
    w.open("cac:PostalAddress");
    if let Some(address) = &part.address {
        w.leaf("cbc:StreetName", address);
    }
    if let Some(postal_city) = &part.postal_city {
        w.leaf("cbc:CityName", postal_city);
    }
    if let Some(postal_code) = &part.postal_code {
        w.leaf("cbc:PostalZone", postal_code);
    }
    w.open("cac:Country");
    w.leaf("cbc:IdentificationCode", &part.land);
    w.close("cac:Country");
    w.close("cac:PostalAddress");
    if part.vat_registered {
        w.open("cac:PartyTaxScheme");
        // A Norwegian mva id is the orgnr plus MVA.
        w.leaf("cbc:CompanyID", &format!("NO{}MVA", part.orgnumber));
        w.open("cac:TaxScheme");
        w.leaf("cbc:ID", "VAT");
        w.close("cac:TaxScheme");
        w.close("cac:PartyTaxScheme");
    }
    if part.business_registered {
        w.open("cac:PartyTaxScheme");
        w.leaf("cbc:CompanyID", "Foretaksregisteret");
        w.open("cac:TaxScheme");
        w.leaf("cbc:ID", "TAX");
        w.close("cac:TaxScheme");
        w.close("cac:PartyTaxScheme");
    }
    w.open("cac:PartyLegalEntity");
    w.leaf("cbc:RegistrationName", &part.name);
    w.leaf_attr(
        "cbc:CompanyID",
        &format!("schemeID=\"{SCHEME_ORGNUMBER}\""),
        &part.orgnumber,
    );
    w.close("cac:PartyLegalEntity");
    if let Some(email) = &part.email {
        w.open("cac:Contact");
        w.leaf("cbc:ElectronicMail", email);
        w.close("cac:Contact");
    }
    w.close("cac:Party");
    w.close(wrapper);
}

/// Renders the EHF document. Deterministic: the same invoice yields
/// byte-identical XML forever.
pub fn render(doc: &EhfDocument) -> String {
    let root = doc.document_type.root();
    let currency = &doc.currency;
    let money = |ore: i64| -> String { crate::xml::decimal(ore) };
    let attr = format!("currencyID=\"{}\"", esc(currency));

    let netto_sum: i64 = doc.linjer.iter().map(|l| l.net_ore).sum();
    let vat_sum: i64 = doc.linjer.iter().map(|l| l.vat_ore).sum();

    let mut w = Writer::new();
    w.out
        .push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    w.out.push_str(&format!(
        "<{root} xmlns=\"{}\" \
         xmlns:cac=\"urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2\" \
         xmlns:cbc=\"urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2\">\n",
        doc.document_type.namespace()
    ));
    w.depth = 1;

    w.leaf("cbc:CustomizationID", CUSTOMIZATION_ID);
    w.leaf("cbc:ProfileID", PROFILE_ID);
    w.leaf("cbc:ID", &doc.invoice_number);
    w.leaf("cbc:IssueDate", &doc.invoice_date.to_string());
    if doc.document_type == DocumentType::Invoice
        && let Some(due_date) = doc.due_date
    {
        w.leaf("cbc:DueDate", &due_date.to_string());
    }
    match doc.document_type {
        DocumentType::Invoice => w.leaf("cbc:InvoiceTypeCode", doc.document_type.type_code()),
        DocumentType::CreditNote => w.leaf("cbc:CreditNoteTypeCode", doc.document_type.type_code()),
    }
    w.leaf("cbc:DocumentCurrencyCode", currency);
    if let Some(reference) = &doc.buyer_reference {
        w.leaf("cbc:BuyerReference", reference);
    }
    if let Some(kreditert) = &doc.krediterer {
        w.open("cac:BillingReference");
        w.open("cac:InvoiceDocumentReference");
        w.leaf("cbc:ID", kreditert);
        w.close("cac:InvoiceDocumentReference");
        w.close("cac:BillingReference");
    }

    write_party(&mut w, "cac:AccountingSupplierParty", &doc.seller);
    // BR-O-02: a document in category O may not carry the buyer's VAT id.
    if doc.seller.vat_registered {
        write_party(&mut w, "cac:AccountingCustomerParty", &doc.buyer);
    } else {
        let buyer = EhfPart {
            vat_registered: false,
            ..doc.buyer.clone()
        };
        write_party(&mut w, "cac:AccountingCustomerParty", &buyer);
    }

    // cac:Delivery sits between the customer party and PaymentMeans in
    // the UBL 2.1 sequence — the XSD run in tests and CI enforces that,
    // so a wrong position fails loudly rather than shipping.
    if doc.delivery_date.is_some() || doc.delivery_place.is_some() {
        w.open("cac:Delivery");
        if let Some(date) = doc.delivery_date {
            w.leaf("cbc:ActualDeliveryDate", &date.to_string());
        }
        if let Some(sted) = &doc.delivery_place {
            w.open("cac:DeliveryLocation");
            w.open("cac:Address");
            w.leaf("cbc:StreetName", sted);
            // BR-57 requires a country. The place is free text, and we
            // have no separate delivery country, so it is the buyer's.
            w.open("cac:Country");
            w.leaf("cbc:IdentificationCode", &doc.buyer.land);
            w.close("cac:Country");
            w.close("cac:Address");
            w.close("cac:DeliveryLocation");
        }
        w.close("cac:Delivery");
    }

    if doc.document_type == DocumentType::Invoice
        && let Some(account) = &doc.account_number
    {
        w.open("cac:PaymentMeans");
        // UNCL4461 30: credit transfer.
        w.leaf("cbc:PaymentMeansCode", "30");
        if let Some(kid) = &doc.kid {
            w.leaf("cbc:PaymentID", kid);
        }
        w.open("cac:PayeeFinancialAccount");
        w.leaf("cbc:ID", account);
        w.close("cac:PayeeFinancialAccount");
        w.close("cac:PaymentMeans");
    }

    // One TaxSubtotal per rate — the recipient reconciles per rate.
    let mut rates: Vec<(&'static str, i64)> = Vec::new();
    for linje in &doc.linjer {
        let key = tax_category(doc.seller.vat_registered, linje.vat_rate_bp);
        if !rates.contains(&key) {
            rates.push(key);
        }
    }
    w.open("cac:TaxTotal");
    w.leaf_attr("cbc:TaxAmount", &attr, &money(vat_sum));
    for (kategori, bp) in &rates {
        let basis: i64 = doc
            .linjer
            .iter()
            .filter(|l| tax_category(doc.seller.vat_registered, l.vat_rate_bp) == (*kategori, *bp))
            .map(|l| l.net_ore)
            .sum();
        let avgift: i64 = doc
            .linjer
            .iter()
            .filter(|l| tax_category(doc.seller.vat_registered, l.vat_rate_bp) == (*kategori, *bp))
            .map(|l| l.vat_ore)
            .sum();
        w.open("cac:TaxSubtotal");
        w.leaf_attr("cbc:TaxableAmount", &attr, &money(basis));
        w.leaf_attr("cbc:TaxAmount", &attr, &money(avgift));
        w.open("cac:TaxCategory");
        w.leaf("cbc:ID", kategori);
        // Category O carries no rate (BR-O-05) but must state why (BR-O-10).
        if *kategori == "O" {
            w.leaf("cbc:TaxExemptionReason", NOT_VAT_REGISTERED);
        } else {
            w.leaf("cbc:Percent", &percent(*bp));
        }
        w.open("cac:TaxScheme");
        w.leaf("cbc:ID", "VAT");
        w.close("cac:TaxScheme");
        w.close("cac:TaxCategory");
        w.close("cac:TaxSubtotal");
    }
    w.close("cac:TaxTotal");

    w.open("cac:LegalMonetaryTotal");
    w.leaf_attr("cbc:LineExtensionAmount", &attr, &money(netto_sum));
    w.leaf_attr("cbc:TaxExclusiveAmount", &attr, &money(netto_sum));
    w.leaf_attr("cbc:TaxInclusiveAmount", &attr, &money(netto_sum + vat_sum));
    if doc.prepaid_ore != 0 {
        w.leaf_attr("cbc:PrepaidAmount", &attr, &money(doc.prepaid_ore));
    }
    w.leaf_attr(
        "cbc:PayableAmount",
        &attr,
        &money(netto_sum + vat_sum - doc.prepaid_ore),
    );
    w.close("cac:LegalMonetaryTotal");

    let line_tag = match doc.document_type {
        DocumentType::Invoice => "cac:InvoiceLine",
        DocumentType::CreditNote => "cac:CreditNoteLine",
    };
    let quantity_tag = match doc.document_type {
        DocumentType::Invoice => "cbc:InvoicedQuantity",
        DocumentType::CreditNote => "cbc:CreditedQuantity",
    };
    for (i, linje) in doc.linjer.iter().enumerate() {
        let (kategori, bp) = tax_category(doc.seller.vat_registered, linje.vat_rate_bp);
        w.open(line_tag);
        w.leaf("cbc:ID", &(i + 1).to_string());
        w.leaf_attr(
            quantity_tag,
            &format!("unitCode=\"{}\"", esc(&linje.unit)),
            &quantity(linje.quantity_milli),
        );
        w.leaf_attr("cbc:LineExtensionAmount", &attr, &money(linje.net_ore));
        // A line discount is a line-level allowance (BG-27), so the price
        // stays the agreed list price and quantity × price − allowance =
        // LineExtensionAmount to the øre (PEPPOL-EN16931-R120).
        if linje.discount_bp != 0 {
            let before = crate::invoice::line_net_ore(linje.quantity_milli, linje.unit_price_ore);
            w.open("cac:AllowanceCharge");
            w.leaf("cbc:ChargeIndicator", "false");
            w.leaf("cbc:AllowanceChargeReasonCode", "95");
            w.leaf("cbc:AllowanceChargeReason", "Rabatt");
            w.leaf("cbc:MultiplierFactorNumeric", &percent(linje.discount_bp));
            w.leaf_attr("cbc:Amount", &attr, &money(before - linje.net_ore));
            w.leaf_attr("cbc:BaseAmount", &attr, &money(before));
            w.close("cac:AllowanceCharge");
        }
        w.open("cac:Item");
        w.leaf("cbc:Name", &linje.description);
        w.open("cac:ClassifiedTaxCategory");
        w.leaf("cbc:ID", kategori);
        if kategori != "O" {
            w.leaf("cbc:Percent", &percent(bp));
        }
        w.open("cac:TaxScheme");
        w.leaf("cbc:ID", "VAT");
        w.close("cac:TaxScheme");
        w.close("cac:ClassifiedTaxCategory");
        w.close("cac:Item");
        w.open("cac:Price");
        w.leaf_attr("cbc:PriceAmount", &attr, &money(linje.unit_price_ore));
        w.close("cac:Price");
        w.close(line_tag);
    }

    w.out.push_str(&format!("</{root}>\n"));
    w.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(name: &str, orgnumber: &str, vat: bool) -> EhfPart {
        EhfPart {
            name: name.into(),
            orgnumber: orgnumber.into(),
            address: Some("Storgata 1".into()),
            postal_code: Some("0155".into()),
            postal_city: Some("Oslo".into()),
            land: "NO".into(),
            vat_registered: vat,
            business_registered: false,
            email: Some("post@example.no".into()),
        }
    }

    fn document(document_type: DocumentType) -> EhfDocument {
        EhfDocument {
            document_type,
            invoice_number: "1001".into(),
            krediterer: (document_type == DocumentType::CreditNote).then(|| "1000".to_string()),
            invoice_date: NaiveDate::from_ymd_opt(2026, 7, 1).unwrap(),
            due_date: NaiveDate::from_ymd_opt(2026, 7, 15),
            currency: "NOK".into(),
            buyer_reference: Some("Bestilling 42".into()),
            seller: EhfPart {
                business_registered: true,
                ..part("Selger AS", "915933149", true)
            },
            buyer: part("Kjøper & Sønn AS", "923609016", true),
            delivery_date: NaiveDate::from_ymd_opt(2026, 6, 28),
            delivery_place: Some("Lagerveien 3, 0666 Oslo".into()),
            account_number: Some("86011117947".into()),
            kid: Some("1234567897".into()),
            prepaid_ore: 0,
            linjer: vec![
                EhfLinje {
                    description: "Konsulentbistand".into(),
                    quantity_milli: 2_000,
                    unit: "HUR".into(),
                    unit_price_ore: 1_250_00,
                    discount_bp: 0,
                    net_ore: 2_500_00,
                    vat_rate_bp: Some(2500),
                    vat_ore: 625_00,
                },
                EhfLinje {
                    description: "Utlegg uten mva".into(),
                    quantity_milli: 1_000,
                    unit: "EA".into(),
                    unit_price_ore: 500_00,
                    discount_bp: 0,
                    net_ore: 500_00,
                    vat_rate_bp: None,
                    vat_ore: 0,
                },
            ],
        }
    }

    /// The fixture with 10 % off its first line: 2 × 1 250 = 2 500, so
    /// 250 off, 2 250 net and 562,50 VAT.
    fn discounted(document_type: DocumentType) -> EhfDocument {
        let mut doc = document(document_type);
        doc.linjer[0].discount_bp = 1_000;
        doc.linjer[0].net_ore = 2_250_00;
        doc.linjer[0].vat_ore = 562_50;
        doc
    }

    #[test]
    fn a_line_discount_is_a_line_allowance_on_the_list_price() {
        let xml = render(&discounted(DocumentType::Invoice));
        let allowance =
            "<cac:AllowanceCharge>\n      <cbc:ChargeIndicator>false</cbc:ChargeIndicator>";
        assert!(xml.contains(allowance), "{xml}");
        assert!(xml.contains("<cbc:MultiplierFactorNumeric>10.00</cbc:MultiplierFactorNumeric>"));
        assert!(xml.contains("<cbc:Amount currencyID=\"NOK\">250.00</cbc:Amount>"));
        assert!(xml.contains("<cbc:BaseAmount currencyID=\"NOK\">2500.00</cbc:BaseAmount>"));
        assert!(xml.contains("<cbc:PriceAmount currencyID=\"NOK\">1250.00</cbc:PriceAmount>"));
        assert!(
            xml.contains(
                "<cbc:LineExtensionAmount currencyID=\"NOK\">2750.00</cbc:LineExtensionAmount>"
            ),
            "the document total is the sum of the discounted lines"
        );
        assert!(!render(&document(DocumentType::Invoice)).contains("AllowanceCharge"));
    }

    /// Writes one document per shape for scripts/ehf-schematron.sh, which
    /// checks them against the official Peppol rules. No-op without the
    /// variable, because the rules and Java are CI tools.
    #[test]
    fn writes_the_schematron_matrix() {
        let Ok(dir) = std::env::var("EHF_MATRIX_DIR") else {
            return;
        };
        let line = |net_ore: i64, vat_rate_bp: Option<i64>| EhfLinje {
            description: "Vare".into(),
            quantity_milli: 1_000,
            unit: "EA".into(),
            unit_price_ore: net_ore,
            discount_bp: 0,
            net_ore,
            vat_rate_bp,
            vat_ore: vat_rate_bp.map_or(0, |bp| net_ore * bp / 10_000),
        };
        let mut matrix = vec![
            ("invoice", document(DocumentType::Invoice)),
            ("credit-note", document(DocumentType::CreditNote)),
        ];
        let mut currency = document(DocumentType::Invoice);
        currency.currency = "EUR".into();
        matrix.push(("currency", currency));
        let mut zero = document(DocumentType::Invoice);
        zero.linjer = vec![line(100_000, Some(0))];
        matrix.push(("zero-rate", zero));
        let mut rates = document(DocumentType::Invoice);
        rates.linjer = vec![
            line(100_000, Some(2500)),
            line(100_000, Some(1500)),
            line(100_000, Some(1200)),
        ];
        matrix.push(("several-rates", rates));
        matrix.push(("line-discount", discounted(DocumentType::Invoice)));
        matrix.push(("credit-note-discount", discounted(DocumentType::CreditNote)));
        let mut no_kid = document(DocumentType::Invoice);
        no_kid.kid = None;
        matrix.push(("no-kid", no_kid));
        let mut no_vat = document(DocumentType::Invoice);
        no_vat.seller.vat_registered = false;
        no_vat.linjer = vec![line(100_000, None)];
        matrix.push(("seller-without-vat", no_vat));
        for (name, doc) in matrix {
            std::fs::write(format!("{dir}/{name}.xml"), render(&doc)).unwrap();
        }
    }

    #[test]
    fn a_seller_outside_the_vat_register_uses_category_o() {
        let mut doc = document(DocumentType::Invoice);
        doc.seller.vat_registered = false;
        for line in &mut doc.linjer {
            line.vat_rate_bp = None;
            line.vat_ore = 0;
        }
        let xml = render(&doc);
        assert!(xml.contains("<cbc:ID>O</cbc:ID>"));
        assert!(xml.contains(NOT_VAT_REGISTERED));
        assert!(!xml.contains("<cbc:ID>Z</cbc:ID>"));
        assert!(!xml.contains("<cbc:Percent>"));
        assert!(!xml.contains("NO915933149MVA"));
        assert!(!xml.contains("NO923609016MVA"), "BR-O-02: no buyer VAT id");
    }

    #[test]
    fn the_seller_states_foretaksregisteret() {
        let xml = render(&document(DocumentType::Invoice));
        assert!(xml.contains("<cbc:CompanyID>Foretaksregisteret</cbc:CompanyID>"));
        assert!(xml.contains("<cbc:ID>TAX</cbc:ID>"));
        let mut doc = document(DocumentType::Invoice);
        doc.seller.business_registered = false;
        assert!(!render(&doc).contains("Foretaksregisteret"));
    }

    #[test]
    fn a_delivery_place_carries_a_country() {
        let xml = render(&document(DocumentType::Invoice));
        let location = &xml[xml.find("<cac:DeliveryLocation>").unwrap()
            ..xml.find("</cac:DeliveryLocation>").unwrap()];
        assert!(location.contains("<cbc:IdentificationCode>NO</cbc:IdentificationCode>"));
    }

    #[test]
    fn the_invoice_carries_the_peppol_profile_and_a_norwegian_participant_id() {
        let xml = render(&document(DocumentType::Invoice));
        assert!(xml.contains(CUSTOMIZATION_ID));
        assert!(xml.contains(PROFILE_ID));
        assert!(xml.contains("<cbc:EndpointID schemeID=\"0192\">915933149</cbc:EndpointID>"));
        assert!(xml.contains("<cbc:CompanyID>NO915933149MVA</cbc:CompanyID>"));
        assert!(xml.contains("<cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>"));
        assert!(xml.contains("<cbc:PaymentID>1234567897</cbc:PaymentID>"));
    }

    /// Leveringstidspunktet er lovpålagt på salgsdokumentet
    /// (bokføringsforskriften §5-1-1 nr. 4) og BT-72 i EN 16931. Det må
    /// stå på BÅDE faktura og kreditnota, og cac:Delivery må ligge
    /// mellom kjøperen og betalingsopplysningene — UBL-sekvensen er
    /// bundet, og XSD-testen under fanger feil plassering.
    #[test]
    fn the_delivery_date_is_carried_on_both_document_kinds() {
        for kind in [DocumentType::Invoice, DocumentType::CreditNote] {
            let xml = render(&document(kind));
            assert!(
                xml.contains("<cbc:ActualDeliveryDate>2026-06-28</cbc:ActualDeliveryDate>"),
                "{kind:?} mangler leveringstidspunkt"
            );
            assert!(xml.contains("<cbc:StreetName>Lagerveien 3, 0666 Oslo</cbc:StreetName>"));
            let delivery = xml.find("<cac:Delivery>").expect("cac:Delivery");
            let buyer = xml
                .find("<cac:AccountingCustomerParty>")
                .expect("kjøperparten");
            assert!(delivery > buyer, "cac:Delivery must follow the buyer");
        }
    }

    /// A document with no recorded delivery (issued before #81) omits
    /// the element entirely rather than shipping an empty one.
    #[test]
    fn a_document_without_a_delivery_omits_the_element() {
        let mut doc = document(DocumentType::Invoice);
        doc.delivery_date = None;
        doc.delivery_place = None;
        let xml = render(&doc);
        assert!(!xml.contains("cac:Delivery"));
    }

    #[test]
    fn amounts_are_integer_ore_with_a_dot_and_a_currency_code() {
        let xml = render(&document(DocumentType::Invoice));
        assert!(xml.contains(
            "<cbc:TaxInclusiveAmount currencyID=\"NOK\">3625.00</cbc:TaxInclusiveAmount>"
        ));
        assert!(xml.contains("<cbc:PayableAmount currencyID=\"NOK\">3625.00</cbc:PayableAmount>"));
        assert!(xml.contains(
            "<cbc:LineExtensionAmount currencyID=\"NOK\">3000.00</cbc:LineExtensionAmount>"
        ));
        // Desimalskilletegnet i XML er punktum. Sjekken gjelder de
        // NUMERISKE elementene, ikke hele dokumentet: et navn eller en
        // leveringsadresse ("Lagerveien 3, 0666 Oslo") kan inneholde
        // komma helt lovlig, og en blankosjekk på hele teksten ville
        // gjort testen til en felle for fri tekst i stedet for en vakt
        // på tallformatet.
        for line in xml.lines() {
            let numerisk = ["Amount", "Quantity", "Percent"]
                .iter()
                .any(|tag| line.contains(tag));
            assert!(
                !(numerisk && line.contains(',')),
                "desimalskilletegn i XML er punktum: {line}"
            );
        }
    }

    /// #90: the advance is BT-113, and only the rest is payable.
    #[test]
    fn an_advance_is_prepaid_and_the_rest_payable() {
        let mut doc = document(DocumentType::Invoice);
        doc.prepaid_ore = 1_000_00;
        let xml = render(&doc);
        assert!(xml.contains("<cbc:PrepaidAmount currencyID=\"NOK\">1000.00</cbc:PrepaidAmount>"));
        assert!(xml.contains("<cbc:PayableAmount currencyID=\"NOK\">2625.00</cbc:PayableAmount>"));
        assert!(!render(&document(DocumentType::Invoice)).contains("PrepaidAmount"));
    }

    #[test]
    fn one_tax_group_per_rate() {
        let xml = render(&document(DocumentType::Invoice));
        assert_eq!(xml.matches("<cac:TaxSubtotal>").count(), 2);
        assert!(xml.contains("<cbc:TaxableAmount currencyID=\"NOK\">2500.00</cbc:TaxableAmount>"));
        assert!(xml.contains("<cbc:Percent>25.00</cbc:Percent>"));
        // The line without an mva code becomes zero-rated, not omitted.
        assert!(xml.contains("<cbc:ID>Z</cbc:ID>"));
        assert!(xml.contains("<cbc:TaxableAmount currencyID=\"NOK\">500.00</cbc:TaxableAmount>"));
    }

    #[test]
    fn a_credit_note_uses_its_own_element_names_and_points_at_the_invoice() {
        let xml = render(&document(DocumentType::CreditNote));
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<CreditNote "));
        assert!(xml.contains("<cbc:CreditNoteTypeCode>381</cbc:CreditNoteTypeCode>"));
        assert!(xml.contains("<cac:CreditNoteLine>"));
        assert!(
            xml.contains("<cbc:CreditedQuantity unitCode=\"HUR\">2.000</cbc:CreditedQuantity>")
        );
        assert!(
            xml.contains("<cac:InvoiceDocumentReference>\n      <cbc:ID>1000</cbc:ID>"),
            "kreditnotaen navngir fakturaen den krediterer"
        );
        assert!(
            !xml.contains("DueDate"),
            "kreditnota har ingen forfallsdato"
        );
        assert!(
            !xml.contains("PaymentMeans"),
            "og ingen betalingsinformasjon"
        );
    }

    #[test]
    fn characters_needing_escaping_never_leak_through() {
        let xml = render(&document(DocumentType::Invoice));
        assert!(xml.contains("Kjøper &amp; Sønn AS"));
        assert!(!xml.contains("Kjøper & Sønn"));
    }

    #[test]
    fn the_same_invoice_yields_identical_xml() {
        let a = render(&document(DocumentType::Invoice));
        let b = render(&document(DocumentType::Invoice));
        assert_eq!(a, b, "renderen er deterministisk");
    }

    /// The XSD is the authority; xmllint runs it in CI as well.
    #[test]
    fn validates_against_the_ubl_schema() {
        let invoice = "maindoc/UBL-Invoice-2.1.xsd";
        let credit_note = "maindoc/UBL-CreditNote-2.1.xsd";
        let mut prepaid = document(DocumentType::Invoice);
        prepaid.prepaid_ore = 1_000_00;
        // A line allowance has its own place in the element order, so the
        // discounted shapes are checked too (#94).
        for (document_type, schema, doc) in [
            (
                DocumentType::Invoice,
                invoice,
                document(DocumentType::Invoice),
            ),
            (DocumentType::Invoice, invoice, prepaid),
            (
                DocumentType::Invoice,
                invoice,
                discounted(DocumentType::Invoice),
            ),
            (
                DocumentType::CreditNote,
                credit_note,
                document(DocumentType::CreditNote),
            ),
            (
                DocumentType::CreditNote,
                credit_note,
                discounted(DocumentType::CreditNote),
            ),
        ] {
            let xml = render(&doc);
            let dir = std::env::temp_dir().join(format!("regnmed-ehf-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(format!("{}.xml", document_type.root()));
            std::fs::write(&path, &xml).unwrap();
            let xsd = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/ehf/");
            let output = std::process::Command::new("xmllint")
                .arg("--noout")
                .arg("--schema")
                .arg(format!("{xsd}{schema}"))
                .arg(&path)
                .output();
            let Ok(output) = output else {
                eprintln!("xmllint ikke installert — hopper over skjemavalidering");
                return;
            };
            assert!(
                output.status.success(),
                "{} feilet skjemavalidering:\n{}",
                document_type.root(),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
