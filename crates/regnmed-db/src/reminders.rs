//! Payment follow-up: overdue fakturaer (always computed from open
//! items, never stored state) and dunning steps — the rules are
//! applied purely in `regnmed-core::reminders`, the rates come from the
//! rate register, and any fee/interest claimed is posted in the same
//! transaction that records the step (docs/purring.md).

use std::collections::HashMap;

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use regnmed_core::rates::value_on;
use regnmed_core::reminders::{
    InterestCalculation, PreviousStep, ReminderDocument, ReminderError, Step, build_claim_voucher,
    interest_on_parts, render_document, validate_step,
};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::invoice::INVOICE_STATUS_CTE;
use crate::ledger::post_voucher_in;
use crate::rates::load_rates;
use crate::subledger::ensure_standard_account;

#[derive(Debug)]
pub struct OverdueInvoice {
    pub invoice_id: Uuid,
    pub invoice_no: i64,
    pub party_no: String,
    pub party_name: String,
    pub due_date: NaiveDate,
    pub days_overdue: i64,
    /// Aldersfordeling: "1-14", "15-30" eller "30+".
    pub bucket: &'static str,
    pub remaining_ore: i64,
    pub last_steg: Option<String>,
    pub last_sent: Option<NaiveDate>,
}

/// Open, overdue fakturaer as of `per_date`, with an age bucket and the
/// last dunning step. Credit notes never count as overdue.
pub async fn overdue_invoices(
    pool: &PgPool,
    company_id: Uuid,
    per_date: NaiveDate,
) -> Result<Vec<OverdueInvoice>> {
    let rows = sqlx::query(
        "select i.id, i.invoice_no, p.party_no, p.name as party_name, i.due_date,
                e.amount_ore
                - coalesce((select sum(m.amount_ore) from reskontro_match m
                            where m.entry_a = e.id), 0)::bigint
                + coalesce((select sum(m.amount_ore) from reskontro_match m
                            where m.entry_b = e.id), 0)::bigint as remaining_ore,
                r.steg as last_steg, r.sent_date as last_sent
         from invoice i
         join party p on p.id = i.party_id
         join entry e on e.id = i.receivable_entry_id
         left join lateral (
             select steg, sent_date from invoice_reminder
             where invoice_id = i.id and steg <> 'rentekrav'
             order by created_at desc limit 1
         ) r on true
         where i.company_id = $1 and i.credits_invoice_id is null and i.due_date < $2
         order by i.due_date, i.invoice_no",
    )
    .bind(company_id)
    .bind(per_date)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .filter(|r| r.get::<i64, _>("remaining_ore") > 0)
        .map(|r| {
            let due_date: NaiveDate = r.get("due_date");
            let days_overdue = (per_date - due_date).num_days();
            OverdueInvoice {
                invoice_id: r.get("id"),
                invoice_no: r.get("invoice_no"),
                party_no: r.get("party_no"),
                party_name: r.get("party_name"),
                due_date,
                days_overdue,
                bucket: match days_overdue {
                    ..=14 => "1-14",
                    15..=30 => "15-30",
                    _ => "30+",
                },
                remaining_ore: r.get("remaining_ore"),
                last_steg: r.get("last_steg"),
                last_sent: r.get("last_sent"),
            }
        })
        .collect())
}

/// Money received after the due date, per invoice and day: for one invoice,
/// or all of the company's. A credit note or a loss is not a payment.
async fn late_payments(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Option<Uuid>,
) -> Result<Vec<(Uuid, i64, NaiveDate)>> {
    Ok(sqlx::query_as(
        "select i.id, sum(m.amount_ore)::bigint, v.voucher_date
         from invoice i
         join reskontro_match m on m.entry_a = i.receivable_entry_id
         join entry e on e.id = m.entry_b
         join voucher v on v.id = e.voucher_id
         where i.company_id = $1 and ($2::uuid is null or i.id = $2)
           and v.voucher_date > i.due_date
           and exists (select 1 from entry x join account a on a.id = x.account_id
                       where x.voucher_id = v.id and x.amount_ore > 0
                         and (a.number like '19%' or a.number = '1570'))
         group by i.id, v.voucher_date order by i.id, v.voucher_date",
    )
    .bind(company_id)
    .bind(invoice_id)
    .fetch_all(pool)
    .await?)
}

