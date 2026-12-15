//! Faktura-PDF end to end: firmaopplysninger set over the API, an
//! issued invoice stores its salgsdokument as a voucher attachment IN
//! the issuing transaction, the PDF endpoint serves it hash-checked,
//! kreditnotaer get their own document, and purringer render to PDF on
//! demand. Requires DATABASE_URL (skips otherwise).

use crate::common::{
    TestIdp, give_parties_address, make_invoiceable, test_state, unique_orgnumber,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn send(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<String>,
) -> (StatusCode, Vec<u8>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {bearer}"));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let response = router(state.clone())
        .oneshot(builder.body(Body::from(body.unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, bytes.to_vec())
}

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<String>,
) -> (StatusCode, serde_json::Value) {
    let (status, bytes) = send(state, method, uri, bearer, body).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[tokio::test]
async fn invoice_pdf_is_stored_served_and_verified() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "PDF & Co AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (party_id, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunde & Co AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");

    // Firmaopplysninger over the API (admin) — printed on the PDF.
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/settings"),
        &token,
        Some(
            serde_json::json!({
                "address": "Storgata 1, 0155 Oslo",
                "bank_account": "1234.56.78903",
                "orgform": "AS",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Party contact.
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/parties/{party_id}/contact"),
        &token,
        Some(
            serde_json::json!({ "address": "Kundeveien 2, 5003 Bergen", "email": "post@kunde.example" })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Issue an invoice: the PDF must exist as an attachment already.
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-07-24",
                "due_date": "2026-08-07",
                "lines": [{
                    "description": "Konsulentbistand",
                    "unit_price_ore": 10_000_00,
                    "vat_code": "3",
                }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {issued}");
    let invoice_id = issued["invoice_id"].as_str().unwrap().to_string();

    let (status, pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{invoice_id}/pdf"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf.starts_with(b"%PDF-1.4"), "a real PDF is served");
    for expected in [
        &b"FAKTURA"[..],
        b"PDF & Co AS",
        b"Storgata 1, 0155 Oslo",
        b"Foretaksregisteret",
        b"Kundeveien 2, 5003 Bergen",
        b"Kontonummer: 1234.56.78903",
        b"Konsulentbistand",
        b"12 500,00",
    ] {
        assert!(
            find(&pdf, expected).is_some(),
            "PDF missing {:?}",
            String::from_utf8_lossy(expected)
        );
    }

    // The attachment is part of oppbevaringen and passes verification.
    let attachments = regnmed_db::verify_attachments(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(attachments, 1);

    // Kreditnota gets its own stored document.
    let (status, credit) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices/{invoice_id}/credit-note"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {credit}");
    let credit_id = credit["invoice_id"].as_str().unwrap();
    let (status, credit_pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{credit_id}/pdf"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(find(&credit_pdf, b"KREDITNOTA").is_some());
    assert!(find(&credit_pdf, b"Krediterer faktura").is_some());

    // A purring renders to PDF from its stored text.
    // (Invoice 1 is settled by the kreditnota, so remind on a fresh one.)
    let (_, unpaid) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-01-10",
                "due_date": "2026-01-24",
                "lines": [{ "description": "Gammel jobb", "unit_price_ore": 1_000_00 }],
            })
            .to_string(),
        ),
    )
    .await;
    let unpaid_id = unpaid["invoice_id"].as_str().unwrap();
    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    let (status, reminder) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices/{unpaid_id}/reminders"),
        &token,
        Some(
            serde_json::json!({
                "steg": "paminnelse",
                "frist_date": (today + chrono::Days::new(14)).to_string(),
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {reminder}");
    let reminder_id = reminder["reminder_id"].as_str().unwrap();
    let (status, reminder_pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{unpaid_id}/reminders/{reminder_id}?format=pdf"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(reminder_pdf.starts_with(b"%PDF-1.4"));
    assert!(find(&reminder_pdf, b"/BaseFont /Courier").is_some());

    // Settings are guarded: a bokforing member cannot change them.
    let clerk_sub = format!("test|{}", Uuid::new_v4());
    let clerk = regnmed_db::ensure_person(&state.pool, &clerk_sub, Some("Bo Bokfører"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, clerk, "bokforing")
        .await
        .unwrap();
    let clerk_token = idp.token(&clerk_sub, "Bo Bokfører");
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/settings"),
        &clerk_token,
        Some(serde_json::json!({ "address": "X" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// §5-1-2 knytter «MVA» til REGISTRERING i Merverdiavgiftsregisteret og
/// «Foretaksregisteret» til registrering DER. Begge ble utledet av
/// dokumentet: mva-suffikset av om akkurat denne fakturaen bar mva, og
/// foretaksregister-påtegningen av orgform AS/ASA (#81).
///
/// Denne testen er nettopp tilfellet den gamle logikken tok feil av: en
/// registrert selger som fakturerer AVGIFTSFRITT (eksport, fritatt) fra
/// et ENK som ER registrert i Foretaksregisteret. Gammel kode ga null
/// påtegninger; begge skal stå.
#[tokio::test]
async fn the_registration_notes_come_from_the_register_not_from_the_document() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Eksportøren"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Eksport ENK")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    // ENK — the old rule (AS/ASA) would deny it the påtegning.
    regnmed_db::update_company_settings(
        &state.pool,
        company,
        Some("Storgata 1, 0155 Oslo"),
        None,
        Some("ENK"),
        None,
        None,
    )
    .await
    .unwrap();
    regnmed_db::record_registrering(
        &state.pool,
        company,
        chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        regnmed_db::Registrering {
            vat_registered: true,
            business_registered: true,
        },
        "brreg",
        None,
        "test",
    )
    .await
    .unwrap();
    let (_, party_no) = regnmed_db::create_party(
        &state.pool,
        company,
        "kunde",
        "Utenlandsk Kjøper",
        None,
        None,
    )
    .await
    .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Eksportøren");

    // Avgiftsfritt salg: the document carries NO mva at all.
    let issued = regnmed_db::create_invoice(
        &state.pool,
        company,
        &regnmed_db::InvoiceDraft {
            language: None,
            buyer_reference: None,
            cash_payment_method: None,
            prepaid_ore: 0,
            party_no,
            invoice_date: chrono::NaiveDate::from_ymd_opt(2026, 6, 1).unwrap(),
            due_date: chrono::NaiveDate::from_ymd_opt(2026, 6, 15).unwrap(),
            delivery_date: chrono::NaiveDate::from_ymd_opt(2026, 6, 1).unwrap(),
            delivery_place: None,
            journal_code: "GL".into(),
            receivable_account: "1500".into(),
            vat_account: "2700".into(),
            currency: None,
            exchange_rate_micro: None,
            document_text: None,
            lines: vec![regnmed_db::InvoiceLineDraft {
                description: "Eksportsalg".into(),
                account_number: "3000".into(),
                quantity_milli: 1_000,
                unit_price_ore: 10_000_00,
                discount_bp: 0,
                vat_code: Some("5".into()),
                department: None,
                project: None,
                product_id: None,
            }],
        },
        "Eksportøren",
        None,
    )
    .await
    .unwrap();
    assert_eq!(issued.vat_ore, 0, "salget er avgiftsfritt");

    let (status, pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{}/pdf", issued.invoice_id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        find(&pdf, b"MVA").is_some(),
        "en registrert selger beholder MVA-suffikset selv uten mva på dokumentet"
    );
    assert!(
        find(&pdf, b"Foretaksregisteret").is_some(),
        "registreringen gjelder, ikke organisasjonsformen"
    );
}

/// Registreringen er DATERT: et salgsdokument fra før registreringen
/// skal ikke bære påtegningen. Uten dateringen ville tilbud og
/// ordrebekreftelser — som rendres på forespørsel — fått dagens status
/// neste gang noen lastet dem ned.
#[tokio::test]
async fn a_document_predating_the_registration_carries_no_note() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Nyregistrert"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Fersk AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    regnmed_db::update_company_settings(
        &state.pool,
        company,
        Some("Storgata 1, 0155 Oslo"),
        None,
        Some("AS"),
        None,
        None,
    )
    .await
    .unwrap();
    // Registrert FRA 1. juli.
    regnmed_db::record_registrering(
        &state.pool,
        company,
        chrono::NaiveDate::from_ymd_opt(2026, 7, 1).unwrap(),
        regnmed_db::Registrering {
            vat_registered: true,
            business_registered: true,
        },
        "brreg",
        None,
        "test",
    )
    .await
    .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Tidlig Kunde", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Nyregistrert");

    // Faktura datert FØR registreringen.
    let issued = regnmed_db::create_invoice(
        &state.pool,
        company,
        &regnmed_db::InvoiceDraft {
            language: None,
            buyer_reference: None,
            cash_payment_method: None,
            prepaid_ore: 0,
            party_no,
            invoice_date: chrono::NaiveDate::from_ymd_opt(2026, 6, 1).unwrap(),
            due_date: chrono::NaiveDate::from_ymd_opt(2026, 6, 15).unwrap(),
            delivery_date: chrono::NaiveDate::from_ymd_opt(2026, 6, 1).unwrap(),
            delivery_place: None,
            journal_code: "GL".into(),
            receivable_account: "1500".into(),
            vat_account: "2700".into(),
            currency: None,
            exchange_rate_micro: None,
            document_text: None,
            lines: vec![regnmed_db::InvoiceLineDraft {
                description: "Salg før registrering".into(),
                account_number: "3000".into(),
                quantity_milli: 1_000,
                unit_price_ore: 5_000_00,
                discount_bp: 0,
                // Uncoded, because the seller was not registered yet:
                // code 5 is a REGISTERED seller's exemption, and using
                // it here would be the very document #99 refuses. The
                // påtegning this test is about depends on the date, not
                // on the line's code.
                vat_code: None,
                department: None,
                project: None,
                product_id: None,
            }],
        },
        "Nyregistrert",
        None,
    )
    .await
    .unwrap();

    let (status, pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{}/pdf", issued.invoice_id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        find(&pdf, b"Foretaksregisteret").is_none(),
        "dokumentet er datert før registreringen"
    );
}

/// KID hører til en BANKAVTALE, ikke til fakturanummeret (#104).
///
/// Et selskap uten KID-/OCR-avtale kan ikke ta imot en KID: betalerens
/// bank tilbyr den ikke mot kontoen, eller avviser betalingen. En KID
/// på dokumentet er derfor en instruks som ikke kan følges — og den
/// traff det første ekte selskapet som fakturerte i regnmed.
///
/// Begge retninger står her: uten avtale skal linjen VÆRE BORTE, med
/// avtale skal den stå. En vakt som bare fjerner noe er ikke verifisert.
#[tokio::test]
async fn kid_is_printed_only_when_the_bank_agreement_exists() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Uten avtale"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Bankavtalelos AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    // Kontonummer, men ingen KID-avtale — nettopp kombinasjonen et
    // nystartet AS har.
    regnmed_db::update_company_settings(
        &state.pool,
        company,
        Some("Storgata 1, 0155 Oslo"),
        Some("60750595270"),
        Some("AS"),
        None,
        None,
    )
    .await
    .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunden", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Uten avtale");

    let date = chrono::NaiveDate::from_ymd_opt(2026, 10, 28).unwrap();
    let utsted = |n: i64| regnmed_db::InvoiceDraft {
        language: None,
        buyer_reference: None,
        cash_payment_method: None,
        prepaid_ore: 0,
        party_no: party_no.clone(),
        invoice_date: date,
        due_date: date,
        delivery_date: date,
        delivery_place: None,
        journal_code: "GL".into(),
        receivable_account: "1500".into(),
        vat_account: "2700".into(),
        currency: None,
        exchange_rate_micro: None,
        document_text: None,
        lines: vec![regnmed_db::InvoiceLineDraft {
            description: format!("Serverleie {n}"),
            account_number: "3000".into(),
            quantity_milli: 1_000,
            unit_price_ore: 1_000_00,
            discount_bp: 0,
            vat_code: None,
            department: None,
            project: None,
            product_id: None,
        }],
    };

    let without = regnmed_db::create_invoice(&state.pool, company, &utsted(1), "test", None)
        .await
        .unwrap();
    let (status, pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{}/pdf", without.invoice_id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        find(&pdf, b"Kontonummer").is_some(),
        "betalingsinformasjonen skal stå — det er bare KID-en som mangler avtale"
    );
    assert!(
        find(&pdf, b"KID").is_none(),
        "uten bankavtale er en KID en instruks betaleren ikke kan følge"
    );
    // Men betaleren trenger fortsatt å vite hva som skal stå i meldingen,
    // ellers kommer innbetalingen uten referanse og noen må gjette.
    assert!(
        find(&pdf, "Merk betalingen med fakturanummer".as_bytes()).is_some(),
        "uten KID må dokumentet si hva betalingen skal merkes med"
    );
    // Verdien lagres likevel: OCR-importen slår opp faktura PÅ KID (#7).
    assert!(!without.kid.is_empty(), "KID-en beregnes og lagres uansett");

    // Avtalen kommer: fra nå skal den stå.
    regnmed_db::update_company_settings(&state.pool, company, None, None, None, None, Some(true))
        .await
        .unwrap();
    let med = regnmed_db::create_invoice(&state.pool, company, &utsted(2), "test", None)
        .await
        .unwrap();
    let (status, pdf) = send(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{}/pdf", med.invoice_id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        find(&pdf, b"KID").is_some(),
        "med avtale er KID-en nettopp det betaleren skal bruke"
    );

    // The agreement fixes the layout: 6 characters, MOD11. Invoices issued
    // from now on follow it; the ones already issued keep theirs.
    let settings = format!("/companies/{company}/settings");
    let (status, body) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "kid_length": 3, "bank_account": "1234.56.78903" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "below 4: {body}");
    let (_, read) = request(&state, "GET", &settings, &token, None).await;
    assert_eq!(
        read["kid_avtale"], true,
        "a refused layout saves nothing, not even the account: {read}"
    );
    let (status, _) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "kid_length": 6, "kid_check": "mod11" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let agreed = regnmed_db::create_invoice(&state.pool, company, &utsted(3), "test", None)
        .await
        .unwrap();
    assert_eq!(agreed.kid.len(), 6, "{}", agreed.kid);
    assert!(agreed.kid.starts_with("00003"), "{}", agreed.kid);
    assert!(regnmed_core::kid::is_valid_mod11(&agreed.kid) || agreed.kid.ends_with('-'));
    assert_eq!(med.kid.len(), 9, "an issued KID never moves");

    // The agreement belongs to the old account: a new one turns it off
    // until someone says the new account has one too.
    let (status, _) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "bank_account": "1234.56.78903" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, read) = request(&state, "GET", &settings, &token, None).await;
    assert_eq!(read["kid_avtale"], false, "{read}");
    assert_eq!(
        read["kid_length"], 6,
        "the layout is kept for when it returns"
    );
    // The same account typed differently is not a change.
    let (status, _) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "kid_avtale": true }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "bank_account": "12345678903" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, read) = request(&state, "GET", &settings, &token, None).await;
    assert_eq!(read["kid_avtale"], true, "{read}");

    // The series outgrows the agreed length: invoices are refused, a
    // kreditnota is not (nobody pays against its KID), and the length can
    // no longer be set to one the next number does not fit.
    let (status, body) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "kid_length": 4 }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    sqlx::query("update invoice_counter set last_number = 999 where company_id = $1")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    let refused = regnmed_db::create_invoice(&state.pool, company, &utsted(4), "test", None).await;
    assert!(
        refused.is_err(),
        "invoice 1000 does not fit four characters"
    );
    let credit = regnmed_db::credit_invoice(&state.pool, company, med.invoice_id, "test")
        .await
        .unwrap();
    assert_eq!(credit.kid.len(), 9, "{}", credit.kid);
    let (status, body) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "kid_length": 4 }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// Two things the Firmaopplysninger form could get wrong without anyone
/// noticing: a company kontonummer that fails MOD11 was stored and then
/// printed on every invoice as where to pay, and a second registration
/// status for a date that already had one returned OK and changed nothing.
#[tokio::test]
async fn bad_company_account_and_same_day_registration_change_are_refused() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Astrid Admin"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Konto AS")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    let token = idp.token(&sub, "Astrid Admin");
    let settings = format!("/companies/{company}/settings");

    let (status, body) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "bank_account": "1234.56.78901" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "MOD11 fails: {body}");
    assert!(
        body.to_string().contains("Kontonummeret er ugyldig"),
        "{body}"
    );
    let (status, _) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(serde_json::json!({ "bank_account": "1234.56.78903" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = request(&state, "GET", &settings, &token, None).await;
    let read = body;
    assert_eq!(read["bank_account"], "1234.56.78903", "kept as typed");

    let registrering = format!("/companies/{company}/settings/registrering");
    let reg = |vat: bool| {
        serde_json::json!({
            "mva_registrert": vat,
            "foretaksregistrert": true,
            "valid_from": "2026-03-01",
        })
        .to_string()
    };
    let (status, _) = request(&state, "POST", &registrering, &token, Some(reg(true))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(&state, "POST", &registrering, &token, Some(reg(true))).await;
    assert_eq!(status, StatusCode::OK, "the same status again is harmless");
    let (status, body) = request(&state, "POST", &registrering, &token, Some(reg(false))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("01.03.2026"), "{body}");
    let (_, body) = request(&state, "GET", &settings, &token, None).await;
    let read = body;
    let history = read["registrering_historikk"].as_array().unwrap();
    let march: Vec<_> = history
        .iter()
        .filter(|h| h["valid_from"] == "2026-03-01")
        .collect();
    assert_eq!(march.len(), 1);
    assert_eq!(march[0]["mva_registrert"], true, "the first status stands");
}

/// #92: a customer abroad gets English documents. The language is the
/// customer's standing choice, can be overridden per invoice, is FIXED on
/// the invoice at issue, and its credit note, reminders and mails follow
/// the invoice -- not whatever the customer's setting has become since.
#[tokio::test]
async fn an_english_customer_gets_english_documents_fixed_at_issue() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Export AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (party_id, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Abroad Ltd", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");
    let contact = format!("/companies/{company}/parties/{party_id}/contact");

    // An unknown language is refused before anything is saved.
    let (status, body) = request(
        &state,
        "PUT",
        &contact,
        &token,
        Some(serde_json::json!({ "email": "x@abroad.example", "language": "de" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (_, parties) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties"),
        &token,
        None,
    )
    .await;
    let party = |parties: &serde_json::Value| {
        parties
            .as_array()
            .or_else(|| parties["parties"].as_array())
            .unwrap()
            .iter()
            .find(|p| p["party_no"] == party_no.as_str())
            .unwrap()
            .clone()
    };
    assert_eq!(party(&parties)["language"], "nb", "the default is bokmål");
    assert!(party(&parties)["email"].is_null(), "nothing was saved");

    let (status, _) = request(
        &state,
        "PUT",
        &contact,
        &token,
        Some(serde_json::json!({ "email": "ap@abroad.example", "language": "en" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, parties) = request(
        &state,
        "GET",
        &format!("/companies/{company}/parties"),
        &token,
        None,
    )
    .await;
    assert_eq!(party(&parties)["language"], "en");

    let issue = |language: Option<&str>| {
        let mut body = serde_json::json!({
            "party_no": party_no,
            "invoice_date": "2026-01-10",
            "due_date": "2026-01-24",
            "lines": [{ "description": "Consulting", "unit_price_ore": 1_000_00, "vat_code": "3" }],
        });
        if let Some(language) = language {
            body["language"] = serde_json::json!(language);
        }
        body.to_string()
    };
    let invoices = format!("/companies/{company}/invoices");
    let (status, body) = request(&state, "POST", &invoices, &token, Some(issue(Some("de")))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // No language on the invoice: the customer's.
    let (status, english) = request(&state, "POST", &invoices, &token, Some(issue(None))).await;
    assert_eq!(status, StatusCode::OK, "{english}");
    let english_id = english["invoice_id"].as_str().unwrap().to_string();
    let pdf_of = |id: String| {
        let state = state.clone();
        let token = token.clone();
        async move {
            let (status, pdf) = send(
                &state,
                "GET",
                &format!("/companies/{company}/invoices/{id}/pdf"),
                &token,
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            pdf
        }
    };
    let pdf = pdf_of(english_id.clone()).await;
    assert!(find(&pdf, b"INVOICE").is_some());
    assert!(find(&pdf, b"1,250.00").is_some(), "English numbers");
    assert!(find(&pdf, b"FAKTURA").is_none());
    let (_, detail) = request(
        &state,
        "GET",
        &format!("{invoices}/{english_id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(detail["language"], "en");

    // Overridden per invoice.
    let (status, norwegian) =
        request(&state, "POST", &invoices, &token, Some(issue(Some("nb")))).await;
    assert_eq!(status, StatusCode::OK, "{norwegian}");
    let pdf = pdf_of(norwegian["invoice_id"].as_str().unwrap().to_string()).await;
    assert!(find(&pdf, b"FAKTURA").is_some());

    // The customer goes back to bokmål. The English invoice stays
    // English, and so does everything that follows it up.
    let (status, _) = request(
        &state,
        "PUT",
        &contact,
        &token,
        Some(serde_json::json!({ "language": "nb" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let pdf = pdf_of(english_id.clone()).await;
    assert!(
        find(&pdf, b"INVOICE").is_some(),
        "the stored PDF never moves"
    );

    let english_uuid: Uuid = english_id.parse().unwrap();
    let mail = regnmed_db::invoice_email_payload(&state.pool, company, english_uuid, None)
        .await
        .unwrap();
    assert!(
        mail.subject.starts_with("Invoice ") && mail.subject.ends_with(" from Export AS"),
        "{}",
        mail.subject
    );
    assert!(mail.text.contains("Amount:   NOK 1250.00"), "{}", mail.text);
    assert!(mail.text.contains("Kind regards"));
    assert_eq!(
        mail.attachment.as_ref().unwrap().filename,
        format!("invoice-{}.pdf", english["invoice_no"])
    );
    // No KID agreement (the default): the mail must not hand out a KID
    // the payer's bank cannot accept, but say what to write (#104).
    assert!(!mail.text.contains("KID:"), "{}", mail.text);
    assert!(
        mail.text
            .contains("Reference the payment with invoice number"),
        "{}",
        mail.text
    );
    sqlx::query("update company set kid_avtale = true where id = $1")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    let mail = regnmed_db::invoice_email_payload(&state.pool, company, english_uuid, None)
        .await
        .unwrap();
    assert!(mail.text.contains("KID:"), "{}", mail.text);

    let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    let (status, reminder) = request(
        &state,
        "POST",
        &format!("{invoices}/{english_id}/reminders"),
        &token,
        Some(
            serde_json::json!({
                "steg": "paminnelse",
                "frist_date": (today + chrono::Days::new(14)).to_string(),
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reminder}");
    let reminder_id: Uuid = reminder["reminder_id"].as_str().unwrap().parse().unwrap();
    let text = regnmed_db::reminder_document(&state.pool, company, english_uuid, reminder_id)
        .await
        .unwrap();
    assert!(text.starts_with("PAYMENT REMINDER\n"), "{text}");
    assert!(text.contains("Outstanding amount:"));
    let mail =
        regnmed_db::reminder_email_payload(&state.pool, company, english_uuid, reminder_id, None)
            .await
            .unwrap();
    assert!(
        mail.subject.starts_with("Payment reminder — invoice "),
        "{}",
        mail.subject
    );
    assert_eq!(
        mail.attachment.as_ref().unwrap().filename,
        format!("payment-reminder-invoice-{}.pdf", english["invoice_no"])
    );

    let (status, credit) = request(
        &state,
        "POST",
        &format!("{invoices}/{english_id}/credit-note"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{credit}");
    let pdf = pdf_of(credit["invoice_id"].as_str().unwrap().to_string()).await;
    assert!(find(&pdf, b"CREDIT NOTE").is_some(), "follows the invoice");

    // A new invoice now follows the customer's new choice.
    let (_, fresh) = request(&state, "POST", &invoices, &token, Some(issue(None))).await;
    let pdf = pdf_of(fresh["invoice_id"].as_str().unwrap().to_string()).await;
    assert!(find(&pdf, b"FAKTURA").is_some());
}

/// #93: the document settings are stored and served, a refused value
/// saves nothing, and the logo and the text reach the documents. The
/// invoice keeps the logo it was issued with; a quote, rendered on
/// demand, follows the logo the company has now.
#[tokio::test]
async fn logo_and_document_texts_reach_the_documents() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari Bokfører"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Logo AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunden AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let token = idp.token(&sub, "Kari Bokfører");
    let settings = format!("/companies/{company}/settings");

    let (status, body) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(
            serde_json::json!({
                "forfall_dager": 30,
                "fakturatekst": "Betalingsbetingelser: 30 dager netto.",
                "tilbudstekst": "Tilbudet gjelder i 30 dager.",
                "eposttekst": "Ta kontakt om noe er uklart.",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // A refused value saves nothing, not even the address beside it.
    let (status, _) = request(
        &state,
        "PUT",
        &settings,
        &token,
        Some(r#"{"address":"Ny gate 1","forfall_dager":400}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, s) = request(&state, "GET", &settings, &token, None).await;
    assert_eq!(s["forfall_dager"], 30);
    assert_eq!(s["tilbudstekst"], "Tilbudet gjelder i 30 dager.");
    assert!(s["eposttekst"].is_string());
    assert_ne!(s["address"], "Ny gate 1", "{s}");
    assert_eq!(s["har_logo"], false);

    // The logo: a file the PDF writer cannot embed is refused at upload.
    let upload = |bytes: Vec<u8>| {
        let state = state.clone();
        let token = token.clone();
        async move {
            let response = router(state)
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri(format!("/companies/{company}/settings/logo"))
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::from(bytes))
                        .unwrap(),
                )
                .await
                .unwrap();
            response.status()
        }
    };
    assert_eq!(upload(b"GIF89a".to_vec()).await, StatusCode::BAD_REQUEST);
    // A JPEG header is all the writer reads: SOF0, 20 high, 30 wide, RGB.
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0];
    jpeg.extend([0xFF, 0xC0, 0, 17, 8, 0, 20, 0, 30, 3]);
    jpeg.extend([0; 9]);
    assert_eq!(upload(jpeg.clone()).await, StatusCode::OK);
    let (status, served) = send(&state, "GET", &format!("{settings}/logo"), &token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(served, jpeg);

    // The invoice carries what the form sent, and the logo.
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-07-24",
                "due_date": "2026-08-23",
                "tekst": "Betalingsbetingelser: 30 dager netto.",
                "lines": [{"description": "Konsulentbistand", "unit_price_ore": 1_000_00}],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    let invoice_pdf = format!(
        "/companies/{company}/invoices/{}/pdf",
        issued["invoice_id"].as_str().unwrap()
    );
    let (_, pdf) = send(&state, "GET", &invoice_pdf, &token, None).await;
    assert!(find(&pdf, b"/Im1 Do").is_some(), "the logo is drawn");
    assert!(find(&pdf, b"/Filter /DCTDecode").is_some());
    assert!(find(&pdf, b"Betalingsbetingelser: 30 dager netto.").is_some());

    // A quote with its own text.
    let (status, quote) = request(
        &state,
        "POST",
        &format!("/companies/{company}/quotes"),
        &token,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "doc_date": "2026-07-24",
                "tekst": "Tilbudet gjelder i 30 dager.",
                "lines": [{"description": "Konsulentbistand", "unit_price_ore": 1_000_00}],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{quote}");
    let quote_pdf = format!(
        "/companies/{company}/quotes/{}/pdf",
        quote["id"].as_str().unwrap()
    );
    let (_, pdf) = send(&state, "GET", &quote_pdf, &token, None).await;
    assert!(find(&pdf, b"Tilbudet gjelder i 30 dager.").is_some());
    assert!(find(&pdf, b"/Im1 Do").is_some());

    // Without a logo the quote has none; the issued invoice keeps its own.
    let (status, _) = request(&state, "DELETE", &format!("{settings}/logo"), &token, None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, pdf) = send(&state, "GET", &quote_pdf, &token, None).await;
    assert!(find(&pdf, b"/XObject").is_none());
    let (_, pdf) = send(&state, "GET", &invoice_pdf, &token, None).await;
    assert!(
        find(&pdf, b"/Im1 Do").is_some(),
        "issued with it, kept with it"
    );
}
