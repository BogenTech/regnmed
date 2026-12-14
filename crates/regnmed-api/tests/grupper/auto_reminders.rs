//! Automatic reminders (#68): what the machine sends by itself, and above
//! all everything it must leave to a human. The run takes `today`, so the
//! whole ladder is walked on a shifted clock.
//! Requires DATABASE_URL (skips otherwise).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::common::{
    TestIdp, give_parties_address, make_invoiceable, test_state, unique_orgnumber,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{Days, NaiveDate};
use regnmed_api::{AppState, router};
use regnmed_db::auto_reminders;
use regnmed_db::peppol_worker::SendMail;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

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
                .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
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
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

struct Scene {
    state: AppState,
    idp: TestIdp,
    company: Uuid,
    admin: String,
    party_no: String,
    today: NaiveDate,
    mailed: Arc<Mutex<Vec<Uuid>>>,
    mail_down: Arc<AtomicBool>,
    mail: SendMail,
}

impl Scene {
    async fn new() -> Option<Scene> {
        let idp = TestIdp::new();
        let state = test_state(&idp).await?;
        let sub = format!("test|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&state.pool, &sub, Some("Ada Admin"), None)
            .await
            .unwrap();
        let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), "Purrer AS")
            .await
            .unwrap();
        make_invoiceable(&state.pool, company).await;
        regnmed_db::ensure_company_member(&state.pool, company, person, "admin")
            .await
            .unwrap();
        regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
            .await
            .unwrap();
        // 3950 is missing on purpose: a starter kontoplan has no fee account.
        for (number, name) in [
            ("1500", "Kundefordringer"),
            ("1920", "Bankinnskudd"),
            ("1950", "Skattetrekk"),
            ("3000", "Salgsinntekt"),
            ("2700", "Utgående mva"),
        ] {
            regnmed_db::ensure_account(&state.pool, company, number, name)
                .await
                .unwrap();
        }
        regnmed_db::set_account_subledger(&state.pool, company, "1500", Some("kunde"))
            .await
            .unwrap();
        let (_, party_no) =
            regnmed_db::create_party(&state.pool, company, "kunde", "Sen Betaler", None, None)
                .await
                .unwrap();
        give_parties_address(&state.pool, company).await;
        sqlx::query("update party set email = 'sen@example.test' where company_id = $1")
            .bind(company)
            .execute(&state.pool)
            .await
            .unwrap();
        let today = sqlx::query_scalar("select current_date")
            .fetch_one(&state.pool)
            .await
            .unwrap();

