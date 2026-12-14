//! The income preview for the inntektsmelding to Nav
//! (docs/inntektsmelding.md): § 8-28 from stored payroll lines, and who
//! may see it.
//!
//! Requires DATABASE_URL — skips politely otherwise.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::NaiveDate;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use regnmed_api::{AppState, router};

async fn call(
    state: &AppState,
    token: &str,
    method: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn the_income_preview_follows_8_28_for_payroll_roles_only() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Sykt AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("5000", "Lønn"),
        ("5090", "Feriepenger"),
        ("5400", "Arbeidsgiveravgift"),
        ("2600", "Forskuddstrekk"),
        ("2770", "Skyldig arbeidsgiveravgift"),
        ("2930", "Skyldig lønn"),
        ("2940", "Skyldige feriepenger"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let mut tokens = Vec::new();
    for role in ["admin", "revisor"] {
        let sub = format!("{role}|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(role), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, role)
            .await
            .unwrap();
        tokens.push(idp.token(&sub, role));
    }
    let stranger_sub = format!("stranger|{}", Uuid::new_v4());
    regnmed_db::ensure_person(&state.pool, &stranger_sub, Some("Fremmed"), None)
        .await
        .unwrap();
    let stranger = idp.token(&stranger_sub, "Fremmed");
    let (admin, auditor) = (&tokens[0], &tokens[1]);

    // Started mid-August: August is not a whole month, so only September
    // counts (§ 8-28 «dette kortere tidsrommet»), and Nyansatt is
    // suggested. September also pays feriepenger, which marks the month.
    let (code, created) = call(
        &state,
        admin,
        "POST",
        &format!("/companies/{company}/employees"),
        json!({"fodselsnummer": "26829398612", "navn": "Kari Syk", "ansatt_fra": "2026-08-15",
               "manedslonn_ore": 4_500_000, "trekk_type": "prosent", "trekk_prosent_bp": 3500,
               "siste_lonnsendring": "2026-08-15"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{created}");
    let employee: Uuid = created["employee_id"].as_str().unwrap().parse().unwrap();
    for (month, day, holiday_pay_ore) in [(8, 25, 0), (9, 25, 100_000), (10, 25, 0)] {
        regnmed_db::payroll::run_payroll(
            &state.pool,
            company,
            2026,
            month,
            NaiveDate::from_ymd_opt(2026, month, day).unwrap(),
            "I",
            &[regnmed_db::payroll::PayrollEntry {
                employee_id: employee,
                gross_ore: None,
                holiday_pay_ore,
                holiday_pay_supplement_ore: None,
                from_timesheet: false,
                holiday_pay_exempt: false,
                settle_holiday_pay: false,
            }],
            "Test",
        )
        .await
        .unwrap();
    }

    let uri =
        format!("/companies/{company}/employees/{employee}/income-report?inntektsdato=2026-10-01");
    let (code, body) = call(&state, admin, "GET", &uri, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body["maneder"],
        json!([
            {"maned": "2026-07", "belop_ore": null, "telles": false, "feriepenger": false},
            {"maned": "2026-08", "belop_ore": 4_500_000, "telles": false, "feriepenger": false},
            {"maned": "2026-09", "belop_ore": 4_500_000, "telles": true, "feriepenger": true},
        ])
    );
    // October is the inntektsdato's own month and does not count; the
    // feriepenger are not income either.
    assert_eq!(body["grunnlag"], "kortere_periode");
    assert_eq!(body["gjennomsnitt_ore"], 4_500_000);
    assert_eq!(
        body["inntekt"],
        json!({"beloep": 45000.0, "inntektsdato": "2026-10-01",
               "endringAarsaker": [{"aarsak": "Nyansatt"}, {"aarsak": "Ferietrekk"}]})
    );
    assert!(
        !body.to_string().contains("26829398612"),
        "the national ID stays out of the preview"
    );

    // A revisor reads payroll but not who is off sick; a stranger learns
    // nothing, not even that the employee exists.
    let (code, _) = call(&state, auditor, "GET", &uri, Value::Null).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let (code, _) = call(&state, &stranger, "GET", &uri, Value::Null).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    let other = format!(
        "/companies/{company}/employees/{}/income-report?inntektsdato=2026-10-01",
        Uuid::new_v4()
    );
    let (code, _) = call(&state, admin, "GET", &other, Value::Null).await;
    assert_eq!(code, StatusCode::NOT_FOUND);

    // A lapsed subscription stops changes, never reading: LONN_KJOR is a
    // changing right, but this is a read (docs/abonnement.md).
    sqlx::query("update company set created_at = now() - interval '120 days' where id = $1")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    assert!(
        regnmed_db::subscription::blocked(&state.pool, company)
            .await
            .unwrap()
    );
    let (code, body) = call(&state, admin, "GET", &uri, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (code, _) = call(&state, auditor, "GET", &uri, Value::Null).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
}
