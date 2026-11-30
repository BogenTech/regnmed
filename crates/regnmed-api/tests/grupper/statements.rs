//! Statutory specifications over the web API: the trial balance carries
//! inngående/utgående across a period boundary, kontospesifikasjon has
//! running saldo and dokumentasjonshenvisning, bokføringsspesifikasjon
//! lists vouchers in posting order, and resultat/balanse balance to the
//! øre. Requires DATABASE_URL (skips otherwise).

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

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn entry(account: &str, ore: i64) -> EntryDraft {
    EntryDraft {
        account_number: account.into(),
        amount: Ore(ore),
        vat_code: None,
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    }
}

async fn post(pool: &sqlx::PgPool, company: Uuid, day: NaiveDate, text: &str, e: Vec<EntryDraft>) {
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: day,
        description: text.into(),
        reverses: None,
        entries: e,
    };
    regnmed_db::post_voucher(pool, company, &draft, "test")
        .await
        .unwrap();
}

async fn get(state: &AppState, uri: &str, bearer: &str) -> (StatusCode, serde_json::Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("GET")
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

async fn get_text(state: &AppState, uri: &str, bearer: &str) -> (StatusCode, String, String) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        content_type,
        String::from_utf8(bytes.to_vec()).unwrap(),
    )
}

fn account<'a>(report: &'a serde_json::Value, number: &str) -> &'a serde_json::Value {
    report["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["number"] == number)
        .unwrap_or_else(|| panic!("account {number} in report"))
}