        let mailed = Arc::new(Mutex::new(Vec::new()));
        let mail_down = Arc::new(AtomicBool::new(false));
        let mail: SendMail = {
            let (pool, mailed, down) = (state.pool.clone(), mailed.clone(), mail_down.clone());
            Arc::new(move |id, company_id, payload, sent_by| {
                let (pool, mailed, down) = (pool.clone(), mailed.clone(), down.clone());
                Box::pin(async move {
                    anyhow::ensure!(!down.load(Ordering::SeqCst), "the queue is down");
                    mailed.lock().unwrap().push(id);
                    regnmed_db::log_dispatch(
                        &pool,
                        id,
                        company_id,
                        payload.invoice_id,
                        payload.reminder_id,
                        None,
                        &payload.to,
                        &payload.subject,
                        &sent_by,
                    )
                    .await
                })
            })
        };
        Some(Scene {
            admin: idp.token(&sub, "Ada Admin"),
            state,
            idp,
            company,
            party_no,
            today,
            mailed,
            mail_down,
            mail,
        })
    }

    fn day(&self, offset: u64) -> NaiveDate {
        self.today + Days::new(offset)
    }

    /// An invoice `overdue` days past due; `sent` logs that it was mailed.
    async fn invoice(&self, kr: i64, overdue: u64, sent: bool) -> Uuid {
        self.invoice_in("NOK", kr, overdue, sent).await
    }

    async fn invoice_in(&self, currency: &str, kr: i64, overdue: u64, sent: bool) -> Uuid {
        let due = self.today - Days::new(overdue);
        let (status, body) = request(
            &self.state,
            "POST",
            &format!("/companies/{}/invoices", self.company),
            &self.admin,
            Some(json!({
                "party_no": self.party_no,
                "invoice_date": (due - Days::new(14)).to_string(),
                "due_date": due.to_string(),
                "valuta": (currency != "NOK").then_some(currency),
                "lines": [{ "description": "Arbeid", "unit_price_ore": kr * 100 }],
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let id: Uuid = body["invoice_id"].as_str().unwrap().parse().unwrap();
        if sent {
            regnmed_db::log_dispatch(
                &self.state.pool,
                Uuid::now_v7(),
                self.company,
                Some(id),
                None,
                None,
                "sen@example.test",
                "Faktura",
                "Ada Admin",
            )
            .await
            .unwrap();
        }
        id
    }

    /// A bank statement on `account` reaching `to`, with optional lines.
    async fn bank_data(&self, account: &str, to: NaiveDate, lines_ore: &[i64]) {
        let lines: Vec<_> = lines_ore.iter().map(|ore| (*ore, None)).collect();
        self.bank_lines(account, to, &lines).await;
    }

    async fn bank_lines(&self, account: &str, to: NaiveDate, lines: &[(i64, Option<String>)]) {
        let statement = Uuid::now_v7();
        sqlx::query(
            "insert into bank_statement (id, company_id, account_id, statement_ref, to_date,
                                         imported_by)
             select $1, $2, a.id, $1::text, $4, 'test' from account a
             where a.company_id = $2 and a.number = $3",
        )
        .bind(statement)
        .bind(self.company)
        .bind(account)
        .bind(to)
        .execute(&self.state.pool)
        .await
        .unwrap();
        for (ore, reference) in lines {
            sqlx::query(
                "insert into bank_transaction (id, statement_id, booking_date, amount_ore,
                                               reference)
                 values ($1, $2, $3, $4, $5)",
            )
            .bind(Uuid::now_v7())
            .bind(statement)
            .bind(to)
            .bind(ore)
            .bind(reference)
            .execute(&self.state.pool)
            .await
            .unwrap();
        }
    }

    async fn kid(&self, invoice: Uuid) -> String {
        sqlx::query_scalar("select kid from invoice where id = $1")
            .bind(invoice)
            .fetch_one(&self.state.pool)
            .await
            .unwrap()
    }

    /// What an OCR import leaves behind: the payment, resolved by its KID.
    async fn ocr_payment(&self, invoice: Uuid, amount_ore: i64) {
        sqlx::query(
            "with batch as (
                 insert into ocr_batch (id, company_id, account_id, transmission_number,
                                        assignment_number, agreement_id, bank_account, imported_by)
                 select $1, $2, a.id, $1::text, '1', '1', '1', 'test' from account a
                 where a.company_id = $2 and a.number = '1920' returning id
             )
             insert into ocr_payment (id, batch_id, transaction_number, payment_date, amount_ore,
                                      kid, kid_valid, transaction_type, invoice_id)
             select $1, batch.id, '1', current_date, $4, $5, true, '10', $3 from batch",
        )
        .bind(Uuid::now_v7())
        .bind(self.company)
        .bind(invoice)
        .bind(amount_ore)
        .bind(self.kid(invoice).await)
        .execute(&self.state.pool)
        .await
        .unwrap();
    }

    async fn policy(&self, token: &str, query: &str, body: Value) -> (StatusCode, Value) {
        let uri = format!("/companies/{}/reminders/automatic{query}", self.company);
        request(&self.state, "PUT", &uri, token, Some(body)).await
    }

    async fn turn_on(&self) {
        let (status, body) = self.policy(&self.admin, "", on()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn policy_exists(&self) -> bool {
        auto_reminders::current_policy(&self.state.pool, self.company)
            .await
            .unwrap()
            .is_some()
    }

    async fn pause(&self, invoice: Uuid, body: Value) -> StatusCode {
        let uri = format!(
            "/companies/{}/invoices/{invoice}/reminders/pause",
            self.company
        );
        request(&self.state, "POST", &uri, &self.admin, Some(body))
            .await
            .0
    }

    /// The same run the way production does it: scheduled, queued, claimed.
    async fn run_in_the_worker(&self) -> Value {
        use regnmed_db::job::{self, Runtime};
        sqlx::query(
            "update schedule set next_run_at = now() - interval '1 minute'
             where company_id = $1 and kind = 'reminder_run'",
        )
        .bind(self.company)
        .execute(&self.state.pool)
        .await
        .unwrap();
        regnmed_db::schedule::enqueue_due(&self.state.pool)
            .await
            .unwrap();
        let id: Uuid = sqlx::query_scalar(
            "select id from job where company_id = $1 and kind = 'reminder_run'",
        )
        .bind(self.company)
        .fetch_one(&self.state.pool)
        .await
        .unwrap();
        let claimed = job::claim(&self.state.pool, id, "test")
            .await
            .unwrap()
            .unwrap();
        let runtime = Runtime {
            mail: Some(self.mail.clone()),
            ..Default::default()
        };
        job::process(&self.state.pool, &claimed, "test", &runtime)
            .await
            .unwrap();
        let done = job::get(&self.state.pool, self.company, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(done.status, "done", "{:?}", done.error);
        done.result.unwrap()
    }

    async fn run(&self, today: NaiveDate) -> anyhow::Result<Value> {
        auto_reminders::run(&self.state.pool, self.company, &self.mail, today).await
    }

    /// Why `invoice` waits on `today`; None when no step is due.
    async fn holds(&self, invoice: Uuid, today: NaiveDate) -> Option<Vec<&'static str>> {
        let policy = auto_reminders::current_policy(&self.state.pool, self.company)
            .await
            .unwrap()
            .unwrap();
        auto_reminders::due(&self.state.pool, self.company, &policy, today)
            .await
            .unwrap()
            .iter()
            .find(|d| d.invoice_id == invoice)
            .map(|d| d.holds.iter().map(|h| h.slug()).collect())
    }

    async fn reminders(&self, invoice: Uuid) -> Vec<regnmed_db::ReminderRow> {
        regnmed_db::list_reminders(&self.state.pool, self.company, invoice)
            .await
            .unwrap()
    }
}

fn on() -> Value {
    json!({
        "active": true,
        "reminder_days": 3,
        "demand_days": 17,
        "collection_notice_days": 31,
        "max_amount_ore": 10_000_00,
    })
}

#[tokio::test]
async fn the_machine_walks_the_ladder_once_and_stops_before_the_collection_notice() {
    let Some(s) = Scene::new().await else { return };
    let invoice = s.invoice(1_000, 5, true).await;
    s.bank_data("1920", s.today, &[]).await;

    // Off until somebody turns it on.
    assert_eq!(s.run(s.today).await.unwrap()["sent"], 0);
    assert!(s.mailed.lock().unwrap().is_empty());

    // The preview says what would go out, and stores nothing.
    let (status, preview) = s.policy(&s.admin, "?preview=true", on()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["due"][0]["steg"], "paminnelse");
    assert_eq!(preview["due"][0]["holds"], json!([]));
    assert!(!s.policy_exists().await);

    s.turn_on().await;
    let schedule = regnmed_db::schedule::for_company(&s.state.pool, s.company)
        .await
        .unwrap();
    let run = schedule.iter().find(|r| r.kind == "reminder_run").unwrap();
    let hour = chrono::Timelike::hour(&run.times[0]);
    assert!((7..10).contains(&hour), "in the morning, not at {hour}");

    // Step 1: free, mailed, and only once however often the job runs.
    assert_eq!(s.run_in_the_worker().await["sent"], 1);
    assert_eq!(s.run(s.today).await.unwrap()["sent"], 0);
    let sent = s.reminders(invoice).await;
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].step.as_str(), sent[0].fee_ore), ("paminnelse", 0));
    assert_eq!(sent[0].created_by, auto_reminders::PERFORMED_BY);

    // Old bank data: a payment may be on its way, so the machine waits.
    let stale = Some(vec!["stale_bank_data"]);
    assert_eq!(s.holds(invoice, s.day(15)).await, stale);
    assert_eq!(s.run(s.day(15)).await.unwrap()["sent"], 0);
    // Fresh data on the tax account says nothing about customers' payments.
    s.bank_data("1950", s.day(15), &[]).await;
    assert_eq!(s.holds(invoice, s.day(15)).await, stale);

    // Step 2 waits for the deadline step 1 gave, then carries the fee.
    s.bank_data("1920", s.day(30), &[]).await;
    assert_eq!(s.holds(invoice, s.day(14)).await, None);
    assert_eq!(s.run(s.day(15)).await.unwrap()["sent"], 1);
    let sent = s.reminders(invoice).await;
    assert_eq!(sent[1].step, "purring");
    assert!(sent[1].fee_ore > 0 && sent[1].voucher.is_some());
    assert_eq!(sent[1].interest_ore, 0);

    // Step 3 is the statutory notice: put up for a human, never sent.
    assert_eq!(
        s.holds(invoice, s.day(30)).await,
        Some(vec!["collection_notice"])
    );
    assert_eq!(s.run(s.day(30)).await.unwrap()["waiting"], 1);
    assert_eq!(s.reminders(invoice).await.len(), 2);
    assert_eq!(s.mailed.lock().unwrap().len(), 2);

    // Turned off again: nothing more happens.
    let mut off = on();
    off["active"] = json!(false);
    assert_eq!(s.policy(&s.admin, "", off).await.0, StatusCode::OK);
    s.invoice(500, 5, true).await;
    assert_eq!(s.run(s.today).await.unwrap()["sent"], 0);
}