/// A paid invoice with late-payment interest nobody has claimed yet.
#[derive(Debug)]
pub struct PaidLateInvoice {
    pub invoice_id: Uuid,
    pub invoice_no: i64,
    pub party_no: String,
    pub party_name: String,
    pub due_date: NaiveDate,
    /// The day of the last late payment.
    pub paid_date: NaiveDate,
    /// What a claim made now would come to, without earlier steps' claims.
    /// None when the rate register has no rate for the days.
    pub interest_ore: Option<i64>,
}

/// Invoices paid after they were due, where interest is still unclaimed,
/// the largest first. Computed like the claim itself (`prepare`), so the
/// list never promises an amount the claim would not give.
pub async fn paid_late_invoices(pool: &PgPool, company_id: Uuid) -> Result<Vec<PaidLateInvoice>> {
    let mut payments: HashMap<Uuid, Vec<(i64, NaiveDate)>> = HashMap::new();
    for (invoice, amount, paid) in late_payments(pool, company_id, None).await? {
        payments.entry(invoice).or_default().push((amount, paid));
    }
    let ids: Vec<Uuid> = payments.keys().copied().collect();
    let rates = load_rates(pool).await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{INVOICE_STATUS_CTE}
         select inv.id, invoice_no, party_no, party_name, due_date,
                (select max(r.sent_date) from invoice_reminder r
                 where r.invoice_id = inv.id and r.rente_ore > 0) as interest_to
         from inv where status = 'paid' and remaining_ore = 0 and inv.id = any($4)"
    )))
    .bind(company_id)
    .bind(None::<String>)
    .bind(None::<String>)
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let mut late = Vec::new();
    for r in rows {
        let invoice_id: Uuid = r.get("id");
        let due_date: NaiveDate = r.get("due_date");
        let parts = &payments[&invoice_id];
        let from = r.get::<Option<_>, _>("interest_to").unwrap_or(due_date);
        let interest_ore = match interest_on_parts(parts, from, &rates) {
            Ok(interest) => Some(interest.sum_ore),
            // One old invoice must not take the whole list down.
            Err(ReminderError::MissingInterestRate { .. }) => None,
            Err(e) => return Err(e.into()),
        };
        if interest_ore == Some(0) {
            continue;
        }
        late.push(PaidLateInvoice {
            invoice_id,
            invoice_no: r.get("invoice_no"),
            party_no: r.get("party_no"),
            party_name: r.get("party_name"),
            due_date,
            paid_date: parts.last().map_or(due_date, |(_, paid)| *paid),
            interest_ore,
        });
    }
    late.sort_by_key(|i| (std::cmp::Reverse(i.interest_ore), i.invoice_no));
    Ok(late)
}

#[derive(Debug)]
pub struct ReminderDraft {
    pub step: String,
    /// None → dagens dato (current_date i databasen).
    pub sent_date: Option<NaiveDate>,
    pub grace_date: NaiveDate,
    pub fee_ore: i64,
    /// Claim accrued late-payment interest on top of the principal.
    pub with_interest: bool,
    /// The debtor is næringsdrivende: the fee ceiling is the
    /// standardkompensasjon (forsinkelsesrenteloven §3a), not
    /// purregebyr_maks.
    pub naeringsdrivende: bool,
    pub fee_account: String,
    pub interest_account: String,
    /// The automation policy this step is taken under (#68); None for a
    /// human's.
    pub policy_id: Option<Uuid>,
}

#[derive(Debug)]
pub struct ReminderResult {
    pub reminder_id: Option<Uuid>,
    pub step: String,
    pub sent_date: NaiveDate,
    pub grace_date: NaiveDate,
    pub remaining_ore: i64,
    pub fee_ore: i64,
    pub max_fee_ore: i64,
    pub interest_ore: i64,
    /// Fees and interest from earlier steps, not paid yet.
    pub earlier_claims_ore: i64,
    pub total_ore: i64,
    pub kid: String,
    pub document: String,
    pub voucher: Option<(i32, i64)>,
}

struct InvoiceFacts {
    invoice_no: i64,
    invoice_date: NaiveDate,
    due_date: NaiveDate,
    kid: String,
    /// Whether the KID may be shown at all (#104).
    kid_agreement: bool,
    /// The invoice's language (#92); its reminders follow it.
    language: regnmed_core::language::Language,
    party_no: String,
    party_name: String,
    company_name: String,
    orgnumber: String,
    journal_code: String,
    receivable_account: String,
    remaining_ore: i64,
    /// Money received after the due date, per day. A credit note or a loss
    /// is not a payment and bears no interest.
    late_payments: Vec<(i64, NaiveDate)>,
    history: Vec<PreviousStep>,
    /// The last day an earlier step already claimed interest for.
    interest_claimed_to: Option<NaiveDate>,
    earlier_claims_ore: i64,
}