#[tokio::test]
async fn statutory_reports_reconcile_to_the_ore() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Rita Rapport"), None)
        .await
        .unwrap();
    let stranger_sub = format!("test|{}", Uuid::new_v4());
    regnmed_db::ensure_person(&state.pool, &stranger_sub, Some("Fremmed"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Rapport AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "les")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1920", "Bank"),
        ("2000", "Aksjekapital"),
        ("3000", "Salgsinntekt"),
        ("4300", "Varekjøp"),
        ("7770", "Bankgebyr"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let token = idp.token(&sub, "Rita Rapport");

    // 2025: stiftelse. 2026: ett salg, ett varekjøp, ett gebyr.
    post(
        &state.pool,
        company,
        date(2025, 12, 1),
        "Stiftelse",
        vec![entry("1920", 100_000_00), entry("2000", -100_000_00)],
    )
    .await;
    post(
        &state.pool,
        company,
        date(2026, 2, 10),
        "Salg",
        vec![entry("1920", 10_000_00), entry("3000", -10_000_00)],
    )
    .await;
    post(
        &state.pool,
        company,
        date(2026, 3, 5),
        "Varekjøp",
        vec![entry("4300", 8_000_00), entry("1920", -8_000_00)],
    )
    .await;
    post(
        &state.pool,
        company,
        date(2026, 3, 6),
        "Gebyr",
        vec![entry("7770", 150_00), entry("1920", -150_00)],
    )
    .await;

    // Saldobalanse 2026: bank carries inngående from 2025 and splits
    // period movement into debet/kredit.
    let base = format!("/companies/{company}/reports");
    let (status, sb) = get(
        &state,
        &format!("{base}/saldobalanse?from=2026-01-01&to=2026-12-31"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sb}");
    let bank = account(&sb, "1920");
    assert_eq!(bank["inngaende_ore"], 100_000_00);
    assert_eq!(bank["debet_ore"], 10_000_00);
    assert_eq!(bank["kredit_ore"], -8_150_00);
    assert_eq!(bank["utgaende_ore"], 101_850_00);
    // Aksjekapital: no 2026 movement, but the balance must still appear.
    assert_eq!(account(&sb, "2000")["utgaende_ore"], -100_000_00);

    // Kontospesifikasjon for bank: running saldo seeded from inngående,
    // with the bilagshenvisning the forskrift requires.
    let (status, ks) = get(
        &state,
        &format!("{base}/kontospesifikasjon?from=2026-01-01&to=2026-12-31&account=1920"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let posts = ks["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 3);
    assert_eq!(posts[0]["bilag"], "GL-2026-1");
    assert_eq!(posts[0]["saldo_ore"], 110_000_00);
    assert_eq!(posts[1]["saldo_ore"], 102_000_00);
    assert_eq!(posts[2]["saldo_ore"], 101_850_00);

    // Bokføringsspesifikasjon: all three 2026 vouchers in posting order,
    // every voucher balancing to zero.
    let (_, bs) = get(
        &state,
        &format!("{base}/bokforingsspesifikasjon?from=2026-01-01&to=2026-12-31"),
        &token,
    )
    .await;
    let vouchers = bs["vouchers"].as_array().unwrap();
    assert_eq!(vouchers.len(), 3);
    assert_eq!(vouchers[0]["description"], "Salg");
    for voucher in vouchers {
        let sum: i64 = voucher["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["amount_ore"].as_i64().unwrap())
            .sum();
        assert_eq!(sum, 0, "voucher {} balances", voucher["bilag"]);
    }

    // Paging (the portal's view): a page is a slice of the whole period,
    // so the running saldo on page two is the one the full list has, and
    // the total says how many there are.
    let (_, page) = get(
        &state,
        &format!(
            "{base}/kontospesifikasjon?from=2026-01-01&to=2026-12-31&account=1920&limit=1&offset=1"
        ),
        &token,
    )
    .await;
    assert_eq!(page["total"], 3);
    assert_eq!(page["posts"].as_array().unwrap().len(), 1);
    assert_eq!(page["posts"][0]["saldo_ore"], 102_000_00);
    let (_, page) = get(
        &state,
        &format!("{base}/bokforingsspesifikasjon?from=2026-01-01&to=2026-12-31&limit=2&offset=2"),
        &token,
    )
    .await;
    assert_eq!(page["total"], 3);
    assert_eq!(page["vouchers"].as_array().unwrap().len(), 1);
    assert_eq!(page["vouchers"][0]["bilag"], vouchers[2]["bilag"]);
    assert!(page["vouchers"][0]["voucher_id"].is_string());

    // CSV is the whole period whatever the paging says: the file is the
    // specification, not a view of it.
    let (status, content_type, csv) = get_text(
        &state,
        &format!("{base}/kontospesifikasjon?from=2026-01-01&to=2026-12-31&account=1920&limit=1&format=csv"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type, "text/csv");
    let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(lines.len(), 4, "{csv}");
    assert!(lines[0].starts_with("Konto;Kontonavn;Bilag;Dato;"));
    assert!(lines[1].starts_with("1920;"), "{}", lines[1]);
    assert!(lines[3].contains(";101850,00;"), "{}", lines[3]);
    let (_, _, csv) = get_text(
        &state,
        &format!("{base}/bokforingsspesifikasjon?from=2026-01-01&to=2026-12-31&format=csv"),
        &token,
    )
    .await;
    let rows = csv.lines().count() - 1;
    let lines_in_vouchers: usize = vouchers
        .iter()
        .map(|v| v["lines"].as_array().unwrap().len())
        .sum();
    assert_eq!(rows, lines_in_vouchers);

    // Income statement 2026: revenue positive, annual result 1 850,00.
    let (_, r) = get(
        &state,
        &format!("{base}/resultat?from=2026-01-01&to=2026-12-31"),
        &token,
    )
    .await;
    assert_eq!(r["seksjoner"][0]["sum_ore"], 10_000_00);
    assert_eq!(r["driftsresultat_ore"], 1_850_00);
    assert_eq!(r["arsresultat_ore"], 1_850_00);

    // Balance sheet per 2026-12-31: balances to the øre via undistributed
    // resultat, and includes the 2025 history.
    let (_, b) = get(&state, &format!("{base}/balanse?date=2026-12-31"), &token).await;
    assert_eq!(b["eiendeler"]["sum_ore"], 101_850_00);
    assert_eq!(b["egenkapital_gjeld"]["sum_ore"], 100_000_00);
    assert_eq!(b["udisponert_resultat_ore"], 1_850_00);
    assert_eq!(b["differanse_ore"], 0);

    // Guards: no access → 404; nonsense period → 400.
    let stranger_token = idp.token(&stranger_sub, "Fremmed");
    let (status, _) = get(
        &state,
        &format!("{base}/saldobalanse?from=2026-01-01&to=2026-12-31"),
        &stranger_token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get(
        &state,
        &format!("{base}/resultat?from=2026-12-31&to=2026-01-01"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

fn party_entry(account: &str, ore: i64, party_no: &str) -> EntryDraft {
    EntryDraft {
        party_no: Some(party_no.into()),
        ..entry(account, ore)
    }
}

#[tokio::test]
async fn subledger_specification_carries_balance_per_party() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Reidun Reskontro"), None)
        .await
        .unwrap();
    let stranger_sub = format!("test|{}", Uuid::new_v4());
    regnmed_db::ensure_person(&state.pool, &stranger_sub, Some("Fremmed"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Reskontro AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "les")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("1920", "Bank"),
        ("2400", "Leverandørgjeld"),
        ("3000", "Salgsinntekt"),
        ("4300", "Varekjøp"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    regnmed_db::set_account_subledger(&state.pool, company, "2400", Some("leverandor"))
        .await
        .unwrap();
    let (_, customer_a) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunde A", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let (_, customer_b) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunde B", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    let (_, supplier) =
        regnmed_db::create_party(&state.pool, company, "leverandor", "Grossisten", None, None)
            .await
            .unwrap();
    let token = idp.token(&sub, "Reidun Reskontro");

    // 2025: both kunder invoiced. 2026: A pays and buys again, B is
    // untouched; one supplier invoice arrives.
    post(
        &state.pool,
        company,
        date(2025, 12, 15),
        "Salg A",
        vec![
            party_entry("1500", 5_000_00, &customer_a),
            entry("3000", -5_000_00),
        ],
    )
    .await;
    post(
        &state.pool,
        company,
        date(2025, 12, 20),
        "Salg B",
        vec![
            party_entry("1500", 2_000_00, &customer_b),
            entry("3000", -2_000_00),
        ],
    )
    .await;
    post(
        &state.pool,
        company,
        date(2026, 1, 10),
        "Innbetaling A",
        vec![
            entry("1920", 5_000_00),
            party_entry("1500", -5_000_00, &customer_a),
        ],
    )
    .await;
    post(
        &state.pool,
        company,
        date(2026, 1, 15),
        "Varekjøp",
        vec![
            entry("4300", 8_000_00),
            party_entry("2400", -8_000_00, &supplier),
        ],
    )
    .await;
    post(
        &state.pool,
        company,
        date(2026, 2, 1),
        "Salg A igjen",
        vec![
            party_entry("1500", 3_000_00, &customer_a),
            entry("3000", -3_000_00),
        ],
    )
    .await;

    let base = format!("/companies/{company}/reports");
    let (status, ks) = get(
        &state,
        &format!("{base}/kundespesifikasjon?from=2026-01-01&to=2026-12-31"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ks}");
    let parties = ks["parties"].as_array().unwrap();
    // Only kunder — the supplier must not leak into this report.
    assert_eq!(parties.len(), 2);
    let a = &parties[0];
    assert_eq!(a["party_no"], customer_a);
    assert_eq!(a["inngaende_ore"], 5_000_00);
    assert_eq!(a["utgaende_ore"], 3_000_00);
    let posts = a["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 2);
    // Running saldo per party, seeded from inngående, with the
    // bilagshenvisning the forskrift requires.
    assert_eq!(posts[0]["bilag"], "GL-2026-1");
    assert_eq!(posts[0]["account"], "1500");
    assert_eq!(posts[0]["amount_ore"], -5_000_00);
    assert_eq!(posts[0]["saldo_ore"], 0);
    assert_eq!(posts[1]["amount_ore"], 3_000_00);
    assert_eq!(posts[1]["saldo_ore"], 3_000_00);
    // B has no movement in the period, but the saldo exists and must be
    // in the spesifikasjon.
    let b = &parties[1];
    assert_eq!(b["party_no"], customer_b);
    assert_eq!(b["inngaende_ore"], 2_000_00);
    assert_eq!(b["utgaende_ore"], 2_000_00);
    assert!(b["posts"].as_array().unwrap().is_empty());

    let (status, ls) = get(
        &state,
        &format!("{base}/leverandorspesifikasjon?from=2026-01-01&to=2026-12-31"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ls}");
    let parties = ls["parties"].as_array().unwrap();
    assert_eq!(parties.len(), 1);
    let g = &parties[0];
    assert_eq!(g["party_no"], supplier);
    assert_eq!(g["inngaende_ore"], 0);
    assert_eq!(g["utgaende_ore"], -8_000_00);
    let posts = g["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["account"], "2400");
    assert_eq!(posts[0]["saldo_ore"], -8_000_00);

    // Guards: no access → 404; nonsense period → 400.
    let stranger_token = idp.token(&stranger_sub, "Fremmed");
    let (status, _) = get(
        &state,
        &format!("{base}/leverandorspesifikasjon?from=2026-01-01&to=2026-12-31"),
        &stranger_token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get(
        &state,
        &format!("{base}/kundespesifikasjon?from=2026-12-31&to=2026-01-01"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// Årsregnskapet (#12, docs/aarsregnskap.md): the RR-0002 figures come
/// straight from the ledger, last year rides along, an undisposed year
/// is refused with the reason, and a stranger learns nothing.
#[tokio::test]
async fn the_annual_accounts_follow_the_ledger_and_wait_for_the_disposition() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Rita Rapport"), None)
        .await
        .unwrap();
    let stranger_sub = format!("test|{}", Uuid::new_v4());
    regnmed_db::ensure_person(&state.pool, &stranger_sub, Some("Fremmed"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Årsregnskap AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "les")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1920", "Bank"),
        ("2000", "Aksjekapital"),
        ("2050", "Annen egenkapital"),
        ("2500", "Betalbar skatt"),
        ("3000", "Salgsinntekt"),
        ("4300", "Varekjøp"),
        ("8300", "Skattekostnad"),
        ("8800", "Disponering"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let token = idp.token(&sub, "Rita Rapport");
    let url = format!("/companies/{company}/reports/arsregnskap?year=2025");

    // 2024: stiftelse, one sale, the year closed to annen egenkapital.
    for (day, text, e) in [
        (
            date(2024, 3, 1),
            "Stiftelse",
            vec![entry("1920", 30_000_00), entry("2000", -30_000_00)],
        ),
        (
            date(2024, 6, 1),
            "Salg",
            vec![entry("1920", 10_000_00), entry("3000", -10_000_00)],
        ),
        (
            date(2024, 12, 31),
            "Årsavslutning 2024",
            vec![entry("8800", 10_000_00), entry("2050", -10_000_00)],
        ),
        (
            date(2025, 2, 1),
            "Salg",
            vec![entry("1920", 200_000_00), entry("3000", -200_000_00)],
        ),
        (
            date(2025, 3, 1),
            "Varekjøp",
            vec![entry("4300", 50_000_00), entry("1920", -50_000_00)],
        ),
    ] {
        post(&state.pool, company, day, text, e).await;
    }

    // 2025 is not disposed yet: the preview says why, the file is refused.
    let (status, preview) = get(&state, &url, &token).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(
        preview["hindringer"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h.as_str().unwrap().contains("150000 kr står udisponert")),
        "{preview}"
    );
    let (status, _, body) = get_text(&state, &format!("{url}&format=xml"), &token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    post(
        &state.pool,
        company,
        date(2025, 12, 31),
        "Årsavslutning 2025",
        vec![
            entry("8300", 33_000_00),
            entry("2500", -33_000_00),
            entry("8800", 117_000_00),
            entry("2050", -117_000_00),
        ],
    )
    .await;

    let (status, preview) = get(&state, &url, &token).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["hindringer"], serde_json::json!([]), "{preview}");
    assert_eq!(preview["frist"], "2026-07-31");
    assert_eq!(preview["har_fjorar"], true);
    let row = |key: &str| {
        preview["linjer"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["linje"] == key)
            .unwrap_or_else(|| panic!("{key} in {preview}"))
            .clone()
    };
    assert_eq!(row("salgsinntekt")["ar_kr"], 200_000);
    assert_eq!(row("salgsinntekt")["fjor_kr"], 10_000);
    assert_eq!(row("aarsresultat")["ar_kr"], 117_000);
    assert_eq!(row("aarsresultat")["fjor_kr"], 10_000);
    assert_eq!(row("annenEgenkapital")["ar_kr"], 127_000);
    assert_eq!(row("betalbarSkatt")["ar_kr"], 33_000);
    assert_eq!(row("sumEiendeler")["ar_kr"], 190_000);
    assert_eq!(row("sumEgenkapitalGjeld")["ar_kr"], 190_000);

    let (status, content_type, xml) =
        get_text(&state, &format!("{url}&format=xml&aarsverk=1"), &token).await;
    assert_eq!(status, StatusCode::OK, "{xml}");
    assert!(
        content_type.starts_with("application/xml"),
        "{content_type}"
    );
    assert!(
        xml.contains(r#"<aarets orid="172">117000</aarets>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<fjoraarets orid="7054">10000</fjoraarets>"#),
        "{xml}"
    );
    assert!(xml.contains(r#"<antallAarsverk orid="37467">1</antallAarsverk>"#));

    // A year that has not ended cannot be filed.
    let (_, future) = get(
        &state,
        &format!("/companies/{company}/reports/arsregnskap?year=2099"),
        &token,
    )
    .await;
    assert!(
        future["hindringer"][0]
            .as_str()
            .unwrap()
            .contains("er ikke over"),
        "{future}"
    );

    let (status, _) = get(&state, &url, &idp.token(&stranger_sub, "Fremmed")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Næringsspesifikasjonen (#11, docs/skattemelding.md): every account on
/// its standard line from the ledger, an undisposed year refused with the
/// reason, an unconfirmed schema year refused, and the guard holds.
#[tokio::test]
async fn the_business_specification_follows_the_ledger() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Rita Rapport"), None)
        .await
        .unwrap();
    let employee_sub = format!("test|{}", Uuid::new_v4());
    let employee = regnmed_db::ensure_person(&state.pool, &employee_sub, Some("Ansatt"), None)
        .await
        .unwrap();
    let stranger_sub = format!("test|{}", Uuid::new_v4());
    regnmed_db::ensure_person(&state.pool, &stranger_sub, Some("Fremmed"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Skatt AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_company_member(&state.pool, company, person, "les")
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, employee, "ansatt")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1920", "Bank"),
        ("2000", "Aksjekapital"),
        ("2050", "Annen egenkapital"),
        ("2500", "Betalbar skatt"),
        ("3000", "Salgsinntekt"),
        ("4300", "Varekjøp"),
        ("8300", "Skattekostnad"),
        ("8800", "Disponering"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let token = idp.token(&sub, "Rita Rapport");
    let url = format!("/companies/{company}/reports/skattemelding?year=2025");

    for (day, text, e) in [
        (
            date(2025, 1, 2),
            "Stiftelse",
            vec![entry("1920", 30_000_00), entry("2000", -30_000_00)],
        ),
        (
            date(2025, 2, 1),
            "Salg",
            vec![entry("1920", 200_000_50), entry("3000", -200_000_50)],
        ),
        (
            date(2025, 3, 1),
            "Varekjøp",
            vec![entry("4300", 50_000_00), entry("1920", -50_000_00)],
        ),
    ] {
        post(&state.pool, company, day, text, e).await;
    }

    let (status, preview) = get(&state, &url, &token).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(
        preview["hindringer"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h.as_str().unwrap().contains("150000,50 kr står udisponert")),
        "{preview}"
    );

    post(
        &state.pool,
        company,
        date(2025, 12, 31),
        "Årsavslutning 2025",
        vec![
            entry("8300", 33_000_00),
            entry("2500", -33_000_00),
            entry("8800", 117_000_50),
            entry("2050", -117_000_50),
        ],
    )
    .await;

    let (status, preview) = get(&state, &url, &token).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["hindringer"], serde_json::json!([]), "{preview}");
    assert_eq!(preview["versjon"]["naeringsspesifikasjon"], "v6");
    assert_eq!(preview["frist"], "2026-05-31");
    assert_eq!(preview["arsresultat_ore"], 117_000_50);
    assert_eq!(preview["eiendeler_ore"], 180_000_50);
    assert_eq!(preview["egenkapital_og_gjeld_ore"], 180_000_50);
    let line = |code: &str| {
        preview["linjer"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["kode"] == code)
            .unwrap_or_else(|| panic!("{code} in {preview}"))
            .clone()
    };
    assert_eq!(line("3000")["belop_ore"], 200_000_50);
    assert_eq!(line("3000")["del"], "Salgsinntekt");
    // 4300 is not in the code list: placed on 4005 varekostnad, and said.
    assert_eq!(line("4005")["kontoer"], serde_json::json!(["4300"]));
    assert_eq!(preview["advarsler"].as_array().unwrap().len(), 1);
    assert_eq!(line("2050")["belop_ore"], 117_000_50);

    // 2026's schema version is not confirmed by Skatteetaten.
    let (_, unconfirmed) = get(
        &state,
        &format!("/companies/{company}/reports/skattemelding?year=2026"),
        &token,
    )
    .await;
    assert!(
        unconfirmed["hindringer"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h.as_str().unwrap().contains("ikke bekreftet")),
        "{unconfirmed}"
    );

    // A member without RAPPORT_LES is refused; a stranger learns nothing.
    for (who, name, expected) in [
        (&employee_sub, "Ansatt", StatusCode::FORBIDDEN),
        (&stranger_sub, "Fremmed", StatusCode::NOT_FOUND),
    ] {
        let (status, _) = get(&state, &url, &idp.token(who, name)).await;
        assert_eq!(status, expected, "{name}");
    }
}
