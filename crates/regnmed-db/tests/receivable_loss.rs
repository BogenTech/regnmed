//! Tap på krav (#83): the write-off closes the open item and corrects
//! VAT at the invoice's own mix and rate, in the period it is written
//! off; a later payment takes the correction back in ITS period; and the
//! mva-melding carries both as `tapPåKrav` lines. Requires DATABASE_URL
//! (skips otherwise).

use chrono::NaiveDate;
use regnmed_core::receivable_loss::Ground;
use regnmed_core::vat::{Period, PeriodScheme, SpecLine};
use sqlx::PgPool;
use uuid::Uuid;

async fn pool() -> Option<PgPool> {
    dotenvy::dotenv().ok();
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping: DATABASE_URL not set");
        return None;
    };
    let pool = regnmed_db::connect(&url).await.expect("connect to dev db");
    regnmed_db::MIGRATOR.run(&pool).await.expect("migrate");
    Some(pool)
}

use regnmed_db::test_support::unique_orgnumber;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

async fn balance(pool: &PgPool, company: Uuid, number: &str) -> i64 {
    sqlx::query_scalar::<_, Option<i64>>(
        "select sum(e.amount_ore)::bigint from entry e
         join account a on a.id = e.account_id
         where a.company_id = $1 and a.number = $2",
    )
    .bind(company)
    .bind(number)
    .fetch_one(pool)
    .await
    .unwrap()
    .unwrap_or(0)
}

async fn loss_lines(pool: &PgPool, company: Uuid, from: NaiveDate, to: NaiveDate) -> Vec<SpecLine> {
    regnmed_db::vat_specification(pool, company, from, to)
        .await
        .unwrap()
        .into_iter()
        .filter(|l| l.specification.is_some())
        .collect()
}

async fn status(pool: &PgPool, company: Uuid) -> String {
    let page = regnmed_db::list_invoices(pool, company, &regnmed_db::InvoiceFilter::default())
        .await
        .unwrap();
    page.rows[0].status.clone()
}

fn line(account: &str, price: i64, code: &str) -> regnmed_db::InvoiceLineDraft {
    regnmed_db::InvoiceLineDraft {
        description: "Vare".into(),
        account_number: account.into(),
        quantity_milli: 1000,
        unit_price_ore: price,
        discount_bp: 0,
        vat_code: Some(code.into()),
        department: None,
        project: None,
        product_id: None,
    }
}

