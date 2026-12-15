//! The access matrix (#56): who gets in where.
//!
//! This test is written as a **regression guard on authorization**, not
//! as a functional test. When the 22 copies of `require_access` were
//! merged into one guard (`regnmed_api::access`) there was no test that
//! would have said anything if one of them had been translated wrong — a
//! `false` that became `Krav::Bokfor` would have closed an endpoint, a
//! `true` that became `Krav::Les` would have opened one.
//!
//! So it is the REFUSALS that are tested. That an admin gets in is
//! covered everywhere else; that a reader does NOT is caught by nothing
//! else.
//!
//! The matrix is also the specification the following issues are measured
//! against (#54 the ansatt role, #58 docs/auth.md).
//!
//! Requires DATABASE_URL; skips otherwise.

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

/// Like [`status`], but with the response body — for endpoints where the
/// error message is half the point.
async fn json_call(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: &str,
) -> (StatusCode, serde_json::Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let code = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        code,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

async fn status(state: &AppState, method: &str, uri: &str, bearer: &str, body: &str) -> StatusCode {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    response.status()
}

/// A person with the given role on a fresh company.
async fn person_with_role(state: &AppState, idp: &TestIdp, company: Uuid, role: &str) -> String {
    let sub = format!("{role}|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some(role), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, role)
        .await
        .unwrap();
    idp.token(&sub, role)
}

/// One **reading** endpoint per group. All three roles must get in; it is
/// membership itself that grants read access.
const LESING: &[&str] = &[
    "/companies/{c}/invoices",
    "/companies/{c}/products",
    "/companies/{c}/assets",
    "/companies/{c}/dimensions",
    "/companies/{c}/parties",
    "/companies/{c}/period-lock",
    "/companies/{c}/reports/saldobalanse?from=2026-01-01&to=2026-12-31",
    "/companies/{c}/settings",
    "/companies/{c}/authority-calls",
];

/// Endpoints that change something. `les` must get 403 — not 404, since
/// the company exists and the person has access to it; it is the level
/// that falls short.
///
/// The bodies must be **valid**: axum runs the `Json<T>` extractor before
/// the handler, so an empty body gives 422 and the guard is never asked.
/// A test with `{}` would therefore have passed without proving
/// anything.
const SKRIVING: &[(&str, &str, &str)] = &[
    (
        "POST",
        "/companies/{c}/bulk-invoices",
        r#"{"party_nos":["10000"],"invoice_date":"2026-03-01","due_date":"2026-03-31",
            "lines":[{"description":"Kontingent","unit_price_ore":1000}]}"#,
    ),
    (
        "POST",
        "/companies/{c}/products",
        r#"{"nummer":"1","navn":"Vare","salgspris_ore":1000}"#,
    ),
    (
        "POST",
        "/companies/{c}/dimensions",
        r#"{"kind":"prosjekt","code":"P1","name":"Prosjekt"}"#,
    ),
    (
        "POST",
        "/companies/{c}/assets",
        r#"{"navn":"Maskin","anskaffelsesdato":"2026-01-01","kostpris_ore":100000,
            "levetid_maneder":60,"saldogruppe":"d"}"#,
    ),
    (
        "PUT",
        "/companies/{c}/period-lock",
        r#"{"locked_through":"2026-01-31"}"#,
    ),
    (
        "POST",
        "/companies/{c}/timesheet",
        r#"{"dato":"2026-01-15","minutter":60,"beskrivelse":"Arbeid"}"#,
    ),
    ("POST", "/companies/{c}/tax-cards?year=2026", ""),
    (
        "POST",
        "/companies/{c}/tax-cards/00000000-0000-0000-0000-000000000000/answer",
        "",
    ),
];

