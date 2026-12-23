//! Private withdrawals and deposits for a sole proprietor (#97): what is
//! posted, what is refused, and the equity statement that has to add up
//! against the balance sheet. Requires DATABASE_URL (skips otherwise).

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json")
                .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

/// A VAT-registered company of the given form with `sub` in `role`.
async fn company(state: &AppState, form: &str, sub: &str, role: &str) -> Uuid {
    let person = regnmed_db::ensure_person(&state.pool, sub, Some("Kari Nordmann"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Kari Nordmann")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    sqlx::query("update company set orgform = $2 where id = $1")
        .bind(company)
        .bind(form)
        .execute(&state.pool)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, role)
        .await
        .unwrap();
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    regnmed_db::ensure_account(&state.pool, company, "1920", "Bank")
        .await
        .unwrap();
    company
}

fn lines(v: &Value) -> Vec<(String, i64, Option<String>)> {
    v["linjer"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["konto"].as_str().unwrap().to_string(),
                l["belop_ore"].as_i64().unwrap(),
                l["vat_code"].as_str().map(str::to_string),
            )
        })
        .collect()
}

fn line(account: &str, ore: i64, code: Option<&str>) -> (String, i64, Option<String>) {
    (account.into(), ore, code.map(str::to_string))
}

#[tokio::test]
async fn withdrawals_and_deposits_post_to_equity_and_the_statement_adds_up() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let id = company(&state, "ENK", &sub, "bokforing").await;
    let token = idp.token(&sub, "Kari Nordmann");
    let url = format!("/companies/{id}/owner-equity");

    // /me carries the form, which is what shows the menu choice.
    let (_, me) = request(&state, "GET", "/me", &token, None).await;
    assert_eq!(me["companies"][0]["orgform"], "ENK");

    let deposit = json!({ "type": "innskudd", "dato": "2025-12-30", "belop_ore": 50_000_00, "pengekonto": "1920" });
    let (status, r) = request(&state, "POST", &url, &token, Some(deposit)).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(
        lines(&r),
        [
            line("1920", 50_000_00, None),
            line("2065", -50_000_00, None)
        ]
    );

    // A preview goes through every rule and leaves nothing behind.
    let money = json!({ "type": "uttak_penger", "dato": "2026-03-01", "belop_ore": 10_000_00, "pengekonto": "1920", "beskrivelse": "Mars" });
    let (status, preview) = request(
        &state,
        "POST",
        &format!("{url}?preview=true"),
        &token,
        Some(money.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["voucher"], Value::Null);
    let (status, r) = request(&state, "POST", &url, &token, Some(money)).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["voucher"], "2026-1", "the preview took no number");
    assert_eq!(r["linjer"], preview["linjer"]);
    assert_eq!(
        lines(&r),
        [
            line("2060", 10_000_00, None),
            line("1920", -10_000_00, None)
        ]
    );

    // Goods at market value: income, and VAT the owner carries.
    let mut goods = json!({ "type": "uttak_varer", "dato": "2026-03-02", "belop_ore": 1_000_00, "beskrivelse": "Lampe fra lageret" });
    let (status, r) = request(&state, "POST", &url, &token, Some(goods.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "the VAT answer is asked");
    assert!(r.to_string().contains("3-21"), "{r}");
    goods["vat_code"] = json!("3");
    let (status, r) = request(&state, "POST", &url, &token, Some(goods)).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(
        lines(&r),
        [
            line("2060", 1_250_00, None),
            line("3000", -1_000_00, Some("3")),
            line("2700", -250_00, None)
        ]
    );
    // Goods bought without a deduction carry no VAT.
    let (status, r) = request(&state, "POST", &url, &token, Some(json!({ "type": "uttak_varer", "dato": "2026-03-03", "belop_ore": 400_00, "vat_code": "6", "beskrivelse": "Kaffemaskin" }))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(
        lines(&r),
        [line("2060", 400_00, None), line("3200", -400_00, Some("6"))]
    );

    let (status, e) = request(
        &state,
        "GET",
        &format!("/companies/{id}/reports/egenkapital?from=2026-01-01&to=2026-12-31"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{e}");
    assert_eq!(e["inngaende_ore"], 50_000_00);
    assert_eq!(e["resultat_ore"], 1_400_00);
    assert_eq!(e["uttak_ore"], 11_650_00);
    assert_eq!(
        e["innskudd_ore"], 0,
        "last year's deposit is in the opening"
    );
    assert_eq!(e["andre_endringer_ore"], 0);
    assert_eq!(e["utgaende_ore"], 39_750_00);
    assert_eq!(e["differanse_ore"], 0);
    // § 3-1 nr. 5: in order, at market value, with date and reference.
    let out = e["uttak"].as_array().unwrap();
    assert_eq!(out.len(), 3);
    assert_eq!(out[1]["bilag"], "GL-2026-2");
    assert_eq!(out[1]["date"], "2026-03-02");
    assert_eq!(
        out[1]["description"],
        "Uttak av varer: Lampe fra lageret. Virkelig verdi 1 000,00 kr, mva 250,00 kr"
    );

    // The same equity as the balance sheet shows.
    let (_, b) = request(
        &state,
        "GET",
        &format!("/companies/{id}/reports/balanse?date=2026-12-31"),
        &token,
        None,
    )
    .await;
    let equity: i64 = b["egenkapital_gjeld"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["number"].as_str().unwrap().starts_with("20"))
        .map(|l| l["saldo_ore"].as_i64().unwrap())
        .sum::<i64>()
        + b["udisponert_resultat_ore"].as_i64().unwrap();
    assert_eq!(e["utgaende_ore"], equity);

    // And the withdrawal is in the VAT specification like a sale.
    let (_, m) = request(
        &state,
        "GET",
        &format!("/companies/{id}/reports/mva?year=2026&termin=2"),
        &token,
        None,
    )
    .await;
    assert_eq!(m["utgaende_ore"], 250_00, "{m}");
}

#[tokio::test]
async fn what_is_not_a_private_withdrawal_is_refused() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let token = idp.token(&sub, "Kari Nordmann");
    let enk = company(&state, "ENK", &sub, "bokforing").await;
    let stock = company(&state, "AS", &sub, "bokforing").await;
    let reader = company(&state, "ENK", &sub, "les").await;

    let money = json!({ "type": "uttak_penger", "dato": "2026-03-01", "belop_ore": 100_00, "pengekonto": "1920" });
    let goods = json!({ "type": "uttak_varer", "dato": "2026-03-01", "belop_ore": 100_00, "vat_code": "3", "beskrivelse": "Vare" });
    let with = |base: &Value, key: &str, value: Value| {
        let mut v = base.clone();
        v[key] = value;
        v
    };
    let tomorrow = (chrono::Utc::now().date_naive() + chrono::Days::new(2)).to_string();
    for (id, body, status, why) in [
        (stock, money.clone(), 400, "an AS has no private account"),
        (reader, money.clone(), 403, "reading is not posting"),
        (Uuid::new_v4(), money.clone(), 404, "another company"),
        (enk, with(&money, "belop_ore", json!(0)), 400, "zero"),
        (enk, with(&money, "belop_ore", json!(-100)), 400, "negative"),
        (
            enk,
            with(&money, "pengekonto", json!("6300")),
            400,
            "a cost account",
        ),
        (
            enk,
            with(&money, "pengekonto", Value::Null),
            400,
            "no account",
        ),
        (
            enk,
            with(&money, "vat_code", json!("3")),
            400,
            "VAT on money",
        ),
        (enk, with(&money, "dato", json!(tomorrow)), 400, "future"),
        (
            enk,
            with(&money, "type", json!("lonn")),
            400,
            "unknown type",
        ),
        (enk, with(&goods, "beskrivelse", json!(" ")), 400, "§ 5-8"),
        (
            enk,
            with(&goods, "vat_code", json!("1")),
            400,
            "an input code",
        ),
        (
            enk,
            with(&goods, "pengekonto", json!("1920")),
            400,
            "goods have no bank",
        ),
    ] {
        let (got, r) = request(
            &state,
            "POST",
            &format!("/companies/{id}/owner-equity"),
            &token,
            Some(body),
        )
        .await;
        assert_eq!(got.as_u16(), status, "{why}: {r}");
    }
    let posted: i64 = sqlx::query_scalar("select count(*) from voucher where company_id = any($1)")
        .bind(vec![enk, stock, reader])
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(posted, 0);

    // With an active approval policy this is no side door around it (#47).
    regnmed_db::set_policy(&state.pool, reader, true, Some(100_00), None, None, "test")
        .await
        .unwrap();
    for (ore, refused) in [(100_00, true), (99_99, false)] {
        let result = regnmed_db::post_owner_transaction(
            &state.pool,
            reader,
            &regnmed_db::OwnerTransaction {
                kind: regnmed_core::owner_equity::Kind::MoneyWithdrawal,
                date: "2026-03-01".parse().unwrap(),
                amount_ore: ore,
                money_account: Some("1920"),
                vat_code: None,
                description: "",
            },
            "test",
            false,
        )
        .await;
        match result {
            Err(e) => assert!(refused && format!("{e:#}").contains("attestering"), "{e:#}"),
            Ok(_) => assert!(!refused, "{ore} needs an approval"),
        }
    }

    // Without a VAT registration there is no VAT answer to give, and a
    // VAT code is refused by the posting itself.
    sqlx::query("insert into company_registrering (id, company_id, valid_from, mva_registrert, foretaksregistrert, kilde, recorded_by) values ($1, $2, '2026-01-01', false, false, 'manuell', 'test')")
        .bind(Uuid::now_v7())
        .bind(enk)
        .execute(&state.pool)
        .await
        .unwrap();
    let url = format!("/companies/{enk}/owner-equity");
    let (status, _) = request(&state, "POST", &url, &token, Some(goods.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, r) = request(
        &state,
        "POST",
        &url,
        &token,
        Some(with(&goods, "vat_code", Value::Null)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(
        lines(&r),
        [line("2060", 100_00, None), line("3200", -100_00, None)]
    );

    let (status, _) = request(
        &state,
        "GET",
        &format!("/companies/{stock}/reports/egenkapital?from=2026-01-01&to=2026-12-31"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "built for ENK only");
}

#[tokio::test]
async fn an_enk_is_onboarded_with_equity_accounts_and_has_no_tax_cost_of_its_own() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Kari"), None)
        .await
        .unwrap();
    for (form, expected) in [("ENK", vec!["2050", "2060", "2065"]), ("AS", vec![])] {
        let onboarded = regnmed_db::onboard_company(
            &state.pool,
            &unique_orgnumber(),
            "Kari Nordmann",
            person,
            &regnmed_db::RegistryFacts {
                org_form: Some(form.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let equity: Vec<String> = sqlx::query_scalar(
            "select number from account where company_id = $1 and number like '20%' order by number",
        )
        .bind(onboarded.company_id)
        .fetch_all(&state.pool)
        .await
        .unwrap();
        assert_eq!(equity, expected, "{form}");
        assert_eq!(onboarded.seeded_accounts, 17 + expected.len(), "{form}");
    }

    let id = company(&state, "ENK", &sub, "admin").await;
    let token = idp.token(&sub, "Kari");
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{id}/owner-equity"),
        &token,
        Some(json!({ "type": "uttak_varer", "dato": "2025-06-01", "belop_ore": 1_000_00, "vat_code": "6", "beskrivelse": "Vare" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let close = |tax: i64| json!({ "ar": 2025, "skattekostnad_ore": tax });
    let url = format!("/companies/{id}/arsavslutning");
    let (status, r) = request(&state, "POST", &url, &token, Some(close(100_00))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(r.to_string().contains("privatuttak"), "{r}");
    let dividend = json!({ "ar": 2025, "skattekostnad_ore": 0, "foreslatt_utbytte_ore": 100 });
    let (status, r) = request(&state, "POST", &url, &token, Some(dividend)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(r.to_string().contains("ikke ut utbytte"), "{r}");
    let (status, r) = request(&state, "POST", &url, &token, Some(close(0))).await;
    assert_eq!(status, StatusCode::OK, "{r}");

    // The closed year reads the same, and the next one opens on it.
    for (year, opening, result) in [(2025, 0, 1_000_00), (2026, 0, 0)] {
        let (_, e) = request(
            &state,
            "GET",
            &format!("/companies/{id}/reports/egenkapital?from={year}-01-01&to={year}-12-31"),
            &token,
            None,
        )
        .await;
        assert_eq!(e["inngaende_ore"], opening, "{year}");
        assert_eq!(e["resultat_ore"], result, "{year}");
        assert_eq!(e["andre_endringer_ore"], 0, "{year}: {e}");
        assert_eq!(e["differanse_ore"], 0, "{year}");
    }
}