#[tokio::test]
async fn a_lost_claim_is_written_off_with_its_vat_and_recovered_in_part() {
    let Some(pool) = pool().await else { return };
    let company = regnmed_db::create_company(&pool, &unique_orgnumber(), "Tap AS")
        .await
        .unwrap();
    regnmed_db::ensure_journal(&pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("2700", "Utgående mva"),
        ("3000", "Salgsinntekt"),
        ("3010", "Salgsinntekt, middels sats"),
    ] {
        regnmed_db::ensure_account(&pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(&pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    regnmed_db::update_company_settings(
        &pool,
        company,
        Some("Storgata 1, 0155 Oslo"),
        Some("60750595270"),
        Some("AS"),
        None,
        None,
    )
    .await
    .unwrap();
    regnmed_db::record_registrering(
        &pool,
        company,
        d(2000, 1, 1),
        regnmed_db::Registrering {
            vat_registered: true,
            business_registered: true,
        },
        "manuell",
        Some("testfixtur"),
        "test",
    )
    .await
    .unwrap();
    let (party_id, party_no) =
        regnmed_db::create_party(&pool, company, "kunde", "Konkurs AS", None, None)
            .await
            .unwrap();
    regnmed_db::update_party_contact(
        &pool,
        company,
        party_id,
        Some("Torget 2, 0155 Oslo"),
        None,
        None,
    )
    .await
    .unwrap();

    // 1 250 kr at 25 % and 1 150 kr at 15 %; 400 kr paid, 2 000 kr lost.
    let issued = regnmed_db::create_invoice(
        &pool,
        company,
        &regnmed_db::InvoiceDraft {
            language: None,
            buyer_reference: None,
            cash_payment_method: None,
            prepaid_ore: 0,
            party_no,
            invoice_date: d(2026, 1, 10),
            due_date: d(2026, 1, 24),
            delivery_date: d(2026, 1, 10),
            delivery_place: None,
            journal_code: "GL".into(),
            receivable_account: "1500".into(),
            vat_account: "2700".into(),
            currency: None,
            exchange_rate_micro: None,
            document_text: None,
            lines: vec![line("3000", 1_000_00, "3"), line("3010", 1_000_00, "31")],
        },
        "test",
        None,
    )
    .await
    .unwrap();
    let invoice = issued.invoice_id;
    regnmed_db::register_invoice_payment(
        &pool,
        company,
        invoice,
        d(2026, 2, 1),
        400_00,
        None,
        "1920",
        false,
        false,
        "test",
    )
    .await
    .unwrap();

    // Bokstav b is checked against the books: not six months, no reminders.
    let err = regnmed_db::write_off_invoice(
        &pool,
        company,
        invoice,
        d(2026, 3, 15),
        Ground::UnpaidAfterReminders,
        "x",
        "test",
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("seks måneder"), "{err}");
    // The ground must be documented.
    let err = regnmed_db::write_off_invoice(
        &pool,
        company,
        invoice,
        d(2026, 3, 15),
        Ground::OtherwiseClear,
        "  ",
        "test",
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("bokettersyn"), "{err}");

    // A credit note already under way when the claim is written off, held
    // back at the invoice counter: it must see the write-off.
    let mut held = pool.begin().await.unwrap();
    sqlx::query("select 1 from invoice_counter where company_id = $1 for update")
        .bind(company)
        .execute(&mut *held)
        .await
        .unwrap();
    let late_credit = tokio::spawn({
        let pool = pool.clone();
        async move { regnmed_db::credit_invoice(&pool, company, invoice, "test").await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let write_off = regnmed_db::write_off_invoice(
        &pool,
        company,
        invoice,
        d(2026, 3, 15),
        Ground::Insolvency,
        "Bobehandlingen avsluttet uten dekning til usikrede kreditorer",
        "test",
    )
    .await
    .unwrap();

    held.rollback().await.unwrap();
    let Err(late) = late_credit.await.unwrap() else {
        panic!("the credit note missed a write-off made while it waited");
    };
    assert!(late.to_string().contains("tapsført"), "{late}");

    // The claim is gone and the invoice says why.
    assert_eq!(balance(&pool, company, "1500").await, 0);
    assert_eq!(status(&pool, company).await, "written_off");
    // 2 000 kr in the sale's mix: 1 041,67 at 25 %, 958,33 at 15 %.
    assert_eq!(balance(&pool, company, "2710").await, 208_33 + 125_00);
    assert_eq!(balance(&pool, company, "7830").await, 833_34 + 833_33);
    let again = regnmed_db::write_off_invoice(
        &pool,
        company,
        invoice,
        d(2026, 3, 16),
        Ground::Insolvency,
        "igjen",
        "test",
    )
    .await
    .unwrap_err();
    assert!(again.to_string().contains("ikke noe utestående"), "{again}");
    let Err(credit) = regnmed_db::credit_invoice(&pool, company, invoice, "test").await else {
        panic!("a written-off invoice was credited, correcting its VAT twice");
    };
    assert!(credit.to_string().contains("tapsført"), "{credit}");

    // The return: one tapPåKrav deduction per input code, in March's period.
    let march = loss_lines(&pool, company, d(2026, 3, 1), d(2026, 4, 30)).await;
    let codes: Vec<&str> = march.iter().map(|l| l.code.as_str()).collect();
    assert_eq!(codes, ["1", "11"]);
    assert!(
        march
            .iter()
            .all(|l| l.specification.as_deref() == Some("tapPåKrav"))
    );
    let melding = regnmed_core::vat_return::build(
        "999888777",
        Period::new(2026, 2).unwrap(),
        PeriodScheme::ToManeder,
        "r",
        "0",
        &march,
    );
    assert_eq!(melding.assessed_kr, -208 - 125, "tapet gir fradrag");

    // 500 kr arrives from the estate in May: the deduction comes back there.
    let err = regnmed_db::recover_written_off(
        &pool,
        company,
        invoice,
        d(2026, 5, 10),
        2_000_01,
        "1920",
        "test",
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("kan ikke føres her"), "{err}");
    let recovery = regnmed_db::recover_written_off(
        &pool,
        company,
        invoice,
        d(2026, 5, 10),
        500_00,
        "1920",
        "test",
    )
    .await
    .unwrap();
    let may = loss_lines(&pool, company, d(2026, 5, 1), d(2026, 6, 30)).await;
    let melding = regnmed_core::vat_return::build(
        "999888777",
        Period::new(2026, 3).unwrap(),
        PeriodScheme::ToManeder,
        "r",
        "0",
        &may,
    );
    assert_eq!(
        melding.assessed_kr,
        52 + 31,
        "innbetalingen tar fradraget tilbake"
    );
    assert!(regnmed_core::vat_return::render(&melding).contains("<merknad>"));
    // March is untouched: a correction lands where the money came.
    assert_eq!(
        loss_lines(&pool, company, d(2026, 3, 1), d(2026, 4, 30))
            .await
            .len(),
        2
    );

    // Angring: not under a recovery; once that is reversed, the write-off
    // can be, and the specification follows both reversals.
    let Err(blocked) =
        regnmed_db::reverse_voucher(&pool, company, write_off.id, d(2026, 6, 1), "test").await
    else {
        panic!("a write-off with a recovery must not be reversible");
    };
    assert!(
        blocked.to_string().contains("innbetalingen først"),
        "{blocked}"
    );
    regnmed_db::reverse_voucher(&pool, company, recovery.id, d(2026, 6, 1), "test")
        .await
        .unwrap();
    regnmed_db::reverse_voucher(&pool, company, write_off.id, d(2026, 6, 1), "test")
        .await
        .unwrap();
    assert_ne!(status(&pool, company).await, "written_off");
    let june: i64 = loss_lines(&pool, company, d(2026, 5, 1), d(2026, 6, 30))
        .await
        .iter()
        .map(|l| l.basis_ore)
        .sum();
    let march: i64 = loss_lines(&pool, company, d(2026, 3, 1), d(2026, 4, 30))
        .await
        .iter()
        .map(|l| l.basis_ore)
        .sum();
    assert_eq!(
        june + march,
        0,
        "alt er tilbakeført, også i spesifikasjonen"
    );
    assert_eq!(balance(&pool, company, "2710").await, 0);
    assert_eq!(
        balance(&pool, company, "1500").await,
        2_000_00,
        "kravet er åpent igjen"
    );

    regnmed_db::verify_chain(&pool, company).await.unwrap();
}
