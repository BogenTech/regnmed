//! Automatic payment follow-up, opt-in per company (docs/purring.md, #68).
//!
//! The daily job decides nothing a person could not have decided from the
//! same list: [`due`] computes which step each overdue invoice is due for
//! and every reason the machine must leave it to a human, and [`run`] takes
//! the ones with no such reason. The portal shows the same list, so what
//! waits is never a surprise and never stored.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Days, NaiveDate, Utc};
use regnmed_core::rates::value_on;
use regnmed_core::reminders::{Cadence, STEP_INTERVAL_DAYS, Step};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::job::Kind;
use crate::peppol_worker::SendMail;
use crate::rates::load_rates;
use crate::reminders::{ReminderDraft, create_reminder};

pub const PERFORMED_BY: &str = "regnmed automatisk purring";
/// A payment made in time must have had a chance to show up before we claim
/// it is missing. Three days carry a Friday statement over to Monday.
const BANK_DATA_MAX_AGE_DAYS: i64 = 3;
/// A reminder that was recorded but never left is sent late for this long;
/// after that its own deadline is too close, and a human decides.
const RESEND_DAYS: i64 = 3;

#[derive(Debug, Clone)]
pub struct ReminderPolicy {
    /// None until it is stored (a preview).
    pub id: Option<Uuid>,
    pub active: bool,
    pub cadence: Cadence,
    /// Outstanding above this waits for a human.
    pub max_amount_ore: i64,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

/// The policy in force: the newest row, or None if none was ever set.
pub async fn current_policy(pool: &PgPool, company_id: Uuid) -> Result<Option<ReminderPolicy>> {
    let row = sqlx::query(
        "select id, active, reminder_days, demand_days, collection_notice_days,
                max_amount_ore, created_by, created_at
         from reminder_policy where company_id = $1
         order by created_at desc, id desc limit 1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| ReminderPolicy {
        id: Some(r.get("id")),
        active: r.get("active"),
        cadence: Cadence {
            reminder: r.get("reminder_days"),
            demand: r.get("demand_days"),
            collection_notice: r.get("collection_notice_days"),
        },
        max_amount_ore: r.get("max_amount_ore"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
    }))
}

pub fn validate_policy(cadence: &Cadence, max_amount_ore: i64) -> Result<()> {
    cadence.validate().map_err(anyhow::Error::msg)?;
    ensure!(max_amount_ore > 0, "beløpsgrensen må være over null");
    Ok(())
}

/// Records a new policy row. Turning it on also gives the company its daily
/// schedule; turning it off leaves the schedule, which then runs nothing
/// (`schedule::rules`).
pub async fn set_policy(
    pool: &PgPool,
    company_id: Uuid,
    active: bool,
    cadence: &Cadence,
    max_amount_ore: i64,
    created_by: &str,
) -> Result<()> {
    validate_policy(cadence, max_amount_ore)?;
    if active {
        crate::schedule::ensure(pool, company_id, Kind::ReminderRun, created_by).await?;
    }
    sqlx::query(
        "insert into reminder_policy
             (id, company_id, active, reminder_days, demand_days,
              collection_notice_days, max_amount_ore, created_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(active)
    .bind(cadence.reminder)
    .bind(cadence.demand)
    .bind(cadence.collection_notice)
    .bind(max_amount_ore)
    .bind(created_by)
    .execute(pool)
    .await?;
    Ok(())
}

/// Why the machine leaves a due step to a human.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    CollectionNotice,
    AboveLimit,
    /// Not more than the fee a reminder may carry.
    SmallAmount,
    /// Paid at another rate than it was booked at, so neither the amount nor
    /// the kroner claim in the letter can be trusted.
    ForeignCurrency,
    Paused(String),
    InvoiceNotSent,
    PreviousNotSent,
    NoEmail,
    UnmatchedPayment,
    /// The newest bank data, when there is any.
    StaleBankData(Option<NaiveDate>),
}

impl Hold {
    pub fn slug(&self) -> &'static str {
        match self {
            Hold::CollectionNotice => "collection_notice",
            Hold::AboveLimit => "above_limit",
            Hold::SmallAmount => "small_amount",
            Hold::ForeignCurrency => "foreign_currency",
            Hold::Paused(_) => "paused",
            Hold::InvoiceNotSent => "invoice_not_sent",
            Hold::PreviousNotSent => "previous_not_sent",
            Hold::NoEmail => "no_email",
            Hold::UnmatchedPayment => "unmatched_payment",
            Hold::StaleBankData(_) => "stale_bank_data",
        }
    }

    pub fn description(&self) -> String {
        match self {
            Hold::CollectionNotice => "Inkassovarsel sendes aldri uten at du godkjenner det".into(),
            Hold::AboveLimit => "Beløpet er over grensen dere har satt".into(),
            Hold::SmallAmount => "Det utestående er ikke større enn purregebyret".into(),
            Hold::ForeignCurrency => {
                "Fakturaen er i valuta, så regnmed kan ikke se sikkert om den er betalt".into()
            }
            Hold::Paused(note) => format!("Unntatt: {note}"),
            Hold::InvoiceNotSent => "Fakturaen er ikke sendt fra regnmed".into(),
            Hold::PreviousNotSent => {
                "Forrige purring er registrert, men ikke sendt. Send den fra fakturaen".into()
            }
            Hold::NoEmail => "Kunden mangler e-postadresse".into(),
            Hold::UnmatchedPayment => {
                "Kunden kan ha betalt: det finnes en innbetaling som ikke er ført mot en faktura"
                    .into()
            }
            Hold::StaleBankData(Some(date)) => format!(
                "Bankdataene går bare til {}. Hent eller last opp nyere først",
                date.format("%d.%m.%Y")
            ),
            Hold::StaleBankData(None) => {
                "Ingen bankdata, så regnmed kan ikke se om kunden har betalt".into()
            }
        }
    }
}

#[derive(Debug)]
pub struct DueReminder {
    pub invoice_id: Uuid,
    pub invoice_no: i64,
    pub party_no: String,
    pub party_name: String,
    pub due_date: NaiveDate,
    pub remaining_ore: i64,
    pub step: Step,
    /// Empty: the next run sends it.
    pub holds: Vec<Hold>,
    /// The step is already recorded and only the mail is missing.
    resend: Option<Uuid>,
}

/// How far the bank data reaches. Customers pay to the account printed on
/// the invoice, so when that one is connected it alone counts. Otherwise the
/// freshest account does, except 1950 (skattetrekk), where no customer pays.
async fn bank_data_until(pool: &PgPool, company_id: Uuid) -> Result<Option<NaiveDate>> {
    Ok(sqlx::query_scalar(
        "with account_data as (
             select a.id, a.number,
                    exists(select 1 from bank_connection b join company c on c.id = b.company_id
                           where b.account_id = a.id
                             and b.bban = regexp_replace(c.bank_account, '[^0-9]', '', 'g'))
                        as receives_payments,
                    greatest(
                        (select max((b.last_synced_at at time zone 'Europe/Oslo')::date)
                         from bank_connection b where b.account_id = a.id),
                        (select max(s.to_date) from bank_statement s where s.account_id = a.id),
                        (select max(t.booking_date) from bank_transaction t
                         join bank_statement s on s.id = t.statement_id
                         where s.account_id = a.id)) as until
             from account a where a.company_id = $1
         )
         select until from account_data
         where until is not null and (receives_payments or number <> '1950')
         order by receives_payments desc, until desc limit 1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?)
}

/// The purregebyr ceiling is lawful against consumers and businesses alike;
/// the higher standardkompensasjon is a choice we leave to a human.
async fn max_fee_ore(pool: &PgPool, today: NaiveDate) -> Result<i64> {
    value_on(&load_rates(pool).await?, "purregebyr_maks", today)
        .context("purregebyr_maks mangler i satsregisteret")
}

/// Every overdue invoice with a step due on `today`, and what holds it back.
/// The drift company's own subscription invoices are left out: they have
/// their own ladder (docs/abonnement.md §5.3).
pub async fn due(
    pool: &PgPool,
    company_id: Uuid,
    policy: &ReminderPolicy,
    today: NaiveDate,
) -> Result<Vec<DueReminder>> {
    let bank_until = bank_data_until(pool, company_id).await?;
    let stale = bank_until.is_none_or(|d| (today - d).num_days() > BANK_DATA_MAX_AGE_DAYS);
    let max_fee = max_fee_ore(pool, today).await?;
    // Read once and looked up per invoice: the list can be long.
    let mut unmatched_kids = HashSet::new();
    let mut unmatched_amounts: HashMap<i64, NaiveDate> = HashMap::new();
    for line in crate::bank::unmatched_bank_rows(pool, company_id, None).await? {
        if line.amount_ore <= 0 {
            continue;
        }
        unmatched_kids.extend(line.reference.as_deref().and_then(crate::bank::kid_digits));
        // Oldest first, so the newest date stays.
        unmatched_amounts.insert(line.amount_ore, line.booking_date);
    }
    let rows = sqlx::query(
        "select i.id, i.invoice_no, i.invoice_date, i.due_date, i.kid,
                i.valuta is not null as foreign_currency, p.party_no, p.name as party_name,
                nullif(trim(p.email), '') is not null as has_email,
                o.remaining_ore::bigint as remaining_ore,
                -- Reached the buyer: a mail went out, or Peppol confirmed
                -- delivery. A reminder's own mail does not count.
                exists(select 1 from utsendelse u
                       where u.invoice_id = i.id and u.reminder_id is null
                         and (u.channel = 'epost'
                              or exists(select 1 from dispatch_event e
                                        where e.dispatch_id = u.id and e.kind = 'levert')))
                    as invoice_sent,
                r.id as last_id, r.steg as last_step, r.sent_date as last_sent,
                r.frist_date as last_deadline, r.policy_id is not null as last_automatic,
                exists(select 1 from utsendelse u where u.reminder_id = r.id) as last_dispatched,
                (select case when h.paused then h.note end from reminder_pause h
                 where h.invoice_id = i.id
                 order by h.created_at desc, h.id desc limit 1) as pause_note,
                -- Money from this customer that is not booked on the invoice:
                -- an open credit, or more paid through OCR than is settled
                -- (the import books nothing).
                (exists(select 1 from subledger_entry_open x
                        where x.party_id = i.party_id and x.account_id = o.account_id
                          and x.remaining_ore < 0)
                 or coalesce(ocr.paid_ore, 0) > o.amount_ore - o.remaining_ore)
                    as unbooked_payment
         from invoice i
         join party p on p.id = i.party_id
         join subledger_entry_open o on o.entry_id = i.receivable_entry_id
         left join lateral (
             select id, steg, sent_date, frist_date, policy_id from invoice_reminder
             where invoice_id = i.id order by created_at desc limit 1
         ) r on true
         left join (
             select op.invoice_id, sum(op.amount_ore) as paid_ore
             from ocr_payment op join ocr_batch b on b.id = op.batch_id
             where b.company_id = $1 group by op.invoice_id
         ) ocr on ocr.invoice_id = i.id
         where i.company_id = $1 and i.credits_invoice_id is null and i.due_date < $2
           and o.remaining_ore > 0
           and not exists(select 1 from abonnement_faktura_run a where a.invoice_id = i.id)
         order by i.due_date, i.invoice_no",
    )
    .bind(company_id)
    .bind(today)
    .fetch_all(pool)
    .await?;

    let mut due = Vec::new();
    for r in &rows {
        let due_date: NaiveDate = r.get("due_date");
        let last = match r.get::<Option<String>, _>("last_step") {
            Some(step) => Some((
                Step::parse(&step).with_context(|| format!("unknown step {step}"))?,
                r.get::<NaiveDate, _>("last_deadline"),
            )),
            None => None,
        };
        let undelivered = last.is_some() && !r.get::<bool, _>("last_dispatched");
        // The machine's own reminder never left: finish that one first.
        let unfinished = undelivered && r.get::<bool, _>("last_automatic");
        let step = match last {
            Some((step, _)) if unfinished => step,
            _ => match policy.cadence.due_step(last, due_date, today) {
                Some(step) => step,
                None => continue,
            },
        };
        let resend =
            unfinished && (today - r.get::<NaiveDate, _>("last_sent")).num_days() <= RESEND_DAYS;
        let remaining_ore: i64 = r.get("remaining_ore");

        let mut holds = Vec::new();
        if let Some(note) = r.get::<Option<String>, _>("pause_note") {
            holds.push(Hold::Paused(note));
        }
        if step == Step::CollectionNotice {
            holds.push(Hold::CollectionNotice);
        }
        if remaining_ore > policy.max_amount_ore {
            holds.push(Hold::AboveLimit);
        }
        if remaining_ore <= max_fee {
            holds.push(Hold::SmallAmount);
        }
        if r.get("foreign_currency") {
            holds.push(Hold::ForeignCurrency);
        }
        // A bank line may be the customer's when it carries the invoice's KID,
        // whatever the amount, or is exactly what is outstanding.
        let on_the_bank_line = r
            .get::<Option<String>, _>("kid")
            .is_some_and(|kid| unmatched_kids.contains(&kid))
            || unmatched_amounts
                .get(&remaining_ore)
                .is_some_and(|date| *date >= r.get::<NaiveDate, _>("invoice_date"));
        if on_the_bank_line || r.get("unbooked_payment") {
            holds.push(Hold::UnmatchedPayment);
        }
        if stale {
            holds.push(Hold::StaleBankData(bank_until));
        }
        if !r.get::<bool, _>("invoice_sent") {
            holds.push(Hold::InvoiceNotSent);
        }
        if undelivered && !resend {
            holds.push(Hold::PreviousNotSent);
        }
        if !r.get::<bool, _>("has_email") {
            holds.push(Hold::NoEmail);
        }
        due.push(DueReminder {
            invoice_id: r.get("id"),
            invoice_no: r.get("invoice_no"),
            party_no: r.get("party_no"),
            party_name: r.get("party_name"),
            due_date,
            remaining_ore,
            step,
            holds,
            resend: resend.then(|| r.get("last_id")),
        });
    }
    Ok(due)
}

/// The daily run: records and mails every due step nothing holds back. One
/// invoice's failure never stops the others; it is in the result, and the
/// next run tries again. The reminder's id is the dispatch id, so repeating a
/// run finishes the same mail instead of starting another.
pub async fn run(
    pool: &PgPool,
    company_id: Uuid,
    mail: &SendMail,
    today: NaiveDate,
) -> Result<Value> {
    let policy = current_policy(pool, company_id).await?;
    let Some(policy) = policy.filter(|p| p.active) else {
        return Ok(json!({ "sent": 0, "waiting": 0, "failed": [] }));
    };
    let (ready, waiting): (Vec<_>, Vec<_>) = due(pool, company_id, &policy, today)
        .await?
        .into_iter()
        .partition(|d| d.holds.is_empty());
    let mut sent = 0;
    let mut failed = Vec::new();
    for item in &ready {
        match take_step(pool, company_id, &policy, item, mail, today).await {
            Ok(()) => sent += 1,
            Err(e) => {
                eprintln!(
                    "automatic reminder: company {company_id}, invoice {}: {e:#}",
                    item.invoice_no
                );
                failed.push(json!({ "invoice_no": item.invoice_no, "error": format!("{e:#}") }));
            }
        }
    }
    // Nothing got through: the run failed, and shows up as a failed job.
    if sent == 0
        && let Some(first) = failed.first()
    {
        bail!(
            "ingen av {} purringer ble sendt. Faktura {}: {}",
            failed.len(),
            first["invoice_no"],
            first["error"].as_str().unwrap_or_default()
        );
    }
    Ok(json!({ "sent": sent, "waiting": waiting.len(), "failed": failed }))
}

async fn take_step(
    pool: &PgPool,
    company_id: Uuid,
    policy: &ReminderPolicy,
    item: &DueReminder,
    mail: &SendMail,
    today: NaiveDate,
) -> Result<()> {
    let reminder_id = match item.resend {
        Some(id) => id,
        None => {
            let fee_ore = if item.step == Step::Demand {
                crate::ensure_account(pool, company_id, "3950", "Annen driftsrelatert inntekt")
                    .await?;
                max_fee_ore(pool, today).await?
            } else {
                0
            };
            let draft = ReminderDraft {
                step: item.step.as_str().into(),
                sent_date: Some(today),
                grace_date: today + Days::new(STEP_INTERVAL_DAYS as u64),
                fee_ore,
                with_interest: false,
                naeringsdrivende: false,
                fee_account: "3950".into(),
                interest_account: "8050".into(),
                policy_id: policy.id,
            };
            create_reminder(pool, company_id, item.invoice_id, &draft, PERFORMED_BY)
                .await?
                .reminder_id
                .context("the reminder got no id")?
        }
    };
    let payload =
        crate::reminder_email_payload(pool, company_id, item.invoice_id, reminder_id, None).await?;
    mail(reminder_id, company_id, payload, PERFORMED_BY.into()).await
}

/// Takes one invoice out of the automation, or puts it back.
pub async fn set_paused(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    paused: bool,
    note: Option<&str>,
    created_by: &str,
) -> Result<()> {
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    ensure!(
        !paused || note.is_some(),
        "skriv hvorfor fakturaen skal unntas"
    );
    let inserted = sqlx::query(
        "insert into reminder_pause (id, invoice_id, paused, note, created_by)
         select $1, i.id, $4, $5, $6 from invoice i
         where i.id = $2 and i.company_id = $3 and i.credits_invoice_id is null",
    )
    .bind(Uuid::now_v7())
    .bind(invoice_id)
    .bind(company_id)
    .bind(paused)
    .bind(note)
    .bind(created_by)
    .execute(pool)
    .await?
    .rows_affected();
    ensure!(inserted == 1, "no such invoice (or it is a kreditnota)");
    Ok(())
}

/// Whether the company's automation is on, and the reason this invoice is
/// taken out of it, if it is.
pub async fn invoice_status(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
) -> Result<(bool, Option<String>)> {
    let row = sqlx::query(
        "select coalesce((select active from reminder_policy where company_id = $1
                          order by created_at desc, id desc limit 1), false) as active,
                (select case when paused then note end from reminder_pause
                 where invoice_id = $2
                 order by created_at desc, id desc limit 1) as pause_note",
    )
    .bind(company_id)
    .bind(invoice_id)
    .fetch_one(pool)
    .await?;
    Ok((row.get("active"), row.get("pause_note")))
}