#[tokio::test]
async fn what_the_machine_must_leave_to_a_human() {
    let Some(s) = Scene::new().await else { return };
    let above = s.invoice(10_001, 5, true).await;
    let at_limit = s.invoice(10_000, 5, true).await;
    let never_sent = s.invoice(200, 5, false).await;
    let disputed = s.invoice(300, 5, true).await;
    let maybe_paid = s.invoice(444, 5, true).await;
    let not_yet = s.invoice(600, 2, true).await;
    s.bank_data("1920", s.today, &[444_00]).await;
    s.turn_on().await;

    assert_eq!(
        s.pause(disputed, json!({ "paused": true })).await,
        StatusCode::BAD_REQUEST,
        "a pause needs a reason"
    );
    assert_eq!(
        s.pause(disputed, json!({ "paused": true, "note": "Bestridt" }))
            .await,
        StatusCode::OK
    );

    for (invoice, expected) in [
        (above, Some(vec!["above_limit"])),
        (at_limit, Some(vec![])),
        (never_sent, Some(vec!["invoice_not_sent"])),
        (disputed, Some(vec!["paused"])),
        (maybe_paid, Some(vec!["unmatched_payment"])),
        (not_yet, None),
    ] {
        assert_eq!(s.holds(invoice, s.today).await, expected);
    }

    let result = s.run(s.today).await.unwrap();
    assert_eq!(
        (&result["sent"], &result["waiting"]),
        (&json!(1), &json!(4))
    );
    for invoice in [above, never_sent, disputed, maybe_paid, not_yet] {
        assert!(s.reminders(invoice).await.is_empty());
    }

    // Put back, it goes out with the next run.
    assert_eq!(
        s.pause(disputed, json!({ "paused": false })).await,
        StatusCode::OK
    );
    assert_eq!(s.run(s.today).await.unwrap()["sent"], 1);
    assert_eq!(s.reminders(disputed).await.len(), 1);

    // A customer without an address is not recorded as if they were mailed.
    sqlx::query("update party set email = null where company_id = $1")
        .bind(s.company)
        .execute(&s.state.pool)
        .await
        .unwrap();
    let silent = s.invoice(700, 5, true).await;
    assert_eq!(s.holds(silent, s.today).await, Some(vec!["no_email"]));
}