/// Endpoints only an admin should reach. Both `les` and `bokforing` must
/// be refused — and `bokforing` is the interesting one: it has full write
/// access to the hovedbok and must still not be able to let in an
/// integration or change the company details.
const ADMIN: &[(&str, &str, &str)] = &[
    ("PUT", "/companies/{c}/settings", r#"{"address":"Gata 1"}"#),
    ("PUT", "/companies/{c}/settings/logo", "x"),
    ("DELETE", "/companies/{c}/settings/logo", ""),
    (
        "POST",
        "/companies/{c}/integrations",
        r#"{"client_id":"maskin","navn":"Robot","access":"les"}"#,
    ),
    (
        "POST",
        "/companies/{c}/attestering/policy",
        r#"{"aktiv":true,"belopsgrense_ore":100000}"#,
    ),
    (
        "POST",
        "/companies/{c}/mva/terminordning",
        r#"{"ordning":"arlig","valid_from":"2026-01-01"}"#,
    ),
    (
        "PUT",
        "/companies/{c}/timesheet/lock",
        r#"{"locked_through":"2026-01-31"}"#,
    ),
];

async fn setup() -> Option<(AppState, TestIdp, Uuid, String, String, String)> {
    let idp = TestIdp::new();
    let state = test_state(&idp).await?;
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Tilgangstest AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    let admin = person_with_role(&state, &idp, company, "admin").await;
    let bookkeeping = person_with_role(&state, &idp, company, "bokforing").await;
    let les = person_with_role(&state, &idp, company, "les").await;
    Some((state, idp, company, admin, bookkeeping, les))
}

#[tokio::test]
async fn every_role_may_read() {
    let Some((state, _idp, company, admin, bookkeeping, les)) = setup().await else {
        return;
    };
    for uri in LESING {
        let uri = uri.replace("{c}", &company.to_string());
        for (name, token) in [
            ("admin", &admin),
            ("bokforing", &bookkeeping),
            ("les", &les),
        ] {
            let s = status(&state, "GET", &uri, token, "").await;
            assert_ne!(s, StatusCode::FORBIDDEN, "{name} nektet lesing av {uri}");
            assert_ne!(s, StatusCode::NOT_FOUND, "{name} fikk 404 på {uri}");
        }
    }
}

/// The heart of the matter: a revisor (who gets `les` through their
/// oppdrag) must not be able to change anything at all.
#[tokio::test]
async fn read_access_cannot_change_anything() {
    let Some((state, _idp, company, _admin, _bookkeeping, les)) = setup().await else {
        return;
    };
    for (method, uri, body) in SKRIVING {
        let uri = uri.replace("{c}", &company.to_string());
        assert_eq!(
            status(&state, method, &uri, &les, body).await,
            StatusCode::FORBIDDEN,
            "les skulle vært nektet {method} {uri}"
        );
    }
}

/// Posting access is not administration. Whoever keeps the accounts must
/// not be able to change company details, let in an integration, or set
/// the attestering policy that is meant to check them.
#[tokio::test]
async fn bookkeeping_is_not_administration() {
    let Some((state, _idp, company, admin, bookkeeping, les)) = setup().await else {
        return;
    };
    for (method, uri, body) in ADMIN {
        let uri = uri.replace("{c}", &company.to_string());
        assert_eq!(
            status(&state, method, &uri, &bookkeeping, body).await,
            StatusCode::FORBIDDEN,
            "bokforing skulle vært nektet {method} {uri}"
        );
        assert_eq!(
            status(&state, method, &uri, &les, body).await,
            StatusCode::FORBIDDEN,
            "les skulle vært nektet {method} {uri}"
        );
        // Admin gets past the guard. What happens afterwards is not this
        // test's business — the point is that the answer is NOT 403.
        assert_ne!(
            status(&state, method, &uri, &admin, body).await,
            StatusCode::FORBIDDEN,
            "admin skulle sluppet forbi vakten på {method} {uri}"
        );
    }
}

/// Without access the company must not even be confirmed to exist — 404,
/// never 403. Otherwise the access error becomes a lookup service for who
/// is a customer of ours.
#[tokio::test]
async fn an_outsider_gets_404_not_403() {
    let Some((state, idp, company, _admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let sub = format!("fremmed|{}", Uuid::new_v4());
    regnmed_db::ensure_person(&state.pool, &sub, Some("Fremmed"), None)
        .await
        .unwrap();
    let stranger = idp.token(&sub, "Fremmed");

    for uri in LESING {
        let uri = uri.replace("{c}", &company.to_string());
        assert_eq!(
            status(&state, "GET", &uri, &stranger, "").await,
            StatusCode::NOT_FOUND,
            "{uri} lekket at selskapet finnes"
        );
    }
    for (method, uri, body) in SKRIVING {
        let uri = uri.replace("{c}", &company.to_string());
        assert_eq!(
            status(&state, method, &uri, &stranger, body).await,
            StatusCode::NOT_FOUND,
            "{method} {uri} lekket at selskapet finnes"
        );
    }
}

// ---------------------------------------------------------------------
// The ansatt role (#54).
//
// What is worth testing are the REFUSALS. That an employee may log their
// own hours is easy to see in the portal; that they cannot reach the
// hovedbok, their colleagues' hours or other people's payslips is caught
// by nothing else.
// ---------------------------------------------------------------------

/// Everything an employee must NOT reach. The list is deliberately
/// broad: it covers the hovedbok, reports, money, registers and everyone
/// else's data. Note that the query strings must be **valid**, for the
/// same reason as the bodies in SKRIVING: axum runs the `Query<T>`
/// extractor before the handler, so a missing parameter gives 400 and the
/// guard is never asked. The test would then have passed without proving
/// anything.
const DENIED_FOR_EMPLOYEE: &[(&str, &str)] = &[
    ("GET", "/companies/{c}/vouchers"),
    (
        "GET",
        "/companies/{c}/reports/saldobalanse?from=2026-01-01&to=2026-12-31",
    ),
    (
        "GET",
        "/companies/{c}/reports/resultat?from=2026-01-01&to=2026-12-31",
    ),
    ("GET", "/companies/{c}/invoices"),
    ("GET", "/companies/{c}/parties"),
    ("GET", "/companies/{c}/bank/reconciliation?account=1920"),
    ("GET", "/companies/{c}/payments/runs"),
    ("GET", "/companies/{c}/products"),
    ("GET", "/companies/{c}/assets"),
    ("GET", "/companies/{c}/employees"),
    ("GET", "/companies/{c}/payroll"),
    ("GET", "/companies/{c}/settings"),
    ("GET", "/companies/{c}/inbox"),
    ("GET", "/companies/{c}/access"),
    // Company-wide hour overviews: the totals per prosjekt and what is
    // unbilled are not the employee's business.
    (
        "GET",
        "/companies/{c}/timesheet/summary?from=2026-01-01&to=2026-12-31",
    ),
    ("GET", "/companies/{c}/timesheet/unbilled"),
];

/// And what they SHALL reach — the self-service, which would be useless otherwise.
const ALLOWED_FOR_EMPLOYEE: &[&str] = &[
    "/companies/{c}/timesheet?from=2026-01-01&to=2026-12-31",
    "/companies/{c}/timesheet/lock",
    "/companies/{c}/expenses",
    "/companies/{c}/dimensions",
];

#[tokio::test]
async fn an_employee_cannot_reach_the_hovedbok() {
    let Some((state, idp, company, _admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let employee = person_with_role(&state, &idp, company, "ansatt").await;

    for (method, uri) in DENIED_FOR_EMPLOYEE {
        let uri = uri.replace("{c}", &company.to_string());
        assert_eq!(
            status(&state, method, &uri, &employee, "").await,
            StatusCode::FORBIDDEN,
            "ansatt skulle vært nektet {method} {uri}"
        );
    }
}

#[tokio::test]
async fn an_employee_may_do_their_own() {
    let Some((state, idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let employee = person_with_role(&state, &idp, company, "ansatt").await;

    for uri in ALLOWED_FOR_EMPLOYEE {
        let uri = uri.replace("{c}", &company.to_string());
        let s = status(&state, "GET", &uri, &employee, "").await;
        assert_ne!(s, StatusCode::FORBIDDEN, "ansatt nektet {uri}");
        assert_ne!(s, StatusCode::NOT_FOUND, "ansatt fikk 404 på {uri}");
    }

    // Log an hour of their own, and submit an utlegg of their own.
    assert_ne!(
        status(
            &state,
            "POST",
            &format!("/companies/{company}/timesheet"),
            &employee,
            r#"{"dato":"2026-01-15","minutter":60,"beskrivelse":"Arbeid"}"#,
        )
        .await,
        StatusCode::FORBIDDEN,
        "ansatt skulle fått føre sine egne timer"
    );
    assert_ne!(
        status(
            &state,
            "POST",
            &format!("/companies/{company}/expenses/kjoring"),
            &employee,
            r#"{"dato":"2026-01-15","beskrivelse":"Kundebesøk","km":10}"#,
        )
        .await,
        StatusCode::FORBIDDEN,
        "ansatt skulle fått sende inn eget utlegg"
    );

    // One claim page each: their own opens, a colleague's does not exist.
    let (code, own) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/expenses/kjoring"),
        &employee,
        r#"{"dato":"2026-01-16","beskrivelse":"Kundebesøk igjen","km":12}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{own}");
    let (code, other) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/expenses/kjoring"),
        &admin,
        r#"{"dato":"2026-01-16","beskrivelse":"Styremøte","km":40}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{other}");
    let own_id = own["expense_id"].as_str().unwrap();
    let other_id = other["expense_id"].as_str().unwrap();
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/expenses/{own_id}"),
            &employee,
            ""
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/expenses/{other_id}"),
            &employee,
            ""
        )
        .await,
        StatusCode::NOT_FOUND,
        "en kollegas krav finnes ikke for den som bare ser sine egne"
    );
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/expenses/{own_id}"),
            &admin,
            ""
        )
        .await,
        StatusCode::OK
    );
}

/// Uploading a receipt is not posting it. The document lands in the
/// innboks and waits for somebody with BILAG_BOKFOR — the employee
/// reaches neither the innboks nor the posting.
#[tokio::test]
async fn an_employee_may_upload_but_not_post() {
    let Some((state, idp, company, _admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let employee = person_with_role(&state, &idp, company, "ansatt").await;

    let opplasting = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/companies/{company}/inbox?filename=kvittering.pdf"
                ))
                .header("authorization", format!("Bearer {employee}"))
                .header("content-type", "application/pdf")
                .body(Body::from("kvittering"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        opplasting.status(),
        StatusCode::OK,
        "opplasting skulle gått"
    );

    // But the innboks is not hers to read.
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/inbox"),
            &employee,
            ""
        )
        .await,
        StatusCode::FORBIDDEN
    );
}

/// The scope, not just the rettighet: an employee with
/// LONNSSLIPP_LES_EGEN must get THEIR slip and not a colleague's. This is
/// the very reason `_EGNE`/`_ALLE` exists — without it the rettighet
/// would grant either everything or nothing.
#[tokio::test]
async fn an_employee_gets_only_their_own_payslip() {
    let Some((state, idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    for (number, name) in [
        ("5000", "Lønn"),
        ("5090", "Feriepenger"),
        ("5400", "Aga"),
        ("2600", "Trekk"),
        ("2770", "Skyldig aga"),
        ("2930", "Skyldig lønn"),
        ("2940", "Skyldige feriepenger"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }

    // Two employees, each linked to their own portal user.
    let mut employees = Vec::new();
    for (nin, name) in [("03048810003", "Ansatt En"), ("03048810194", "Ansatt To")] {
        let sub = format!("{name}|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(name), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, "ansatt")
            .await
            .unwrap();
        let employee = regnmed_db::payroll::create_employee(
            &state.pool,
            company,
            &regnmed_db::payroll::NewEmployee {
                nin: nin.into(),
                name: name.into(),
                stilling: None,
                employed_from: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
                monthly_salary_ore: Some(5_000_000),
                hourly_wage_ore: None,
                withholding_type: "prosent".into(),
                withholding_percent_bp: Some(3000),
                withholding_table: None,
                holiday_pay_bp: 1020,
                bank_account: None,
                note: None,
                details: Default::default(),
            },
            "Test",
        )
        .await
        .unwrap();
        sqlx::query("update employee set person_id = $2 where id = $1")
            .bind(employee)
            .bind(person)
            .execute(&state.pool)
            .await
            .unwrap();
        employees.push((employee, idp.token(&sub, name)));
    }

    let payroll_run = regnmed_db::payroll::run_payroll(
        &state.pool,
        company,
        2026,
        3,
        chrono::NaiveDate::from_ymd_opt(2026, 3, 25).unwrap(),
        "I",
        &employees
            .iter()
            .map(|(id, _)| regnmed_db::payroll::PayrollEntry {
                employee_id: *id,
                gross_ore: None,
                holiday_pay_ore: 0,
                holiday_pay_supplement_ore: None,
                from_timesheet: false,
                holiday_pay_exempt: false,
                settle_holiday_pay: false,
            })
            .collect::<Vec<_>>(),
        "Test",
    )
    .await
    .unwrap();

    let (en_id, en_token) = &employees[0];
    let (to_id, _) = &employees[1];
    let run = payroll_run.id;

    // Their own: yes.
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/payroll/{run}/slip/{en_id}"),
            en_token,
            "",
        )
        .await,
        StatusCode::OK,
        "ansatt skulle fått sin egen lønnsslipp"
    );
    // The colleague's: 404, not 403 — she must not learn it exists.
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/payroll/{run}/slip/{to_id}"),
            en_token,
            "",
        )
        .await,
        StatusCode::NOT_FOUND,
        "ansatt skulle ikke nådd kollegaens lønnsslipp"
    );
    // Admin has LONNSSLIPP_LES_ALLE and reaches both — today's behavior,
    // unchanged by #54 (it is #55 that narrows it).
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/payroll/{run}/slip/{to_id}"),
            &admin,
            "",
        )
        .await,
        StatusCode::OK
    );
}

