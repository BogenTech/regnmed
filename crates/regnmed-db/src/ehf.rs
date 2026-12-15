//! EHF outbound and inbound (docs/ehf.md, #14).
//!
//! **Outbound:** the document is rendered INSIDE the issuing transaction
//! and stored as an attachment on the invoice voucher, next to the PDF
//! (#222). Rendering it on request read the seller's and buyer's CURRENT
//! contact data (editable, not hashed), so a download after an address
//! change was not the document issued -- and from 1.1.2027 an e-invoice
//! must be kept in its original format (bokføringsloven § 13 second
//! paragraph). Invoices issued before this have no stored EHF and are
//! still rendered on request.
//!
//! **Inbound:** a received EHF is stored as-is in the bilagsinnboks
//! (immutable from arrival, hash-checked — #21), and the posting
//! suggestion is computed from the original every time it is asked for.
//! Nothing derived is stored, so an improved suggestion applies to
//! documents already sitting there as well.

use anyhow::{Context, Result};
use regnmed_core::ehf::{DocumentType, EhfDocument, EhfLinje, EhfPart};
use regnmed_core::ehf_import::{ReceivedInvoice, parse};
use sqlx::{PgConnection, PgPool, Row};
use uuid::Uuid;

/// Splits "Storgata 1, 0155 Oslo" into street / postnr / poststed.
/// Addresses are free text in our master data; EHF wants them apart.
/// A shape we do not recognize goes out whole as the street line —
/// better a complete address in one field than a wrong split.
pub(crate) fn split_address(
    address: Option<String>,
) -> (Option<String>, Option<String>, Option<String>) {
    let Some(address) = address
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
    else {
        return (None, None, None);
    };
    let Some((gate, resten)) = address.rsplit_once(',') else {
        return (Some(address), None, None);
    };
    let resten = resten.trim();
    let (postal_code, postal_city) = match resten.split_once(' ') {
        Some((number, sted)) if number.len() == 4 && number.chars().all(|c| c.is_ascii_digit()) => {
            (Some(number.to_string()), Some(sted.trim().to_string()))
        }
        _ => return (Some(address), None, None),
    };
    (Some(gate.trim().to_string()), postal_code, postal_city)
}

/// The EHF for an issued invoice: the document stored at issue
/// (hash-checked on read), or -- for invoices issued before #222 -- one
/// rendered now from the invoice's rows.
pub async fn invoice_ehf(pool: &PgPool, company_id: Uuid, invoice_id: Uuid) -> Result<String> {
    let stored =
        crate::settings::issued_attachment_id(pool, company_id, invoice_id, "application/xml")
            .await?;
    if let Some(attachment_id) = stored {
        let (_, xml) = crate::get_attachment(pool, company_id, attachment_id).await?;
        return String::from_utf8(xml).context("stored EHF is not UTF-8");
    }
    let mut conn = pool.acquire().await?;
    render_invoice_ehf(pool, &mut conn, company_id, invoice_id, None).await
}

/// What the issuing transaction already knows, so rendering inside it
/// needs no second connection and repeats no lookup.
pub(crate) struct IssueFacts {
    pub registrering: crate::settings::Registrering,
    /// Per line, in line order: the rate on the invoice date (None = no
    /// vat code), exactly as the posting resolved it.
    pub line_rates_bp: Vec<Option<i64>>,
    /// A kontantfaktura: the payment means are left out, since a KID for
    /// money already received is a false instruction.
    pub paid_at_issue: bool,
}

