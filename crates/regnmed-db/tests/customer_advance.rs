//! Forskudd fra kunde (#90): an advance lies on 2900 with the customer
//! as party; the final invoice takes it back in its own transaction, so
//! the customer owes exactly the rest; a credit note returns it to 2900.
//! Requires DATABASE_URL (skips otherwise).

use chrono::NaiveDate;
use regnmed_core::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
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

fn unique_orgnumber() -> String {
    let n = u32::from_be_bytes(Uuid::new_v4().as_bytes()[..4].try_into().unwrap());
    format!("{:09}", u64::from(n) % 1_000_000_000)
}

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

/// Open remainders of the party's items on one account, oldest first.
async fn open_on(pool: &PgPool, company: Uuid, party: Uuid, number: &str) -> Vec<i64> {
    sqlx::query_scalar(
        "select o.remaining_ore::bigint from subledger_entry_open o
         join account a on a.id = o.account_id
         join voucher v on v.id = o.voucher_id
         join entry e on e.id = o.entry_id
         where a.company_id = $1 and o.party_id = $2 and a.number = $3
         order by v.voucher_number, e.line_no",
    )
    .bind(company)
    .bind(party)
    .bind(number)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn invoices(pool: &PgPool, company: Uuid) -> i64 {
    sqlx::query_scalar("select count(*) from invoice where company_id = $1")
        .bind(company)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn company(pool: &PgPool) -> (Uuid, Uuid, String) {
    let company = regnmed_db::create_company(pool, &unique_orgnumber(), "Forskudd AS")
        .await
        .unwrap();
    regnmed_db::ensure_journal(pool, company, "GL", "Hovedbok")
        .await
        .unwrap();
    for (number, name) in [
        ("1500", "Kundefordringer"),
        ("2700", "Utgående mva"),
        ("3000", "Salgsinntekt"),
    ] {
        regnmed_db::ensure_account(pool, company, number, name)
            .await
            .unwrap();
    }
    regnmed_db::set_account_subledger(pool, company, "1500", Some("kunde"))
        .await
        .unwrap();
    regnmed_db::update_company_settings(
        pool,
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
        pool,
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
        regnmed_db::create_party(pool, company, "kunde", "Byggherre AS", None, None)
            .await
            .unwrap();
    regnmed_db::update_party_contact(
        pool,
        company,
        party_id,
        Some("Torget 2, 0155 Oslo"),
        None,
        None,
    )
    .await
    .unwrap();
    (company, party_id, party_no)
}

fn invoice(party_no: &str, price_ore: i64, prepaid_ore: i64) -> regnmed_db::InvoiceDraft {
    regnmed_db::InvoiceDraft {
        language: None,
        buyer_reference: None,
        cash_payment_method: None,
        prepaid_ore,
        party_no: party_no.into(),
        invoice_date: d(2026, 3, 1),
        due_date: d(2026, 3, 15),
        delivery_date: d(2026, 3, 1),
        delivery_place: None,
        journal_code: "GL".into(),
        receivable_account: "1500".into(),
        vat_account: "2700".into(),
        currency: None,
        exchange_rate_micro: None,
        document_text: None,
        lines: vec![regnmed_db::InvoiceLineDraft {
            description: "Arbeid".into(),
            account_number: "3000".into(),
            quantity_milli: 1000,
            unit_price_ore: price_ore,
            discount_bp: 0,
            vat_code: Some("3".into()),
            department: None,
            project: None,
            product_id: None,
        }],
    }
}

#[tokio::test]
async fn an_advance_is_offset_by_the_invoice_and_returned_by_its_credit_note() {
    let Some(pool) = pool().await else { return };
    let (company, party, party_no) = company(&pool).await;

    // Refused before anything is posted.
    for (amount, account) in [(0, "1920"), (1_000_00, "3000")] {
        assert!(
            regnmed_db::register_advance(
                &pool,
                company,
                party,
                d(2026, 1, 10),
                amount,
                account,
                None,
                "test"
            )
            .await
            .is_err()
        );
    }

    // Two advances, 3 000 + 1 000 kr: a liability with the customer on
    // it, no income and no VAT.
    for (date, amount) in [(d(2026, 1, 10), 3_000_00), (d(2026, 1, 20), 1_000_00)] {
        regnmed_db::register_advance(
            &pool,
            company,
            party,
            date,
            amount,
            "1920",
            Some("Depositum"),
            "test",
        )
        .await
        .unwrap();
    }
    assert_eq!(balance(&pool, company, "2900").await, -4_000_00);
    assert_eq!(balance(&pool, company, "1920").await, 4_000_00);
    assert_eq!(balance(&pool, company, "2700").await, 0);
    assert_eq!(
        regnmed_db::open_advance(&pool, company, party)
            .await
            .unwrap(),
        4_000_00
    );

    // More than the open advance, or more than the invoice: nothing issued.
    for (price, prepaid) in [(10_000_00, 4_000_01), (2_000_00, 2_500_01)] {
        let err = regnmed_db::create_invoice(
            &pool,
            company,
            &invoice(&party_no, price, prepaid),
            "test",
            None,
        )
        .await
        .unwrap_err();
        eprintln!("refused: {err}");
    }
    assert_eq!(invoices(&pool, company).await, 0);

    // 12 500 kr with 3 500 kr taken back: the customer owes 9 000 kr, and
    // the oldest advance is closed first. Issued through the path that
    // also bills hours and expenses, which rebuilds the draft and once
    // dropped the advance on the way.
    let issued = regnmed_db::create_invoice_with_billables(
        &pool,
        company,
        &invoice(&party_no, 10_000_00, 3_500_00),
        &[],
        &[],
        None,
        "test",
    )
    .await
    .unwrap();
    assert_eq!(issued.gross_ore, 12_500_00);
    assert_eq!(balance(&pool, company, "1500").await, 9_000_00);
    assert_eq!(balance(&pool, company, "2900").await, -500_00);
    assert_eq!(balance(&pool, company, "2700").await, -2_500_00);
    assert_eq!(
        open_on(&pool, company, party, "2900").await,
        vec![0, -500_00, 0]
    );
    assert_eq!(
        open_on(&pool, company, party, "1500").await,
        vec![9_000_00, 0]
    );
    let prepaid: i64 = sqlx::query_scalar("select prepaid_ore from invoice where id = $1")
        .bind(issued.invoice_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(prepaid, 3_500_00);

    // The offset belongs to the invoice: reversing it in Hovedbok would
    // leave prepaid_ore claiming money the invoice no longer took, and the
    // credit note below would release the advance a second time.
    let refuse_reversal = |invoice_id: Uuid| {
        let pool = pool.clone();
        async move {
            let voucher: Uuid =
                sqlx::query_scalar("select advance_voucher_id from invoice where id = $1")
                    .bind(invoice_id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            let err = regnmed_db::reverse_voucher(
                &pool,
                company,
                voucher,
                chrono::Local::now().date_naive(),
                "test",
            )
            .await
            .err()
            .expect("the advance voucher cannot be reversed on its own");
            assert!(err.to_string().contains("faktura"), "{err}");
        }
    };
    refuse_reversal(issued.invoice_id).await;

    // The credit note: nothing was delivered after all, so the 3 500 kr is
    // an advance again, and the customer owes nothing on 1500.
    let credit = regnmed_db::credit_invoice(&pool, company, issued.invoice_id, "test")
        .await
        .unwrap();
    refuse_reversal(credit.invoice_id).await;
    assert_eq!(balance(&pool, company, "1500").await, 0);
    assert_eq!(balance(&pool, company, "2900").await, -4_000_00);
    assert_eq!(
        regnmed_db::open_advance(&pool, company, party)
            .await
            .unwrap(),
        4_000_00
    );
    assert!(
        open_on(&pool, company, party, "1500")
            .await
            .iter()
            .all(|r| *r == 0),
        "every receivable item is closed"
    );
}

/// An unflagged 2900 with a balance holds advances without a party;
/// flagging it would make the subledger disagree with the ledger.
#[tokio::test]
async fn an_advance_account_with_partyless_postings_is_refused() {
    let Some(pool) = pool().await else { return };
    let (company, party, _) = company(&pool).await;
    for (number, name) in [("1920", "Bank"), ("2900", "Forskudd fra kunder")] {
        regnmed_db::ensure_account(&pool, company, number, name)
            .await
            .unwrap();
    }
    let entry = |account: &str, amount: i64| EntryDraft {
        account_number: account.into(),
        amount: Ore(amount),
        vat_code: None,
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    };
    regnmed_db::post_voucher(
        &pool,
        company,
        &VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: d(2026, 1, 5),
            description: "Forskudd uten kunde".into(),
            reverses: None,
            entries: vec![entry("1920", 500_00), entry("2900", -500_00)],
        },
        "test",
    )
    .await
    .unwrap();
    let err = regnmed_db::register_advance(
        &pool,
        company,
        party,
        d(2026, 1, 10),
        1_000_00,
        "1920",
        None,
        "test",
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("uten kunde"), "{err}");
}