/// Lønn is not general reading (#55).
///
/// Before this, anyone with read access could download anybody's payslip
/// and see the employee list with birth date, monthly salary and
/// withholding percentage. Now we separate them: a **revisor** sees lønn,
/// because it is subject to audit, while an **internal reader** does
/// not.
#[tokio::test]
async fn payroll_is_not_general_reading() {
    let Some((state, idp, company, admin, bookkeeping, les)) = setup().await else {
        return;
    };

    // A revisor comes in through an oppdrag, not as a member.
    let firm = regnmed_db::ensure_firm(&state.pool, &unique_orgnumber(), "Revisjon AS", "revisjon")
        .await
        .unwrap();
    let sub = format!("revisor|{}", Uuid::new_v4());
    let rp = regnmed_db::ensure_person(&state.pool, &sub, Some("Revisor"), None)
        .await
        .unwrap();
    regnmed_db::ensure_firm_member(&state.pool, firm, rp, "ansatt")
        .await
        .unwrap();
    regnmed_db::ensure_engagement(&state.pool, firm, company, "revisjon")
        .await
        .unwrap();
    let auditor = idp.token(&sub, "Revisor");
    let employee = person_with_role(&state, &idp, company, "ansatt").await;

    for uri in ["/companies/{c}/employees", "/companies/{c}/payroll"] {
        let uri = uri.replace("{c}", &company.to_string());
        // Refused: internal reader and employee.
        for (name, token) in [("les", &les), ("ansatt", &employee)] {
            assert_eq!(
                status(&state, "GET", &uri, token, "").await,
                StatusCode::FORBIDDEN,
                "{name} skulle vært nektet {uri}"
            );
        }
        // Allowed: revisor (audit duty), bokføring and admin.
        for (name, token) in [
            ("revisor", &auditor),
            ("bokforing", &bookkeeping),
            ("admin", &admin),
        ] {
            assert_ne!(
                status(&state, "GET", &uri, token, "").await,
                StatusCode::FORBIDDEN,
                "{name} skulle nådd {uri}"
            );
        }
    }

    // The revisor is still read-only — access to lønn is reading, not an
    // upgrade.
    assert_eq!(
        status(
            &state,
            "POST",
            &format!("/companies/{company}/employees"),
            &auditor,
            r#"{"fodselsnummer":"03048810003","navn":"X","ansatt_fra":"2026-01-01"}"#,
        )
        .await,
        StatusCode::FORBIDDEN,
        "revisor skulle ikke fått registrere ansatte"
    );
    // Nor change an arbeidsforhold. `{}` is a valid body (every field is
    // optional), so a 403 here is the guard and not the extractor.
    for (name, token) in [("revisor", &auditor), ("les", &les), ("ansatt", &employee)] {
        assert_eq!(
            status(
                &state,
                "PUT",
                &format!(
                    "/companies/{company}/employees/{}/employment",
                    Uuid::new_v4()
                ),
                token,
                "{}",
            )
            .await,
            StatusCode::FORBIDDEN,
            "{name} skulle ikke fått endre arbeidsforholdet"
        );
        assert_eq!(
            status(
                &state,
                "PUT",
                &format!(
                    "/companies/{company}/employees/{}/holiday-rate",
                    Uuid::new_v4()
                ),
                token,
                r#"{"feriepenger_bp":1250}"#,
            )
            .await,
            StatusCode::FORBIDDEN,
            "{name} skulle ikke fått endre feriepengesatsen"
        );
    }
    // The a-melding carries every employee's fødselsnummer, so it needs
    // LONN_KJOR — the revisor READS lønn but does not get the file.
    let amelding = format!("/companies/{company}/payroll/{}/amelding", Uuid::new_v4());
    for (name, token) in [("revisor", &auditor), ("les", &les), ("ansatt", &employee)] {
        assert_eq!(
            status(&state, "GET", &amelding, token, "").await,
            StatusCode::FORBIDDEN,
            "{name} skulle ikke fått a-meldingen"
        );
    }
    for (name, token) in [("bokforing", &bookkeeping), ("admin", &admin)] {
        assert_ne!(
            status(&state, "GET", &amelding, token, "").await,
            StatusCode::FORBIDDEN,
            "{name} skulle nådd a-meldingen"
        );
    }
}

