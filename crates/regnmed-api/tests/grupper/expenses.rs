//! Utlegg og kjøregodtgjørelse end to end: immutable receipt from
//! submission, one-way decisions (avvisning requires note), approval
//! posting kostnad + mva mot mellomregning with the receipt attached
//! to the voucher, kjøregodtgjørelse from the dated satsregister with
//! the trekkpliktige del surfaced as a warning, and utbetaling posting
//! mellomregning mot bank. Requires DATABASE_URL (skips otherwise).

use crate::common::{
    TestIdp, give_parties_address, make_invoiceable, test_state, unique_orgnumber,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<String>,
) -> (StatusCode, serde_json::Value) {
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
async fn expenses_flow() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Reisende Medarbeider"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Utlegg AS")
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
        ("7790", "Annen kostnad"),
        ("7100", "Bilgodtgjørelse"),
        ("2710", "Inngående mva"),
        ("2910", "Gjeld til ansatte"),
        ("1920", "Bank"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let token = idp.token(&sub, "Reisende Medarbeider");
    let base = format!("/companies/{company}/expenses");

    // Utlegg with a receipt, uploaded as a raw body.
    let receipt = b"kvittering: taxi 625,00 kr inkl. mva".to_vec();
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "{base}/utlegg?filename=taxi.txt&dato=2026-07-01&belop_ore=62500&beskrivelse=Taxi%20kundebes%C3%B8k"
                ))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "text/plain")
                .body(Body::from(receipt.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let made: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let expense_id = made["expense_id"].as_str().unwrap().to_string();

    // The same receipt again is a double submission, not a second claim.
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "{base}/utlegg?filename=taxi-igjen.txt&dato=2026-07-01&belop_ore=62500&beskrivelse=Taxi"
                ))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "text/plain")
                .body(Body::from(receipt.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let message = String::from_utf8_lossy(&bytes);
    assert!(message.contains("allerede sendt inn"), "{message}");
    // A double tap: the second submission of the same receipt waits on
    // the per-company-and-hash advisory lock, then sees the first claim.
    // Held from outside here, so the wait is observed, not hoped for.
    let parking = b"kvittering: parkering 99,00 kr".to_vec();
    let upload = |name: &str| {
        router(state.clone()).oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "{base}/utlegg?filename={name}&dato=2026-07-02&belop_ore=9900&beskrivelse=Parkering"
                ))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "text/plain")
                .body(Body::from(parking.clone()))
                .unwrap(),
        )
    };
    assert_eq!(upload("p1.txt").await.unwrap().status(), StatusCode::OK);
    let mut held = state.pool.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1::text || encode($2, 'hex'), 0))")
        .bind(company)
        .bind(regnmed_core::hash::sha256(&parking).to_vec())
        .execute(&mut *held)
        .await
        .unwrap();
    let second = tokio::spawn(upload("p2.txt"));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !second.is_finished(),
        "the second submission must wait for the lock"
    );
    held.rollback().await.unwrap();
    assert_eq!(
        second.await.unwrap().unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // A missing amount is a sentence, not a deserializer error.
    let (status, body) = request(
        &state,
        "POST",
        &format!("{base}/kjoring"),
        &token,
        Some(serde_json::json!({ "dato": "2026-07-01", "beskrivelse": "Tur" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body.to_string().contains("oppgi antall kilometer"),
        "{body}"
    );

    // Receipt round-trips integrity-checked; content is DB-immutable.
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .uri(format!("{base}/{expense_id}/receipt"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(bytes.to_vec(), receipt);
    let tamper = sqlx::query("update expense set receipt_content = 'forfalsket' where id = $1")
        .bind(Uuid::parse_str(&expense_id).unwrap())
        .execute(&state.pool)
        .await;
    assert!(tamper.is_err(), "receipt is immutable from submission");
    let tamper = sqlx::query("delete from expense where id = $1")
        .bind(Uuid::parse_str(&expense_id).unwrap())
        .execute(&state.pool)
        .await;
    assert!(tamper.is_err(), "claims are never deleted");

    // Approve with inngående mva (code 1, 25 %): 625 = 500 + 125.
    let (status, approved) = request(
        &state,
        "POST",
        &format!("{base}/{expense_id}/approve"),
        &token,
        Some(serde_json::json!({ "mva_kode": "1" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {approved}");
    assert!(approved["warning"].is_null());
    assert_eq!(balance(&state, company, "7790").await, 500_00);
    assert_eq!(balance(&state, company, "2710").await, 125_00);
    assert_eq!(balance(&state, company, "2910").await, -625_00);
    // The receipt followed the claim onto the voucher (oppbevaring).
    let attachment_count: i64 = sqlx::query_scalar(
        "select count(*) from attachment a
         join voucher v on v.id = a.voucher_id
         where v.company_id = $1 and a.filename = 'taxi.txt'",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(attachment_count, 1);
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{expense_id}/approve"),
        &token,
        Some("{}".to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "decisions are one-way");

    // The form asks for the satser first, so it can show the amount.
    let (status, rate) = request(
        &state,
        "GET",
        &format!("{base}/kjoring?dato=2026-03-10"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rate}");
    assert_eq!(rate["sats_ore_per_km"], 530);
    assert_eq!(rate["trekkfri_ore_per_km"], 350);

    // Kjøregodtgjørelse: 120 km on 2026-03-10 → 5,30/3,50 kr satser.
    let (status, made) = request(
        &state,
        "POST",
        &format!("{base}/kjoring"),
        &token,
        Some(
            serde_json::json!({
                "dato": "2026-03-10", "beskrivelse": "Oslo–Drammen t/r, kundemøte", "km": 120,
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {made}");
    assert_eq!(made["belop_ore"], 63_600);
    assert_eq!(made["trekkpliktig_ore"], 21_600);
    let run_id = made["expense_id"].as_str().unwrap().to_string();
    // Before the register's coverage: refused loudly, never guessed.
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/kjoring"),
        &token,
        Some(
            serde_json::json!({ "dato": "2024-03-10", "beskrivelse": "Gammel tur", "km": 10 })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The claimant is no employee, so nothing will report the allowance:
    // approval says so, out loud.
    let (status, approved) = request(
        &state,
        "POST",
        &format!("{base}/{run_id}/approve"),
        &token,
        Some("{}".to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        approved["warning"]
            .as_str()
            .unwrap()
            .contains("ikke ansatt under Lønn"),
        "warning: {approved}"
    );
    assert_eq!(balance(&state, company, "7100").await, 636_00);

    // Avvisning requires a note; the note sticks.
    let (status, made) = request(
        &state,
        "POST",
        &format!("{base}/kjoring"),
        &token,
        Some(
            serde_json::json!({ "dato": "2026-07-02", "beskrivelse": "Privat tur", "km": 30 })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let privat_id = made["expense_id"].as_str().unwrap().to_string();
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{privat_id}/reject"),
        &token,
        Some(serde_json::json!({ "note": "  " }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "tom begrunnelse avvises");
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{privat_id}/reject"),
        &token,
        Some(serde_json::json!({ "note": "privat kjøring dekkes ikke" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Illegal transition straight in the database: trigger says no.
    let tamper = sqlx::query("update expense set status = 'utbetalt' where id = $1")
        .bind(Uuid::parse_str(&privat_id).unwrap())
        .execute(&state.pool)
        .await;
    assert!(tamper.is_err(), "avvist → utbetalt is not a transition");

    // Utbetaling: mellomregning → bank, one-way; pay of innsendt fails.
    let (status, paid) = request(
        &state,
        "POST",
        &format!("{base}/{expense_id}/pay"),
        &token,
        Some(serde_json::json!({ "dato": "2026-07-05" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {paid}");
    assert_eq!(
        balance(&state, company, "2910").await,
        -636_00,
        "kjøringen står igjen"
    );
    assert_eq!(balance(&state, company, "1920").await, -625_00);
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{expense_id}/pay"),
        &token,
        Some("{}".to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "already paid");

    // The list tells the whole story, and the chain verifies.
    let (_, listed) = request(&state, "GET", &base, &token, None).await;
    let statuses: Vec<String> = listed["expenses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["status"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(statuses.len(), 4);
    assert!(statuses.contains(&"utbetalt".into()));
    assert!(statuses.contains(&"godkjent".into()));
    assert!(statuses.contains(&"avvist".into()));
    assert_eq!(listed["total"], 4);
    assert_eq!(listed["counts"]["utbetalt"], 1);
    assert_eq!(listed["counts"]["godkjent"], 1);
    assert_eq!(listed["counts"]["avvist"], 1);
    assert_eq!(listed["counts"]["innsendt"], 1, "the parking claim");
    // The tabs: «åpne» is what still owes money, the rest are done.
    let (_, open) = request(
        &state,
        "GET",
        &format!("{base}?status=apne&limit=1&offset=5"),
        &token,
        None,
    )
    .await;
    assert_eq!(
        open["total"], 2,
        "a page past the end still knows the total"
    );
    assert!(open["expenses"].as_array().unwrap().is_empty());
    let (_, open) = request(&state, "GET", &format!("{base}?status=apne"), &token, None).await;
    let open_ids: Vec<&str> = open["expenses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["expense_id"].as_str().unwrap())
        .collect();
    assert!(open_ids.contains(&run_id.as_str()), "{open}");
    let (status, _) = request(&state, "GET", &format!("{base}?status=tull"), &token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // One claim, with both vouchers it produced.
    let (status, one) = request(&state, "GET", &format!("{base}/{expense_id}"), &token, None).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["status"], "utbetalt");
    assert!(
        one["voucher"].is_string() && one["utbetalt_voucher"].is_string(),
        "{one}"
    );
    assert_ne!(one["voucher"], one["utbetalt_voucher"]);
    let report = regnmed_db::verify_chain(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(report.vouchers_checked, 3, "utlegg + kjøring + utbetaling");
}

async fn upload(
    state: &AppState,
    uri: &str,
    method: &str,
    bearer: &str,
    bytes: &[u8],
) -> (StatusCode, serde_json::Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "image/jpeg")
                .body(Body::from(bytes.to_vec()))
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

/// Drafts: a receipt saved at once and finished later, invisible to
/// everyone but its claimant and whoever entered it, frozen from
/// submission; dimensions onto the voucher; a trip with route,
/// passengers and its tolls; filing on someone's behalf under four eyes.
#[tokio::test]
async fn expense_drafts_flow() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Utkast AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("7790", "Annen kostnad"),
        ("7100", "Bilgodtgjørelse"),
        ("2910", "Gjeld til ansatte"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::create_dimension(
        &state.pool,
        company,
        "prosjekt",
        "P1",
        "Kundeprosjekt",
        None,
    )
    .await
    .unwrap();
    let mut people = Vec::new();
    for (name, role) in [("Admin Utkast", "admin"), ("Ansatt Utkast", "ansatt")] {
        let sub = format!("test|{}", Uuid::new_v4());
        let id = regnmed_db::ensure_person(&state.pool, &sub, Some(name), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, id, role)
            .await
            .unwrap();
        people.push((id, idp.token(&sub, name)));
    }
    let (admin, admin_token) = people[0].clone();
    let (employee, employee_token) = people[1].clone();
    let base = format!("/companies/{company}/expenses");

    // A photo alone is a draft: no date, no amount, nothing promised yet.
    let photo = format!("jpeg {}", Uuid::new_v4()).into_bytes();
    let (status, made) = upload(
        &state,
        &format!("{base}/receipts?filename=taxi.jpg"),
        "POST",
        &employee_token,
        &photo,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let draft = made["expense_id"].as_str().unwrap().to_string();
    let (_, got) = request(
        &state,
        "GET",
        &format!("{base}/{draft}"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(got["status"], "utkast");
    assert_eq!(got["editable"], true);
    assert!(got["dato"].is_null());

    // Drafts stay out of the ordinary lists and are nobody else's business.
    let (_, open) = request(
        &state,
        "GET",
        &format!("{base}?status=apne"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(open["expenses"].as_array().unwrap().len(), 0);
    let (_, drafts) = request(
        &state,
        "GET",
        &format!("{base}?status=utkast"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(drafts["counts"]["utkast"], 1);
    let (status, _) = request(
        &state,
        "GET",
        &format!("{base}/{draft}"),
        &admin_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "someone else's draft");
    let (status, _) = request(
        &state,
        "GET",
        &format!("{base}/{draft}/receipt"),
        &admin_token,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "nor its receipt, even with UTLEGG_LES_ALLE"
    );
    let (status, _) = request(
        &state,
        "PUT",
        &format!("{base}/{draft}"),
        &admin_token,
        Some(serde_json::json!({ "beskrivelse": "kapret" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Incomplete: refused with the missing thing named.
    let (status, body) = request(
        &state,
        "POST",
        &format!("{base}/{draft}/submit"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("velg dato"), "{body}");

    let fields = |project: &str| {
        serde_json::json!({
            "dato": "2026-07-03", "belop_ore": 31_200, "beskrivelse": "Taxi til kunde",
            "project": project, "billable": true,
        })
        .to_string()
    };
    let (status, body) = request(
        &state,
        "PUT",
        &format!("{base}/{draft}"),
        &employee_token,
        Some(fields("P9")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("ukjent prosjekt"), "{body}");
    let (status, _) = request(
        &state,
        "PUT",
        &format!("{base}/{draft}"),
        &employee_token,
        Some(fields("P1")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Rotated or cropped: the picture may still change.
    let cropped = format!("cropped {}", Uuid::new_v4()).into_bytes();
    let (status, _) = upload(
        &state,
        &format!("{base}/{draft}/receipt?filename=taxi.jpg"),
        "PUT",
        &employee_token,
        &cropped,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // ...but not into a picture another claim already has.
    let (status, other) = upload(
        &state,
        &format!("{base}/receipts?filename=b.jpg"),
        "POST",
        &employee_token,
        &photo,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the replaced photo is free again");
    let other = other["expense_id"].as_str().unwrap().to_string();
    let (status, body) = upload(
        &state,
        &format!("{base}/{other}/receipt?filename=c.jpg"),
        "PUT",
        &employee_token,
        &cropped,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body.to_string().contains("ligger allerede i et utkast"),
        "{body}"
    );

    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{draft}/submit"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // From submission the content is evidence — in the API and in the DB.
    let (status, body) = request(
        &state,
        "PUT",
        &format!("{base}/{draft}"),
        &employee_token,
        Some(fields("P1")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("kan ikke endres"), "{body}");
    let draft_id: Uuid = draft.parse().unwrap();
    for sql in [
        "update expense set project = null where id = $1",
        "update expense set status = 'utkast' where id = $1",
    ] {
        assert!(
            sqlx::query(sql)
                .bind(draft_id)
                .execute(&state.pool)
                .await
                .is_err(),
            "{sql}"
        );
    }

    // Approval puts the project on the cost line, not on the debt.
    let (status, approved) = request(
        &state,
        "POST",
        &format!("{base}/{draft}/approve"),
        &admin_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let tagged: Vec<(String, Option<String>)> = sqlx::query_as(
        "select a.number, d.code from expense x
         join entry e on e.voucher_id = x.voucher_id
         join account a on a.id = e.account_id
         left join dimension d on d.id = e.prosjekt_id
         where x.id = $1 order by a.number",
    )
    .bind(draft_id)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        tagged,
        vec![("2910".into(), None), ("7790".into(), Some("P1".into()))]
    );

    // A trip: round trip, zero-emission car, one colleague, and two
    // tolls — one with its receipt, one still waiting for AutoPASS.
    let (status, rates) = request(
        &state,
        "GET",
        &format!("{base}/kjoring?dato=2026-07-04&vehicle=motorsykkel"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rates["sats_ore_per_km"], 295);
    assert_eq!(rates["passenger_rate_ore_per_km"], 100);
    let (status, made) = request(
        &state,
        "POST",
        &base,
        &employee_token,
        Some(
            serde_json::json!({
                "kind": "kjoring", "dato": "2026-07-04", "beskrivelse": "Kundemøte",
                "route_from": "Storgata 1, Oslo", "route_to": "Bragernes torg, Drammen",
                "round_trip": true, "km": 100, "vehicle": "bil_utslippsfri",
                "passengers": ["Kari Kollega"],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let trip = made["expense_id"].as_str().unwrap().to_string();
    let mut tolls = Vec::new();
    for what in ["Bompenger Oslo", "Rushtidsavgift"] {
        let (status, made) = request(
            &state,
            "POST",
            &base,
            &employee_token,
            Some(serde_json::json!({
                "trip_expense_id": trip, "dato": "2026-07-04", "beskrivelse": what, "belop_ore": 4_500,
            }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{made}");
        tolls.push(made["expense_id"].as_str().unwrap().to_string());
    }
    let toll_receipt = format!("autopass {}", Uuid::new_v4()).into_bytes();
    let (status, _) = upload(
        &state,
        &format!("{base}/{}/receipt?filename=bom.pdf", tolls[0]),
        "PUT",
        &employee_token,
        &toll_receipt,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, done) = request(
        &state,
        "POST",
        &format!("{base}/{trip}/submit"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    // 100 km × (5,30 + 1,00) kr, of which (3,50 + 1,00) kr is trekkfri.
    assert_eq!(done["belop_ore"], 63_000);
    assert_eq!(done["trekkpliktig_ore"], 18_000);
    assert_eq!(done["costs_submitted"], 1);
    assert_eq!(done["costs_waiting"].as_array().unwrap().len(), 1, "{done}");
    let (_, costs) = request(
        &state,
        "GET",
        &format!("{base}?trip={trip}"),
        &employee_token,
        None,
    )
    .await;
    let statuses: Vec<&str> = costs["expenses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses.len(), 2);
    assert!(statuses.contains(&"innsendt") && statuses.contains(&"utkast"));
    let (_, got) = request(
        &state,
        "GET",
        &format!("{base}/{trip}"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(got["passenger_rate_ore_per_km"], 100);
    assert_eq!(got["vehicle"], "bil_utslippsfri");
    let (status, approved) = request(
        &state,
        "POST",
        &format!("{base}/{trip}/approve"),
        &admin_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let line: String = sqlx::query_scalar(
        "select e.description from expense x join entry e on e.voucher_id = x.voucher_id
         join account a on a.id = e.account_id where x.id = $1 and a.number = '7100'",
    )
    .bind(trip.parse::<Uuid>().unwrap())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert!(
        line.contains("Storgata 1, Oslo–Bragernes torg, Drammen t/r")
            && line.contains("Kari Kollega"),
        "{line}"
    );

    // On someone's behalf: only for those who handle claims, only for
    // members, and the one who entered it is no second pair of eyes.
    let stranger = regnmed_db::ensure_person(
        &state.pool,
        &format!("test|{}", Uuid::new_v4()),
        Some("Fremmed"),
        None,
    )
    .await
    .unwrap();
    let on_behalf =
        |who: Uuid| serde_json::json!({ "kind": "kjoring", "person_id": who }).to_string();
    let (status, _) = request(
        &state,
        "POST",
        &base,
        &employee_token,
        Some(on_behalf(admin)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an ansatt files only their own"
    );
    let (status, _) = request(
        &state,
        "POST",
        &base,
        &admin_token,
        Some(on_behalf(stranger)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, made) = request(
        &state,
        "POST",
        &base,
        &admin_token,
        Some(serde_json::json!({
            "kind": "kjoring", "person_id": employee, "dato": "2026-07-05", "beskrivelse": "Lager",
            "route_from": "A", "route_to": "B", "km": 10,
        }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let filed = made["expense_id"].as_str().unwrap().to_string();
    let (_, got) = request(
        &state,
        "GET",
        &format!("{base}/{filed}"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(
        got["registered_by"], "Admin Utkast",
        "the claimant sees who entered it"
    );
    // Whoever entered the trip may add its tolls; the cost is the
    // claimant's like the trip.
    let (status, made) = request(
        &state,
        "POST",
        &base,
        &admin_token,
        Some(
            serde_json::json!({ "trip_expense_id": filed, "beskrivelse": "Bompenger", "belop_ore": 3_000 })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let toll: Uuid = made["expense_id"].as_str().unwrap().parse().unwrap();
    let toll_owner: Uuid = sqlx::query_scalar("select person_id from expense where id = $1")
        .bind(toll)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(toll_owner, employee);
    // A draft has no decision trail, not even written directly.
    assert!(
        sqlx::query("update expense set decided_by = 'x' where id = $1")
            .bind(toll)
            .execute(&state.pool)
            .await
            .is_err()
    );
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{filed}/submit"),
        &admin_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    regnmed_db::set_policy(&state.pool, company, true, None, None, None, "test")
        .await
        .unwrap();
    let (status, body) = request(
        &state,
        "POST",
        &format!("{base}/{filed}/approve"),
        &admin_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("fire øyne"), "{body}");

    // Discarding a trip takes its drafts along; nothing is deleted.
    let (_, made) = request(
        &state,
        "POST",
        &base,
        &employee_token,
        Some(serde_json::json!({ "kind": "kjoring" }).to_string()),
    )
    .await;
    let trip2 = made["expense_id"].as_str().unwrap().to_string();
    let (_, made) = request(
        &state,
        "POST",
        &base,
        &employee_token,
        Some(serde_json::json!({ "trip_expense_id": trip2 }).to_string()),
    )
    .await;
    let cost2: Uuid = made["expense_id"].as_str().unwrap().parse().unwrap();
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{trip2}/discard"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let status2: String = sqlx::query_scalar("select status from expense where id = $1")
        .bind(cost2)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(status2, "forkastet");
    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{trip2}/submit"),
        &employee_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "discarded is one way");
}

/// Kartverket and OpenRouteService stood in for by one local server,
/// answering in their documented shapes. Kartverket only knows the
/// street ("Storgata 1 …", "Bragernes torg 1 …"), so a field holding
/// "Company, street, postcode town" is found only by dropping the
/// company — which is what `locate` must do.
async fn start_map_services() -> String {
    use axum::Json;
    use axum::extract::Query;
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    let app = axum::Router::new()
        .route(
            "/sok",
            get(
                |Query(q): Query<std::collections::HashMap<String, String>>| async move {
                    let text = q.get("sok").cloned().unwrap_or_default();
                    let point = if text.starts_with("Storgata 1") {
                        serde_json::json!({ "lat": 59.9139, "lon": 10.7522 })
                    } else if text.starts_with("Bragernes torg 1") {
                        serde_json::json!({ "lat": 59.7433, "lon": 10.2032 })
                    } else {
                        return Json(serde_json::json!({ "adresser": [] }));
                    };
                    Json(serde_json::json!({ "adresser": [
                        { "adressetekst": text, "representasjonspunkt": point }
                    ]}))
                },
            ),
        )
        .route(
            "/enheter",
            get(|| async { Json(serde_json::json!({ "page": { "totalElements": 0 } })) }),
        )
        .route(
            "/v2/directions/driving-car/geojson",
            post(
                |headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(headers["authorization"], "test-key");
                    Json(serde_json::json!({ "features": [{
                        "properties": { "summary": { "distance": 41_873.2 } },
                        "geometry": { "coordinates": body["coordinates"] },
                    }]}))
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

#[tokio::test]
async fn a_trip_route_is_found_from_two_addresses() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Rute AS")
        .await
        .unwrap();
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Sjåfør"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "ansatt")
        .await
        .unwrap();
    let token = idp.token(&sub, "Sjåfør");
    let uri = format!(
        "/companies/{company}/expenses/route?from=Nordvik%20AS%2C%20Storgata%201%2C%200155%20OSLO&to=Bragernes%20torg%201%2C%203017%20DRAMMEN"
    );

    // Process-wide env: nextest gives every test its own process.
    unsafe {
        std::env::remove_var("ORS_API_KEY");
    }
    let (status, body) = request(&state, "GET", &uri, &token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["available"], false,
        "no key, no routing — the form asks for km"
    );

    let services = start_map_services().await;
    unsafe {
        std::env::set_var("ORS_API_KEY", "test-key");
        std::env::set_var("ORS_API_URL", &services);
        std::env::set_var("ADDRESS_API_URL", &services);
    }
    let (status, body) = request(&state, "GET", &uri, &token, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["km"], 42);
    assert_eq!(body["from"], serde_json::json!([59.9139, 10.7522]));
    // GeoJSON's [lon, lat] turned into the map's [lat, lon].
    assert_eq!(
        body["line"],
        serde_json::json!([[59.9139, 10.7522], [59.7433, 10.2032]])
    );

    let (status, body) = request(
        &state,
        "GET",
        &format!("/companies/{company}/expenses/route?from=Ingensteds%201&to=Bragernes%20torg%201"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body.to_string()
            .contains("fant ikke adressen «Ingensteds 1»"),
        "{body}"
    );

    // Suggestions: the customer register is RESKONTRO_LES territory, so
    // an employee filing a trip does not get it — an admin does.
    unsafe {
        std::env::set_var("BRREG_API_URL", &services);
    }
    regnmed_db::create_party(
        &state.pool,
        company,
        "leverandor",
        "Nordvik Grossist AS",
        None,
        None,
    )
    .await
    .unwrap();
    sqlx::query("update party set address = 'Industriveien 4, 3036 DRAMMEN' where company_id = $1")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    let names = |body: &serde_json::Value| -> Vec<String> {
        body["addresses"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["name"].as_str().map(String::from))
            .collect()
    };
    let suggest = format!("/companies/{company}/expenses/addresses?q=nordvik");
    let (_, body) = request(&state, "GET", &suggest, &token, None).await;
    assert!(names(&body).is_empty(), "{body}");
    let admin_sub = format!("test|{}", Uuid::new_v4());
    let admin = regnmed_db::ensure_person(&state.pool, &admin_sub, Some("Admin"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, admin, "admin")
        .await
        .unwrap();
    let (_, body) = request(
        &state,
        "GET",
        &suggest,
        &idp.token(&admin_sub, "Admin"),
        None,
    )
    .await;
    assert_eq!(names(&body), vec!["Nordvik Grossist AS"]);

    // Your own earlier addresses come first, even for an empty field.
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/expenses"),
        &token,
        Some(
            serde_json::json!({ "kind": "kjoring", "route_from": "Storgata 1, 0155 OSLO" })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = request(
        &state,
        "GET",
        &format!("/companies/{company}/expenses/addresses?q="),
        &token,
        None,
    )
    .await;
    assert_eq!(body["addresses"][0]["address"], "Storgata 1, 0155 OSLO");
}

/// The text-recognition sidecar and Enhetsregisteret, as stand-ins: the
/// sidecar "reads" what regnmed-ocr returned for its own test receipt,
/// and fails for a body that asks it to.
async fn start_reader() -> String {
    use axum::Json;
    use axum::body::Bytes;
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    let app = axum::Router::new()
        .route(
            "/read",
            post(|body: Bytes| async move {
                if body.ends_with(b"fail") {
                    return Err(StatusCode::INTERNAL_SERVER_ERROR);
                }
                Ok(Json(serde_json::json!({ "text": "REMA 1000 GRONLAND
Rema Gr?nland AS
Ora.nr: 915 933 149 MVA
Kvittering 12.11.2026 14:32
Kaffe filtermalt  89.90
TOTALT  157,70
Bankkort  157,70
Sum MVA  19.49" })))
            }),
        )
        .route(
            "/enheter/915933149",
            get(|| async {
                Json(serde_json::json!({
                    "organisasjonsnummer": "915933149", "navn": "REMA GRØNLAND AS",
                }))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

#[tokio::test]
async fn a_receipt_photo_prefills_the_draft() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Kvittering AS")
        .await
        .unwrap();
    let mut tokens = Vec::new();
    for name in ["Ansatt", "Kollega"] {
        let sub = format!("test|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some(name), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, person, "ansatt")
            .await
            .unwrap();
        tokens.push(idp.token(&sub, name));
    }
    let (me, colleague) = (&tokens[0], &tokens[1]);
    let photo = |tail: &str| [&[0xFF, 0xD8, 0xFF, 0xE0][..], tail.as_bytes()].concat();
    let (status, body) = upload(
        &state,
        &format!("/companies/{company}/expenses/receipts?filename=kvittering.jpg"),
        "POST",
        me,
        &photo("rema"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let uri = format!(
        "/companies/{company}/expenses/{}/suggestion",
        body["expense_id"].as_str().unwrap()
    );

    // Process-wide env: nextest gives every test its own process.
    unsafe {
        std::env::remove_var("OCR_URL");
    }
    let (status, body) = request(&state, "GET", &uri, me, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["source"], "ingen", "no sidecar, no reading: {body}");
    assert!(body["amount_ore"].is_null());

    let reader = start_reader().await;
    unsafe {
        std::env::set_var("OCR_URL", &reader);
        std::env::set_var("BRREG_API_URL", &reader);
    }
    let (status, body) = request(&state, "GET", &uri, me, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["source"], "ocr");
    assert_eq!(body["date"], "2026-11-12");
    assert_eq!(body["amount_ore"], 15770);
    // The registry's spelling, not the OCR's ASCII top line.
    assert_eq!(body["description"], "REMA GRØNLAND AS");
    let why = |field: &str| {
        body["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["field"] == field)
            .map(|r| r["why"].as_str().unwrap().to_string())
    };
    assert_eq!(why("amount_ore").as_deref(), Some("etter «totalt»"));
    assert!(why("description").unwrap().contains("Enhetsregisteret"));

    // A draft is its claimant's: a colleague learns nothing, not even
    // that it exists.
    let (status, _) = request(&state, "GET", &uri, colleague, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A sidecar that fails is a warning, never a broken form.
    let (_, made) = upload(
        &state,
        &format!("/companies/{company}/expenses/receipts?filename=b.jpg"),
        "POST",
        me,
        &photo("fail"),
    )
    .await;
    let (status, body) = request(
        &state,
        "GET",
        &format!(
            "/companies/{company}/expenses/{}/suggestion",
            made["expense_id"].as_str().unwrap()
        ),
        me,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["warnings"].to_string().contains("tekstgjenkjenningen"),
        "{body}"
    );
}

/// Billable claims are rebilled on the project customer's invoice
/// (docs/utlegg.md «Viderefakturering»): resold at the cost they booked
/// plus output VAT, or passed on as a disbursement outside the VAT base —
/// which only a claim approved without input VAT onto a balance account
/// may be. Each claim goes on one invoice, once.
#[tokio::test]
async fn billable_claims_are_rebilled_once() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Prosjekt Leder"), None)
        .await
        .unwrap();
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Rådgiver AS")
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
        ("1579", "Utlegg for kunder"),
        ("2700", "Utgående mva"),
        ("2710", "Inngående mva"),
        ("2910", "Gjeld til ansatte"),
        ("3000", "Salgsinntekt"),
        ("7100", "Bilgodtgjørelse"),
        ("7140", "Reisekostnad"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    let (_, customer) =
        regnmed_db::create_party(&state.pool, company, "kunde", "Kunden AS", None, None)
            .await
            .unwrap();
    give_parties_address(&state.pool, company).await;
    regnmed_db::create_dimension(
        &state.pool,
        company,
        "prosjekt",
        "P1",
        "Kundeprosjekt",
        Some(&customer),
    )
    .await
    .unwrap();

    let date = |d| chrono::NaiveDate::from_ymd_opt(2026, 8, d).unwrap();
    // One claim per treatment, each approved as its treatment needs.
    let claim =
        |kind: &'static str, day: u32, what: &'static str, amount: Option<i64>, km: Option<i64>| {
            let state = &state;
            async move {
                let draft = regnmed_db::ExpenseDraft {
                    date: Some(date(day)),
                    description: what.into(),
                    amount_ore: amount,
                    km,
                    route_from: km.map(|_| "Oslo".into()),
                    route_to: km.map(|_| "Drammen".into()),
                    project: Some("P1".into()),
                    billable: true,
                    ..Default::default()
                };
                let receipt = format!("kvittering {}", Uuid::new_v4());
                let id = regnmed_db::create_draft(
                    &state.pool,
                    company,
                    person,
                    person,
                    kind,
                    None,
                    &draft,
                    (kind == "utlegg").then(|| regnmed_db::Receipt {
                        filename: "k.txt",
                        content_type: "text/plain",
                        content: receipt.as_bytes(),
                    }),
                    "Prosjekt Leder",
                )
                .await
                .unwrap();
                regnmed_db::submit_expense(&state.pool, company, id)
                    .await
                    .unwrap();
                id
            }
        };
    let hotel = claim("utlegg", 3, "Hotell", Some(1_250_00), None).await;
    regnmed_db::approve_expense(
        &state.pool,
        company,
        hotel,
        "7140",
        Some("1"),
        &[],
        "2710",
        "2910",
        "PL",
        person,
    )
    .await
    .unwrap();
    let ticket = claim("utlegg", 4, "Billett i kundens navn", Some(500_00), None).await;
    regnmed_db::approve_expense(
        &state.pool,
        company,
        ticket,
        "1579",
        None,
        &[],
        "2710",
        "2910",
        "PL",
        person,
    )
    .await
    .unwrap();
    let trip = claim("kjoring", 5, "Til kunden", None, Some(120)).await;
    regnmed_db::approve_expense(
        &state.pool,
        company,
        trip,
        "7100",
        None,
        &[],
        "2710",
        "2910",
        "PL",
        person,
    )
    .await
    .unwrap();

    let token = idp.token(&sub, "Prosjekt Leder");

    // One receipt, several VAT rates: 115 kr food, 125 kr other goods and
    // 60 kr without a deduction. The parts must be the whole receipt.
    let shop = claim("utlegg", 6, "Handel til kunden", Some(300_00), None).await;
    let approve = |body: serde_json::Value| {
        let (state, token) = (&state, &token);
        async move {
            let path = format!("/companies/{company}/expenses/{shop}/approve");
            request(state, "POST", &path, token, Some(body.to_string())).await
        }
    };
    let food = serde_json::json!({ "mva_kode": "11", "belop_ore": 115_00 });
    let goods = serde_json::json!({ "mva_kode": "1", "belop_ore": 125_00 });
    let rest = serde_json::json!({ "belop_ore": 60_00 });
    for (wrong, says) in [
        (
            serde_json::json!({ "konto": "7140", "mva_fordeling": [food, goods] }),
            "summere",
        ),
        (
            serde_json::json!({ "konto": "7140", "mva_kode": "1", "mva_fordeling": [food, goods, rest] }),
            "ikke begge",
        ),
        (
            serde_json::json!({ "konto": "7140", "mva_fordeling": [
                food, goods, rest, { "belop_ore": 0 }] }),
            "over 0",
        ),
    ] {
        let (status, refused) = approve(wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(refused.to_string().contains(says), "{refused}");
    }
    let before = (
        balance(&state, company, "7140").await,
        balance(&state, company, "2710").await,
    );
    let (status, approved) =
        approve(serde_json::json!({ "konto": "7140", "mva_fordeling": [food, goods, rest] })).await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(balance(&state, company, "7140").await - before.0, 260_00);
    assert_eq!(balance(&state, company, "2710").await - before.1, 40_00);
    let posted: Vec<(i64, Option<String>)> = sqlx::query_as(
        "select e.amount_ore, e.vat_code from entry e
         join expense x on x.voucher_id = e.voucher_id where x.id = $1 order by e.line_no",
    )
    .bind(shop)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        posted,
        [
            (100_00, Some("11".into())),
            (100_00, Some("1".into())),
            (60_00, None),
            (15_00, None),
            (25_00, None),
            (-300_00, None),
        ]
    );

    let (status, billable) = request(
        &state,
        "GET",
        &format!("/companies/{company}/expenses/billable"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {billable}");
    let listed = billable["expenses"].as_array().unwrap();
    assert_eq!(listed.len(), 4);
    let of = |id: Uuid| {
        listed
            .iter()
            .find(|e| e["expense_id"] == id.to_string())
            .unwrap()
    };
    assert_eq!(
        of(hotel)["cost_ore"],
        1_000_00,
        "net of the input VAT deducted"
    );
    assert_eq!(
        of(hotel)["party_no"],
        customer.as_str(),
        "the project's customer"
    );
    assert_eq!(of(hotel)["can_disburse"], false);
    assert_eq!(of(shop)["cost_ore"], 260_00, "every part of the receipt");
    assert_eq!(of(shop)["can_disburse"], false);
    assert_eq!(of(ticket)["can_disburse"], true);
    assert_eq!(of(trip)["can_disburse"], false);

    let invoice = |expenses: serde_json::Value| {
        let state = &state;
        let token = &token;
        let customer = customer.clone();
        async move {
            request(
                state,
                "POST",
                &format!("/companies/{company}/invoices"),
                token,
                Some(
                    serde_json::json!({
                        "party_no": customer, "invoice_date": "2026-08-10",
                        "due_date": "2026-08-24", "lines": [], "expenses": expenses,
                    })
                    .to_string(),
                ),
            )
            .await
        }
    };
    // Input VAT was deducted on the hotel: it cannot also pass outside VAT.
    let (status, refused) =
        invoice(serde_json::json!([{ "expense_id": hotel, "treatment": "disbursement" }])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(refused.to_string().contains("videresalg"), "{refused}");

    let (status, issued) = invoice(serde_json::json!([
        { "expense_id": hotel, "treatment": "resale" },
        { "expense_id": ticket, "treatment": "disbursement" },
        { "expense_id": trip, "treatment": "resale" },
        { "expense_id": shop, "treatment": "resale" },
    ]))
    .await;
    assert_eq!(status, StatusCode::OK, "body: {issued}");
    // 1 000 + 636 + 260 kr resold with 25 % VAT, 500 kr passed on without.
    assert_eq!(issued["net_ore"], 1_000_00 + 636_00 + 260_00 + 500_00);
    assert_eq!(issued["vat_ore"], 250_00 + 159_00 + 65_00);
    assert_eq!(
        balance(&state, company, "1579").await,
        0,
        "the disbursement is cleared"
    );

    // Once: nothing is left to rebill, and a second invoice is refused.
    let (_, billable) = request(
        &state,
        "GET",
        &format!("/companies/{company}/expenses/billable"),
        &token,
        None,
    )
    .await;
    assert!(billable["expenses"].as_array().unwrap().is_empty());
    let (status, refused) =
        invoice(serde_json::json!([{ "expense_id": trip, "treatment": "resale" }])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        refused.to_string().contains("allerede viderefakturert"),
        "{refused}"
    );

    // Out of the VAT register: resold without VAT (code 7), never 25 %.
    regnmed_db::record_registrering(
        &state.pool,
        company,
        date(20),
        regnmed_db::Registrering {
            vat_registered: false,
            business_registered: true,
        },
        "manuell",
        Some("test"),
        "test",
    )
    .await
    .unwrap();
    let late = claim("kjoring", 21, "Ny tur", None, Some(10)).await;
    regnmed_db::approve_expense(
        &state.pool,
        company,
        late,
        "7100",
        None,
        &[],
        "2710",
        "2910",
        "PL",
        person,
    )
    .await
    .unwrap();
    let (status, issued) = request(
        &state,
        "POST",
        &format!("/companies/{company}/invoices"),
        &token,
        Some(
            serde_json::json!({
                "party_no": customer, "invoice_date": "2026-08-25", "due_date": "2026-09-08",
                "lines": [], "expenses": [{ "expense_id": late, "treatment": "resale" }],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {issued}");
    assert_eq!(issued["net_ore"], 53_00);
    assert_eq!(issued["vat_ore"], 0);
}

/// A business trip is one reiseregning (docs/utlegg.md «Reise og diett»):
/// times to the minute, a døgn table, the company's choice of rates, its
/// costs and drives hanging under it and going in with it — and the
/// state's country rate abroad converted at Norges Bank's rate on the
/// døgn's date, stored on the claim as evidence.
#[tokio::test]
async fn a_trip_is_one_reiseregning() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Reise AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("7150", "Diettkostnad"),
        ("7100", "Bilgodtgjørelse"),
        ("2910", "Gjeld til ansatte"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let sub = format!("test|{}", Uuid::new_v4());
    let admin = regnmed_db::ensure_person(&state.pool, &sub, Some("Reise Admin"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, admin, "admin")
        .await
        .unwrap();
    let token = idp.token(&sub, "Reise Admin");
    let base = format!("/companies/{company}/expenses");

    // The form's rates: trekkfri by default, the state's table abroad.
    let (status, rates) = request(
        &state,
        "GET",
        &format!("{base}/reise?dato=2026-03-02"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rates}");
    assert_eq!(rates["scheme"], "trekkfri");
    assert_eq!(rates["trekkfri"]["hotell"], 69_300);
    assert_eq!(rates["statens"]["overnatting"], 101_200);
    let berlin = rates["abroad"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "Tyskland|Berlin")
        .expect("Berlin in the state's table");
    assert_eq!(berlin["amount_minor"], 8_700);
    assert_eq!(berlin["currency"], "EUR");

    // Two full døgn and 6 hours: three døgn to fill in; 5 h 59 min: two.
    let (_, days) = request(
        &state,
        "GET",
        &format!("{base}/reise/days?departure_at=2026-03-02T08:00:00&return_at=2026-03-04T14:00:00&overnight=true"),
        &token,
        None,
    )
    .await;
    assert_eq!(days["days"], 3);
    let (status, short) = request(
        &state,
        "GET",
        &format!(
            "{base}/reise/days?departure_at=2026-03-02T08:00:00&return_at=2026-03-02T13:00:00"
        ),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        short["error"].as_str().unwrap().contains("6 timer"),
        "{short}"
    );

    // The trip as a draft; nothing is computed until submission.
    let trip_body = |days: serde_json::Value| {
        serde_json::json!({
            "kind": "reise",
            "beskrivelse": "Messe",
            "destination": "Berlin",
            "departure_at": "2026-03-02T06:00:00",
            "return_at": "2026-03-04T14:00:00",
            "overnight": true,
            "over_15_km": true,
            "travel_days": days,
        })
        .to_string()
    };
    let berlin_days = serde_json::json!([
        { "place": "Tyskland|Berlin", "lodging": "hotell", "dinner": true },
        { "place": "Tyskland|Berlin", "lodging": "hotell" },
        { "place": "Tyskland|Berlin" },
    ]);
    let (status, made) = request(
        &state,
        "POST",
        &base,
        &token,
        Some(trip_body(berlin_days.clone())),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let trip = made["expense_id"].as_str().unwrap().to_string();

    // A hotel bill without its receipt yet, and the drive to the airport.
    let (status, hotel) = request(
        &state,
        "POST",
        &base,
        &token,
        Some(serde_json::json!({ "trip_expense_id": trip, "dato": "2026-03-04", "beskrivelse": "Hotell", "belop_ore": 250_000 }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hotel}");
    let (status, drive) = request(
        &state,
        "POST",
        &base,
        &token,
        Some(
            serde_json::json!({
                "kind": "kjoring", "trip_expense_id": trip, "dato": "2026-03-02",
                "beskrivelse": "Til flyplassen", "route_from": "Kontoret", "route_to": "Gardermoen",
                "km": 50, "vehicle": "bil",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{drive}");
    // A reiseregning is written after the trip, not before.
    let (_, future) = request(
        &state,
        "POST",
        &base,
        &token,
        Some(
            serde_json::json!({
                "kind": "reise", "beskrivelse": "Neste år", "destination": "Oslo",
                "departure_at": "2099-03-02T08:00:00", "return_at": "2099-03-02T20:00:00",
                "over_15_km": true, "travel_days": [{ "place": "NO" }],
            })
            .to_string(),
        ),
    )
    .await;
    let (status, refused) = request(
        &state,
        "POST",
        &format!("{base}/{}/submit", future["expense_id"].as_str().unwrap()),
        &token,
        Some("{}".into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        refused["error"].as_str().unwrap().contains("ikke over"),
        "{refused}"
    );
    // A trip hangs under nothing.
    let (status, _) = request(
        &state,
        "POST",
        &base,
        &token,
        Some(serde_json::json!({ "kind": "reise", "trip_expense_id": trip }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Paying the trekkfri rates, Berlin is paid like home: 693 − 347 for
    // the dinner, 693, and 693 for the part døgn. All trekkfri.
    let (status, preview) = request(
        &state,
        "POST",
        &format!("{base}/reise/preview"),
        &token,
        Some(trip_body(berlin_days.clone())),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["belop_ore"], 34_600 + 69_300 + 69_300);
    assert_eq!(preview["trekkpliktig_ore"], 0);

    // On the state's rates abroad the euro rate of the day is needed.
    let (status, _) = request(
        &state,
        "PUT",
        &format!("/companies/{company}/settings"),
        &token,
        Some(r#"{"reise_satser":"statens"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for day in ["2026-03-02", "2026-03-03", "2026-03-04"] {
        sqlx::query(
            "insert into valutakurs (valuta, dato, kurs_micro, kilde) values ('EUR', $1, 11750000, 'test')
             on conflict do nothing",
        )
        .bind(chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap())
        .execute(&state.pool)
        .await
        .unwrap();
    }
    let rate = |day: &str| {
        let pool = state.pool.clone();
        let day = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap();
        async move {
            regnmed_db::require_exchange_rate(&pool, "EUR", day)
                .await
                .unwrap()
                .1
        }
    };
    let nok = |micro| regnmed_core::currency::nok_ore(8_700, micro);
    let (d1, d2, d3) = (
        nok(rate("2026-03-02").await),
        nok(rate("2026-03-03").await),
        nok(rate("2026-03-04").await),
    );
    // Dinner: 50 % of the day's rate, rounded to whole kroner.
    let first = d1 - (d1 * 50 / 100 + 50) / 100 * 100;
    // 8 hours into the last døgn: half the country's rate.
    let last = (d3 + 1) / 2;

    let (status, submitted) = request(
        &state,
        "POST",
        &format!("{base}/{trip}/submit"),
        &token,
        Some("{}".into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{submitted}");
    assert_eq!(submitted["belop_ore"], first + d2 + last);
    assert_eq!(
        submitted["trekkpliktig_ore"],
        first + d2 + last - (34_600 + 69_300 + last.min(69_300))
    );
    // The drive went in with the trip; the hotel waits for its receipt.
    assert_eq!(submitted["costs_submitted"], 1);
    assert!(
        submitted["costs_waiting"][0]
            .as_str()
            .unwrap()
            .contains("kvittering"),
        "{submitted}"
    );

    let (_, got) = request(&state, "GET", &format!("{base}/{trip}"), &token, None).await;
    assert_eq!(got["status"], "innsendt");
    assert_eq!(got["rate_scheme"], "statens");
    assert_eq!(got["dato"], "2026-03-02");
    let lines = got["travel_lines"].as_array().unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["currency"], "EUR");
    assert_eq!(lines[0]["foreign_amount_minor"], 8_700);
    assert!(lines[0]["exchange_rate_micro"].as_i64().unwrap() > 0);
    assert_eq!(lines[2]["kind"], "rest");
    let (_, drive_now) = request(
        &state,
        "GET",
        &format!("{base}/{}", drive["expense_id"].as_str().unwrap()),
        &token,
        None,
    )
    .await;
    assert_eq!(drive_now["status"], "innsendt");
    assert_eq!(drive_now["belop_ore"], 50 * 530);

    // The døgn are evidence from submission, in the database too.
    let tampered = sqlx::query("update expense set travel_lines = '[]' where id = $1")
        .bind(Uuid::parse_str(&trip).unwrap())
        .execute(&state.pool)
        .await;
    assert!(tampered.is_err());

    // Approval posts the whole amount with the reiseregning's essentials.
    let (status, approved) = request(
        &state,
        "POST",
        &format!("{base}/{trip}/approve"),
        &token,
        Some(r#"{"konto":"7150"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(balance(&state, company, "7150").await, first + d2 + last);
    let posted: String = sqlx::query_scalar(
        "select e.description from entry e join account a on a.id = e.account_id
         where a.company_id = $1 and a.number = '7150'",
    )
    .bind(company)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert!(
        posted.contains("Berlin, 02.03.2026 06:00 til 04.03.2026 14:00, 3 døgn"),
        "{posted}"
    );
    // Not an employee under Lønn: said aloud, not hidden.
    assert!(
        approved["warning"]
            .as_str()
            .unwrap_or_default()
            .contains("a-meldingen"),
        "{approved}"
    );
}

/// A company card (docs/utlegg.md «Firmakort»): the receipt documents the
/// company's money, so approval credits the card's account — not the debt
/// to the employee — and the claim is settled at once. The card's
/// statement is imported like a bank's; a line without a receipt is shown
/// to the cardholder, and a receipt filed from it reconciles it.
#[tokio::test]
async fn company_card_purchases_are_documented_not_reimbursed() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Kort AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("7140", "Reisekostnad"),
        ("2910", "Gjeld til ansatte"),
        ("2391", "Kredittkort Ola"),
    ] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    let mut people = Vec::new();
    for (name, role) in [
        ("Admin Kort", "admin"),
        ("Ola Kort", "ansatt"),
        ("Kari Kort", "ansatt"),
    ] {
        let sub = format!("test|{}", Uuid::new_v4());
        let id = regnmed_db::ensure_person(&state.pool, &sub, Some(name), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&state.pool, company, id, role)
            .await
            .unwrap();
        people.push((id, idp.token(&sub, name)));
    }
    let (_, admin) = people[0].clone();
    let (ola, ola_token) = people[1].clone();
    let (_, kari_token) = people[2].clone();
    let base = format!("/companies/{company}/expenses");
    let cards = format!("/companies/{company}/cards");

    // The register: last four digits only, one card per account.
    let card_body = |last4: &str| {
        serde_json::json!({ "name": "Visa bedrift", "last4": last4, "holder_person_id": ola, "konto": "2391" })
            .to_string()
    };
    let (status, bad) = request(
        &state,
        "POST",
        &cards,
        &admin,
        Some(card_body("4111111111111111")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    let (status, made) = request(&state, "POST", &cards, &admin, Some(card_body("1234"))).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let card = made["card_id"].as_str().unwrap().to_string();
    let (status, twice) = request(&state, "POST", &cards, &admin, Some(card_body("5678"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        twice["error"].as_str().unwrap().contains("egen konto"),
        "{twice}"
    );
    // An employee cannot register cards; the holder sees theirs, a
    // colleague none.
    let (status, _) = request(&state, "POST", &cards, &ola_token, Some(card_body("9999"))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, own) = request(&state, "GET", &cards, &ola_token, None).await;
    assert_eq!(own["cards"][0]["label"], "Visa bedrift ••1234");
    let (_, none) = request(&state, "GET", &cards, &kari_token, None).await;
    assert_eq!(none["cards"].as_array().unwrap().len(), 0);

    // The card's statement comes in through the bank import, on its account.
    let csv = "Dato;Forklaring;Ut fra konto;Inn på konto\n\
               10.03.2026;TAXI OSLO;499,00;\n\
               12.03.2026;SCANDIC BERGEN;1 250,00;\n";
    let (status, imported) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=2391"),
        &admin,
        Some(csv.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    // The card account shows among the accounts to reconcile, class 2 or not.
    let (_, accounts) = request(
        &state,
        "GET",
        &format!("/companies/{company}/bank/accounts"),
        &admin,
        None,
    )
    .await;
    assert!(accounts.to_string().contains("2391"), "{accounts}");

    // Both purchases wait for a receipt — for Ola, not for Kari.
    let (_, lines) = request(
        &state,
        "GET",
        &format!("{base}/card-lines"),
        &ola_token,
        None,
    )
    .await;
    let lines = lines["lines"].as_array().unwrap().clone();
    assert_eq!(lines.len(), 2);
    let (_, kari_lines) = request(
        &state,
        "GET",
        &format!("{base}/card-lines"),
        &kari_token,
        None,
    )
    .await;
    assert_eq!(kari_lines["lines"].as_array().unwrap().len(), 0);
    let taxi = lines.iter().find(|l| l["belop_ore"] == 49_900).unwrap();
    let taxi_line = taxi["bank_transaction_id"].as_str().unwrap().to_string();

    // Kari cannot document Ola's purchase.
    let (status, _) = upload(
        &state,
        &format!("{base}/receipts?filename=taxi.jpg&bank_transaction_id={taxi_line}"),
        "POST",
        &kari_token,
        b"kari taxi",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Ola photographs the receipt from the line: date, amount and card
    // come from the statement.
    let (status, drafted) = upload(
        &state,
        &format!("{base}/receipts?filename=taxi.jpg&bank_transaction_id={taxi_line}"),
        "POST",
        &ola_token,
        format!("taxi {}", Uuid::new_v4()).as_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{drafted}");
    let taxi_claim = drafted["expense_id"].as_str().unwrap().to_string();
    let (_, got) = request(
        &state,
        "GET",
        &format!("{base}/{taxi_claim}"),
        &ola_token,
        None,
    )
    .await;
    assert_eq!(got["belop_ore"], 49_900);
    assert_eq!(got["dato"], "2026-03-10");
    assert_eq!(got["card_label"], "Visa bedrift ••1234");
    // Saving the draft with the card keeps the line it was filed from.
    let (status, _) = request(
        &state,
        "PUT",
        &format!("{base}/{taxi_claim}"),
        &ola_token,
        Some(serde_json::json!({ "dato": "2026-03-10", "beskrivelse": "Taxi til kunde", "belop_ore": 49_900, "company_card_id": card }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, got) = request(
        &state,
        "GET",
        &format!("{base}/{taxi_claim}"),
        &ola_token,
        None,
    )
    .await;
    assert_eq!(got["bank_transaction_id"], taxi_line.as_str());
    // A line is documented once: no second claim from it.
    let (status, _) = upload(
        &state,
        &format!("{base}/receipts?filename=taxi2.jpg&bank_transaction_id={taxi_line}"),
        "POST",
        &ola_token,
        b"second taxi",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Kari cannot put her own receipt on Ola's card.
    let (status, _) = request(
        &state,
        "POST",
        &base,
        &kari_token,
        Some(serde_json::json!({ "dato": "2026-03-11", "beskrivelse": "Lunsj", "belop_ore": 20_000, "company_card_id": card }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = request(
        &state,
        "POST",
        &format!("{base}/{taxi_claim}/submit"),
        &ola_token,
        Some("{}".into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, approved) = request(
        &state,
        "POST",
        &format!("{base}/{taxi_claim}/approve"),
        &admin,
        Some(r#"{"konto":"7140"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    // The card account carries it, nobody is owed anything, and the claim
    // is settled with its own voucher.
    assert_eq!(balance(&state, company, "2391").await, -49_900);
    assert_eq!(balance(&state, company, "2910").await, 0);
    let (_, got) = request(
        &state,
        "GET",
        &format!("{base}/{taxi_claim}"),
        &ola_token,
        None,
    )
    .await;
    assert_eq!(got["status"], "utbetalt");
    assert_eq!(got["paid_by"], "firmakort");
    assert_eq!(got["voucher"], got["utbetalt_voucher"]);
    // Approval reconciled the line it was filed from, then and there:
    // only the hotel is left unmatched on the card account.
    let (_, recon) = request(
        &state,
        "GET",
        &format!("/companies/{company}/bank/reconciliation?account=2391"),
        &admin,
        None,
    )
    .await;
    assert_eq!(
        recon["unmatched_bank"].as_array().unwrap().len(),
        1,
        "{recon}"
    );

    // The hotel receipt filed on its own (not from the line) still
    // reconciles the line when approved: equal amount, nearest date.
    let (status, hotel) = upload(
        &state,
        &format!("{base}/receipts?filename=hotell.pdf"),
        "POST",
        &ola_token,
        format!("hotell {}", Uuid::new_v4()).as_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hotel = hotel["expense_id"].as_str().unwrap().to_string();
    let (status, _) = request(
        &state,
        "PUT",
        &format!("{base}/{hotel}"),
        &ola_token,
        Some(serde_json::json!({ "dato": "2026-03-11", "beskrivelse": "Hotell Bergen", "belop_ore": 125_000, "company_card_id": card }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    request(
        &state,
        "POST",
        &format!("{base}/{hotel}/submit"),
        &ola_token,
        Some("{}".into()),
    )
    .await;
    let (status, approved) = request(
        &state,
        "POST",
        &format!("{base}/{hotel}/approve"),
        &admin,
        Some(r#"{"konto":"7140"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert!(approved["warning"].is_null(), "{approved}");
    let (_, left) = request(
        &state,
        "GET",
        &format!("{base}/card-lines"),
        &ola_token,
        None,
    )
    .await;
    assert_eq!(left["lines"].as_array().unwrap().len(), 0, "{left}");
    let (_, recon) = request(
        &state,
        "GET",
        &format!("/companies/{company}/bank/reconciliation?account=2391"),
        &admin,
        None,
    )
    .await;
    assert_eq!(
        recon["unmatched_bank"].as_array().unwrap().len(),
        0,
        "{recon}"
    );
    assert_eq!(balance(&state, company, "2391").await, -174_900);

    // A debit card on the bank account shares it with everything else:
    // only lines naming the card's last four digits are the card's.
    regnmed_db::ensure_account(&state.pool, company, "1920", "Bank")
        .await
        .unwrap();
    let (status, _) = request(
        &state,
        "POST",
        &cards,
        &admin,
        Some(serde_json::json!({ "name": "Debet", "last4": "5678", "holder_person_id": ola, "konto": "1920" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let bank_csv = "Dato;Forklaring;Ut fra konto;Inn på konto\n\
                    13.03.2026;Husleie mars;15 000,00;\n\
                    13.03.2026;Faktura 256789 Leverandør AS;800,00;\n\
                    14.03.2026;VISA 5678 KIWI MAJORSTUA;312,50;\n";
    let (status, _) = request(
        &state,
        "POST",
        &format!("/companies/{company}/bank/statements?account=1920"),
        &admin,
        Some(bank_csv.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, lines) = request(
        &state,
        "GET",
        &format!("{base}/card-lines"),
        &ola_token,
        None,
    )
    .await;
    let lines = lines["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["belop_ore"], 31_250);

    // Retiring the card does not hide its last purchase: the line stays,
    // and its receipt can still be filed from it — but nothing new goes
    // on the card.
    let debit = lines[0]["card_id"].as_str().unwrap().to_string();
    let kiwi_line = lines[0]["bank_transaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = request(
        &state,
        "PUT",
        &format!("{cards}/{debit}"),
        &admin,
        Some(
            serde_json::json!({ "name": "Debet", "holder_person_id": ola, "active": false })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, lines) = request(
        &state,
        "GET",
        &format!("{base}/card-lines"),
        &ola_token,
        None,
    )
    .await;
    assert_eq!(lines["lines"].as_array().unwrap().len(), 1, "{lines}");
    let (status, filed) = upload(
        &state,
        &format!("{base}/receipts?filename=kiwi.jpg&bank_transaction_id={kiwi_line}"),
        "POST",
        &ola_token,
        format!("kiwi {}", Uuid::new_v4()).as_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{filed}");
    let (status, refused) = request(
        &state,
        "POST",
        &base,
        &ola_token,
        Some(serde_json::json!({ "dato": "2026-03-20", "beskrivelse": "Ny", "belop_ore": 10_000, "company_card_id": debit }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        refused["error"].as_str().unwrap().contains("ikke i bruk"),
        "{refused}"
    );
}

/// A company straight from onboarding has neither 2910 nor the suggested
/// cost accounts: the first approval of each kind adds them. A number
/// regnmed has no name for, and a deactivated account, are still refused.
#[tokio::test]
async fn a_new_company_can_approve_its_first_claims() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Ny Gründer"), None)
        .await
        .unwrap();
    let company = regnmed_db::onboard_company(
        &state.pool,
        &unique_orgnumber(),
        "Nystartet AS",
        person,
        &regnmed_db::RegistryFacts::default(),
    )
    .await
    .unwrap()
    .company_id;
    let token = idp.token(&sub, "Ny Gründer");

    let at = |hour| {
        chrono::NaiveDate::from_ymd_opt(2026, 8, 4)
            .unwrap()
            .and_hms_opt(hour, 0, 0)
    };
    let claim = |kind: &'static str| {
        let state = &state;
        async move {
            let draft = match kind {
                "reise" => regnmed_db::ExpenseDraft {
                    departure_at: at(8),
                    return_at: at(20),
                    destination: Some("Bergen".into()),
                    over_15_km: true,
                    travel_days: vec![regnmed_db::travel::TravelDayDraft {
                        place: "NO".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                "kjoring" => regnmed_db::ExpenseDraft {
                    km: Some(100),
                    route_from: Some("Oslo".into()),
                    route_to: Some("Drammen".into()),
                    ..Default::default()
                },
                _ => regnmed_db::ExpenseDraft {
                    amount_ore: Some(100_00),
                    ..Default::default()
                },
            };
            let receipt = format!("kvittering {}", Uuid::new_v4());
            let id = regnmed_db::create_draft(
                &state.pool,
                company,
                person,
                person,
                kind,
                None,
                &regnmed_db::ExpenseDraft {
                    date: at(8).map(|t| t.date()),
                    description: "Første krav".into(),
                    ..draft
                },
                (kind == "utlegg").then(|| regnmed_db::Receipt {
                    filename: "k.txt",
                    content_type: "text/plain",
                    content: receipt.as_bytes(),
                }),
                "Ny Gründer",
            )
            .await
            .unwrap();
            regnmed_db::submit_expense(&state.pool, company, id)
                .await
                .unwrap();
            id
        }
    };
    let approve = |id: Uuid, body: serde_json::Value| {
        let (state, token) = (&state, &token);
        async move {
            let uri = format!("/companies/{company}/expenses/{id}/approve");
            request(state, "POST", &uri, token, Some(body.to_string())).await
        }
    };

    for (kind, account) in [("utlegg", "7790"), ("kjoring", "7100"), ("reise", "7150")] {
        let owed = balance(&state, company, "2910").await;
        let id = claim(kind).await;
        let (status, approved) = approve(id, serde_json::json!({})).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {approved}");
        let cost = balance(&state, company, account).await;
        assert!(cost > 0, "{kind}");
        assert_eq!(
            balance(&state, company, "2910").await,
            owed - cost,
            "{kind}"
        );
    }

    let id = claim("utlegg").await;
    sqlx::query("update account set active = false where company_id = $1 and number = '7790'")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    for body in [
        serde_json::json!({ "konto": "7999" }),
        serde_json::json!({}),
    ] {
        let (status, refused) = approve(id, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(refused.to_string().contains("kontoplanen"), "{refused}");
    }
    let status: String = sqlx::query_scalar("select status from expense where id = $1")
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(status, "innsendt");
}
