//! End-to-end bank reconciliation over the web API: upload a camt.053
//! statement, auto-matching pairs it with posted vouchers, the leftover
//! is matched manually, and duplicate import is rejected. A revisor
//! ('les' via revisjon engagement) can read the reconciliation but not
//! mutate it. Requires DATABASE_URL (skips otherwise).

use crate::common::{
    TestIdp, give_parties_address, make_invoiceable, test_state, unique_orgnumber,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::NaiveDate;
use regnmed_core::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

const CAMT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.02">
 <BkToCstmrStmt>
  <Stmt>
   <Id>ST-{REF}</Id>
   <Acct><Id><IBAN>NO9386011117947</IBAN></Id></Acct>
   <Bal><Tp><CdOrPrtry><Cd>OPBD</Cd></CdOrPrtry></Tp>
        <Amt Ccy="NOK">0.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2026-01-01</Dt></Dt></Bal>
   <Bal><Tp><CdOrPrtry><Cd>CLBD</Cd></CdOrPrtry></Tp>
        <Amt Ccy="NOK">12350.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2026-01-31</Dt></Dt></Bal>
   <Ntry><Amt Ccy="NOK">12500.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Sts>BOOK</Sts>
         <BookgDt><Dt>2026-01-20</Dt></BookgDt>
         <NtryDtls><TxDtls><RmtInf><Ustrd>Innbetaling faktura</Ustrd></RmtInf></TxDtls></NtryDtls></Ntry>
   <Ntry><Amt Ccy="NOK">150.00</Amt><CdtDbtInd>DBIT</CdtDbtInd><Sts>BOOK</Sts>
         <BookgDt><Dt>2026-01-27</Dt></BookgDt>
         <AddtlNtryInf>Gebyr</AddtlNtryInf></Ntry>
  </Stmt>
 </BkToCstmrStmt>
</Document>"#;

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<String>,
    json: bool,
) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {bearer}"));
    if json {
        builder = builder.header("content-type", "application/json");
    }
    let response = router(state.clone())
        .oneshot(builder.body(Body::from(body.unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, value)
}

/// Company with a bank account, a matching sale voucher (12 500 kr in on
/// 2026-01-20) and an accountant (bokforing) + a revisor (les).
async fn seed(state: &AppState, accountant_sub: &str, auditor_sub: &str) -> Uuid {
    let accountant =
        regnmed_db::ensure_person(&state.pool, accountant_sub, Some("Kari Bokfører"), None)
            .await
            .unwrap();
    let auditor = regnmed_db::ensure_person(&state.pool, auditor_sub, Some("Revy Sorsen"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Bankklient AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    let firm = regnmed_db::ensure_firm(
        &state.pool,
        &unique_orgnumber(),
        "Tall & Orden AS",
        "regnskap",
    )
    .await
    .unwrap();
    regnmed_db::ensure_firm_member(&state.pool, firm, accountant, "ansatt")
        .await
        .unwrap();
    regnmed_db::ensure_engagement(&state.pool, firm, company, "regnskap")
        .await
        .unwrap();
    let revisorfirma =
        regnmed_db::ensure_firm(&state.pool, &unique_orgnumber(), "Revisjon AS", "revisjon")
            .await
            .unwrap();
    regnmed_db::ensure_firm_member(&state.pool, revisorfirma, auditor, "ansatt")
        .await
        .unwrap();
    regnmed_db::ensure_engagement(&state.pool, revisorfirma, company, "revisjon")
        .await
        .unwrap();

    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1920", "Bankinnskudd"),
        ("3000", "Salgsinntekt"),
        ("2700", "Utgående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let sale = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: NaiveDate::from_ymd_opt(2026, 1, 20).unwrap(),
        description: "Salg".into(),
        reverses: None,
        entries: vec![
            EntryDraft {
                account_number: "1920".into(),
                amount: Ore(12_500_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "3000".into(),
                amount: Ore(-10_000_00),
                vat_code: Some("3".into()),
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "2700".into(),
                amount: Ore(-2_500_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
        ],
    };
    regnmed_db::post_voucher(&state.pool, company, &sale, "test")
        .await
        .unwrap();
    company
}

#[tokio::test]
async fn import_auto_match_manual_match_and_permissions() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let auditor_sub = format!("test|{}", Uuid::new_v4());
    let company = seed(&state, &accountant_sub, &auditor_sub).await;
    let accountant = idp.token(&accountant_sub, "Kari Bokfører");
    let auditor = idp.token(&auditor_sub, "Revy Sorsen");
    let camt = CAMT.replace("{REF}", &Uuid::new_v4().to_string());

    // A revisor cannot import (403 — company known via engagement).
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=1920"),
        &auditor,
        Some(camt.clone()),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // The accountant imports: 2 transactions, the 12 500 kr inflow
    // auto-matches the posted sale on the same date.
    let (status, body) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=1920"),
        &accountant,
        Some(camt.clone()),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["transactions"], 2);
    assert_eq!(body["auto_matched"], 1);

    // Re-import of the same statement id is rejected.
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=1920"),
        &accountant,
        Some(camt),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The revisor can read the reconciliation: the 150 kr gebyr is the
    // one unmatched bank transaction; the ledger has no entry for it yet.
    let (status, recon) = request(
        &state,
        "GET",
        &format!("/companies/{company}/bank/reconciliation?account=1920"),
        &auditor,
        None,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(recon["matched_count"], 1);
    assert_eq!(recon["ledger_balance_ore"], 12_500_00);
    assert_eq!(recon["statement_closing_ore"], 12_350_00);
    assert_eq!(recon["unmatched_bank"].as_array().unwrap().len(), 1);
    assert_eq!(recon["unmatched_bank"][0]["amount_ore"], -150_00);

    // Post the gebyr voucher (dated two days after the bank booking),
    // then match it manually.
    let fee = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: NaiveDate::from_ymd_opt(2026, 1, 29).unwrap(),
        description: "Bankgebyr".into(),
        reverses: None,
        entries: vec![
            EntryDraft {
                account_number: "1920".into(),
                amount: Ore(-150_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "3000".into(),
                amount: Ore(150_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
        ],
    };
    regnmed_db::post_voucher(&state.pool, company, &fee, "test")
        .await
        .unwrap();

    let (_, recon) = request(
        &state,
        "GET",
        &format!("/companies/{company}/bank/reconciliation?account=1920"),
        &accountant,
        None,
        false,
    )
    .await;
    let bank_tx_id = recon["unmatched_bank"][0]["bank_transaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    let entry_id = recon["unmatched_entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["amount_ore"] == -150_00)
        .unwrap()["entry_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/matches"),
        &accountant,
        Some(
            serde_json::json!({ "bank_transaction_id": bank_tx_id, "entry_id": entry_id })
                .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Fully reconciled: no unmatched bank transactions left.
    let (_, recon) = request(
        &state,
        "GET",
        &format!("/companies/{company}/bank/reconciliation?account=1920"),
        &accountant,
        None,
        false,
    )
    .await;
    assert_eq!(recon["matched_count"], 2);
    assert!(recon["unmatched_bank"].as_array().unwrap().is_empty());

    // Unmatch works, and a stranger sees nothing at all.
    let (status, _) = request(
        &state,
        "DELETE",
        &format!("/companies/{company}/bank/matches/{bank_tx_id}"),
        &accountant,
        None,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let stranger = idp.token(&format!("test|{}", Uuid::new_v4()), "Ukjent Person");
    let (status, _) = request(
        &state,
        "GET",
        &format!("/companies/{company}/bank/reconciliation?account=1920"),
        &stranger,
        None,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Tier 1b: a bank CSV export goes through the SAME import endpoint and
/// engine — auto-matching, idempotent re-import (content-hash ref) and
/// loud rejection of unknown layouts.
#[tokio::test]
async fn csv_export_imports_through_the_same_engine() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let auditor_sub = format!("test|{}", Uuid::new_v4());
    let company = seed(&state, &accountant_sub, &auditor_sub).await;
    let accountant = idp.token(&accountant_sub, "Kari Bokfører");

    // A DNB-style export: the 12 500 kr inflow matches the seeded sale.
    let csv = "Dato;Forklaring;Rentedato;Ut fra konto;Inn på konto\n\
               20.01.2026;Innbetaling faktura;20.01.2026;;12 500,00\n\
               27.01.2026;Gebyr;27.01.2026;150,00;\n";
    let (status, body) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=1920"),
        &accountant,
        Some(csv.to_string()),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["transactions"], 2);
    assert_eq!(body["auto_matched"], 1);

    // Same file again: the content-hash statement ref makes it a
    // duplicate, exactly like a camt.053 re-import.
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=1920"),
        &accountant,
        Some(csv.to_string()),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // An overlapping export (a different file, so a different ref): the fee
    // already here is skipped, a second fee the same day is not, and the new
    // day comes in.
    let overlap = "Dato;Forklaring;Rentedato;Ut fra konto;Inn på konto\n\
                   27.01.2026;Gebyr;27.01.2026;150,00;\n\
                   27.01.2026;Gebyr;27.01.2026;150,00;\n\
                   28.01.2026;Husleie;28.01.2026;9 000,00;\n";
    let (status, body) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=1920"),
        &accountant,
        Some(overlap.to_string()),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["transactions"], 2, "{body}");
    assert_eq!(body["skipped"], 1, "{body}");

    // The reconciliation view carries the CSV lines (no closing balance
    // in a CSV — the view treats it as absent, not zero).
    let (status, recon) = request(
        &state,
        "GET",
        &format!("/companies/{company}/bank/reconciliation?account=1920"),
        &accountant,
        None,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(recon["matched_count"], 1);
    let mut unmatched: Vec<i64> = recon["unmatched_bank"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["amount_ore"].as_i64().unwrap())
        .collect();
    unmatched.sort();
    assert_eq!(unmatched, vec![-9_000_00, -150_00, -150_00]);
    assert!(recon["statement_closing_ore"].is_null());

    // A spreadsheet without recognizable columns fails loudly.
    let (status, error) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=1920"),
        &accountant,
        Some("Kolonne A;Kolonne B\n1;2\n".to_string()),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        error["error"].as_str().unwrap().contains("kolonne"),
        "{error}"
    );
}

/// The bank line with no posting behind it (the 150 kr fee): suggestions
/// never offer a different amount, a manual match of unequal amounts is
/// refused, and the fee is posted and matched from the line itself in one
/// step — subject to the same attestering gate as a manual voucher.
#[tokio::test]
async fn a_bank_line_is_posted_from_the_statement_and_amounts_must_agree() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let auditor_sub = format!("test|{}", Uuid::new_v4());
    let company = seed(&state, &accountant_sub, &auditor_sub).await;
    regnmed_db::ensure_account(&state.pool, company, "7770", "Bank- og kortgebyrer")
        .await
        .unwrap();
    let accountant = idp.token(&accountant_sub, "Kari Bokfører");
    let auditor = idp.token(&auditor_sub, "Revy Sorsen");
    let camt = CAMT.replace("{REF}", &Uuid::new_v4().to_string());
    let base = format!("/companies/{company}/bank");
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/statements?account=1920"),
        &accountant,
        Some(camt),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, accounts) = request(
        &state,
        "GET",
        &format!("{base}/accounts"),
        &auditor,
        None,
        false,
    )
    .await;
    let bank = accounts["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["number"] == "1920")
        .unwrap()
        .clone();
    assert_eq!(bank["unmatched_bank"], 1);
    assert_eq!(bank["last_statement_to"], "2026-01-31");

    let (_, recon) = request(
        &state,
        "GET",
        &format!("{base}/reconciliation?account=1920"),
        &auditor,
        None,
        false,
    )
    .await;
    let fee = recon["unmatched_bank"][0].clone();
    assert_eq!(fee["amount_ore"], -150_00);
    assert!(
        fee["suggestions"].as_array().unwrap().is_empty(),
        "no -150 entry exists: {fee}"
    );
    assert_eq!(recon["statements"].as_array().unwrap().len(), 1);
    assert_eq!(recon["statements"][0]["closing_ore"], 12_350_00);
    assert_eq!(
        recon["ledger_at_statement_ore"], 12_500_00,
        "the sale, not yet the fee"
    );
    let fee_id = fee["bank_transaction_id"].as_str().unwrap().to_string();

    // Undo the auto-match of the sale, find its entry by searching for
    // the amount as typed, and try to pair it with the FEE: refused.
    let inflow_id = recon["recent_matches"][0]["bank_transaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = request(
        &state,
        "DELETE",
        &format!("{base}/matches/{inflow_id}"),
        &accountant,
        None,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, found) = request(
        &state,
        "GET",
        &format!("{base}/entries?account=1920&q=12%20500"),
        &auditor,
        None,
        false,
    )
    .await;
    // A typed % is a percent sign, not "match everything".
    let (_, wild) = request(
        &state,
        "GET",
        &format!("{base}/entries?account=1920&q=%25"),
        &auditor,
        None,
        false,
    )
    .await;
    assert!(wild["entries"].as_array().unwrap().is_empty(), "{wild}");
    let sale_entry = found["entries"][0]["entry_id"]
        .as_str()
        .unwrap()
        .to_string();
    let pair = |bank: &str| {
        serde_json::json!({ "bank_transaction_id": bank, "entry_id": sale_entry }).to_string()
    };
    let (status, body) = request(
        &state,
        "POST",
        &format!("{base}/matches"),
        &accountant,
        Some(pair(&fee_id)),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("ulike"), "{body}");
    // The equal amount is fine, and is what the suggestion offers.
    let (_, recon) = request(
        &state,
        "GET",
        &format!("{base}/reconciliation?account=1920"),
        &auditor,
        None,
        false,
    )
    .await;
    let inflow = recon["unmatched_bank"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["amount_ore"] == 12_500_00)
        .unwrap()
        .clone();
    assert_eq!(inflow["suggestions"][0]["entry_id"], sale_entry.as_str());
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/matches"),
        &accountant,
        Some(pair(&inflow_id)),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let post = format!("{base}/transactions/{fee_id}/post");
    let body = serde_json::json!({ "konto": "7770", "tekst": "Bankgebyr januar" }).to_string();
    let (status, _) = request(&state, "POST", &post, &auditor, Some(body.clone()), true).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a revisor reads, never posts"
    );

    // With attestering on (no limit), a voucher without a document is refused here too.
    regnmed_db::set_policy(&state.pool, company, true, None, None, None, "test")
        .await
        .unwrap();
    let (status, refused) =
        request(&state, "POST", &post, &accountant, Some(body.clone()), true).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(refused.to_string().contains("attester"), "{refused}");
    regnmed_db::set_policy(&state.pool, company, false, None, None, None, "test")
        .await
        .unwrap();

    let (status, posted) =
        request(&state, "POST", &post, &accountant, Some(body.clone()), true).await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    let (status, _) = request(&state, "POST", &post, &accountant, Some(body), true).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a matched line is not posted twice"
    );

    let (_, recon) = request(
        &state,
        "GET",
        &format!("{base}/reconciliation?account=1920"),
        &auditor,
        None,
        false,
    )
    .await;
    assert!(recon["unmatched_bank"].as_array().unwrap().is_empty());
    assert_eq!(recon["ledger_at_statement_ore"], 12_350_00);
    assert_eq!(
        recon["statement_closing_ore"], 12_350_00,
        "reconciled to the øre"
    );
    let matched = recon["recent_matches"].as_array().unwrap();
    assert!(
        matched
            .iter()
            .any(|m| m["voucher"] == posted["voucher"] && m["method"] == "manual"),
        "{recon}"
    );
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(report.vouchers_checked, 2, "the sale and the fee");
}

/// The wizards (#98): `/accounts` carries the kinds and the
/// aktiveringsgrense, a supplier carries the account it was last posted
/// on, and a bank line posted with a VAT code splits the VAT out at the
/// booking date's rate — refused when the code points the wrong way.
#[tokio::test]
async fn a_bank_line_posted_with_a_vat_code_splits_out_the_vat() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let auditor_sub = format!("test|{}", Uuid::new_v4());
    let company = seed(&state, &accountant_sub, &auditor_sub).await;
    let accountant = idp.token(&accountant_sub, "Kari Bokfører");
    let c = format!("/companies/{company}");

    let (_, chart) = request(
        &state,
        "GET",
        &format!("{c}/accounts"),
        &accountant,
        None,
        false,
    )
    .await;
    let wizard = &chart["veiviser"];
    assert_eq!(wizard["aktiveringsgrense_ore"], 3_000_000, "{wizard}");
    assert!(
        wizard["kjop"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["type"] == "it" && k["anleggskonto"] == "1280"),
        "{wizard}"
    );
    assert!(
        wizard["inntekt"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["vat_code"] == "3")
    );

    // A supplier's last cost account is offered as the suggestion.
    for (number, name) in [
        ("2400", "Leverandørgjeld"),
        ("6995", "Kontorrekvisita"),
        ("2710", "Inngående mva"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "2400", Some("leverandor"))
        .await
        .unwrap();
    let (party_id, party_no) =
        regnmed_db::create_party(&state.pool, company, "leverandor", "Papir AS", None, None)
            .await
            .unwrap();
    let line = |account: &str, ore: i64, party: Option<&str>| EntryDraft {
        account_number: account.into(),
        amount: Ore(ore),
        vat_code: None,
        description: None,
        party_no: party.map(str::to_string),
        department: None,
        project: None,
        currency: None,
    };
    let bought = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: NaiveDate::from_ymd_opt(2026, 1, 10).unwrap(),
        description: "Papir".into(),
        reverses: None,
        entries: vec![
            line("6995", 400_00, None),
            line("2400", -400_00, Some(&party_no)),
        ],
    };
    regnmed_db::post_voucher(&state.pool, company, &bought, "test")
        .await
        .unwrap();
    let (_, party) = request(
        &state,
        "GET",
        &format!("{c}/parties/{party_id}"),
        &accountant,
        None,
        false,
    )
    .await;
    assert_eq!(party["siste_konto"], "6995", "{party}");

    let camt = CAMT.replace("{REF}", &Uuid::new_v4().to_string());
    let (status, _) = request(
        &state,
        "POST",
        &format!("{c}/bank/statements?account=1920"),
        &accountant,
        Some(camt),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, recon) = request(
        &state,
        "GET",
        &format!("{c}/bank/reconciliation?account=1920"),
        &accountant,
        None,
        false,
    )
    .await;
    let fee_id = recon["unmatched_bank"][0]["bank_transaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    let post = format!("{c}/bank/transactions/{fee_id}/post");
    let body = |code: &str| {
        serde_json::json!({ "konto": "6995", "tekst": "Blekk", "vat_code": code }).to_string()
    };
    let (status, wrong) = request(&state, "POST", &post, &accountant, Some(body("3")), true).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "output VAT on money out: {wrong}"
    );
    assert!(wrong.to_string().contains("retningen"), "{wrong}");

    let (status, posted) = request(&state, "POST", &post, &accountant, Some(body("1")), true).await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    let lines: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "select a.number, e.amount_ore, e.vat_code from entry e
         join account a on a.id = e.account_id join voucher v on v.id = e.voucher_id
         where v.company_id = $1 and v.description = 'Blekk' order by a.number",
    )
    .bind(company)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        lines,
        vec![
            ("1920".into(), -150_00, None),
            ("2710".into(), 30_00, None),
            ("6995".into(), 120_00, Some("1".into())),
        ]
    );
}

/// A customer's payment carrying the invoice's KID is settled from the bank
/// line in one step (#419 F13): the line offers that invoice and nothing
/// guessed, one call posts the payment, closes the receivable and
/// reconciles the line, and a second call, money out, and a revisor are
/// all refused.
#[tokio::test]
async fn a_payment_with_a_kid_settles_its_invoice_from_the_bank_line() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let auditor_sub = format!("test|{}", Uuid::new_v4());
    let company = seed(&state, &accountant_sub, &auditor_sub).await;
    regnmed_db::ensure_account(&state.pool, company, "1500", "Kundefordringer")
        .await
        .unwrap();
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, party_no) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunde & Co AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let accountant = idp.token(&accountant_sub, "Kari Bokfører");
    let auditor = idp.token(&auditor_sub, "Revy Sorsen");

    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &accountant,
        Some(
            serde_json::json!({
                "party_no": party_no,
                "invoice_date": "2026-02-01",
                "due_date": "2026-02-15",
                "lines": [{
                    "description": "Konsulentbistand",
                    "quantity_milli": 1000,
                    "unit_price_ore": 4_000_00,
                    "vat_code": "3",
                }],
            })
            .to_string(),
        ),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    let invoice_id = issued["invoice_id"].as_str().unwrap().to_string();
    let kid = issued["kid"].as_str().unwrap().to_string();

    // The customer pays 5 000 kr with the KID; the same KID on money out
    // (a refund, a mistake) is not a payment of the invoice.
    let csv = format!(
        "Dato;Forklaring;KID;Ut fra konto;Inn på konto\n\
         10.02.2026;Innbetaling;{kid};;5 000,00\n\
         11.02.2026;Feilført;{kid};5 000,00;\n"
    );
    let base = format!("/companies/{company}/bank");
    let (status, body) = request(
        &state,
        "POST",
        &format!("{base}/statements?account=1920"),
        &accountant,
        Some(csv),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (_, recon) = request(
        &state,
        "GET",
        &format!("{base}/reconciliation?account=1920"),
        &accountant,
        None,
        false,
    )
    .await;
    let lines = recon["unmatched_bank"].as_array().unwrap();
    let line = |amount: i64| {
        lines
            .iter()
            .find(|l| l["amount_ore"] == amount)
            .unwrap_or_else(|| panic!("{recon}"))
    };
    let inflow = line(5_000_00);
    assert_eq!(inflow["invoice"]["invoice_id"], invoice_id.as_str());
    assert_eq!(inflow["invoice"]["customer"], "Kunde & Co AS");
    assert_eq!(inflow["invoice"]["remaining_ore"], 5_000_00);
    let outflow = line(-5_000_00);
    assert!(outflow["invoice"].is_null(), "{outflow}");
    let settle = |line: &serde_json::Value| {
        format!(
            "{base}/transactions/{}/settle-invoice",
            line["bank_transaction_id"].as_str().unwrap()
        )
    };
    let body = serde_json::json!({ "invoice_id": invoice_id }).to_string();

    let (status, _) = request(
        &state,
        "POST",
        &settle(inflow),
        &auditor,
        Some(body.clone()),
        true,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a revisor reads, never posts"
    );
    let (status, refused) = request(
        &state,
        "POST",
        &settle(outflow),
        &accountant,
        Some(body.clone()),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(refused.to_string().contains("utbetaling"), "{refused}");

    let (status, posted) = request(
        &state,
        "POST",
        &settle(inflow),
        &accountant,
        Some(body.clone()),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    let (status, twice) = request(
        &state,
        "POST",
        &settle(inflow),
        &accountant,
        Some(body),
        true,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a settled line is not settled twice"
    );
    // The line's own guard, not the invoice's overpayment check.
    assert!(twice.to_string().contains("allerede koblet"), "{twice}");

    // The invoice is paid, on the bank's date, by the voucher that was posted.
    let (_, detail) = request(
        &state,
        "GET",
        &format!("/companies/{company}/invoices/{invoice_id}"),
        &accountant,
        None,
        false,
    )
    .await;
    assert_eq!(detail["remaining_ore"], 0, "{detail}");
    let settlements = detail["settlements"].as_array().unwrap();
    assert_eq!(settlements.len(), 1);
    assert_eq!(settlements[0]["voucher_id"], posted["voucher_id"]);
    assert_eq!(settlements[0]["date"], "2026-02-10");

    // The bank line is reconciled against that voucher; only money out is left.
    let (_, recon) = request(
        &state,
        "GET",
        &format!("{base}/reconciliation?account=1920"),
        &accountant,
        None,
        false,
    )
    .await;
    let left: Vec<i64> = recon["unmatched_bank"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["amount_ore"].as_i64().unwrap())
        .collect();
    assert_eq!(left, vec![-5_000_00], "{recon}");
    assert!(
        recon["recent_matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["voucher"] == posted["voucher"] && m["method"] == "manual"),
        "{recon}"
    );
    regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
}

/// A payout arrives as one sum: the sales less the provider's fee. The bank
/// line is split over both, each with its own VAT, and refused when the
/// parts do not add up to what the bank says.
#[tokio::test]
async fn a_payout_is_split_into_the_sale_and_the_fee() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let auditor_sub = format!("test|{}", Uuid::new_v4());
    let company = seed(&state, &accountant_sub, &auditor_sub).await;
    let accountant = idp.token(&accountant_sub, "Kari Bokfører");
    for (number, name) in [
        ("2700", "Utgående mva"),
        ("2710", "Inngående mva"),
        ("3000", "Salgsinntekt"),
        ("7700", "Andre kostnader"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let camt = CAMT
        .replace("{REF}", &Uuid::new_v4().to_string())
        .replace("12500.00", "970.00")
        .replace("Innbetaling faktura", "Vipps utbetaling");
    let bank = format!("/companies/{company}/bank");
    let (status, imported) = request(
        &state,
        "POST",
        &format!("{bank}/statements?account=1920"),
        &accountant,
        Some(camt),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    let recon = format!("{bank}/reconciliation?account=1920");
    let (_, before) = request(&state, "GET", &recon, &accountant, None, false).await;
    let payout = before["unmatched_bank"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["amount_ore"] == 970_00)
        .unwrap()["bank_transaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    // The provider's own report gives the two amounts.
    let report = "Type,Beløp,Valuta,Utbetalingsnummer,MSN/Vippsnummer,Bokføringsdato\n\
         Belastning,1000.00,NOK,,1,2026-01-19\n\
         Gebyrer fratrukket,-30.00,NOK,,1,2026-01-19\n\
         Utbetaling planlagt,-970.00,NOK,2000001,1,2026-01-19\n";
    let read = format!("{bank}/transactions/{payout}/payout-report");
    let send = |uri: String, bearer: String, file: String| {
        let state = state.clone();
        async move { request(&state, "POST", &uri, &bearer, Some(file), false).await }
    };
    let (status, found) = send(read.clone(), accountant.clone(), report.into()).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(
        (&found["sales_ore"], &found["fees_ore"], &found["from"]),
        (&1_000_00.into(), &(-30_00).into(), &"2026-01-19".into())
    );
    assert_eq!(found["periods"][0]["to"], "2026-01-19", "{found}");
    let short = report.replace("970.00", "960.00");
    let (status, refused) = send(read.clone(), accountant.clone(), short).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let auditor = idp.token(&auditor_sub, "Revy Sorsen");
    let (status, _) = send(read.clone(), auditor, report.into()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let unknown = read.replace(&payout, &Uuid::new_v4().to_string());
    let (status, _) = send(unknown, accountant.clone(), report.into()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let post = format!("{bank}/transactions/{payout}/post");
    let split = |sale: i64, fee: i64, fee_code: Option<&str>| {
        serde_json::json!({ "tekst": "Vipps uke 4", "linjer": [
            { "konto": "3000", "belop_ore": sale, "vat_code": "3" },
            { "konto": "7700", "belop_ore": fee, "vat_code": fee_code },
        ]})
    };
    let mut both = split(1_000_00, -30_00, None);
    both["konto"] = "3000".into();
    for (body, why) in [
        (split(1_000_00, -20_00, None), "banklinjen er"),
        (split(970_00, 0, None), "beløp"),
        // Output VAT is for money in; the fee went out.
        (split(1_000_00, -30_00, Some("3")), "retningen"),
        (both, "ikke begge"),
    ] {
        let (status, refused) = request(
            &state,
            "POST",
            &post,
            &accountant,
            Some(body.to_string()),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(refused.to_string().contains(why), "{refused}");
    }

    let body = split(1_000_00, -30_00, None).to_string();
    let (status, posted) =
        request(&state, "POST", &post, &accountant, Some(body.clone()), true).await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    // The report documents the sale, so it goes on the voucher.
    let attach = format!(
        "/companies/{company}/vouchers/{}/attachments?filename=vipps.csv",
        posted["voucher_id"].as_str().unwrap()
    );
    let (status, attached) = send(attach, accountant.clone(), report.into()).await;
    assert_eq!(status, StatusCode::OK, "{attached}");
    let lines: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "select a.number, e.amount_ore, e.vat_code from entry e
         join account a on a.id = e.account_id join voucher v on v.id = e.voucher_id
         where v.company_id = $1 and v.description = 'Vipps uke 4' order by a.number",
    )
    .bind(company)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        lines,
        vec![
            ("1920".into(), 970_00, None),
            ("2700".into(), -200_00, None),
            ("3000".into(), -800_00, Some("3".into())),
            ("7700".into(), 30_00, None),
        ]
    );
    let (_, after) = request(&state, "GET", &recon, &accountant, None, false).await;
    assert!(
        !after["unmatched_bank"].to_string().contains(&payout),
        "{after}"
    );
    let (status, _) = request(&state, "POST", &post, &accountant, Some(body), true).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "already posted");
}

/// December's sales paid out in January belong to December: their own
/// voucher that day, against 1570 until the bank line closes it. January's
/// part of the same payout follows the money.
#[tokio::test]
async fn sales_paid_out_after_new_year_are_posted_on_their_own_day() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let company = seed(&state, &accountant_sub, &format!("test|{}", Uuid::new_v4())).await;
    let accountant = idp.token(&accountant_sub, "Kari Bokfører");
    for (number, name) in [
        ("2700", "Utgående mva"),
        ("3000", "Salgsinntekt"),
        ("7700", "Andre kostnader"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let camt = CAMT
        .replace("{REF}", &Uuid::new_v4().to_string())
        .replace("12500.00", "920.00");
    let bank = format!("/companies/{company}/bank");
    let statements = format!("{bank}/statements?account=1920");
    let (status, imported) =
        request(&state, "POST", &statements, &accountant, Some(camt), false).await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    let recon = format!("{bank}/reconciliation?account=1920");
    let (_, before) = request(&state, "GET", &recon, &accountant, None, false).await;
    let payout = before["unmatched_bank"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["amount_ore"] == 920_00)
        .unwrap()["bank_transaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    let post = format!("{bank}/transactions/{payout}/post");
    // Returns after Christmas: January is refunds only.
    let body = |december: &str| {
        serde_json::json!({ "tekst": "Vipps uke 1", "linjer": [
            { "konto": "3000", "belop_ore": 1_000_00, "vat_code": "3", "dato": december },
            { "konto": "7700", "belop_ore": -30_00, "dato": december },
            { "konto": "3000", "belop_ore": -50_00, "vat_code": "3" },
        ]})
        .to_string()
    };
    let send = |body: String| {
        let (state, post, token) = (state.clone(), post.clone(), accountant.clone());
        async move { request(&state, "POST", &post, &token, Some(body), true).await }
    };
    let (status, refused) = send(body("2026-01-21")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().contains("etter at pengene"),
        "{refused}"
    );

    // A locked December refuses the whole payout, not half of it.
    let lock = |to: &str| {
        let (pool, to) = (state.pool.clone(), to.parse().unwrap());
        async move { regnmed_db::set_period_lock(&pool, company, to, "test", true).await }
    };
    let vouchers = || async {
        sqlx::query_scalar::<_, i64>("select count(*) from voucher where company_id = $1")
            .bind(company)
            .fetch_one(&state.pool)
            .await
            .unwrap()
    };
    let before = vouchers().await;
    lock("2025-12-31").await.unwrap();
    let (status, refused) = send(body("2025-12-31")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused.to_string().contains("er låst"), "{refused}");
    assert_eq!(vouchers().await, before);
    lock("2025-11-30").await.unwrap();

    let (status, posted) = send(body("2025-12-31")).await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    assert!(
        posted["earlier"][0]["voucher"]
            .as_str()
            .unwrap()
            .starts_with("2025-"),
        "{posted}"
    );
    let lines: Vec<(String, String, i64)> = sqlx::query_as(
        "select v.voucher_date::text, a.number, e.amount_ore from entry e
         join account a on a.id = e.account_id join voucher v on v.id = e.voucher_id
         where v.company_id = $1 and v.description = 'Vipps uke 1'
         order by v.voucher_date, a.number",
    )
    .bind(company)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    let line = |day: &str, account: &str, ore| (day.to_string(), account.to_string(), ore);
    assert_eq!(
        lines,
        [
            line("2025-12-31", "1570", 970_00),
            line("2025-12-31", "2700", -200_00),
            line("2025-12-31", "3000", -800_00),
            line("2025-12-31", "7700", 30_00),
            line("2026-01-20", "1570", -970_00),
            line("2026-01-20", "1920", 920_00),
            line("2026-01-20", "2700", 10_00),
            line("2026-01-20", "3000", 40_00),
        ]
    );
    let (_, after) = request(&state, "GET", &recon, &accountant, None, false).await;
    assert!(
        !after["unmatched_bank"].to_string().contains(&payout),
        "{after}"
    );
}

/// One payment for two invoices, less the provider's fee: one voucher, both
/// receivables closed by it, and the bank line reconciled.
#[tokio::test]
async fn one_bank_line_pays_several_invoices() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let accountant_sub = format!("test|{}", Uuid::new_v4());
    let auditor_sub = format!("test|{}", Uuid::new_v4());
    let company = seed(&state, &accountant_sub, &auditor_sub).await;
    let accountant = idp.token(&accountant_sub, "Kari Bokfører");
    regnmed_db::ensure_account(&state.pool, company, "1500", "Kundefordringer")
        .await
        .unwrap();
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    regnmed_db::ensure_account(&state.pool, company, "7700", "Andre kostnader")
        .await
        .unwrap();
    let mut invoices = Vec::new();
    for (customer, price) in [("Første AS", 1_000_00), ("Andre AS", 2_000_00)] {
        let (_, party_no) =
            regnmed_db::create_party(&state.pool, company, "kunde", customer, None, None)
                .await
                .unwrap();
        give_parties_address(&state.pool, company).await;
        let body = serde_json::json!({
            "party_no": party_no, "invoice_date": "2026-01-02", "due_date": "2026-01-16",
            "lines": [{ "description": "Arbeid", "quantity_milli": 1000,
                        "unit_price_ore": price, "vat_code": "3" }],
        });
        let (status, issued) = request(
            &state,
            "POST",
            &format!("/companies/{company}/invoices"),
            &accountant,
            Some(body.to_string()),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{issued}");
        invoices.push(issued["invoice_id"].as_str().unwrap().to_string());
    }
    // 1 250 + 2 500, less a fee of 50.
    let camt = CAMT
        .replace("{REF}", &Uuid::new_v4().to_string())
        .replace("12500.00", "3700.00");
    let bank = format!("/companies/{company}/bank");
    let (status, imported) = request(
        &state,
        "POST",
        &format!("{bank}/statements?account=1920"),
        &accountant,
        Some(camt),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    let recon = format!("{bank}/reconciliation?account=1920");
    let (_, before) = request(&state, "GET", &recon, &accountant, None, false).await;
    let payment = before["unmatched_bank"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["amount_ore"] == 3_700_00)
        .unwrap()["bank_transaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    let post = format!("{bank}/transactions/{payment}/post");
    let body = |first: serde_json::Value, second: serde_json::Value, fee: i64| {
        serde_json::json!({ "linjer": [
            first, second, { "konto": "7700", "belop_ore": fee },
        ]})
        .to_string()
    };
    let pays =
        |invoice: &str, ore: i64| serde_json::json!({ "invoice_id": invoice, "belop_ore": ore });
    let (a, b) = (invoices[0].as_str(), invoices[1].as_str());
    let mut with_vat = pays(b, 2_500_00);
    with_vat["vat_code"] = "3".into();
    let mut with_account = pays(b, 2_500_00);
    with_account["konto"] = "1500".into();
    for (body, why) in [
        (
            body(pays(a, 1_300_00), pays(b, 2_500_00), -100_00),
            "utestående",
        ),
        (
            body(pays(a, 700_00), pays(a, 700_00), 2_300_00),
            "flere linjer",
        ),
        (
            body(pays(a, 3_800_00), pays(b, -50_00), -50_00),
            "utestående",
        ),
        (
            body(pays(a, 1_250_00), pays(b, -50_00), 2_500_00),
            "større enn null",
        ),
        (body(pays(a, 1_250_00), with_vat, -50_00), "mva-kode"),
        (body(pays(a, 1_250_00), with_account, -50_00), "ikke begge"),
        (
            body(
                pays(a, 1_250_00),
                pays(&Uuid::new_v4().to_string(), 2_500_00),
                -50_00,
            ),
            "finnes ikke",
        ),
    ] {
        let (status, refused) = request(&state, "POST", &post, &accountant, Some(body), true).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(refused.to_string().contains(why), "{why}: {refused}");
    }

    let (status, posted) = request(
        &state,
        "POST",
        &post,
        &accountant,
        Some(body(pays(a, 1_250_00), pays(b, 2_400_00), 50_00)),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    // The first is paid, the second in part, both by the same voucher.
    for (invoice, paid, left) in [(a, 1_250_00, 0), (b, 2_400_00, 100_00)] {
        let (_, detail) = request(
            &state,
            "GET",
            &format!("/companies/{company}/invoices/{invoice}"),
            &accountant,
            None,
            false,
        )
        .await;
        assert_eq!(detail["remaining_ore"], left, "{detail}");
        let settlements = detail["settlements"].as_array().unwrap();
        assert_eq!(settlements.len(), 1, "{detail}");
        assert_eq!(settlements[0]["amount_ore"], paid);
        assert_eq!(settlements[0]["voucher"], posted["voucher"]);
    }
    let (_, after) = request(&state, "GET", &recon, &accountant, None, false).await;
    assert!(
        !after["unmatched_bank"].to_string().contains(&payment),
        "{after}"
    );
    regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
}