// ---------------------------------------------------------------------
// Custom roles (#60).
// ---------------------------------------------------------------------

/// "Someone who only invoices" — a role we never thought of, composed by
/// the company itself, and it works.
#[tokio::test]
async fn a_custom_role_grants_exactly_what_it_says() {
    let Some((state, idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };

    let (code, response) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/roles"),
        &admin,
        r#"{"navn":"Fakturaansvarlig",
            "rettigheter":["FAKTURA_LES","FAKTURA_SKRIV","RESKONTRO_LES"]}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");

    // Give the role to somebody.
    let sub = format!("faktura|{}", Uuid::new_v4());
    let p = regnmed_db::ensure_person(&state.pool, &sub, Some("Fakturafolk"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, p, "Fakturaansvarlig")
        .await
        .unwrap();
    let token = idp.token(&sub, "Fakturafolk");

    // What the role grants.
    for uri in ["/companies/{c}/invoices", "/companies/{c}/parties"] {
        let uri = uri.replace("{c}", &company.to_string());
        assert_ne!(
            status(&state, "GET", &uri, &token, "").await,
            StatusCode::FORBIDDEN,
            "rollen skulle gitt {uri}"
        );
    }
    // And everything it does not — including neighbouring features it is
    // easy to assume come along.
    for uri in [
        "/companies/{c}/vouchers",
        "/companies/{c}/reports/saldobalanse?from=2026-01-01&to=2026-12-31",
        "/companies/{c}/products",
        "/companies/{c}/payroll",
        "/companies/{c}/bank/reconciliation?account=1920",
        "/companies/{c}/access",
    ] {
        let uri = uri.replace("{c}", &company.to_string());
        assert_eq!(
            status(&state, "GET", &uri, &token, "").await,
            StatusCode::FORBIDDEN,
            "rollen skulle IKKE gitt {uri}"
        );
    }
}

/// A role that can change access can give itself everything else. So
/// those rettigheter cannot go into a custom role at all — refused when
/// the role is created, not merely ignored on lookup.
#[tokio::test]
async fn access_governing_rights_cannot_be_delegated() {
    let Some((state, _idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    for farlig in [
        "MEDLEM_ADMIN",
        "SELSKAP_ADMIN",
        "OPPDRAG_ADMIN",
        "INTEGRASJON_ADMIN",
    ] {
        let (code, response) = json_call(
            &state,
            "POST",
            &format!("/companies/{company}/roles"),
            &admin,
            &format!(r#"{{"navn":"Farlig {farlig}","rettigheter":["{farlig}"]}}"#),
        )
        .await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{farlig}: {response}");
        assert!(
            response["error"]
                .as_str()
                .unwrap_or_default()
                .contains("hvem som har tilgang"),
            "{response}"
        );
    }

    // And a name that is not in the vocabulary is refused loudly here —
    // a human is writing, and a role that silently lacks half its
    // contents is worse than an error message.
    let (code, response) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/roles"),
        &admin,
        r#"{"navn":"Tullerolle","rettigheter":["FAKTURA_ALT"]}"#,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{response}");
    assert!(
        response["error"]
            .as_str()
            .unwrap_or_default()
            .contains("ukjent rettighet"),
        "{response}"
    );
}

/// Every built-in role explains itself (#79): the invitation guidance
/// renders these texts, and an empty one would leave the admin guessing
/// what they are granting.
#[tokio::test]
async fn every_builtin_role_describes_itself() {
    let Some((state, _idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let (code, response) = json_call(
        &state,
        "GET",
        &format!("/companies/{company}/roles"),
        &admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    let innebygde = response["innebygde"].as_array().unwrap();
    assert!(!innebygde.is_empty());
    for role in innebygde {
        let description = role["beskrivelse"].as_str().unwrap_or_default();
        assert!(
            !description.is_empty(),
            "rollen {} mangler beskrivelse",
            role["navn"]
        );
    }
}

/// A deactivated role grants nothing — that is how a role is "removed"
/// without losing the history of who held it.
#[tokio::test]
async fn a_deactivated_role_grants_no_access() {
    let Some((state, idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let (_, response) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/roles"),
        &admin,
        r#"{"navn":"Midlertidig","rettigheter":["FAKTURA_LES"]}"#,
    )
    .await;
    let role_id = response["role_id"].as_str().unwrap().to_string();

    let sub = format!("midl|{}", Uuid::new_v4());
    let p = regnmed_db::ensure_person(&state.pool, &sub, Some("Midl"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, p, "Midlertidig")
        .await
        .unwrap();
    let token = idp.token(&sub, "Midl");
    let uri = format!("/companies/{company}/invoices");
    assert_ne!(
        status(&state, "GET", &uri, &token, "").await,
        StatusCode::FORBIDDEN
    );

    let (code, _) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/roles/{role_id}/deactivate"),
        &admin,
        "{}",
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    // The membership stands, but the role grants nothing now. Note 404,
    // not 403: without a single rettighet the person is no longer someone
    // who "has access, but not enough".
    assert_ne!(
        status(&state, "GET", &uri, &token, "").await,
        StatusCode::OK,
        "en deaktivert rolle skal ikke gi tilgang"
    );
}

// ---------------------------------------------------------------------
// No platform administrator (#57).
// ---------------------------------------------------------------------

/// No access route crosses a company boundary. The strongest role there
/// is — admin — is a COMPLETE stranger in the neighbouring company: 404
/// on everything, exactly like someone with no access anywhere.
///
/// The test is the decision's guard, not merely its illustration: a
/// future platform role, a wildcard route in the access lookup or a
/// forgotten company_id filter would all show up here. Should that
/// decision ever be reversed, this test must be changed deliberately —
/// and docs/auth.md §8 along with it.
#[tokio::test]
async fn an_admin_crosses_no_company_boundary() {
    let Some((state, _idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let nabo = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Naboselskapet AS")
        .await
        .unwrap();

    for uri in LESING {
        let uri = uri.replace("{c}", &nabo.to_string());
        assert_eq!(
            status(&state, "GET", &uri, &admin, "").await,
            StatusCode::NOT_FOUND,
            "admin i et annet selskap skulle fått 404 på {uri}"
        );
    }
    for (method, uri, body) in SKRIVING {
        let uri = uri.replace("{c}", &nabo.to_string());
        assert_eq!(
            status(&state, method, &uri, &admin, body).await,
            StatusCode::NOT_FOUND,
            "admin i et annet selskap skulle fått 404 på {method} {uri}"
        );
    }
    for (method, uri, body) in ADMIN {
        let uri = uri.replace("{c}", &nabo.to_string());
        assert_eq!(
            status(&state, method, &uri, &admin, body).await,
            StatusCode::NOT_FOUND,
            "admin i et annet selskap skulle fått 404 på {method} {uri}"
        );
    }
    // Payroll reads are not in LESING (the `les` role is denied payroll).
    let uri = format!("/companies/{nabo}/tax-cards");
    assert_eq!(
        status(&state, "GET", &uri, &admin, "").await,
        StatusCode::NOT_FOUND,
        "admin i et annet selskap skulle fått 404 på {uri}"
    );

    // And /me does not mention the neighbouring company — the access list
    // is the companies the person can actually act for, no more.
    let (code, me) = json_call(&state, "GET", "/me", &admin, "").await;
    assert_eq!(code, StatusCode::OK);
    let ids: Vec<&str> = me["companies"]
        .as_array()
        .expect("companies")
        .iter()
        .filter_map(|c| c["company_id"].as_str())
        .collect();
    assert!(ids.contains(&company.to_string().as_str()));
    assert!(
        !ids.contains(&nabo.to_string().as_str()),
        "/me skulle ikke nevnt naboselskapet"
    );
}

/// The emergency procedure (#57, migration 0040) leaves a trail that is
/// named for what it is — and an emergency entry without a consent
/// reference is refused by the database itself. Without that, the access
/// log could lie about the very entry it exists to catch.
#[tokio::test]
async fn the_emergency_procedure_requires_a_reference_and_names_itself() {
    let Some((state, idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let sub = format!("gjenoppretting|{}", Uuid::new_v4());
    let p = regnmed_db::ensure_person(&state.pool, &sub, Some("Ny Admin"), None)
        .await
        .unwrap();

    // Without a reference: refused by the check constraint.
    let without = sqlx::query(
        "insert into company_member_change
             (id, company_id, person_id, endring, til_rolle, kilde)
         values ($1,$2,$3,'lagt_til','admin','nodprosedyre')",
    )
    .bind(Uuid::new_v4())
    .bind(company)
    .bind(p)
    .execute(&state.pool)
    .await;
    assert!(
        without.is_err(),
        "et nødinnslag uten samtykkereferanse skulle vært avvist"
    );

    // The procedure as documented in docs/auth.md §8.
    let mut tx = state.pool.begin().await.unwrap();
    sqlx::query(
        "insert into company_member (company_id, person_id, role)
         values ($1,$2,'admin')
         on conflict (company_id, person_id)
             do update set role = 'admin', active = true",
    )
    .bind(company)
    .bind(p)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "insert into company_member_change
             (id, company_id, person_id, endring, til_rolle, kilde, notat)
         values ($1,$2,$3,'lagt_til','admin','nodprosedyre',
                 'Samtykke fra styreleder 2026-07-28, ref SAK-123')",
    )
    .bind(Uuid::new_v4())
    .bind(company)
    .bind(p)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // Access works, and the trail stands with its kilde and reference —
    // visible through the same endpoint as every other access change.
    let token = idp.token(&sub, "Ny Admin");
    assert_eq!(
        status(
            &state,
            "GET",
            &format!("/companies/{company}/access"),
            &token,
            ""
        )
        .await,
        StatusCode::OK
    );
    let (_, hist) = json_call(
        &state,
        "GET",
        &format!("/companies/{company}/access/history"),
        &admin,
        "",
    )
    .await;
    let innslag = hist["endringer"]
        .as_array()
        .expect("endringer")
        .iter()
        .find(|e| e["kilde"] == "nodprosedyre")
        .expect("nødinnslaget skulle stått i tilgangsloggen");
    assert!(
        innslag["notat"]
            .as_str()
            .unwrap_or_default()
            .contains("SAK-123"),
        "referansen skulle fulgt innslaget: {innslag}"
    );
}

// ---------------------------------------------------------------------
// One transaction per role change (#62).
// ---------------------------------------------------------------------

/// A role that exists without the change log explaining how is exactly
/// what the log exists to make impossible. If writing the log fails, the
/// role must not come into being.
///
/// The failure is provoked the way it would arise in production:
/// `utfort_av` points at a person who does not exist, and the foreign key
/// rejects the log row — i.e. the third step, after both the role and its
/// rettigheter have been written.
#[tokio::test]
async fn a_role_without_a_log_row_never_comes_into_being() {
    let Some((state, _idp, company, _admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let spokelse = Uuid::new_v4();
    let res = regnmed_db::roles::create(
        &state.pool,
        company,
        "Halvferdig",
        &["FAKTURA_LES".to_string()],
        spokelse,
        "Testadmin",
    )
    .await;
    assert!(res.is_err(), "loggraden skulle ikke gått gjennom");

    let roller = regnmed_db::roles::list_roller(&state.pool, company)
        .await
        .unwrap();
    assert!(
        !roller.iter().any(|r| r.name == "Halvferdig"),
        "rollen står igjen uten spor i loggen: {:?}",
        roller.iter().map(|r| &r.name).collect::<Vec<_>>()
    );
}

/// The access guard must never see the rettighet list mid-rewrite.
///
/// `set_rights` is `delete` + `insert`; outside a transaction a
/// concurrent lookup can read in between and see an EMPTY list — whoever
/// holds the role loses access for a moment, at random, in an entirely
/// different request.
///
/// The test holds the role locked the way a concurrent change would, and
/// reads while the write stands waiting: the answer must be the old list,
/// the whole time. Without the lock and the transaction the write gets
/// past immediately, and the read sees either nothing or the new list —
/// both fail here.
#[tokio::test]
async fn rights_are_never_read_half_written() {
    let Some((state, _idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let (code, response) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/roles"),
        &admin,
        r#"{"navn":"Kasserer","rettigheter":["FAKTURA_LES","FAKTURA_SKRIV"]}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    let role_id: Uuid = response["role_id"].as_str().unwrap().parse().unwrap();
    let name = vec!["Kasserer".to_string()];

    let sortert = |mut r: Vec<String>| {
        r.sort();
        r
    };
    let som_skriver = regnmed_db::ensure_person(
        &state.pool,
        &format!("skriver|{}", Uuid::new_v4()),
        Some("Skriver"),
        None,
    )
    .await
    .unwrap();

    // Lock the role, the way a concurrent rettighet change does.
    let mut lock = state.pool.begin().await.unwrap();
    sqlx::query("select id from company_role where id = $1 for update")
        .bind(role_id)
        .fetch_one(&mut *lock)
        .await
        .unwrap();

    // The change starts — and does not get past the lock.
    let pool = state.pool.clone();
    let skriver = tokio::spawn(async move {
        regnmed_db::roles::set_rights(
            &pool,
            company,
            role_id,
            &["RESKONTRO_LES".to_string()],
            som_skriver,
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    for i in 0..20 {
        let sett = regnmed_db::roles::rights_for(&state.pool, company, &name)
            .await
            .unwrap();
        assert_eq!(
            sortert(sett),
            ["FAKTURA_LES", "FAKTURA_SKRIV"],
            "oppslag {i} så noe annet enn den gamle listen mens endringen pågikk"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }

    lock.commit().await.unwrap();
    skriver.await.unwrap().unwrap();
    let sett = regnmed_db::roles::rights_for(&state.pool, company, &name)
        .await
        .unwrap();
    assert_eq!(
        sortert(sett),
        ["RESKONTRO_LES"],
        "den nye listen skulle stått"
    );
}

/// The name is taken — and it must say precisely that. The unique
/// violation is recognised by SQLSTATE, not by the constraint name, so a
/// rename in a later migration cannot turn the message into a 500.
#[tokio::test]
async fn a_duplicate_role_name_says_the_name_is_taken() {
    let Some((state, _idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    let body = r#"{"navn":"Kontrollør","rettigheter":["FAKTURA_LES"]}"#;
    let (code, response) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/roles"),
        &admin,
        body,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");

    let (code, response) = json_call(
        &state,
        "POST",
        &format!("/companies/{company}/roles"),
        &admin,
        body,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{response}");
    assert!(
        response["error"]
            .as_str()
            .unwrap_or_default()
            .contains("allerede en rolle"),
        "{response}"
    );
}

/// Built-in names cannot be hijacked — a custom "admin" would shadow the
/// real one.
#[tokio::test]
async fn built_in_role_names_are_reserved() {
    let Some((state, _idp, company, admin, _bookkeeping, _les)) = setup().await else {
        return;
    };
    for name in ["admin", "les", "bokforing", "ansatt", "revisor"] {
        let (code, response) = json_call(
            &state,
            "POST",
            &format!("/companies/{company}/roles"),
            &admin,
            &format!(r#"{{"navn":"{name}","rettigheter":["FAKTURA_LES"]}}"#),
        )
        .await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{name}: {response}");
    }
}

/// Trekkpålegg (docs/trekkpalegg.md §3 point 4): who owes what is for
/// LONN_LES, registering is LONN_SKRIV, attesting needs ATTESTERING_UTFOR
/// AND LONN_LES. Every body below is valid, so a 403 is the guard and not
/// an extractor.
#[tokio::test]
async fn garnishments_are_for_payroll_readers_only() {
    let Some((state, idp, company, admin, bookkeeping, les)) = setup().await else {
        return;
    };
    let employee = person_with_role(&state, &idp, company, "ansatt").await;
    let c = company.to_string();
    let some = Uuid::new_v4();
    let reads = [
        format!("/companies/{c}/payroll/garnishments"),
        format!("/companies/{c}/payroll/garnishments/letters/{some}"),
    ];
    for uri in &reads {
        for (name, token) in [("les", &les), ("ansatt", &employee)] {
            assert_eq!(
                status(&state, "GET", uri, token, "").await,
                StatusCode::FORBIDDEN,
                "{name} skulle vært nektet {uri}"
            );
        }
    }
    assert_eq!(
        status(&state, "GET", &reads[0], &bookkeeping, "").await,
        StatusCode::OK
    );
    assert_eq!(
        status(&state, "GET", &reads[0], &admin, "").await,
        StatusCode::OK
    );

    let writes = [
        (
            "POST",
            format!("/companies/{c}/payroll/garnishments/letters?filename=brev.pdf"),
            "%PDF-1.4".to_string(),
        ),
        (
            "PUT",
            format!("/companies/{c}/payroll/garnishment-settings"),
            "{}".to_string(),
        ),
        (
            "POST",
            format!("/companies/{c}/payroll/garnishments/fetch"),
            String::new(),
        ),
        (
            "POST",
            format!("/companies/{c}/payroll/garnishments/{some}/stop"),
            "{}".to_string(),
        ),
        (
            "POST",
            format!("/companies/{c}/payroll/garnishments/{some}/versions/1/attest"),
            r#"{"godkjent":true}"#.to_string(),
        ),
    ];
    for (method, uri, body) in &writes {
        for (name, token) in [("les", &les), ("ansatt", &employee)] {
            assert_eq!(
                status(&state, method, uri, token, body).await,
                StatusCode::FORBIDDEN,
                "{name} skulle vært nektet {method} {uri}"
            );
        }
    }
    // Bokføring may: the attempt reaches the handler and fails on the
    // unknown order, not on the guard.
    assert_eq!(
        status(&state, "POST", &writes[2].1, &bookkeeping, "{}").await,
        StatusCode::BAD_REQUEST
    );
}