#[tokio::test]
async fn a_payment_that_is_not_booked_yet_holds_the_reminder_back() {
    let Some(s) = Scene::new().await else { return };
    let ocr = s.invoice(2_000, 5, true).await;
    let part_paid_with_kid = s.invoice(2_001, 5, true).await;
    let unpaid = s.invoice(2_002, 5, true).await;
    s.ocr_payment(ocr, 500_00).await;
    // Spaced out, as some banks write it. Money out with the same KID is not
    // a payment from the customer.
    let spaced = |kid: String| format!("{} {}", &kid[..2], &kid[2..]);
    let (paid, refund) = (s.kid(part_paid_with_kid).await, s.kid(unpaid).await);
    s.bank_lines(
        "1920",
        s.today,
        &[
            (1_400_00, Some(spaced(paid))),
            (-100_00, Some(spaced(refund))),
        ],
    )
    .await;
    s.turn_on().await;

    let held = Some(vec!["unmatched_payment"]);
    assert_eq!(s.holds(ocr, s.today).await, held);
    assert_eq!(s.holds(part_paid_with_kid, s.today).await, held);
    assert_eq!(s.holds(unpaid, s.today).await, Some(vec![]));

    // Booked, the OCR payment is in the outstanding amount, and what is left
    // is an ordinary overdue debt.
    let (status, body) = request(
        &s.state,
        "POST",
        &format!("/companies/{}/invoices/{ocr}/payments", s.company),
        &s.admin,
        Some(json!({ "dato": s.today.to_string(), "belop_ore": 500_00 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(s.holds(ocr, s.today).await, Some(vec![]));
}

#[tokio::test]
async fn small_change_and_foreign_currency_are_left_to_a_human() {
    let Some(s) = Scene::new().await else { return };
    let fee_ore: i64 = sqlx::query_scalar(
        "select verdi::bigint from sats where domene = 'purregebyr_maks' and valid_from <= $1
         order by valid_from desc limit 1",
    )
    .bind(s.today)
    .fetch_one(&s.state.pool)
    .await
    .unwrap();
    let no_more_than_the_fee = s.invoice(fee_ore / 100, 5, true).await;
    let more_than_the_fee = s.invoice(fee_ore / 100 + 1, 5, true).await;
    sqlx::query(
        "insert into valutakurs (valuta, dato, kurs_micro, kilde)
         values ('EUR', $1, 11750000, 'test') on conflict do nothing",
    )
    .bind(s.today - Days::new(19))
    .execute(&s.state.pool)
    .await
    .unwrap();
    let euro = s.invoice_in("EUR", 100, 5, true).await;
    s.bank_data("1920", s.today, &[]).await;
    s.turn_on().await;

    for (invoice, expected) in [
        (no_more_than_the_fee, vec!["small_amount"]),
        (more_than_the_fee, vec![]),
        (euro, vec!["foreign_currency"]),
    ] {
        assert_eq!(s.holds(invoice, s.today).await, Some(expected));
    }
    assert_eq!(s.run(s.today).await.unwrap()["sent"], 1);
}

#[tokio::test]
async fn a_failed_mail_is_retried_without_a_second_step_or_fee() {
    let Some(s) = Scene::new().await else { return };
    // Only the fee-bearing step, so a duplicate would cost the customer.
    let invoice = s.invoice(1_000, 20, true).await;
    s.bank_data("1920", s.day(10), &[]).await;
    let only_demand = json!({ "active": true, "demand_days": 14, "max_amount_ore": 10_000_00 });
    let (status, body) = s.policy(&s.admin, "", only_demand).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    s.mail_down.store(true, Ordering::SeqCst);
    let error = s.run(s.today).await.unwrap_err().to_string();
    assert!(error.contains("the queue is down"), "{error}");
    assert_eq!(s.reminders(invoice).await.len(), 1, "recorded, not mailed");

    s.mail_down.store(false, Ordering::SeqCst);
    assert_eq!(s.run(s.day(1)).await.unwrap()["sent"], 1);
    let recorded = s.reminders(invoice).await;
    assert_eq!(recorded.len(), 1, "the same step, not a second one");
    assert_eq!(s.mailed.lock().unwrap()[0], recorded[0].reminder_id);
    assert_eq!(s.run(s.day(1)).await.unwrap()["sent"], 0);

    // Not mailed for too long: its deadline is near, so a human decides.
    let late = s.invoice(1_000, 20, true).await;
    s.mail_down.store(true, Ordering::SeqCst);
    s.run(s.today).await.unwrap_err();
    s.mail_down.store(false, Ordering::SeqCst);
    assert_eq!(
        s.holds(late, s.day(4)).await,
        Some(vec!["previous_not_sent"])
    );
}

#[tokio::test]
async fn simultaneous_reminders_become_one() {
    let Some(s) = Scene::new().await else { return };
    let invoice = s.invoice(1_000, 20, true).await;
    regnmed_db::ensure_account(&s.state.pool, s.company, "3950", "Gebyr")
        .await
        .unwrap();
    let (today, deadline) = (s.today, s.day(14));
    // Hold the invoice's lock until both have read the history and wait for
    // it, so the race happens every time and not just now and then.
    const KEY: &str = "hashtextextended('invoice_reminder:' || $1, 0)";
    let mut gate = s.state.pool.begin().await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "select pg_advisory_xact_lock({KEY})"
    )))
    .bind(invoice.to_string())
    .execute(&mut *gate)
    .await
    .unwrap();
    let tasks: Vec<_> = (0..2)
        .map(|_| {
            let (pool, company) = (s.state.pool.clone(), s.company);
            tokio::spawn(async move {
                let draft = regnmed_db::ReminderDraft {
                    step: "purring".into(),
                    sent_date: Some(today),
                    grace_date: deadline,
                    fee_ore: 35_00,
                    with_interest: false,
                    naeringsdrivende: false,
                    fee_account: "3950".into(),
                    interest_account: "8050".into(),
                    policy_id: None,
                };
                regnmed_db::create_reminder(&pool, company, invoice, &draft, "Ada Admin")
                    .await
                    .is_ok()
            })
        })
        .collect();
    let waiting = format!(
        "select count(*) from pg_locks where locktype = 'advisory' and not granted
         and (classid::bigint << 32 | objid::bigint) = {KEY}"
    );
    for _ in 0..100 {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(waiting.as_str()))
            .bind(invoice.to_string())
            .fetch_one(&mut *gate)
            .await
            .unwrap();
        if n == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    gate.commit().await.unwrap();
    let mut recorded = 0;
    for task in tasks {
        recorded += usize::from(task.await.unwrap());
    }
    assert_eq!(recorded, 1);
    assert_eq!(s.reminders(invoice).await.len(), 1);
}

#[tokio::test]
async fn only_an_admin_turns_it_on_and_only_within_the_rules() {
    let Some(s) = Scene::new().await else { return };
    let sub = format!("test|{}", Uuid::new_v4());
    let person = regnmed_db::ensure_person(&s.state.pool, &sub, Some("Bo Bokfører"), None)
        .await
        .unwrap();
    regnmed_db::ensure_company_member(&s.state.pool, s.company, person, "bokforing")
        .await
        .unwrap();
    let bookkeeper = s.idp.token(&sub, "Bo Bokfører");
    let (status, body) = s.policy(&bookkeeper, "", on()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let stranger = s
        .idp
        .token(&format!("test|{}", Uuid::new_v4()), "En Fremmed");
    let (status, _) = s.policy(&stranger, "", on()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for (field, value) in [
        ("demand_days", json!(13)),
        ("demand_days", json!(3)),
        ("collection_notice_days", json!(17)),
        ("max_amount_ore", json!(0)),
    ] {
        let mut body = on();
        body[field] = value.clone();
        let (status, answer) = s.policy(&s.admin, "", body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{field} = {value}: {answer}"
        );
    }
    assert!(!s.policy_exists().await);

    // The bookkeeper may read it: the list is their work.
    let uri = format!("/companies/{}/reminders/automatic", s.company);
    let (status, view) = request(&s.state, "GET", &uri, &bookkeeper, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["policy"], Value::Null);
}
