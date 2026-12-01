//! The abonnement (#65, docs/abonnement.md): status and blocking.
//!
//! What matters here is the PRINCIPLE, tested as refusals and
//! NON-refusals side by side: a blocked abonnement stops changes — and
//! NOTHING else. Reading, export and governance of the company must be
//! proven to work on a blocked company, otherwise "the hovedbok is never
//! taken hostage" is just a sentence in the documentation.
//!
//! Requires DATABASE_URL; skips otherwise.

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{Datelike, Utc};
use tower::ServiceExt;
use uuid::Uuid;

use regnmed_api::{AppState, router};

async fn call(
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
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (
        code,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

async fn config() -> Option<(AppState, TestIdp, Uuid, String)> {
    let idp = TestIdp::new();
    let state = test_state(&idp).await?;
    let company =
        regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Abonnementstest AS")
            .await
            .unwrap();
    make_invoiceable(&state.pool, company).await;
    regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    let sub = format!("admin|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Admin"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
        .await
        .unwrap();
    let token = idp.token(&sub, "Admin");
    Some((state, idp, company, token))
}

/// Puts the company in a given phase by moving the clock and the coverage.
async fn make_blocked(state: &AppState, company: Uuid) {
    // The company "was created" long ago and has no coverage: both the
    // trial and the deadline are over.
    sqlx::query("update company set created_at = now() - interval '120 days' where id = $1")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_new_company_is_in_its_trial_and_can_do_everything() {
    let Some((state, _idp, company, admin)) = config().await else {
        return;
    };
    let (code, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/products"),
        &admin,
        r#"{"nummer":"1","navn":"Vare","salgspris_ore":1000}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "prøvetiden skal virke som normalt");

    let (_, me) = call(&state, "GET", "/me", &admin, "").await;
    let company = me["companies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["company_id"] == company.to_string())
        .expect("selskapet i /me");
    assert_eq!(company["abonnement"]["status"], "prove");
    assert!(
        company["abonnement"]["dato"].is_string(),
        "prøvetiden skal si når den løper ut"
    );
}

/// The core: blocked stops changes — and nothing else.
#[tokio::test]
async fn a_block_stops_changes_and_nothing_else() {
    let Some((state, _idp, company, admin)) = config().await else {
        return;
    };
    make_blocked(&state, company).await;

    // Changes: refused, with the explanation in the response.
    let (code, response) = call(
        &state,
        "POST",
        &format!("/companies/{company}/products"),
        &admin,
        r#"{"nummer":"1","navn":"Vare","salgspris_ore":1000}"#,
    )
    .await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert!(
        response["error"]
            .as_str()
            .unwrap_or_default()
            .contains("abonnement"),
        "avvisningen skal forklare seg: {response}"
    );

    // Lesing: virker.
    let (code, _) = call(
        &state,
        "GET",
        &format!("/companies/{company}/invoices"),
        &admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK, "lesing skal alltid virke");

    // Export: works — the hovedbok is never taken hostage.
    let year = Utc::now().year();
    let (code, _) = call(
        &state,
        "GET",
        &format!(
            "/companies/{company}/reports/saft?year={year}&contact_first=Test&contact_last=Person"
        ),
        &admin,
        "",
    )
    .await;
    assert_ne!(
        code,
        StatusCode::FORBIDDEN,
        "SAF-T-eksport skal virke på et sperret selskap"
    );

    // Governance of the company: works, or nobody could sort things out.
    let (code, _) = call(
        &state,
        "GET",
        &format!("/companies/{company}/access"),
        &admin,
        "",
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (code, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/invitations"),
        &admin,
        r#"{"epost":"hjelp@byra.no","rolle":"bokforing"}"#,
    )
    .await;
    assert_eq!(
        code,
        StatusCode::OK,
        "et sperret selskap må kunne slippe inn den som skal ordne opp"
    );

    // /me says it as it is.
    let (_, me) = call(&state, "GET", "/me", &admin, "").await;
    let company = me["companies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["company_id"] == company.to_string())
        .unwrap();
    assert_eq!(company["abonnement"]["status"], "sperret");
}

/// Documenting what is already booked survives a block (#85).
///
/// Bokføringsloven §10 requires booked information to be documented, and
/// documentation legitimately arrives later. If a missed payment could
/// stop an attachment, the abonnement would prevent the bokføringspliktige
/// from meeting a statutory duty on entries that already stand — the
/// hovedbok taken hostage. Booking MORE stays blocked, which is the line.
#[tokio::test]
async fn a_block_still_allows_documenting_what_is_already_booked() {
    let Some((state, _idp, company, admin)) = config().await else {
        return;
    };
    for (number, name) in [("1920", "Bankinnskudd"), ("6800", "Kontorkostnad")] {
        regnmed_db::ensure_account(&state.pool, company, number, name)
            .await
            .unwrap();
    }
    // Posted while the abonnement was in order.
    let entry = |account: &str, ore: i64| regnmed_core::voucher::EntryDraft {
        account_number: account.into(),
        amount: regnmed_core::Ore(ore),
        vat_code: None,
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    };
    let voucher = regnmed_db::post_voucher(
        &state.pool,
        company,
        &regnmed_core::voucher::VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: Utc::now().date_naive(),
            description: "Kontorrekvisita".into(),
            reverses: None,
            entries: vec![entry("6800", 500_00), entry("1920", -500_00)],
        },
        "test",
    )
    .await
    .unwrap();

    make_blocked(&state, company).await;

    let (code, response) = call(
        &state,
        "POST",
        &format!(
            "/companies/{company}/vouchers/{}/attachments?filename=kvittering.txt",
            voucher.id
        ),
        &admin,
        "kvitteringens innhold",
    )
    .await;
    assert_eq!(
        code,
        StatusCode::OK,
        "dokumentasjonsplikten kan ikke sperres av manglende betaling: {response}"
    );

    // …but the accounts still cannot be carried forward.
    let (code, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/vouchers"),
        &admin,
        &format!(
            r#"{{"journal_code":"GL","date":"{}","description":"Nytt bilag",
                 "lines":[{{"account":"6800","amount_ore":10000}},
                          {{"account":"1920","amount_ore":-10000}}]}}"#,
            Utc::now().date_naive()
        ),
    )
    .await;
    assert_eq!(
        code,
        StatusCode::FORBIDDEN,
        "å bokføre mer er fortsatt sperret"
    );
}

/// Signing up reopens, cancelling gives a deadline — not an instant block.
#[tokio::test]
async fn signing_up_opens_and_cancelling_gives_a_deadline() {
    let Some((state, _idp, company, admin)) = config().await else {
        return;
    };
    make_blocked(&state, company).await;

    let today = Utc::now().date_naive();
    regnmed_db::subscription::open_coverage(
        &state.pool,
        company,
        "standard",
        today,
        None,
        "test: tegning etter sperre",
        "test",
    )
    .await
    .unwrap();

    let (code, _) = call(
        &state,
        "POST",
        &format!("/companies/{company}/products"),
        &admin,
        r#"{"nummer":"2","navn":"Vare to","salgspris_ore":1000}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "tegning skal åpne skrivingen igjen");

    // Oppsigelse fra i morgen: dekningen står ut dagen, deretter løper
    // fristen — endringer virker fortsatt, banneret varsler.
    regnmed_db::subscription::close_coverage(&state.pool, company, today + chrono::Days::new(1))
        .await
        .unwrap();
    let status = regnmed_db::subscription::status_for(&state.pool, company)
        .await
        .unwrap();
    assert_eq!(status.slug(), "aktiv", "dekningen står ut siste dag");
}

/// The invoicing run: regnmed invoices itself with its own engine — and a
/// month cannot be invoiced twice.
#[tokio::test]
async fn the_subscription_invoice_through_our_own_engine_is_idempotent() {
    let Some((state, _idp, customer, _admin)) = config().await else {
        return;
    };
    let drift = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Regnmed Drift AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, drift).await;
    let today = Utc::now().date_naive();
    regnmed_db::subscription::open_coverage(
        &state.pool,
        customer,
        "standard",
        NaiveDateHelper::first_of_the_month(today),
        None,
        "test: dekning for fakturering",
        "test",
    )
    .await
    .unwrap();

    // The `bare` narrowing: the dev database can hold thousands of
    // companies with coverage (the migration's seeding), and the test
    // must not invoice them all.
    let first = regnmed_db::subscription::invoice_month(&state.pool, drift, today, Some(customer))
        .await
        .unwrap();
    let vare = first
        .iter()
        .find(|u| u.company_id == customer)
        .expect("kundeselskapet i utfallet");
    let number = match vare.invoice_no {
        Some(n) => n,
        None => panic!("faktura skal være utstedt, men: {:?}", vare.detail),
    };

    // Kjøring nummer to: samme måned, ingen ny faktura.
    let andre = regnmed_db::subscription::invoice_month(&state.pool, drift, today, Some(customer))
        .await
        .unwrap();
    let vare2 = andre.iter().find(|u| u.company_id == customer).unwrap();
    assert!(
        vare2.invoice_no.is_none(),
        "måneden skal ikke kunne faktureres to ganger (første var {number})"
    );

    // The faktura lives in the OPS COMPANY's hovedbok, with the
    // customer's orgnr on the party — the amount is the price list's.
    let (amount, orgnumber): (i64, String) = sqlx::query_as(
        "select (select sum(l.net_ore)::bigint
                   from invoice_line l where l.invoice_id = i.id),
                p.orgnr
         from invoice i
         join party p on p.id = i.party_id
         where i.company_id = $1 and p.orgnr = $2
         order by i.invoice_no desc limit 1",
    )
    .bind(drift)
    .bind(
        sqlx::query_scalar::<_, String>("select orgnr from company where id = $1")
            .bind(customer)
            .fetch_one(&state.pool)
            .await
            .unwrap(),
    )
    .fetch_one(&state.pool)
    .await
    .unwrap();
    let price = regnmed_db::subscription::price_on(&state.pool, "standard", today)
        .await
        .unwrap();
    assert_eq!(amount, price);
    let customer_orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(customer)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(orgnumber, customer_orgnumber);
}

/// A faktura-ready company whose mva registration we choose.
async fn driftsselskap(pool: &sqlx::PgPool, name: &str, vat_registered: bool) -> Uuid {
    let id = regnmed_db::create_company(pool, &unique_orgnumber(), name)
        .await
        .unwrap();
    make_invoiceable(pool, id).await;
    // gjor_fakturaklar records a registered row from 2000-01-01; a LATER
    // row is what an unregistration (or a never-registered company set
    // straight) looks like, and it exercises the dated lookup rather than
    // an empty table.
    regnmed_db::record_registrering(
        pool,
        id,
        chrono::NaiveDate::from_ymd_opt(2020, 1, 1).unwrap(),
        regnmed_db::Registrering {
            vat_registered,
            business_registered: true,
        },
        "manuell",
        Some("testfixtur"),
        "test",
    )
    .await
    .unwrap();
    id
}

/// Mva on our OWN abonnementsfakturaer follows the ops company's
/// registration, never a constant.
///
/// mval. §11-4: a seller who is not registered in Merverdiavgiftsregisteret
/// must not state merverdiavgift on a salgsdokument — and would owe the
/// state any amount stated anyway. The two ops companies here differ in
/// exactly one fact, so the assertions below are the difference that fact
/// makes: the code on the line, the mva on the faktura, and the gross the
/// card rail would charge.
#[tokio::test]
async fn vat_on_our_own_invoice_follows_the_ops_company_registration() {
    let Some((state, _idp, customer_a, _admin)) = config().await else {
        return;
    };
    let customer_b = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Kunde B AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, customer_b).await;

    let today = Utc::now().date_naive();
    let from = NaiveDateHelper::first_of_the_month(today);
    for customer in [customer_a, customer_b] {
        regnmed_db::subscription::open_coverage(
            &state.pool,
            customer,
            "standard",
            from,
            None,
            "test: dekning",
            "test",
        )
        .await
        .unwrap();
    }

    let registered = driftsselskap(&state.pool, "Drift Registrert AS", true).await;
    let outside = driftsselskap(&state.pool, "Drift Uregistrert AS", false).await;

    let linje = async |drift: Uuid, customer: Uuid| -> (String, i64, i64) {
        let outcome =
            regnmed_db::subscription::invoice_month(&state.pool, drift, today, Some(customer))
                .await
                .unwrap();
        let vare = outcome
            .iter()
            .find(|u| u.company_id == customer)
            .expect("kundeselskapet i utfallet");
        let id = vare
            .invoice_id
            .unwrap_or_else(|| panic!("faktura skal være utstedt, men: {:?}", vare.detail));
        sqlx::query_as::<_, (String, i64, i64)>(
            "select l.vat_code, l.vat_ore::bigint, l.net_ore::bigint
             from invoice_line l where l.invoice_id = $1",
        )
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap()
    };

    let price = regnmed_db::subscription::price_on(&state.pool, "standard", today)
        .await
        .unwrap();

    let (code, vat, net) = linje(registered, customer_a).await;
    assert_eq!(code, "3", "registrert selger fakturerer utgående mva");
    assert_eq!(net, price);
    assert!(vat > 0, "25 % skulle vært beregnet, men mva_ore = {vat}");

    let (code, vat, net) = linje(outside, customer_b).await;
    assert_eq!(
        code, "7",
        "uregistrert selger skal ha «ingen mva-behandling», ikke kode 3"
    );
    assert_eq!(vat, 0, "mval. §11-4: ingen mva skal oppgis");
    assert_eq!(
        net, price,
        "prisen er den samme — bare avgiften faller bort"
    );

    // The same fact decides the Stripe Price: the card is charged the
    // gross, and post_stripe_payment asserts charge == fordring.
    let gross_registered =
        regnmed_db::subscription::gross_before(&state.pool, registered, "standard", "month", today)
            .await
            .unwrap();
    let gross_outside =
        regnmed_db::subscription::gross_before(&state.pool, outside, "standard", "month", today)
            .await
            .unwrap();
    assert!(gross_registered > price, "registrert selger trekker brutto");
    assert_eq!(
        gross_outside, price,
        "kortet skal trekkes fakturaens beløp — en Stripe-pris med 25 % \
         på en uregistrert selger ville sprengt beløpskontrollen i \
         bokfor_stripe_betaling ved hvert eneste trekk"
    );
}

struct NaiveDateHelper;
impl NaiveDateHelper {
    fn first_of_the_month(d: chrono::NaiveDate) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(d.year(), d.month(), 1).unwrap()
    }
}

/// The automatic follow-up (#75) on a shifted clock: påminnelse →
/// purring with gebyr → coverage ended → inkassovarsel → ladder stops —
/// and payment restores coverage, while an oppsigelse never resurrects.
#[tokio::test]
async fn the_follow_up_walks_the_ladder_and_restores_on_payment() {
    use regnmed_db::subscription_follow_up as opf;

    let Some((state, _idp, customer, _admin)) = config().await else {
        return;
    };
    let drift = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Regnmed Drift AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, drift).await;
    let today = Utc::now().date_naive();
    regnmed_db::subscription::open_coverage(
        &state.pool,
        customer,
        "standard",
        NaiveDateHelper::first_of_the_month(today),
        None,
        "test: dekning for oppfølging",
        "test",
    )
    .await
    .unwrap();
    let outcome =
        regnmed_db::subscription::invoice_month(&state.pool, drift, today, Some(customer))
            .await
            .unwrap();
    let gross = outcome
        .iter()
        .find(|u| u.company_id == customer)
        .and_then(|u| u.gross_ore)
        .expect("faktura utstedt");

    let find = |open: Vec<opf::SubscriptionInvoice>| {
        open.into_iter()
            .find(|f| f.company_id == customer)
            .expect("abonnementsfakturaen i listen")
    };
    let f = find(opf::open_invoices(&state.pool, drift).await.unwrap());
    assert!(!f.sent, "ingenting er sendt ennå");
    assert_eq!(f.remaining_ore, gross);
    let due_date = f.due_date;

    // No reminder or fee for an invoice that never reached the buyer.
    assert!(
        opf::purr(&state.pool, drift, &f, due_date + chrono::Days::new(30))
            .await
            .unwrap()
            .is_none()
    );
    // The ladder below tests the cadence, for an invoice the buyer got. The
    // row stays unsent because the end of this test needs a never-mailed one.
    let mine = |open: Vec<opf::SubscriptionInvoice>| opf::SubscriptionInvoice {
        sent: true,
        ..find(open)
    };
    let f = mine(opf::open_invoices(&state.pool, drift).await.unwrap());

    // Too early: the transfer may be in flight.
    assert!(
        opf::purr(&state.pool, drift, &f, due_date + chrono::Days::new(2))
            .await
            .unwrap()
            .is_none()
    );
    // Day 3: the free påminnelse.
    let (_, steg) = opf::purr(&state.pool, drift, &f, due_date + chrono::Days::new(3))
        .await
        .unwrap()
        .expect("påminnelse");
    assert_eq!(steg, "paminnelse");
    // Same snapshot again: the reminder exists now, one step per day max.
    let f = mine(opf::open_invoices(&state.pool, drift).await.unwrap());
    assert!(
        opf::purr(&state.pool, drift, &f, due_date + chrono::Days::new(3))
            .await
            .unwrap()
            .is_none()
    );
    // 14 days later: purring, with the standardkompensasjon gebyr.
    let (reminder_id, steg) = opf::purr(&state.pool, drift, &f, due_date + chrono::Days::new(17))
        .await
        .unwrap()
        .expect("purring");
    assert_eq!(steg, "purring");
    let fee: i64 = sqlx::query_scalar("select gebyr_ore from invoice_reminder where id = $1")
        .bind(reminder_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert!(fee > 0, "purringen bærer gebyret");

    // Not yet 30 days past forfall: coverage stands.
    let f = mine(opf::open_invoices(&state.pool, drift).await.unwrap());
    assert!(
        !opf::sperr_om_moden(&state.pool, &f, due_date + chrono::Days::new(29))
            .await
            .unwrap()
    );
    // Day 30, purring long since sent: coverage is ended and logged.
    assert!(
        opf::sperr_om_moden(&state.pool, &f, due_date + chrono::Days::new(30))
            .await
            .unwrap()
    );
    let (open, log): (bool, String) = (
        sqlx::query_scalar(
            "select exists(select 1 from abonnement where company_id = $1 and valid_to is null)",
        )
        .bind(customer)
        .fetch_one(&state.pool)
        .await
        .unwrap(),
        sqlx::query_scalar(
            "select aksjon from abonnement_oppfolging
             where company_id = $1 order by created_at desc limit 1",
        )
        .bind(customer)
        .fetch_one(&state.pool)
        .await
        .unwrap(),
    );
    assert!(!open, "ingen åpen dekning igjen");
    assert_eq!(log, "sperret");
    // A second look the day after changes nothing — no open row left.
    assert!(
        !opf::sperr_om_moden(&state.pool, &f, due_date + chrono::Days::new(31))
            .await
            .unwrap()
    );

    // The ladder continues past the sperre: inkassovarsel with rente,
    // then silence.
    let (_, steg) = opf::purr(&state.pool, drift, &f, due_date + chrono::Days::new(31))
        .await
        .unwrap()
        .expect("inkassovarsel");
    assert_eq!(steg, "inkassovarsel");
    let f = mine(opf::open_invoices(&state.pool, drift).await.unwrap());
    assert!(
        opf::purr(&state.pool, drift, &f, due_date + chrono::Days::new(90))
            .await
            .unwrap()
            .is_none(),
        "etter inkassovarselet stopper maskinen"
    );

    // Unpaid: no restoration.
    assert!(
        !opf::restore_if_paid(
            &state.pool,
            drift,
            customer,
            due_date + chrono::Days::new(40)
        )
        .await
        .unwrap()
    );

    // The payment lands: an ordinary bank voucher matched against the
    // receivable, exactly what a manual bank import ends in.
    regnmed_db::ensure_account(&state.pool, drift, "1920", "Bank")
        .await
        .unwrap();
    let party_no: String = sqlx::query_scalar(
        "select p.party_no from invoice i join party p on p.id = i.party_id where i.id = $1",
    )
    .bind(f.invoice_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    let linje =
        |account: &str, amount: i64, party: Option<String>| regnmed_core::voucher::EntryDraft {
            account_number: account.into(),
            amount: regnmed_core::Ore(amount),
            vat_code: None,
            description: None,
            party_no: party,
            department: None,
            project: None,
            currency: None,
        };
    let posted = regnmed_db::post_voucher(
        &state.pool,
        drift,
        &regnmed_core::voucher::VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: today,
            description: "Innbetaling abonnement".into(),
            reverses: None,
            entries: vec![
                linje("1920", gross, None),
                linje("1500", -gross, Some(party_no)),
            ],
        },
        "Test",
    )
    .await
    .unwrap();
    let payment: Uuid =
        sqlx::query_scalar("select id from entry where voucher_id = $1 and party_id is not null")
            .bind(posted.id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let fordring: Uuid =
        sqlx::query_scalar("select receivable_entry_id from invoice where id = $1")
            .bind(f.invoice_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    sqlx::query(
        "insert into reskontro_match (id, entry_a, entry_b, amount_ore, matched_by)
         values ($1,$2,$3,$4,'test')",
    )
    .bind(Uuid::now_v7())
    .bind(fordring)
    .bind(payment)
    .bind(gross)
    .execute(&state.pool)
    .await
    .unwrap();

    // Paid, and never mailed: no longer follow-up material, but still
    // owed a send (#223, bokføringsforskriften § 5-2-1 fourth paragraph)
    // -- and the mail must not ask for a payment that has been made.
    assert!(
        !opf::open_invoices(&state.pool, drift)
            .await
            .unwrap()
            .iter()
            .any(|o| o.invoice_id == f.invoice_id),
        "betalt: ute av oppfølgingen"
    );
    let unsent = opf::unsent_invoices(&state.pool, drift).await.unwrap();
    let unsent = unsent
        .iter()
        .find(|u| u.invoice_id == f.invoice_id)
        .expect("betalt og aldri sendt: skal sendes");
    assert_eq!(unsent.remaining_ore, 0);
    let mail = regnmed_db::invoice_email_payload(&state.pool, drift, f.invoice_id, Some("x@y.no"))
        .await
        .unwrap();
    assert!(mail.text.contains("Fakturaen er betalt"), "{}", mail.text);
    assert!(!mail.text.contains("KID:"), "{}", mail.text);
    assert!(mail.attachment.is_some(), "salgsdokumentet følger med");

    // Paid → restored, once; the trail remembers.
    assert!(
        opf::restore_if_paid(
            &state.pool,
            drift,
            customer,
            due_date + chrono::Days::new(41)
        )
        .await
        .unwrap()
    );
    let (plan, valid_to): (String, Option<chrono::NaiveDate>) = sqlx::query_as(
        "select plan, valid_to from abonnement where company_id = $1
         order by valid_from desc, created_at desc limit 1",
    )
    .bind(customer)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(plan, "standard", "planen fortsetter som før");
    assert!(valid_to.is_none(), "dekningen er åpen igjen");
    assert!(
        !opf::restore_if_paid(
            &state.pool,
            drift,
            customer,
            due_date + chrono::Days::new(42)
        )
        .await
        .unwrap(),
        "gjenoppretting skjer én gang"
    );

    // An OPPSIGELSE is never resurrected: no 'sperret' entry in the
    // trail means no restoration, paid or not.
    let oppsagt = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Oppsagt AS")
        .await
        .unwrap();
    regnmed_db::subscription::open_coverage(
        &state.pool,
        oppsagt,
        "basis",
        NaiveDateHelper::first_of_the_month(today),
        None,
        "test: dekning som sies opp",
        "test",
    )
    .await
    .unwrap();
    regnmed_db::subscription::close_coverage(&state.pool, oppsagt, today + chrono::Days::new(1))
        .await
        .unwrap();
    assert!(
        !opf::restore_if_paid(&state.pool, drift, oppsagt, today + chrono::Days::new(60))
            .await
            .unwrap(),
        "en oppsigelse vekkes aldri til live"
    );
}

// ---------------------------------------------------------------------
// Kortskinnen (#74).
// ---------------------------------------------------------------------

async fn webhook_post(
    state: &AppState,
    body: &[u8],
    signature: &str,
) -> (StatusCode, serde_json::Value) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/webhooks/stripe")
                .header("stripe-signature", signature)
                .header("content-type", "application/json")
                .body(Body::from(body.to_vec()))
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

fn with_stripe(base: &AppState, ops_orgnumber: &str) -> AppState {
    AppState {
        stripe: Some(regnmed_api::StripeCfg {
            secret_key: "sk_test_x".into(),
            webhook_secret: "whsec_test".into(),
            api_base: None,
        }),
        ops_orgnumber: Some(ops_orgnumber.into()),
        portal_base: None,
        ..base.clone()
    }
}

/// The webhook is authenticated by the signature — without a valid one
/// NOTHING happens, however correct the payload looks.
#[tokio::test]
async fn the_webhook_rejects_an_invalid_signature() {
    let Some((state, _idp, _company, _admin)) = config().await else {
        return;
    };
    let state = with_stripe(&state, "999999999");
    let payload = br#"{"type":"payment_intent.succeeded","data":{"object":{}}}"#;
    let (code, _) = webhook_post(&state, payload, "t=1,v1=feil").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
}

/// A Stripe account can serve more than one product, so sessions that were
/// never ours arrive here as well — and our OWN subscription sessions carry
/// no setup_intent. Both must be acknowledged. A 4xx would make Stripe
/// retry for three days and then disable the endpoint, which would silence
/// the events that ARE ours.
#[tokio::test]
async fn a_session_that_carries_no_card_is_acknowledged_not_rejected() {
    let Some((state, _idp, customer, _admin)) = config().await else {
        return;
    };
    let state = with_stripe(&state, "999999999");
    let send = |event: serde_json::Value| {
        let state = state.clone();
        async move {
            let payload = serde_json::to_vec(&event).unwrap();
            let sig =
                regnmed_gov::stripe::sign_webhook(&payload, "whsec_test", Utc::now().timestamp());
            webhook_post(&state, &payload, &sig).await
        }
    };

    // Another product's checkout in the same Stripe account: no reference
    // of ours, so nothing to do — but it must still be a 200.
    let (code, response) = send(serde_json::json!({
        "type": "checkout.session.completed",
        "data": { "object": { "id": "cs_someone_else", "mode": "payment" } }
    }))
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(response["handled"], "ignorert");

    // Our own subscription session: the card is attached by Stripe, and the
    // subscription reaches us on customer.subscription.created instead.
    let (code, response) = send(serde_json::json!({
        "type": "checkout.session.completed",
        "data": { "object": {
            "id": "cs_abonnement",
            "mode": "subscription",
            "client_reference_id": customer.to_string(),
            "customer": "cus_test",
            "subscription": "sub_test"
        } }
    }))
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(response["handled"], "abonnement_sesjon");
}

/// The whole card path: an abonnement faktura is issued, the webhook
/// confirms the charge — the payment bilag is posted in the ops company
/// and the reskontro item is closed. And a REPLAY of the same event posts
/// nothing: uniqueness on payment_intent is the dedup key.
#[tokio::test]
async fn a_card_charge_posts_once_and_only_once() {
    let Some((state, _idp, customer, _admin)) = config().await else {
        return;
    };
    let ops_orgnumber = unique_orgnumber();
    let drift = regnmed_db::create_company(&state.pool, &ops_orgnumber, "Regnmed Drift AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, drift).await;
    let state = with_stripe(&state, &ops_orgnumber);

    let today = Utc::now().date_naive();
    regnmed_db::subscription::open_coverage(
        &state.pool,
        customer,
        "standard",
        NaiveDateHelper::first_of_the_month(today),
        None,
        "test: kortvei",
        "test",
    )
    .await
    .unwrap();
    let outcome =
        regnmed_db::subscription::invoice_month(&state.pool, drift, today, Some(customer))
            .await
            .unwrap();
    let invoice = outcome.iter().find(|u| u.company_id == customer).unwrap();
    let invoice_id = invoice.invoice_id.expect("faktura utstedt");
    let gross = invoice.gross_ore.unwrap();

    let payload = serde_json::to_vec(&serde_json::json!({
        "type": "payment_intent.succeeded",
        "data": { "object": {
            "id": format!("pi_test_{invoice_id}"),
            "amount_received": gross,
            "metadata": { "invoice_id": invoice_id.to_string() },
        }}
    }))
    .unwrap();
    let now = Utc::now().timestamp();
    let signatur = regnmed_gov::stripe::sign_webhook(&payload, "whsec_test", now);

    let (code, response) = webhook_post(&state, &payload, &signatur).await;
    assert_eq!(code, StatusCode::OK, "{response}");
    assert_eq!(response["handled"], "bokfort");

    // The reskontro item is closed: the receivable has zero remaining.
    let rest: i64 = sqlx::query_scalar(
        "select (e.amount_ore
                 - coalesce((select sum(m.amount_ore) from reskontro_match m
                              where m.entry_a = e.id), 0))::bigint
         from invoice i join entry e on e.id = i.receivable_entry_id
         where i.id = $1",
    )
    .bind(invoice_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(rest, 0, "fordringen skulle vært lukket av korttrekket");

    // Replay: the same event again — acknowledged, but posts nothing.
    let (code, response) = webhook_post(&state, &payload, &signatur).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(response["handled"], "replay");
    let voucher: i64 = sqlx::query_scalar(
        "select count(*) from voucher
         where company_id = $1 and description like 'Kortbetaling%'",
    )
    .bind(drift)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(voucher, 1, "replay skulle ikke gitt et nytt bilag");
}

/// Card-first: with the card rail on, the abonnement cannot be started
/// self-service without a card — and the error says what is missing.
/// Signing up, on both rails.
///
/// WITHOUT the card rail (self-hosted, or invoicing agreed with ops) the
/// coverage row is written directly and the company is active at once.
///
/// WITH the rail on, signup goes through Stripe Checkout in subscription
/// mode instead — so the assertion that used to live here, that signup is
/// refused until a card exists, is gone on purpose: Checkout collects the
/// card as part of subscribing, and demanding one first would be two
/// steps where Stripe offers one. What must still hold is that a company
/// cannot end up with two live subscriptions, and that check runs BEFORE
/// any call goes out to Stripe — which is also why it is testable here.
#[tokio::test]
async fn signing_up_activates_directly_without_the_card_rail() {
    let Some((state, _idp, company, admin)) = config().await else {
        return;
    };
    // Rail off: `state` from oppsett() has no StripeCfg.
    let (code, response) = call(
        &state,
        "POST",
        &format!("/companies/{company}/subscription"),
        &admin,
        r#"{"plan":"standard"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    assert_eq!(response["status"], "aktiv");
    assert_eq!(
        regnmed_db::subscription::status_for(&state.pool, company)
            .await
            .unwrap()
            .slug(),
        "aktiv"
    );
}

/// One live subscription per company. The guard sits before any Stripe
/// call, so a double click cannot start a second one that would then bill
/// the customer twice every month until somebody noticed.
#[tokio::test]
async fn a_company_cannot_start_a_second_subscription() {
    let Some((state, _idp, company, admin)) = config().await else {
        return;
    };
    let state = with_stripe(&state, "999999999");
    regnmed_db::subscription::save_stripe_subscription(
        &state.pool,
        company,
        &format!("sub_{}", Uuid::new_v4()),
        "price_x",
        "standard",
        "month",
        "active",
        "test",
    )
    .await
    .unwrap();

    let (code, response) = call(
        &state,
        "POST",
        &format!("/companies/{company}/subscription"),
        &admin,
        r#"{"plan":"standard"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{response}");
    assert!(
        response["error"]
            .as_str()
            .unwrap_or_default()
            .contains("løpende abonnement"),
        "{response}"
    );
}

/// A Stripe subscription recurs until it is cancelled — the whole point
/// of moving the abonnement our customers pay US for onto Stripe.
///
/// Driven entirely through webhooks, which is honest: no call goes OUT to
/// Stripe here, so the test proves our side of the contract without a
/// mock pretending to be theirs.
///
/// What must hold, in order:
///   1. `customer.subscription.created` opens coverage — the customer is
///      active because Stripe says the subscription exists.
///   2. `invoice.paid` books it OUR way: a faktura through the ordinary
///      engine, the payment against it, and the reskontro closed — so the
///      sale is in the drift company's hovedbok as bokføringsloven wants,
///      whoever collected the money.
///   3. A REDELIVERED `invoice.paid` books NOTHING. Stripe retries
///      webhooks, so this is not hypothetical.
///   4. `customer.subscription.deleted` closes the coverage.
#[tokio::test]
async fn a_stripe_subscription_recurs_until_cancelled() {
    let Some((state, _idp, customer, _admin)) = config().await else {
        return;
    };
    let ops_orgnumber = unique_orgnumber();
    let drift = regnmed_db::create_company(&state.pool, &ops_orgnumber, "Regnmed Drift AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, drift).await;
    let state = with_stripe(&state, &ops_orgnumber);
    let sub_id = format!("sub_test_{}", Uuid::new_v4());

    let send = async |body: serde_json::Value| -> (StatusCode, serde_json::Value) {
        let payload = serde_json::to_vec(&body).unwrap();
        let sig = regnmed_gov::stripe::sign_webhook(&payload, "whsec_test", Utc::now().timestamp());
        webhook_post(&state, &payload, &sig).await
    };

    // 1. Subscription created → coverage opens.
    let (code, response) = send(serde_json::json!({
        "type": "customer.subscription.created",
        "data": { "object": {
            "id": sub_id,
            "status": "active",
            "metadata": { "regnmed_company_id": customer.to_string() },
            "items": { "data": [ { "price": {
                "id": "price_test", "recurring": { "interval": "month" },
                "metadata": { "regnmed_plan": "standard" }
            } } ] },
        }}
    }))
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    assert_eq!(response["handled"], "abonnement_opprettet");
    assert_eq!(
        regnmed_db::subscription::status_for(&state.pool, customer)
            .await
            .unwrap()
            .slug(),
        "aktiv",
        "et opprettet Stripe-abonnement skal gi dekning"
    );

    // 2. First payment → faktura + payment + closed reskontro, in OUR books.
    let stripe_invoice = format!("in_test_{}", Uuid::new_v4());
    // Shaped like a REAL delivery from Stripe API 2026-05-27.dahlia: the
    // subscription sits under parent.subscription_details, and there is no
    // payment_intent. Written from a captured live event, not from what
    // the handler happens to read — the previous version of this payload
    // carried `subscription` at the top level, so it passed against code
    // that could not bill anyone.
    let betalt = serde_json::json!({
        "type": "invoice.paid",
        "data": { "object": {
            "id": stripe_invoice,
            "parent": { "subscription_details": { "subscription": sub_id } },
            "amount_paid": 12_375i64,   // 99 kr + 25 % mva
            "lines": { "data": [ { "description": "regnmed standard — august 2026" } ] },
        }}
    });
    let (code, response) = send(betalt.clone()).await;
    assert_eq!(code, StatusCode::OK, "{response}");
    assert_eq!(response["handled"], "bokfort");

    let (fakturaer, rest): (i64, i64) = sqlx::query_as(
        "select count(*)::bigint,
                coalesce(sum(e.amount_ore
                    - coalesce((select sum(m.amount_ore) from reskontro_match m
                                 where m.entry_a = e.id), 0)), 0)::bigint
         from invoice i join entry e on e.id = i.receivable_entry_id
         where i.company_id = $1",
    )
    .bind(drift)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(fakturaer, 1, "betalingen skulle gitt én faktura");
    assert_eq!(rest, 0, "fakturaen skulle vært lukket av betalingen");

    // 3. Stripe redelivers the same event — nothing is booked twice.
    let (code, response) = send(betalt).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(response["handled"], "replay", "en replay skal ikke bokføre");
    let fakturaer: i64 = sqlx::query_scalar("select count(*) from invoice where company_id = $1")
        .bind(drift)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(fakturaer, 1, "replay skulle ikke gitt en ny faktura");

    // 4. Cancelled → coverage closes.
    let (code, response) = send(serde_json::json!({
        "type": "customer.subscription.deleted",
        "data": { "object": { "id": sub_id, "status": "canceled" } }
    }))
    .await;
    assert_eq!(code, StatusCode::OK, "{response}");
    assert_eq!(response["handled"], "abonnement_avsluttet");
    assert!(
        regnmed_db::subscription::stripe_abo_for(&state.pool, customer)
            .await
            .unwrap()
            .is_none(),
        "et oppsagt abonnement skal ikke lenger regnes som løpende"
    );

    // The COVERAGE has to close too — closing only the subscription record
    // leaves the access guard reading an open row, so the company keeps
    // everything for free. Same day on purpose: taken out and cancelled in
    // one run is exactly the case CHECK (valid_to > valid_from) made
    // unclosable, and nothing reported it.
    let open: i64 = sqlx::query_scalar(
        "select count(*) from abonnement where company_id = $1 and valid_to is null",
    )
    .bind(customer)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        open, 0,
        "dekningen skulle vært avsluttet, ikke bare abonnementsraden"
    );
}

/// Package guardrails (docs/abonnement.md §7, user decision 2026-11-18):
/// bookkeeping is never blocked — going over the voucher limit is only
/// reported — while an employee or an integration beyond the package is
/// refused where it is created. Trial has no limits, an unlisted plan or an
/// add-on cannot be chosen, and switching to a bigger package lifts the cap.
#[tokio::test]
async fn package_limits_refuse_employees_and_integrations_but_never_bookkeeping() {
    let Some((state, _idp, company, admin)) = config().await else {
        return;
    };
    let base = format!("/companies/{company}");
    let employee = |nin: &str| {
        format!(
            r#"{{"fodselsnummer":"{nin}","navn":"Ansatt {nin}","ansatt_fra":"2026-01-01","manedslonn_ore":5000000,"trekk_type":"prosent","trekk_prosent_bp":3000}}"#
        )
    };
    // Trial: no package, no limits.
    let (code, why) = call(
        &state,
        "POST",
        &format!("{base}/employees"),
        &admin,
        &employee("03048810003"),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{why}");

    // A small package: 1 voucher, 1 employee, no integrations.
    let by = regnmed_db::ensure_person(
        &state.pool,
        &format!("sys|{}", Uuid::new_v4()),
        Some("Sys"),
        None,
    )
    .await
    .unwrap();
    let slug = format!("t{}", &Uuid::new_v4().simple().to_string()[..12]);
    let mut input = regnmed_db::plans::PlanInput {
        name: "Testliten".into(),
        kind: "plan".into(),
        available: true,
        audience: String::new(),
        featured: false,
        listed: true,
        voucher_limit: Some(1),
        employee_limit: Some(1),
        integration_limit: Some(0),
        features: vec![],
        sort: 990,
    };
    regnmed_db::plans::save_plan(&state.pool, &slug, &input, by)
        .await
        .unwrap();
    let today = Utc::now().date_naive();
    regnmed_db::plans::add_price(
        &state.pool,
        &slug,
        "month",
        4900,
        today,
        today,
        "test",
        false,
    )
    .await
    .unwrap()
    .unwrap();

    // An add-on, or a plan without a price, cannot be chosen.
    let (code, _) = call(
        &state,
        "POST",
        &format!("{base}/subscription"),
        &admin,
        r#"{"plan":"bank"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, why) = call(
        &state,
        "POST",
        &format!("{base}/subscription"),
        &admin,
        &format!(r#"{{"plan":"{slug}"}}"#),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{why}");

    // Payroll is capped: the employee from the trial fills the one place.
    let (code, why) = call(
        &state,
        "POST",
        &format!("{base}/employees"),
        &admin,
        &employee("26829398612"),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{why}");
    assert!(
        why["error"].as_str().unwrap().contains("Testliten"),
        "{why}"
    );

    // Integrations are capped at zero.
    let grant = format!(
        r#"{{"client_id":"c-{slug}","navn":"Nettbutikken","kontakt":"x@test.invalid","access":"bokforing"}}"#
    );
    let (code, why) = call(
        &state,
        "POST",
        &format!("{base}/integrations"),
        &admin,
        &grant,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{why}");

    // Bookkeeping is never capped: two vouchers on a one-voucher package.
    for account in ["1920", "1950"] {
        let (code, why) = call(
            &state,
            "POST",
            &format!("{base}/accounts"),
            &admin,
            &format!(r#"{{"number":"{account}"}}"#),
        )
        .await;
        assert!(code.is_success(), "{why}");
    }
    for n in 0..2 {
        let voucher = format!(
            r#"{{"journal_code":"GL","date":"{today}","description":"Bilag {n}","lines":[{{"account":"1920","amount_ore":100}},{{"account":"1950","amount_ore":-100}}]}}"#
        );
        let (code, why) = call(
            &state,
            "POST",
            &format!("{base}/vouchers"),
            &admin,
            &voucher,
        )
        .await;
        assert_eq!(code, StatusCode::OK, "posting is never blocked: {why}");
    }
    let (_, status) = call(&state, "GET", &format!("{base}/subscription"), &admin, "").await;
    assert_eq!(status["pakke"]["slug"], slug.as_str());
    assert_eq!(status["bruk"]["bilag"], 2);
    assert_eq!(status["bruk"]["bilag_grense"], 1);
    assert_eq!(status["bruk"]["over_bilag"], true, "reported, not refused");
    assert_eq!(status["bruk"]["ansatte"], 1);
    assert!(
        status["planer"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["plan"] != "bank"),
        "an add-on is never offered as a package"
    );

    // Switching to Basis (no limits) lifts the cap.
    let (code, why) = call(
        &state,
        "POST",
        &format!("{base}/subscription/change"),
        &admin,
        r#"{"plan":"basis"}"#,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{why}");
    let switched: Vec<String> = sqlx::query_scalar(
        "select plan from abonnement where company_id = $1 order by valid_from, created_at",
    )
    .bind(company)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        switched,
        vec![slug.clone(), "basis".to_string()],
        "the old row keeps its plan"
    );

    // Leave the shared dev database as found: unlist the test package.
    input.listed = false;
    regnmed_db::plans::save_plan(&state.pool, &slug, &input, by)
        .await
        .unwrap();
}

/// A small listed package with a price from today, created directly (the
/// console path is tested in the platform group).
async fn test_package(
    state: &AppState,
    name: &str,
    price_ore: i64,
    employee_limit: Option<i32>,
    integration_limit: Option<i32>,
) -> (String, regnmed_db::plans::PlanInput, Uuid) {
    let by = regnmed_db::ensure_person(
        &state.pool,
        &format!("sys|{}", Uuid::new_v4()),
        Some("Sys"),
        None,
    )
    .await
    .unwrap();
    let slug = format!("t{}", &Uuid::new_v4().simple().to_string()[..12]);
    let input = regnmed_db::plans::PlanInput {
        name: name.into(),
        kind: "plan".into(),
        available: true,
        audience: String::new(),
        featured: false,
        listed: true,
        voucher_limit: None,
        employee_limit,
        integration_limit,
        features: vec![],
        sort: 990,
    };
    regnmed_db::plans::save_plan(&state.pool, &slug, &input, by)
        .await
        .unwrap();
    let today = Utc::now().date_naive();
    regnmed_db::plans::add_price(
        &state.pool,
        &slug,
        "month",
        price_ore,
        today,
        today,
        "test",
        false,
    )
    .await
    .unwrap()
    .unwrap();
    (slug, input, by)
}

/// Unlist the test packages so the shared dev database's public list is unchanged.
async fn unlist(state: &AppState, packages: Vec<(String, regnmed_db::plans::PlanInput, Uuid)>) {
    for (slug, mut input, by) in packages {
        input.listed = false;
        regnmed_db::plans::save_plan(&state.pool, &slug, &input, by)
            .await
            .unwrap();
    }
}

/// Switching packages: only an admin may, never into a package the company does
/// not fit, an upgrade applies today and bills the month's difference once, a
/// downgrade waits for next month, and two concurrent requests cannot both take
/// the last employee place.
#[tokio::test]
async fn switching_packages_bills_upgrades_defers_downgrades_and_checks_fit() {
    let Some((state, idp, company, admin)) = config().await else {
        return;
    };
    let base = format!("/companies/{company}");
    let small = test_package(&state, "Testliten", 4900, Some(1), Some(0)).await;
    let big = test_package(&state, "Teststor", 12900, Some(5), None).await;
    let tiny = test_package(&state, "Testmini", 2900, Some(0), Some(0)).await;
    let (code, why) = call(
        &state,
        "POST",
        &format!("{base}/subscription"),
        &admin,
        &format!(r#"{{"plan":"{}"}}"#, small.0),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{why}");

    // Two concurrent requests for the one employee place: exactly one wins.
    let employee = |nin: &str| {
        format!(
            r#"{{"fodselsnummer":"{nin}","navn":"Ansatt {nin}","ansatt_fra":"2026-01-01","manedslonn_ore":5000000,"trekk_type":"prosent","trekk_prosent_bp":3000}}"#
        )
    };
    let uri = format!("{base}/employees");
    let (first, second) = (employee("03048810003"), employee("26829398612"));
    let (a, b) = tokio::join!(
        call(&state, "POST", &uri, &admin, &first),
        call(&state, "POST", &uri, &admin, &second),
    );
    let ok = [a.0, b.0].iter().filter(|c| **c == StatusCode::OK).count();
    assert_eq!(ok, 1, "one place, one employee: {:?} {:?}", a.1, b.1);

    // A read-only member may not switch.
    let sub = format!("les|{}", Uuid::new_v4());
    let reader = regnmed_db::ensure_person(&state.pool, &sub, Some("Les"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&state.pool, company, reader, "les")
        .await
        .unwrap();
    let (code, _) = call(
        &state,
        "POST",
        &format!("{base}/subscription/change"),
        &idp.token(&sub, "Les"),
        &format!(r#"{{"plan":"{}"}}"#, big.0),
    )
    .await;
    assert!(
        code == StatusCode::FORBIDDEN || code == StatusCode::NOT_FOUND,
        "{code}"
    );

    // Never into a package the company does not fit: one employee, no room in mini.
    let (code, why) = call(
        &state,
        "POST",
        &format!("{base}/subscription/change"),
        &admin,
        &format!(r#"{{"plan":"{}"}}"#, tiny.0),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{why}");
    assert!(
        why["error"].as_str().unwrap().contains("1 ansatte"),
        "{why}"
    );

    // This month is invoiced at the small price; the upgrade bills the difference once.
    let drift = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Drift AS")
        .await
        .unwrap();
    make_invoiceable(&state.pool, drift).await;
    let today = Utc::now().date_naive();
    // The monthly run bills coverage valid on the 1st. Start it a month earlier, not on the
    // 1st itself: on the 1st that is today, and coverage lasts at least a day, so the upgrade
    // would start tomorrow.
    sqlx::query("update abonnement set valid_from = (date_trunc('month', current_date) - interval '1 month')::date where company_id = $1 and valid_to is null")
        .bind(company)
        .execute(&state.pool)
        .await
        .unwrap();
    let run = regnmed_db::subscription::invoice_month(&state.pool, drift, today, Some(company))
        .await
        .unwrap();
    assert!(run[0].invoice_id.is_some(), "{:?}", run[0].detail);
    let change = regnmed_db::subscription::change_plan(
        &state.pool,
        Some(drift),
        company,
        &small.0,
        &big.0,
        today,
        "test",
        "test",
    )
    .await
    .unwrap();
    assert_eq!(change.from, today, "an upgrade applies today");
    assert!(
        change.invoice_no.is_some(),
        "the difference for the month is invoiced"
    );
    let coverage_rows = |pool: sqlx::PgPool| async move {
        sqlx::query_scalar::<_, i64>("select count(*) from abonnement where company_id = $1")
            .bind(company)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let before = coverage_rows(state.pool.clone()).await;
    // The same upgrade again in the same month: refused, and the whole switch rolls back.
    let again = regnmed_db::subscription::change_plan(
        &state.pool,
        Some(drift),
        company,
        &small.0,
        &big.0,
        today,
        "test",
        "test",
    )
    .await;
    assert!(again.is_err(), "billed once per month and plan");
    assert_eq!(
        coverage_rows(state.pool.clone()).await,
        before,
        "no half switch"
    );

    // A downgrade waits for the first of next month.
    let (code, why) = call(
        &state,
        "POST",
        &format!("{base}/subscription/change"),
        &admin,
        &format!(r#"{{"plan":"{}"}}"#, small.0),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{why}");
    let from = chrono::NaiveDate::parse_from_str(why["fra"].as_str().unwrap(), "%Y-%m-%d").unwrap();
    assert_eq!(from.day(), 1);
    assert!(from > today);
    assert!(why["fakturanr_prisforskjell"].is_null());

    unlist(&state, vec![small, big, tiny]).await;
}