/// Renders the EHF from the invoice's rows, read on `conn` so the issuing
/// transaction can render the invoice it has not committed yet. With
/// `issue` (at issue time) nothing else is read; without it (an invoice
/// issued before #222, rendered on request) the rates and registration
/// status are looked up on `pool`, and nothing marks a cash invoice.
pub(crate) async fn render_invoice_ehf(
    pool: &PgPool,
    conn: &mut PgConnection,
    company_id: Uuid,
    invoice_id: Uuid,
    issue: Option<IssueFacts>,
) -> Result<String> {
    let head = sqlx::query(
        "select i.invoice_no, i.invoice_date, i.due_date, i.kid, i.valuta, i.prepaid_ore,
                i.credits_invoice_id, i.delivery_date, i.delivery_place, i.buyer_reference,
                (select k.invoice_no from invoice k where k.id = i.credits_invoice_id)
                    as krediterer_nr,
                c.name as selger_navn, c.orgnr as selger_orgnr, c.address as selger_adresse,
                c.bank_account, c.email as selger_epost, c.kid_avtale,
                p.name as kjoper_navn, p.orgnr as kjoper_orgnr, p.address as kjoper_adresse,
                p.email as kjoper_epost, p.party_no
         from invoice i
         join company c on c.id = i.company_id
         join party p on p.id = i.party_id
         where i.id = $1 and i.company_id = $2",
    )
    .bind(invoice_id)
    .bind(company_id)
    .fetch_optional(&mut *conn)
    .await?
    .context("no such invoice")?;

    let lines = sqlx::query(
        "select l.description, l.quantity_milli, l.unit_price_ore, l.net_ore, l.vat_ore,
                l.vat_code, l.discount_bp
         from invoice_line l where l.invoice_id = $1 order by l.line_no",
    )
    .bind(invoice_id)
    .fetch_all(&mut *conn)
    .await?;

    // The rate that applied on the invoice date — the same dated lookup
    // the posting used, so the document cannot drift from the ledger.
    let invoice_date: chrono::NaiveDate = head.get("invoice_date");
    let rates = match &issue {
        Some(_) => Vec::new(),
        None => crate::vat::load_vat_rates(pool).await?,
    };
    let mut linjer = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let vat_code: Option<String> = line.get("vat_code");
        let vat_rate_bp = match (&issue, &vat_code) {
            (Some(issue), _) => *issue
                .line_rates_bp
                .get(i)
                .context("line count differs from the issued lines")?,
            (None, Some(code)) => {
                let rate_class: Option<String> =
                    sqlx::query_scalar("select rate_class from vat_code where code = $1")
                        .bind(code)
                        .fetch_optional(pool)
                        .await?;
                rate_class
                    .and_then(|class| regnmed_core::vat::rate_on(&rates, &class, invoice_date))
            }
            (None, None) => None,
        };
        linjer.push(EhfLinje {
            description: line.get("description"),
            quantity_milli: line.get("quantity_milli"),
            // Our quantities are unitless counts; EN 16931 wants a UN/ECE
            // Rec 20 code, and "EA" (each) is the honest default.
            unit: "EA".into(),
            unit_price_ore: line.get("unit_price_ore"),
            discount_bp: line.get("discount_bp"),
            net_ore: line.get("net_ore"),
            vat_rate_bp,
            vat_ore: line.get("vat_ore"),
        });
    }

    let (selger_gate, seller_postal_code, seller_postal_city) =
        split_address(head.get("selger_adresse"));
    let (buyer_street, buyer_postal_code, buyer_postal_city) =
        split_address(head.get("kjoper_adresse"));
    let credits_number: Option<i64> = head.get("krediterer_nr");
    let reg = match &issue {
        Some(issue) => issue.registrering,
        None => crate::settings::registrering_on(pool, company_id, invoice_date).await?,
    };
    let paid_at_issue = issue.as_ref().is_some_and(|i| i.paid_at_issue);

    let doc = EhfDocument {
        document_type: if head.get::<Option<Uuid>, _>("credits_invoice_id").is_some() {
            DocumentType::CreditNote
        } else {
            DocumentType::Invoice
        },
        invoice_number: head.get::<i64, _>("invoice_no").to_string(),
        krediterer: credits_number.map(|no| no.to_string()),
        invoice_date: invoice_date,
        due_date: Some(head.get("due_date")),
        currency: head
            .get::<Option<String>, _>("valuta")
            .unwrap_or_else(|| "NOK".into()),
        // BT-10 is the buyer's own reference (#221). PEPPOL-EN16931-R003
        // requires it (or an order reference, which we do not have), so
        // an invoice without one falls back to the customer number we
        // know them by: valid, but a buyer that routes on its reference
        // (the public sector does) cannot use it. Invoices issued before
        // #221 have no reference and keep the old content.
        buyer_reference: head
            .get::<Option<String>, _>("buyer_reference")
            .or_else(|| head.get::<Option<String>, _>("party_no")),
        // BT-72. Null only on invoices issued before #81 — the element
        // is then omitted rather than filled with a guess.
        delivery_date: head.get("delivery_date"),
        delivery_place: head.get("delivery_place"),
        seller: EhfPart {
            name: head.get("selger_navn"),
            orgnumber: head.get("selger_orgnr"),
            address: selger_gate,
            postal_code: seller_postal_code,
            postal_city: seller_postal_city,
            land: "NO".into(),
            // Registreringsstatus på fakturadatoen, ikke «bar dette
            // dokumentet mva» — en eksportfaktura fra en registrert
            // selger skal fortsatt ha PartyTaxScheme (#81).
            vat_registered: reg.vat_registered,
            business_registered: reg.business_registered,
            email: head.get("selger_epost"),
        },
        buyer: EhfPart {
            name: head.get("kjoper_navn"),
            // Without an orgnr we cannot address the receiver in Peppol;
            // the endpoint says so rather than shipping a blank id.
            orgnumber: head
                .get::<Option<String>, _>("kjoper_orgnr")
                .context("kjøperen mangler organisasjonsnummer — EHF krever mottakerens orgnr")?,
            address: buyer_street,
            postal_code: buyer_postal_code,
            postal_city: buyer_postal_city,
            land: "NO".into(),
            vat_registered: false,
            business_registered: false,
            email: head.get("kjoper_epost"),
        },
        account_number: if paid_at_issue {
            None
        } else {
            head.get("bank_account")
        },
        // cbc:PaymentID tells the payer how to mark the payment, so it
        // follows the bank agreement exactly as the printed KID does (#104).
        kid: (head.get::<bool, _>("kid_avtale") && !paid_at_issue)
            .then(|| head.get::<Option<String>, _>("kid"))
            .flatten(),
        prepaid_ore: head.get("prepaid_ore"),
        linjer,
    };
    Ok(regnmed_core::ehf::render(&doc))
}

