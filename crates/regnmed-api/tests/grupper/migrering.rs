//! Migration import, file tier (#19): the contact list from the old
//! system becomes parties (idempotently), open items become ONE bilag
//! with one party line each, the reskontro balance equals the sum of the
//! items because they are the same rows, and an account that already has
//! a balance is refused with the figure in the error message.
//! Requires DATABASE_URL (skips otherwise).

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn post_csv(
    state: &AppState,
    uri: &str,
    bearer: &str,
    csv: &str,
) -> (StatusCode, serde_json::Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "text/csv")
                .body(Body::from(csv.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

async fn get_json(state: &AppState, uri: &str, bearer: &str) -> (StatusCode, serde_json::Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

async fn balance(state: &AppState, company: Uuid, account: &str) -> i64 {
    sqlx::query_scalar(
        "select coalesce(sum(e.amount_ore), 0)::bigint
         from entry e join account a on a.id = e.account_id
         where a.company_id = $1 and a.number = $2",
    )
    .bind(company)
    .bind(account)
    .fetch_one(&state.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn contacts_and_open_items_from_an_old_system() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Mia Migrering"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Flytter AS")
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
        ("2400", "Leverandørgjeld"),
        ("2050", "Annen egenkapital"),
        ("1920", "Bank"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let token = idp.token(&sub, "Mia Migrering");
    let base = format!("/companies/{company}");

    // ---- Kontakter: Tripletex-aktig eksport ----
    let customers = "Kundenr;Navn;Organisasjonsnummer;E-post;Adresse;Kontonummer\n\
                  10001;Hansen AS;915933149;post@hansen.no;Storgata 1, 0155 Oslo;8601.11.17947\n\
                  10002;Lille Bakeri;;bakeri@example.no;;\n";
    let (status, body) = post_csv(
        &state,
        &format!("{base}/import/contacts?kind=kunde"),
        &token,
        customers,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["opprettet"], 2);
    assert_eq!(body["oppdatert"], 0);

    // The customer number comes along — continuity the regnskapsfører sees.
    let (_, parties) = get_json(&state, &format!("{base}/parties?kind=kunde"), &token).await;
    let hansen = parties["parties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Hansen AS")
        .unwrap();
    assert_eq!(hansen["party_no"], "10001");
    assert_eq!(hansen["orgnr"], "915933149");
    assert_eq!(hansen["email"], "post@hansen.no");
    assert_eq!(hansen["bank_account"], "86011117947", "MOD11-validert");

    // Idempotent: the same file again updates, it does not create anew.
    let (_, body) = post_csv(
        &state,
        &format!("{base}/import/contacts?kind=kunde"),
        &token,
        customers,
    )
    .await;
    assert_eq!(body["opprettet"], 0);
    assert_eq!(body["oppdatert"], 2);

    // ---- Open items: preview before anything is posted ----
    // The file has both Beløp and Restbeløp — the remainder must win.
    let open_items_csv = "Kundenr;Navn;Fakturanr;Fakturadato;Forfallsdato;Beløp;Restbeløp;KID\n\
                10001;Hansen AS;F-100;15.01.2026;29.01.2026;12 500,00;12 500,00;1234567897\n\
                10002;Lille Bakeri;F-101;20.01.2026;03.02.2026;5 000,00;2 000,00;\n\
                10003;Nykommer AS;F-102;22.01.2026;05.02.2026;1 000,00;1 000,00;\n";
    let (status, preview) = post_csv(
        &state,
        &format!("{base}/import/open-items?kind=kunde&preview=true"),
        &token,
        open_items_csv,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["antall"], 3);
    assert_eq!(preview["sum_ore"], 15_500_00, "12 500 + 2 000 + 1 000");
    // The rows come back as read, so the user checks the file before posting.
    assert_eq!(preview["rader"].as_array().unwrap().len(), 3);
    assert_eq!(
        preview["rader"][1]["belop_ore"], 2_000_00,
        "the remainder, not the invoice amount"
    );
    assert_eq!(preview["rader"][2]["navn"], "Nykommer AS");
    assert_eq!(preview["konto_saldo_ore"], 0);
    assert_eq!(preview["kan_importeres"], true);
    assert_eq!(
        preview["nye_parter"].as_array().unwrap(),
        &vec![serde_json::json!("Nykommer AS")],
        "bare den ukjente parten"
    );
    assert_eq!(
        balance(&state, company, "1500").await,
        0,
        "intet bokført ennå"
    );

    // ---- Åpne poster: import ----
    let (status, body) = post_csv(
        &state,
        &format!("{base}/import/open-items?kind=kunde&dato=2026-01-01"),
        &token,
        open_items_csv,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["antall"], 3);
    assert_eq!(body["sum_ore"], 15_500_00);
    assert_eq!(body["opprettede_parter"], 1);

    // The reskontro IS the hovedbok here: the balance is the sum of the
    // items because they are the same rows.
    assert_eq!(balance(&state, company, "1500").await, 15_500_00);
    assert_eq!(balance(&state, company, "2050").await, -15_500_00);

    // Each item stands open on its party, with the invoice number in the text.
    let (_, parties) = get_json(&state, &format!("{base}/parties?kind=kunde"), &token).await;
    let hansen_id = parties["parties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Hansen AS")
        .unwrap()["party_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, items) =
        get_json(&state, &format!("{base}/parties/{hansen_id}/items"), &token).await;
    assert_eq!(status, StatusCode::OK, "{items}");
    let open: Vec<_> = items["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["remaining_ore"] != 0)
        .collect();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["remaining_ore"], 12_500_00);
    assert!(
        open[0]["description"]
            .as_str()
            .unwrap_or_default()
            .contains("F-100"),
        "fakturanummeret følger posten: {}",
        open[0]["description"]
    );

    // The preview tells the portal the reskontro is already in place:
    // every øre on 1500 sits on a party.
    let (status, preview) = post_csv(
        &state,
        &format!("{base}/import/open-items?kind=kunde&preview=true"),
        &token,
        open_items_csv,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["kan_importeres"], false);
    assert_eq!(preview["konto_saldo_ore"], 15_500_00);
    assert_eq!(preview["parter_saldo_ore"], 15_500_00);

    // ---- An account with a balance is refused, with the figure in the message ----
    let (status, body) = post_csv(
        &state,
        &format!("{base}/import/open-items?kind=kunde"),
        &token,
        open_items_csv,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let error = body["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("1550000"),
        "saldoen står i meldingen: {error}"
    );
    assert!(error.contains("ERSTATTER"), "{error}");

    // ---- Supplier items land on the credit side ----
    let suppliers = "Leverandørnr;Navn;Bilagsnr;Dato;Forfall;KID;Saldo\n\
                        20001;Grossisten AS;I-77;2026-02-01;2026-03-03;1234567897;4 500,00\n\
                        20001;Grossisten AS;I-78;2026-02-05;;1234567890;500,00\n";
    let (status, body) = post_csv(
        &state,
        &format!("{base}/import/contacts?kind=leverandor"),
        &token,
        "Leverandørnr;Navn\n20001;Grossisten AS\n",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = post_csv(
        &state,
        &format!("{base}/import/open-items?kind=leverandor&dato=2026-02-01"),
        &token,
        suppliers,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        balance(&state, company, "2400").await,
        -5_000_00,
        "leverandørgjeld er kredit"
    );
    // Due date and a valid KID are kept as payable terms, so the payment
    // list pays by them; a bad KID is named and left in the text only.
    assert!(
        body["warnings"].to_string().contains("1234567890"),
        "{body}"
    );
    let (_, payable) = get_json(&state, &format!("{base}/payments/payable"), &token).await;
    let items = payable["items"].as_array().unwrap();
    let first = items.iter().find(|i| i["belop_ore"] == 4_500_00).unwrap();
    assert_eq!(first["due_date"], "2026-03-03", "{payable}");
    assert_eq!(first["kid"], "1234567897");
    let second = items.iter().find(|i| i["belop_ore"] == 500_00).unwrap();
    assert!(
        second["due_date"].is_null() && second["kid"].is_null(),
        "{second}"
    );

    // ---- A file we do not understand fails loudly with the columns ----
    let (status, body) = post_csv(
        &state,
        &format!("{base}/import/open-items?kind=kunde"),
        &token,
        "Kolonne A;Kolonne B\n1;2\n",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let error = body["error"].as_str().unwrap_or_default();
    assert!(error.contains("kolonne a"), "viser hva vi leste: {error}");
}

#[tokio::test]
async fn a_product_register_from_an_old_system() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Varer AS")
        .await
        .unwrap();
    let mut tokens = Vec::new();
    for access in ["admin", "bokforing"] {
        let sub = format!("test|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Vera Vare"), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, access)
            .await
            .unwrap();
        tokens.push(idp.token(&sub, "Vera Vare"));
    }
    let (admin, bookkeeper) = (&tokens[0], &tokens[1]);
    let uri = format!("/companies/{company}/import/products");
    let products = format!("/companies/{company}/products");

    let file = "Varenr;Varenavn;Pris eks. mva;Pris inkl. mva;Mva-kode;Konto;Lagervare\n\
                10;Kaffe;100,00;115,00;31;3010;ja\n\
                11;Kurs;500,00;500,00;;;\n\
                12;Feil konto;10,00;12,50;3;4000;\n\
                13;Uten pris;;;3;;\n";
    let (status, _) = post_csv(&state, &uri, bookkeeper, file).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "migration is for an admin");

    let (status, body) = post_csv(&state, &uri, admin, file).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["opprettet"], 2, "{body}");
    let warnings = body["warnings"].to_string();
    assert!(warnings.contains("linje 5: 13 Uten pris"), "{warnings}");
    assert!(
        warnings.contains("linje 4: 12 Feil konto ble ikke lagret"),
        "{warnings}"
    );
    assert!(
        warnings.contains("1 nye produkter har ingen mva-kode"),
        "{warnings}"
    );

    // A new price list: known numbers are updated, and what the file does
    // not say (VAT code, account, stocked) stays as it was.
    let (_, body) = post_csv(
        &state,
        &uri,
        admin,
        "Varenr;Varenavn;Pris\n10;Kaffe, mørk;110,00\n",
    )
    .await;
    assert_eq!(
        (&body["opprettet"], &body["oppdatert"]),
        (&0.into(), &1.into())
    );
    assert_eq!(body["warnings"], serde_json::json!([]));
    let (_, list) = get_json(&state, &products, admin).await;
    assert_eq!(
        list["products"][0],
        serde_json::json!({
            "nummer": "10", "navn": "Kaffe, mørk", "salgspris_ore": 110_00,
            "vat_code": "31", "konto": "3010", "aktiv": true, "lagerfort": true,
        })
    );
    assert_eq!(list["products"].as_array().unwrap().len(), 2);

    let (status, body) = post_csv(&state, &uri, admin, "Kolonne A;Kolonne B\n1;2\n").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("kolonne a"));
}