async fn invoice_facts(pool: &PgPool, company_id: Uuid, invoice_id: Uuid) -> Result<InvoiceFacts> {
    let row = sqlx::query(
        "select i.invoice_no, i.invoice_date, i.due_date, i.kid, i.language,
                p.party_no, p.name as party_name,
                c.name as company_name, c.orgnr, c.kid_avtale,
                j.code as journal_code,
                (select a.number from entry x join account a on a.id = x.account_id
                 where x.id = i.receivable_entry_id) as receivable_account,
                e.amount_ore
                - coalesce((select sum(m.amount_ore) from reskontro_match m
                            where m.entry_a = e.id), 0)::bigint
                + coalesce((select sum(m.amount_ore) from reskontro_match m
                            where m.entry_b = e.id), 0)::bigint as remaining_ore
         from invoice i
         join party p on p.id = i.party_id
         join company c on c.id = i.company_id
         join entry e on e.id = i.receivable_entry_id
         join voucher v on v.id = i.voucher_id
         join journal j on j.id = v.journal_id
         where i.id = $1 and i.company_id = $2 and i.credits_invoice_id is null",
    )
    .bind(invoice_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("no such invoice (or it is a kreditnota)")?;

    let reminder_rows = sqlx::query(
        "select steg, gebyr_ore from invoice_reminder where invoice_id = $1 order by created_at",
    )
    .bind(invoice_id)
    .fetch_all(pool)
    .await?;
    let history = reminder_rows
        .iter()
        .map(|r| {
            let step = r.get::<String, _>("steg");
            Ok(PreviousStep {
                step: Step::parse(&step).with_context(|| format!("ukjent steg {step}"))?,
                fee_ore: r.get("gebyr_ore"),
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let late_payments = late_payments(pool, company_id, Some(invoice_id))
        .await?
        .into_iter()
        .map(|(_, amount, paid)| (amount, paid))
        .collect();

    let earlier = sqlx::query(
        "select max(r.sent_date) filter (where r.rente_ore > 0) as interest_to,
                coalesce(sum(e.amount_ore
                    - coalesce((select sum(m.amount_ore) from reskontro_match m
                                where m.entry_a = e.id), 0)
                    + coalesce((select sum(m.amount_ore) from reskontro_match m
                                where m.entry_b = e.id), 0)), 0)::bigint as open_ore
         from invoice_reminder r
         join entry e on e.voucher_id = r.voucher_id and e.party_id is not null
         where r.invoice_id = $1",
    )
    .bind(invoice_id)
    .fetch_one(pool)
    .await?;

    Ok(InvoiceFacts {
        language: regnmed_core::language::Language::parse(row.get("language"))
            .context("invoice has an unknown language")?,
        invoice_no: row.get("invoice_no"),
        invoice_date: row.get("invoice_date"),
        due_date: row.get("due_date"),
        kid: row.get("kid"),
        kid_agreement: row.get("kid_avtale"),
        party_no: row.get("party_no"),
        party_name: row.get("party_name"),
        company_name: row.get("company_name"),
        orgnumber: row.get("orgnr"),
        journal_code: row.get("journal_code"),
        receivable_account: row.get("receivable_account"),
        remaining_ore: row.get("remaining_ore"),
        late_payments,
        history,
        interest_claimed_to: earlier.get("interest_to"),
        earlier_claims_ore: earlier.get("open_ore"),
    })
}

struct PreparedReminder {
    facts: InvoiceFacts,
    step: Step,
    sent_date: NaiveDate,
    max_fee_ore: i64,
    interest: InterestCalculation,
    document: String,
}

/// The shared path for preview and recording: facts, rates, rule check
/// and rendering — without writing anything.
async fn prepare(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    draft: &ReminderDraft,
) -> Result<PreparedReminder> {
    let step = Step::parse(&draft.step).with_context(|| {
        format!(
            "ukjent steg {} (paminnelse|purring|inkassovarsel|rentekrav)",
            draft.step
        )
    })?;
    let facts = invoice_facts(pool, company_id, invoice_id).await?;
    let claim = step == Step::InterestClaim;
    if claim {
        ensure!(
            facts.remaining_ore == 0,
            "fakturaen er ikke betalt ennå. Send en purring med forsinkelsesrente i stedet"
        );
        ensure!(
            !facts.late_payments.is_empty(),
            "fakturaen ble ikke betalt etter forfall, så det er ingen forsinkelsesrente å kreve"
        );
    } else {
        ensure!(
            facts.remaining_ore > 0,
            "fakturaen er gjort opp — ingenting å purre"
        );
    }

    let sent_date = match draft.sent_date {
        Some(d) => d,
        None => {
            sqlx::query_scalar("select current_date")
                .fetch_one(pool)
                .await?
        }
    };
    let rates = load_rates(pool).await?;
    let fee_domain = if draft.naeringsdrivende {
        "standardkompensasjon"
    } else {
        "purregebyr_maks"
    };
    let max_fee_ore = value_on(&rates, fee_domain, sent_date).unwrap_or(0);

    let interest = if draft.with_interest || claim {
        // An earlier step has already booked the interest up to its date.
        let from = facts.interest_claimed_to.unwrap_or(facts.due_date);
        let mut parts: Vec<_> = facts
            .late_payments
            .iter()
            .map(|(amount, paid)| (*amount, sent_date.min(*paid)))
            .collect();
        if facts.remaining_ore > 0 {
            parts.push((facts.remaining_ore, sent_date));
        }
        interest_on_parts(&parts, from, &rates)?
    } else {
        InterestCalculation {
            periods: vec![],
            sum_ore: 0,
        }
    };
    ensure!(
        !claim || interest.sum_ore + facts.earlier_claims_ore > 0,
        "forsinkelsesrenten er allerede krevd og betalt"
    );
    validate_step(
        step,
        sent_date,
        draft.grace_date,
        facts.due_date,
        draft.fee_ore,
        max_fee_ore,
        &facts.history,
    )?;

    let document = render_document(&ReminderDocument {
        step,
        company: facts.company_name.clone(),
        orgnumber: facts.orgnumber.clone(),
        customer_name: facts.party_name.clone(),
        customer_no: facts.party_no.clone(),
        invoice_no: facts.invoice_no,
        invoice_date: facts.invoice_date,
        due_date: facts.due_date,
        sent_date,
        grace_date: draft.grace_date,
        remaining_amount_ore: facts.remaining_ore,
        earlier_claims_ore: facts.earlier_claims_ore,
        interest: interest.clone(),
        fee_ore: draft.fee_ore,
        kid: facts.kid_agreement.then(|| facts.kid.clone()),
        language: facts.language,
    });
    Ok(PreparedReminder {
        facts,
        step,
        sent_date,
        max_fee_ore,
        interest,
        document,
    })
}

fn result_of(p: &PreparedReminder, draft: &ReminderDraft) -> ReminderResult {
    ReminderResult {
        reminder_id: None,
        step: p.step.as_str().to_string(),
        sent_date: p.sent_date,
        grace_date: draft.grace_date,
        remaining_ore: p.facts.remaining_ore,
        fee_ore: draft.fee_ore,
        max_fee_ore: p.max_fee_ore,
        interest_ore: p.interest.sum_ore,
        earlier_claims_ore: p.facts.earlier_claims_ore,
        total_ore: p.facts.remaining_ore
            + p.facts.earlier_claims_ore
            + draft.fee_ore
            + p.interest.sum_ore,
        kid: p.facts.kid.clone(),
        document: p.document.clone(),
        voucher: None,
    }
}

/// Preview: computes the fee ceiling, interest and document without writing.
pub async fn preview_reminder(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    draft: &ReminderDraft,
) -> Result<ReminderResult> {
    let prepared = prepare(pool, company_id, invoice_id, draft).await?;
    Ok(result_of(&prepared, draft))
}

/// Records the step: one transaction that posts fee/interest (when
/// claimed) and inserts the reminder row — if posting fails there is no
/// step at all, the same pattern as the bilagsinnboks.
pub async fn create_reminder(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    draft: &ReminderDraft,
    created_by: &str,
) -> Result<ReminderResult> {
    let prepared = prepare(pool, company_id, invoice_id, draft).await?;
    let krav_ore = draft.fee_ore + prepared.interest.sum_ore;

    let mut tx = pool.begin().await?;
    // One step at a time per invoice: the rules were checked against the
    // history `prepare` read, so a step recorded since then (a double click,
    // or a person and the daily run at once) must not get a twin with a fee.
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('invoice_reminder:' || $1, 0))")
        .bind(invoice_id.to_string())
        .execute(&mut *tx)
        .await?;
    let steps: i64 =
        sqlx::query_scalar("select count(*) from invoice_reminder where invoice_id = $1")
            .bind(invoice_id)
            .fetch_one(&mut *tx)
            .await?;
    ensure!(
        steps as usize == prepared.facts.history.len(),
        "det er nettopp registrert en purring på fakturaen. Se historikken før du sender en ny"
    );
    let posted = if krav_ore > 0 {
        for (account, claimed) in [
            (&draft.fee_account, draft.fee_ore),
            (&draft.interest_account, prepared.interest.sum_ore),
        ] {
            if claimed > 0 {
                ensure_standard_account(&mut tx, company_id, account).await?;
            }
        }
        let voucher = build_claim_voucher(
            &prepared.facts.journal_code,
            prepared.sent_date,
            prepared.step,
            prepared.facts.invoice_no,
            &prepared.facts.party_no,
            &prepared.facts.receivable_account,
            &draft.fee_account,
            draft.fee_ore,
            &draft.interest_account,
            prepared.interest.sum_ore,
        )?;
        Some(post_voucher_in(&mut tx, company_id, &voucher, created_by).await?)
    } else {
        None
    };

    let reminder_id = Uuid::now_v7();
    sqlx::query(
        "insert into invoice_reminder (id, invoice_id, steg, sent_date, frist_date,
                                       remaining_ore, gebyr_ore, rente_ore, voucher_id,
                                       document, created_by, policy_id)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(reminder_id)
    .bind(invoice_id)
    .bind(prepared.step.as_str())
    .bind(prepared.sent_date)
    .bind(draft.grace_date)
    .bind(prepared.facts.remaining_ore)
    .bind(draft.fee_ore)
    .bind(prepared.interest.sum_ore)
    .bind(posted.as_ref().map(|p| p.id))
    .bind(&prepared.document)
    .bind(created_by)
    .bind(draft.policy_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut result = result_of(&prepared, draft);
    result.reminder_id = Some(reminder_id);
    result.voucher = posted.map(|p| (p.fiscal_year, p.voucher_number));
    Ok(result)
}

#[derive(Debug)]
pub struct ReminderRow {
    pub reminder_id: Uuid,
    pub step: String,
    pub sent_date: NaiveDate,
    pub grace_date: NaiveDate,
    pub remaining_ore: i64,
    pub fee_ore: i64,
    pub interest_ore: i64,
    pub voucher: Option<(i32, i64)>,
    pub created_by: String,
}

/// The dunning history for an invoice, oldest first (insert-only — this is
/// hele hendelsesloggen).
pub async fn list_reminders(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
) -> Result<Vec<ReminderRow>> {
    let rows = sqlx::query(
        "select r.id, r.steg, r.sent_date, r.frist_date, r.remaining_ore,
                r.gebyr_ore, r.rente_ore, r.created_by,
                v.fiscal_year, v.voucher_number
         from invoice_reminder r
         join invoice i on i.id = r.invoice_id
         left join voucher v on v.id = r.voucher_id
         where r.invoice_id = $1 and i.company_id = $2
         order by r.created_at",
    )
    .bind(invoice_id)
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| ReminderRow {
            reminder_id: r.get("id"),
            step: r.get("steg"),
            sent_date: r.get("sent_date"),
            grace_date: r.get("frist_date"),
            remaining_ore: r.get("remaining_ore"),
            fee_ore: r.get("gebyr_ore"),
            interest_ore: r.get("rente_ore"),
            voucher: r
                .get::<Option<i32>, _>("fiscal_year")
                .zip(r.get::<Option<i64>, _>("voucher_number")),
            created_by: r.get("created_by"),
        })
        .collect())
}

/// Det lagrede dokumentet for ett skritt — bevis, gjenutstedbart for alltid.
pub async fn reminder_document(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    reminder_id: Uuid,
) -> Result<String> {
    let doc: Option<String> = sqlx::query_scalar(
        "select r.document from invoice_reminder r
         join invoice i on i.id = r.invoice_id
         where r.id = $1 and r.invoice_id = $2 and i.company_id = $3",
    )
    .bind(reminder_id)
    .bind(invoice_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    match doc {
        Some(d) => Ok(d),
        None => bail!("no such reminder"),
    }
}