#[derive(Debug)]
pub struct EhfSuggestion {
    pub received: ReceivedInvoice,
    /// The supplier in our register, matched on orgnr — None means the
    /// import would have to create one.
    pub supplier_no: Option<String>,
    pub supplier_name: Option<String>,
    pub warnings: Vec<String>,
}

/// Reads a stored inbox document as EHF and derives the posting
/// suggestion. Nothing is written — the human posts it through the
/// ordinary innboks flow (with attestering, when the policy is on).
pub async fn inbox_ehf_suggestion(
    pool: &PgPool,
    company_id: Uuid,
    document_id: Uuid,
) -> Result<EhfSuggestion> {
    let (_, _, content) = crate::inbox::get_inbox_document(pool, company_id, document_id).await?;
    let xml = String::from_utf8(content).context("dokumentet er ikke tekst — er det en EHF?")?;
    let received = parse(&xml).map_err(|e| anyhow::anyhow!("{e}"))?;

    let mut warnings = Vec::new();
    let (supplier_no, supplier_name) = match &received.seller_orgnumber {
        Some(orgnumber) => {
            let row = sqlx::query(
                "select party_no, name from party
                 where company_id = $1 and kind = 'leverandor' and orgnr = $2 limit 1",
            )
            .bind(company_id)
            .bind(orgnumber)
            .fetch_optional(pool)
            .await?;
            match row {
                Some(r) => (
                    Some(r.get::<String, _>("party_no")),
                    Some(r.get::<String, _>("name")),
                ),
                None => {
                    warnings.push(format!(
                        "leverandøren {} (orgnr {orgnumber}) finnes ikke i reskontroen ennå",
                        received.seller_name
                    ));
                    (None, None)
                }
            }
        }
        None => {
            warnings.push("dokumentet oppgir ikke avsenderens organisasjonsnummer".into());
            (None, None)
        }
    };
    if received.net_ore + received.vat_ore != received.gross_ore {
        warnings.push(format!(
            "netto + mva ({}) stemmer ikke med forfalt beløp ({}) — kontroller dokumentet",
            received.net_ore + received.vat_ore,
            received.gross_ore
        ));
    }
    if received.currency != "NOK" {
        warnings.push(format!(
            "fakturaen er i {} — bokfør med valuta (docs/valuta.md)",
            received.currency
        ));
    }
    Ok(EhfSuggestion {
        received,
        supplier_no,
        supplier_name,
        warnings,
    })
}

/// The general suggestion for ANY document (docs/bilagstolkning.md,
/// #34): an inbox document or an expense receipt. EHF is the exact case;
/// a PDF with a text layer is the heuristic one, and so is a photo when
/// the text-recognition sidecar has read it; anything else yields
/// nothing at all — and says so, rather than inventing numbers.
#[derive(Debug)]
pub struct Bokforingsforslag {
    /// "ehf" | "pdf-tekst" | "tekst" | "ocr" | "ingen"
    pub source: &'static str,
    pub seller_name: Option<String>,
    /// The document's top line and why -- on a till receipt, the shop.
    /// Kept apart from `seller_name`, which is exact (EHF): a top line on
    /// an invoice is as often «FAKTURA» or «Side 1 av 2».
    pub top_line: Option<(String, String)>,
    pub orgnumber: Option<String>,
    pub invoice_number: Option<String>,
    pub date: Option<chrono::NaiveDate>,
    pub due_date: Option<chrono::NaiveDate>,
    pub kid: Option<String>,
    pub account_number: Option<String>,
    pub net_ore: Option<i64>,
    pub vat_ore: Option<i64>,
    pub gross_ore: Option<i64>,
    pub supplier_no: Option<String>,
    pub supplier_name: Option<String>,
    /// The account this supplier was posted to last time — the single
    /// most useful suggestion we can make, and it comes from the
    /// company's own history, not from a model.
    pub account: Option<String>,
    pub account_reason: Option<String>,
    /// Per-field provenance, shown next to the value in the UI.
    pub begrunnelser: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

/// `image_text` is what the text-recognition sidecar read from a photo,
/// when the caller had one to ask; the database layer never calls out.
pub async fn document_suggestion(
    pool: &PgPool,
    company_id: Uuid,
    content_type: &str,
    content: &[u8],
    image_text: Option<String>,
) -> Result<Bokforingsforslag> {
    let mut suggestion = Bokforingsforslag {
        source: "ingen",
        seller_name: None,
        top_line: None,
        orgnumber: None,
        invoice_number: None,
        date: None,
        due_date: None,
        kid: None,
        account_number: None,
        net_ore: None,
        vat_ore: None,
        gross_ore: None,
        supplier_no: None,
        supplier_name: None,
        account: None,
        account_reason: None,
        begrunnelser: Vec::new(),
        warnings: Vec::new(),
    };

    // 1. EHF — the structured case, where nothing is guessed.
    let text = std::str::from_utf8(content).ok();
    if let Some(xml) = text.filter(|t| t.contains("<Invoice") || t.contains("<CreditNote"))
        && let Ok(m) = regnmed_core::ehf_import::parse(xml)
    {
        suggestion.source = "ehf";
        suggestion.seller_name = Some(m.seller_name.clone());
        suggestion.orgnumber = m.seller_orgnumber.clone();
        suggestion.invoice_number = Some(m.invoice_number.clone());
        suggestion.date = m.invoice_date;
        suggestion.due_date = m.due_date;
        suggestion.kid = m.kid.clone();
        suggestion.account_number = m.account_number.clone();
        suggestion.net_ore = Some(m.net_ore);
        suggestion.vat_ore = Some(m.vat_ore);
        suggestion.gross_ore = Some(m.gross_ore);
        suggestion
            .begrunnelser
            .push(("alle".into(), "lest direkte fra EHF-dokumentet".into()));
        if m.currency != "NOK" {
            suggestion
                .warnings
                .push(format!("fakturaen er i {} — bokfør med valuta", m.currency));
        }
    } else {
        // 2. A PDF text layer, or a plain-text document.
        let text = if content_type.contains("pdf") || content.starts_with(b"%PDF") {
            regnmed_core::pdftext::extract(content).inspect(|_| suggestion.source = "pdf-tekst")
        } else if let Some(read) = image_text.filter(|t| !t.trim().is_empty()) {
            suggestion.source = "ocr";
            Some(read)
        } else {
            text.filter(|t| t.len() > 20)
                .map(str::to_string)
                .inspect(|_| suggestion.source = "tekst")
        };
        match text {
            None => {
                suggestion
                    .warnings
                    .push("fant ingen lesbar tekst i dokumentet — fyll inn feltene selv".into());
                return Ok(suggestion);
            }
            Some(text) => {
                let t = regnmed_core::voucher_hints::read(&text);
                let mut note = |felt: &str, begrunnelse: &str| {
                    suggestion
                        .begrunnelser
                        .push((felt.to_string(), begrunnelse.to_string()));
                };
                if let Some(f) = &t.orgnumber {
                    suggestion.orgnumber = Some(f.value.clone());
                    note("orgnr", &f.reason);
                }
                suggestion.top_line = t.seller.clone().map(|f| (f.value, f.reason));
                if let Some(f) = &t.invoice_number {
                    suggestion.invoice_number = Some(f.value.clone());
                    note("fakturanr", &f.reason);
                }
                if let Some(f) = &t.kid {
                    suggestion.kid = Some(f.value.clone());
                    note("kid", &f.reason);
                }
                if let Some(f) = &t.account_number {
                    suggestion.account_number = Some(f.value.clone());
                    note("kontonummer", &f.reason);
                }
                if let Some(f) = &t.date {
                    suggestion.date = Some(f.value);
                    note("dato", &f.reason);
                }
                if let Some(f) = &t.due_date {
                    suggestion.due_date = Some(f.value);
                    note("forfall", &f.reason);
                }
                if let Some(f) = &t.amount_ore {
                    suggestion.gross_ore = Some(f.value);
                    note("brutto", &f.reason);
                }
                if t.several_vat_lines {
                    suggestion.warnings.push(
                        "dokumentet har mva på flere satser — kontroller beløpet og del linjene \
                         per sats under «Avansert»"
                            .into(),
                    );
                }
                if let Some(f) = &t.vat_ore {
                    suggestion.vat_ore = Some(f.value);
                    note("mva", &f.reason);
                }
                if let (Some(gross), Some(vat)) = (suggestion.gross_ore, suggestion.vat_ore) {
                    suggestion.net_ore = Some(gross - vat);
                }
            }
        }
    }

    // 3. The supplier, and what we posted for them last time.
    if let Some(orgnumber) = &suggestion.orgnumber {
        let row = sqlx::query(
            "select party_no, name from party
             where company_id = $1 and kind = 'leverandor' and orgnr = $2 limit 1",
        )
        .bind(company_id)
        .bind(orgnumber)
        .fetch_optional(pool)
        .await?;
        match row {
            Some(r) => {
                let party_no: String = r.get("party_no");
                suggestion.supplier_name = Some(r.get("name"));
                if let Some((account, date)) =
                    last_expense_account(pool, company_id, &party_no).await?
                {
                    suggestion.account_reason = Some(format!(
                        "samme leverandør ble sist bokført på {account} ({date})"
                    ));
                    suggestion.account = Some(account);
                }
                suggestion.supplier_no = Some(party_no);
            }
            None => suggestion.warnings.push(format!(
                "orgnr {orgnumber} finnes ikke i leverandørreskontroen — opprett parten først"
            )),
        }
    }
    Ok(suggestion)
}

/// The cost account most recently used on a voucher that also touched
/// this supplier. Pure query over the company's own history.
pub async fn last_expense_account(
    pool: &PgPool,
    company_id: Uuid,
    party_no: &str,
) -> Result<Option<(String, chrono::NaiveDate)>> {
    let row = sqlx::query(
        "select a.number, v.voucher_date
         from entry e
         join voucher v on v.id = e.voucher_id
         join account a on a.id = e.account_id
         where v.company_id = $1
           and a.number >= '4000'
           and e.amount_ore > 0
           and exists (
               select 1 from entry pe join party p on p.id = pe.party_id
               where pe.voucher_id = v.id and p.party_no = $2 and p.company_id = $1
                 and p.kind = 'leverandor'
           )
         order by v.voucher_date desc, v.voucher_number desc
         limit 1",
    )
    .bind(company_id)
    .bind(party_no)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.get("number"), r.get("voucher_date"))))
}

#[cfg(test)]
mod tests {
    use super::split_address;

    #[test]
    fn the_address_is_split_when_its_shape_is_recognisable() {
        assert_eq!(
            split_address(Some("Storgata 1, 0155 Oslo".into())),
            (
                Some("Storgata 1".into()),
                Some("0155".into()),
                Some("Oslo".into())
            )
        );
        // Unknown shape: the whole address goes out as the street line, never misfiled.
        assert_eq!(
            split_address(Some("Postboks 42 Sentrum".into())),
            (Some("Postboks 42 Sentrum".into()), None, None)
        );
        assert_eq!(
            split_address(Some("Storgata 1, Oslo".into())),
            (Some("Storgata 1, Oslo".into()), None, None)
        );
        assert_eq!(split_address(None), (None, None, None));
    }
}
