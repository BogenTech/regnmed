//! Payment follow-up, pure side: late-payment interest, dunning rules
//! and deterministic document rendering (docs/purring.md).
//!
//! All regelverk is pulled as data from the satsregister
//! ([`crate::rates`]) — this module knows *how* the rules are applied
//! (forsinkelsesrenteloven, inkassoforskriften, inkassoloven §9), never
//! which numbers are in force. Interest is computed in integer øre, and
//! the document renders deterministically so an archived claim can be
//! reproduced byte for byte.

use std::fmt;

use chrono::NaiveDate;

use crate::language::Language;
use crate::rates::{RatePeriod, value_on};
use crate::voucher::{EntryDraft, VoucherDraft};
use crate::{LedgerError, Ore};

/// The dunning ladder. The steps are one-way: a claim can never go back to a
/// milder step, and inkasso itself is outside regnmed (it requires a
/// licence).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// Interest on an invoice that was paid late. Not a step on the ladder:
    /// it sorts below them all, so it never holds a real step back.
    InterestClaim,
    Reminder,
    Demand,
    CollectionNotice,
}

impl Step {
    pub fn as_str(self) -> &'static str {
        match self {
            Step::InterestClaim => "rentekrav",
            Step::Reminder => "paminnelse",
            Step::Demand => "purring",
            Step::CollectionNotice => "inkassovarsel",
        }
    }

    pub fn parse(s: &str) -> Option<Step> {
        match s {
            "rentekrav" => Some(Step::InterestClaim),
            "paminnelse" => Some(Step::Reminder),
            "purring" => Some(Step::Demand),
            "inkassovarsel" => Some(Step::CollectionNotice),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Step::InterestClaim => "Krav om forsinkelsesrente",
            Step::Reminder => "Betalingspåminnelse",
            Step::Demand => "Purring",
            Step::CollectionNotice => "Inkassovarsel",
        }
    }

    /// The title on the customer's document, in its language (#92).
    /// [`Step::title`] stays the bokmål one: it is also the posted
    /// voucher's text, which is ours and not the customer's.
    pub fn title_in(self, language: Language) -> &'static str {
        match language {
            Language::Nb => self.title(),
            Language::En => match self {
                Step::InterestClaim => "Late payment interest claim",
                Step::Reminder => "Payment reminder",
                Step::Demand => "Payment demand",
                Step::CollectionNotice => "Debt collection notice",
            },
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReminderError {
    /// The send date is not after the due date — the claim is not yet due.
    NotDue {
        due_date: NaiveDate,
    },
    /// No late-payment interest rate covers this day (before the earliest
    /// verified period) — we never guess a rate.
    MissingInterestRate {
        date: NaiveDate,
    },
    /// The dunning ladder is one-way.
    StepBackwards {
        last: Step,
        attempted: Step,
    },
    /// A payment reminder carries no fee; with one it is a demand.
    FeeOnReminder,
    /// Inkassoforskriften §1-2: no fee earlier than 14 days after the due date.
    FeeTooEarly {
        earliest: NaiveDate,
    },
    FeeAboveMax {
        max_ore: i64,
    },
    /// At most two fee-bearing steps per claim (inkassoforskriften §1-2).
    TooManyFees,
    NegativeAmount,
    DeadlineBeforeSendDate,
    /// Inkassoloven §9: a payment deadline of at least 14 days.
    GraceTooShort {
        at_least: NaiveDate,
    },
    InterestOverflow,
}

impl fmt::Display for ReminderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReminderError::NotDue { due_date } => {
                write!(f, "fakturaen forfaller {due_date} og er ikke forfalt")
            }
            ReminderError::MissingInterestRate { date } => {
                write!(f, "ingen forsinkelsesrentesats dekker {date}")
            }
            ReminderError::StepBackwards { last, attempted } => write!(
                f,
                "purretrappen er enveis: {} er allerede sendt, kan ikke sende {}",
                last.title(),
                attempted.title()
            ),
            ReminderError::FeeOnReminder => {
                write!(f, "bare purring og inkassovarsel kan ha gebyr")
            }
            ReminderError::FeeTooEarly { earliest } => write!(
                f,
                "purregebyr tidligst 14 dager etter forfall, dvs. {earliest} (inkassoforskriften §1-2)"
            ),
            ReminderError::FeeAboveMax { max_ore } => {
                write!(f, "gebyret overstiger maksimalsatsen {} kr", Ore(*max_ore))
            }
            ReminderError::TooManyFees => write!(
                f,
                "maksimalt to gebyrbelagte purringer/varsler per krav (inkassoforskriften §1-2)"
            ),
            ReminderError::NegativeAmount => write!(f, "beløp kan ikke være negative"),
            ReminderError::DeadlineBeforeSendDate => {
                write!(f, "betalingsfristen må være etter sendedatoen")
            }
            ReminderError::GraceTooShort { at_least } => write!(
                f,
                "et inkassovarsel krever minst 14 dagers betalingsfrist, tidligst {at_least} (inkassoloven §9)"
            ),
            ReminderError::InterestOverflow => write!(f, "rentebeløpet gikk over i64"),
        }
    }
}

impl std::error::Error for ReminderError {}

/// One rate period of the interest run, as shown in the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterestPeriod {
    /// What the interest runs on.
    pub principal_ore: i64,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub rate_bp: i64,
    pub days: i64,
    pub interest_ore: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterestCalculation {
    pub periods: Vec<InterestPeriod>,
    pub sum_ore: i64,
}

/// `amount × rate × days / (10000 × 365)`, rounded half away from zero.
fn interest_for_segment(amount_ore: i64, rate_bp: i64, days: i64) -> Option<i64> {
    let numerator = i128::from(amount_ore) * i128::from(rate_bp) * i128::from(days);
    let denominator: i128 = 10_000 * 365;
    let rounded = (2 * numerator.abs() + denominator) / (2 * denominator);
    i64::try_from(rounded * numerator.signum()).ok()
}

/// Late-payment interest under forsinkelsesrenteloven §2: interest runs
/// from the day after the due date through `to`, at whichever rate was in force on
/// each single day (actual days / 365). Every rate period is rounded on
/// its own, so the spesifikasjon in the document sums exactly to the
/// total.
pub fn late_payment_interest(
    amount_ore: i64,
    due_date: NaiveDate,
    to: NaiveDate,
    rates: &[RatePeriod],
) -> Result<InterestCalculation, ReminderError> {
    if amount_ore < 0 {
        return Err(ReminderError::NegativeAmount);
    }
    let mut periods = Vec::new();
    let mut sum: i64 = 0;
    let mut day = due_date.succ_opt().expect("date in range");
    while day <= to {
        let rate = value_on(rates, "forsinkelsesrente", day)
            .ok_or(ReminderError::MissingInterestRate { date: day })?;
        let next_change = rates
            .iter()
            .filter(|s| s.domain == "forsinkelsesrente" && s.valid_from > day)
            .map(|s| s.valid_from)
            .min();
        let end = match next_change {
            Some(change) if change <= to => change.pred_opt().expect("date in range"),
            _ => to,
        };
        let days = (end - day).num_days() + 1;
        let interest =
            interest_for_segment(amount_ore, rate, days).ok_or(ReminderError::InterestOverflow)?;
        sum = sum
            .checked_add(interest)
            .ok_or(ReminderError::InterestOverflow)?;
        periods.push(InterestPeriod {
            principal_ore: amount_ore,
            from: day,
            to: end,
            rate_bp: rate,
            days,
            interest_ore: interest,
        });
        day = end.succ_opt().expect("date in range");
    }
    Ok(InterestCalculation {
        periods,
        sum_ore: sum,
    })
}

/// Interest on an invoice settled in parts: every `(amount, until)` bears
/// interest from the day after `from` to its own day, a payment to the day
/// it came and the rest to the day of the claim.
pub fn interest_on_parts(
    parts: &[(i64, NaiveDate)],
    from: NaiveDate,
    rates: &[RatePeriod],
) -> Result<InterestCalculation, ReminderError> {
    let mut all = InterestCalculation {
        periods: vec![],
        sum_ore: 0,
    };
    for (amount_ore, until) in parts {
        let part = late_payment_interest(*amount_ore, from, *until, rates)?;
        all.sum_ore = all
            .sum_ore
            .checked_add(part.sum_ore)
            .ok_or(ReminderError::InterestOverflow)?;
        all.periods.extend(part.periods);
    }
    Ok(all)
}

/// A previously sent step, in the shape the rule checks need.
#[derive(Debug, Clone, Copy)]
pub struct PreviousStep {
    pub step: Step,
    pub fee_ore: i64,
}

/// The machine's next move on an overdue invoice (#75) — the cadence
/// the automatic follow-up walks. A SUGGESTION shape like everything
/// else in this module: `valider_steg` still judges the actual step.
#[derive(Debug, PartialEq, Eq)]
pub struct NextStep {
    pub step: Step,
    /// Charge the fee the rate register allows on the send date.
    pub with_fee: bool,
    /// Add late-payment interest to the claim.
    pub with_interest: bool,
    /// Payment deadline, days from the send date.
    pub grace_days: i64,
}

/// Days past the due date before the first (free) reminder — a bank
/// transfer needs a few days to land before we nag.
pub const REMINDER_AFTER_DAYS: i64 = 3;
/// Days between steps — matches the deadline each step gives the debtor.
pub const STEP_INTERVAL_DAYS: i64 = 14;

/// What the automatic follow-up should do today, or None when nothing
/// is due: the ladder is reminder (free) → demand (fee) → collection
/// notice (interest, 14-day deadline as the law requires) → stop.
/// Debt collection itself needs a licence (docs/purring.md), so
/// after the inkassovarsel the machine's job is blocking, not nagging.
pub fn next_step(
    last: Option<(Step, NaiveDate)>,
    due_date: NaiveDate,
    today: NaiveDate,
) -> Option<NextStep> {
    match last {
        None if today >= due_date + chrono::Days::new(REMINDER_AFTER_DAYS as u64) => {
            Some(NextStep {
                step: Step::Reminder,
                with_fee: false,
                with_interest: false,
                grace_days: STEP_INTERVAL_DAYS,
            })
        }
        Some((Step::Reminder, sent))
            if today >= sent + chrono::Days::new(STEP_INTERVAL_DAYS as u64) =>
        {
            Some(NextStep {
                step: Step::Demand,
                with_fee: true,
                with_interest: false,
                grace_days: STEP_INTERVAL_DAYS,
            })
        }
        Some((Step::Demand, sent))
            if today >= sent + chrono::Days::new(STEP_INTERVAL_DAYS as u64) =>
        {
            Some(NextStep {
                step: Step::CollectionNotice,
                with_fee: false,
                with_interest: true,
                grace_days: STEP_INTERVAL_DAYS,
            })
        }
        _ => None,
    }
}

/// When a company's own automation takes each step (#68): days after the
/// due date, `None` for a step it does not use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cadence {
    pub reminder: Option<i32>,
    pub demand: Option<i32>,
    pub collection_notice: Option<i32>,
}

impl Cadence {
    fn steps(&self) -> impl Iterator<Item = (Step, i32)> {
        [
            (Step::Reminder, self.reminder),
            (Step::Demand, self.demand),
            (Step::CollectionNotice, self.collection_notice),
        ]
        .into_iter()
        .filter_map(|(step, days)| days.map(|d| (step, d)))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.reminder.is_none() && self.demand.is_none() {
            return Err("velg minst ett steg som skal sendes automatisk".into());
        }
        let mut previous = 0;
        for (step, days) in self.steps() {
            // The fee is what makes a demand wait (inkassoforskriften § 1-2).
            let earliest = if step == Step::Reminder { 1 } else { 14 };
            if !(earliest..=365).contains(&days) {
                return Err(format!(
                    "{} kan sendes fra {earliest} til 365 dager etter forfall",
                    step.title().to_lowercase()
                ));
            }
            if days <= previous {
                return Err("hvert steg må komme senere enn det forrige".into());
            }
            previous = days;
        }
        Ok(())
    }

    /// The step due today, if any. `last` is the last step and the deadline
    /// it gave: the next one always waits until that deadline has passed, so
    /// an invoice that was old when the automation was turned on climbs the
    /// ladder from the bottom, one deadline at a time.
    pub fn due_step(
        &self,
        last: Option<(Step, NaiveDate)>,
        due_date: NaiveDate,
        today: NaiveDate,
    ) -> Option<Step> {
        if last.is_some_and(|(_, deadline)| today <= deadline) {
            return None;
        }
        let (step, days) = self
            .steps()
            .find(|(step, _)| last.is_none_or(|(taken, _)| *step > taken))?;
        (today >= due_date + chrono::Days::new(days as u64)).then_some(step)
    }
}

/// The rule check before a new step is recorded. `max_fee_ore` is the
/// rate valid on the send date (purregebyr_maks or, for
/// næringsdrivende debtors, standardkompensasjon) — the caller does the
/// lookup, the rules are applied here.
pub fn validate_step(
    step: Step,
    sent_date: NaiveDate,
    grace_date: NaiveDate,
    due_date: NaiveDate,
    fee_ore: i64,
    max_fee_ore: i64,
    history: &[PreviousStep],
) -> Result<(), ReminderError> {
    if fee_ore < 0 {
        return Err(ReminderError::NegativeAmount);
    }
    if sent_date <= due_date {
        return Err(ReminderError::NotDue { due_date });
    }
    if let Some(last) = history.iter().map(|s| s.step).max()
        && step != Step::InterestClaim
        && step < last
    {
        return Err(ReminderError::StepBackwards {
            last,
            attempted: step,
        });
    }
    if grace_date <= sent_date {
        return Err(ReminderError::DeadlineBeforeSendDate);
    }
    if step == Step::CollectionNotice {
        let at_least = sent_date + chrono::Days::new(14);
        if grace_date < at_least {
            return Err(ReminderError::GraceTooShort { at_least });
        }
    }
    if fee_ore > 0 {
        if step <= Step::Reminder {
            return Err(ReminderError::FeeOnReminder);
        }
        let earliest = due_date + chrono::Days::new(14);
        if sent_date < earliest {
            return Err(ReminderError::FeeTooEarly { earliest });
        }
        if fee_ore > max_fee_ore {
            return Err(ReminderError::FeeAboveMax {
                max_ore: max_fee_ore,
            });
        }
        if history.iter().filter(|s| s.fee_ore > 0).count() >= 2 {
            return Err(ReminderError::TooManyFees);
        }
    }
    Ok(())
}

/// The text on a claim voucher's forsinkelsesrente line, which the
/// skattemelding reads to tell that interest apart (regnmed-db::tax_return_filing).
pub const INTEREST_LINE: &str = "Forsinkelsesrente";

/// The voucher when a fee and/or interest is claimed: debit the reskontro
/// receivable (with the customer — the claim becomes an open item on the
/// same reskontro as the faktura), credit the revenue accounts. Called
/// only when the sum is positive; a step with neither fee nor interest
/// posts nothing.
#[allow(clippy::too_many_arguments)]
pub fn build_claim_voucher(
    journal_code: &str,
    sent_date: NaiveDate,
    step: Step,
    invoice_no: i64,
    party_no: &str,
    receivable_account: &str,
    fee_account: &str,
    fee_ore: i64,
    interest_account: &str,
    interest_ore: i64,
) -> Result<VoucherDraft, LedgerError> {
    let mut entries = vec![EntryDraft {
        account_number: receivable_account.to_string(),
        amount: Ore(fee_ore + interest_ore),
        vat_code: None,
        description: None,
        party_no: Some(party_no.to_string()),
        department: None,
        project: None,
        currency: None,
    }];
    if fee_ore > 0 {
        entries.push(EntryDraft {
            account_number: fee_account.to_string(),
            amount: Ore(-fee_ore),
            vat_code: None,
            description: Some("Purregebyr".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }
    if interest_ore > 0 {
        entries.push(EntryDraft {
            account_number: interest_account.to_string(),
            amount: Ore(-interest_ore),
            vat_code: None,
            description: Some(INTEREST_LINE.into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }
    let draft = VoucherDraft {
        journal_code: journal_code.to_string(),
        voucher_date: sent_date,
        description: format!("{} faktura {}", step.title(), invoice_no),
        reverses: None,
        entries,
    };
    draft.validate()?;
    Ok(draft)
}

/// Everything the document needs, gathered by the persistence layer. No
/// clock and
/// ingen oppslag her — samme input gir samme bytes for alltid.
#[derive(Debug, Clone)]
pub struct ReminderDocument {
    pub step: Step,
    pub company: String,
    pub orgnumber: String,
    pub customer_name: String,
    pub customer_no: String,
    pub invoice_no: i64,
    pub invoice_date: NaiveDate,
    pub due_date: NaiveDate,
    pub sent_date: NaiveDate,
    pub grace_date: NaiveDate,
    pub remaining_amount_ore: i64,
    /// Fees and interest claimed by earlier steps and not paid yet.
    pub earlier_claims_ore: i64,
    /// The interest spesifikasjon when interest is claimed; empty otherwise.
    pub interest: InterestCalculation,
    pub fee_ore: i64,
    /// None when the seller has no KID/OCR agreement (#104).
    pub kid: Option<String>,
    /// The invoice's language (#92): a reminder speaks the language of
    /// the claim it follows up.
    pub language: Language,
}

fn percent(bp: i64, language: Language) -> String {
    let decimal = if language == Language::En { '.' } else { ',' };
    format!("{}{decimal}{:02} %", bp / 100, bp % 100)
}

/// Deterministic plain-text rendering of the claim, stored when the step
/// is recorded and reissuable forever (`?format=tekst`).
pub fn render_document(doc: &ReminderDocument) -> String {
    let lang = doc.language;
    let en = lang == Language::En;
    let pick = |nb: &'static str, english: &'static str| if en { english } else { nb };
    let cur = pick("kr", "NOK");
    let amount = |ore: i64| lang.amount(ore);
    let mut out = String::with_capacity(1024);
    let mut line = |s: &str| {
        out.push_str(s);
        out.push('\n');
    };
    let title = doc.step.title_in(lang).to_uppercase();
    line(&title);
    line(&"=".repeat(title.chars().count()));
    line("");
    line(&format!(
        "{}{} ({})",
        pick("Fra:    ", "From:   "),
        doc.company,
        doc.orgnumber
    ));
    line(&format!(
        "{}{} ({} {})",
        pick("Til:    ", "To:     "),
        doc.customer_name,
        pick("kunde", "customer"),
        doc.customer_no
    ));
    line(&format!(
        "{}{}",
        pick("Sendt:  ", "Sent:   "),
        doc.sent_date
    ));
    line("");
    let paid_late = doc.step == Step::InterestClaim;
    line(&if en {
        format!(
            "Invoice {} of {} fell due on {}{}.",
            doc.invoice_no,
            doc.invoice_date,
            doc.due_date,
            if paid_late { " and was paid late" } else { "" }
        )
    } else {
        format!(
            "Faktura {} av {} forfalt {}{}.",
            doc.invoice_no,
            doc.invoice_date,
            doc.due_date,
            if paid_late {
                " og ble betalt for sent"
            } else {
                ""
            }
        )
    });
    line("");
    let mut total = doc.remaining_amount_ore;
    if !paid_late {
        line(&format!(
            "{:<41}{:>12} {cur}",
            pick("Utestående beløp:", "Outstanding amount:"),
            amount(doc.remaining_amount_ore)
        ));
    }
    if doc.earlier_claims_ore > 0 {
        line(&format!(
            "{:<41}{:>12} {cur}",
            pick(
                "Tidligere krevd gebyr og rente:",
                "Fees and interest claimed earlier:"
            ),
            amount(doc.earlier_claims_ore)
        ));
        total += doc.earlier_claims_ore;
    }
    if doc.interest.sum_ore > 0 {
        line(pick(
            "Forsinkelsesrente (forsinkelsesrenteloven §2):",
            "Late payment interest (forsinkelsesrenteloven §2):",
        ));
        // Which amount the interest runs on is said when it is not simply
        // the outstanding amount above.
        let mut principal = doc.remaining_amount_ore;
        for p in &doc.interest.periods {
            if p.principal_ore != principal {
                principal = p.principal_ore;
                line(&format!(
                    "  {} {} {cur}:",
                    pick("Av", "On"),
                    amount(principal)
                ));
            }
            line(&format!(
                "  {} – {}  {:>8}  {:>3} {}  {:>10} {cur}",
                p.from,
                p.to,
                percent(p.rate_bp, lang),
                p.days,
                pick("dager", "days "),
                amount(p.interest_ore)
            ));
        }
        total += doc.interest.sum_ore;
    }
    if doc.fee_ore > 0 {
        line(&format!(
            "{:<41}{:>12} {cur}",
            pick(
                "Purregebyr (inkassoforskriften §1-2):",
                "Reminder fee (inkassoforskriften §1-2):"
            ),
            amount(doc.fee_ore)
        ));
        total += doc.fee_ore;
    }
    line("");
    line(&format!(
        "{:<41}{:>12} {cur}",
        pick("Å betale:", "Amount due:"),
        amount(total)
    ));
    line(&format!(
        "{}{}",
        pick("Betales innen:  ", "Pay by:         "),
        doc.grace_date
    ));
    if let Some(kid) = &doc.kid {
        line(&format!("KID:            {kid}"));
    }
    if doc.step == Step::CollectionNotice {
        line("");
        // The notice cites Norwegian law and is given as Norwegian law
        // words it: on an English document it is introduced, never
        // translated (#92).
        if en {
            line("Notice under the Norwegian Debt Collection Act");
            line("(inkassoloven §9). The binding text follows in Norwegian:");
            line("");
        }
        line("Dette er et inkassovarsel etter inkassoloven §9. Betales ikke");
        line("kravet innen fristen, kan det uten ytterligere varsel sendes");
        line("til inkasso. Videre inndriving skjer hos foretak med");
        line("inkassobevilling — regnmed utfører ikke inkasso.");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn the_ladder_walks_reminder_demand_collection_notice_then_stops() {
        let due_date = date(2026, 3, 1);
        // Too early: the transfer may be in flight.
        assert_eq!(next_step(None, due_date, date(2026, 3, 3)), None);
        // Day 3: the free reminder.
        let p = next_step(None, due_date, date(2026, 3, 4)).unwrap();
        assert_eq!(p.step, Step::Reminder);
        assert!(!p.with_fee && !p.with_interest);
        // 14 days after the reminder: a demand, now with a fee.
        let sent = date(2026, 3, 4);
        assert_eq!(
            next_step(Some((Step::Reminder, sent)), due_date, date(2026, 3, 17)),
            None,
            "not before the frist has run out"
        );
        let p = next_step(Some((Step::Reminder, sent)), due_date, date(2026, 3, 18)).unwrap();
        assert_eq!(p.step, Step::Demand);
        assert!(p.with_fee);
        // 14 more: collection notice with interest and the statutory deadline.
        let p = next_step(
            Some((Step::Demand, date(2026, 3, 18))),
            due_date,
            date(2026, 4, 1),
        )
        .unwrap();
        assert_eq!(p.step, Step::CollectionNotice);
        assert!(p.with_interest && !p.with_fee);
        assert_eq!(p.grace_days, 14);
        // After the inkassovarsel the machine stops nagging — no matter
        // how long it waits.
        assert_eq!(
            next_step(
                Some((Step::CollectionNotice, date(2026, 4, 1))),
                due_date,
                date(2026, 12, 31)
            ),
            None
        );
    }

    fn rates() -> Vec<RatePeriod> {
        [
            (date(2025, 1, 1), 1250),
            (date(2025, 7, 1), 1225),
            (date(2026, 1, 1), 1200),
        ]
        .into_iter()
        .map(|(valid_from, value)| RatePeriod {
            domain: "forsinkelsesrente".into(),
            valid_from,
            value,
        })
        .collect()
    }

    #[test]
    fn interest_is_segmented_across_a_rate_change_and_is_pinned() {
        // 10 000 kr, due 2025-06-15, claimed as of 2025-07-15: 15 days at
        // 12.50 % + 15 days at 12.25 %, actual days / 365.
        let calculation =
            late_payment_interest(1_000_000, date(2025, 6, 15), date(2025, 7, 15), &rates())
                .unwrap();
        assert_eq!(calculation.periods.len(), 2);
        assert_eq!(
            calculation.periods[0].from,
            date(2025, 6, 16),
            "fra dagen etter forfall"
        );
        assert_eq!(calculation.periods[0].to, date(2025, 6, 30));
        assert_eq!(calculation.periods[0].days, 15);
        assert_eq!(
            calculation.periods[0].interest_ore, 5137,
            "10000 × 12,5 % × 15/365"
        );
        assert_eq!(calculation.periods[1].from, date(2025, 7, 1));
        assert_eq!(calculation.periods[1].days, 15);
        assert_eq!(calculation.periods[1].interest_ore, 5034);
        assert_eq!(
            calculation.sum_ore, 10_171,
            "periodene summerer til totalen"
        );
    }

    #[test]
    fn a_companys_cadence_climbs_one_deadline_at_a_time() {
        let due = date(2026, 1, 31);
        let all = Cadence {
            reminder: Some(3),
            demand: Some(17),
            collection_notice: Some(31),
        };
        assert_eq!(all.due_step(None, due, date(2026, 2, 2)), None);
        assert_eq!(
            all.due_step(None, due, date(2026, 2, 3)),
            Some(Step::Reminder)
        );
        // Turned on long after the due date: still the mildest step first,
        // and the next one only when the deadline it gave has passed.
        let late = date(2026, 6, 1);
        assert_eq!(all.due_step(None, due, late), Some(Step::Reminder));
        let deadline = date(2026, 6, 15);
        let last = Some((Step::Reminder, deadline));
        assert_eq!(all.due_step(last, due, deadline), None);
        assert_eq!(
            all.due_step(last, due, date(2026, 6, 16)),
            Some(Step::Demand)
        );
        // Nothing after the inkassovarsel, and unused steps are skipped.
        let notice = Some((Step::CollectionNotice, deadline));
        assert_eq!(all.due_step(notice, due, date(2027, 1, 1)), None);
        let no_demand = Cadence {
            demand: None,
            ..all
        };
        assert_eq!(
            no_demand.due_step(last, due, date(2026, 6, 16)),
            Some(Step::CollectionNotice)
        );
    }

    #[test]
    fn no_interest_through_the_forfall_day_itself() {
        let calculation =
            late_payment_interest(1_000_000, date(2025, 6, 15), date(2025, 6, 15), &rates())
                .unwrap();
        assert_eq!(calculation.sum_ore, 0);
        assert!(calculation.periods.is_empty());
    }

    #[test]
    fn a_missing_rate_fails_loudly_never_guesses() {
        let err = late_payment_interest(1_000_000, date(2024, 12, 15), date(2025, 1, 15), &rates())
            .unwrap_err();
        assert_eq!(
            err,
            ReminderError::MissingInterestRate {
                date: date(2024, 12, 16)
            }
        );
    }

    #[test]
    fn a_negative_amount_is_rejected() {
        assert_eq!(
            late_payment_interest(-1, date(2025, 6, 15), date(2025, 7, 15), &rates()).unwrap_err(),
            ReminderError::NegativeAmount
        );
    }

    fn ok_steps(
        step: Step,
        sent: NaiveDate,
        deadline: NaiveDate,
        fee: i64,
        history: &[PreviousStep],
    ) -> Result<(), ReminderError> {
        validate_step(step, sent, deadline, date(2026, 1, 10), fee, 3800, history)
    }

    #[test]
    fn the_step_rules_enforce_the_statutory_requirements() {
        let none = &[][..];
        // A reminder the day after the due date, without a fee: fine.
        assert_eq!(
            ok_steps(
                Step::Reminder,
                date(2026, 1, 11),
                date(2026, 1, 25),
                0,
                none
            ),
            Ok(())
        );
        // Not yet due.
        assert!(matches!(
            ok_steps(Step::Demand, date(2026, 1, 10), date(2026, 1, 30), 0, none),
            Err(ReminderError::NotDue { .. })
        ));
        // A fee on a reminder is not a thing.
        assert_eq!(
            ok_steps(
                Step::Reminder,
                date(2026, 1, 25),
                date(2026, 2, 10),
                3500,
                none
            ),
            Err(ReminderError::FeeOnReminder)
        );
        // A fee before 14 days after the due date (inkassoforskriften §1-2).
        assert_eq!(
            ok_steps(
                Step::Demand,
                date(2026, 1, 20),
                date(2026, 2, 5),
                3500,
                none
            ),
            Err(ReminderError::FeeTooEarly {
                earliest: date(2026, 1, 24)
            })
        );
        // Gebyr over maksimalsatsen.
        assert_eq!(
            ok_steps(
                Step::Demand,
                date(2026, 1, 24),
                date(2026, 2, 10),
                3900,
                none
            ),
            Err(ReminderError::FeeAboveMax { max_ore: 3800 })
        );
        // The dunning ladder is one-way.
        let after_notice = &[PreviousStep {
            step: Step::CollectionNotice,
            fee_ore: 0,
        }][..];
        assert!(matches!(
            ok_steps(
                Step::Demand,
                date(2026, 2, 1),
                date(2026, 2, 15),
                0,
                after_notice
            ),
            Err(ReminderError::StepBackwards { .. })
        ));
        // At most two fee-bearing steps.
        let two_fees = &[
            PreviousStep {
                step: Step::Demand,
                fee_ore: 3500,
            },
            PreviousStep {
                step: Step::Demand,
                fee_ore: 3500,
            },
        ][..];
        assert_eq!(
            ok_steps(
                Step::CollectionNotice,
                date(2026, 3, 1),
                date(2026, 3, 16),
                3800,
                two_fees
            ),
            Err(ReminderError::TooManyFees)
        );
        // A third step without a fee is still allowed.
        assert_eq!(
            ok_steps(
                Step::CollectionNotice,
                date(2026, 3, 1),
                date(2026, 3, 16),
                0,
                two_fees
            ),
            Ok(())
        );
    }

    #[test]
    fn an_inkassovarsel_requires_at_least_a_14_day_deadline() {
        assert_eq!(
            ok_steps(
                Step::CollectionNotice,
                date(2026, 2, 1),
                date(2026, 2, 14),
                0,
                &[]
            ),
            Err(ReminderError::GraceTooShort {
                at_least: date(2026, 2, 15)
            })
        );
        assert_eq!(
            ok_steps(
                Step::CollectionNotice,
                date(2026, 2, 1),
                date(2026, 2, 15),
                0,
                &[]
            ),
            Ok(())
        );
    }

    #[test]
    fn a_deadline_before_the_send_date_is_rejected() {
        assert_eq!(
            ok_steps(Step::Demand, date(2026, 2, 1), date(2026, 2, 1), 0, &[]),
            Err(ReminderError::DeadlineBeforeSendDate)
        );
    }

    #[test]
    fn the_claim_bilag_balances_and_carries_the_customer() {
        let draft = build_claim_voucher(
            "GL",
            date(2026, 2, 1),
            Step::Demand,
            7,
            "10000",
            "1500",
            "3950",
            3800,
            "8050",
            10_171,
        )
        .unwrap();
        assert_eq!(draft.description, "Purring faktura 7");
        assert_eq!(draft.entries.len(), 3);
        assert_eq!(draft.entries[0].amount, Ore(13_971));
        assert_eq!(draft.entries[0].party_no.as_deref(), Some("10000"));
        assert_eq!(draft.entries.iter().map(|e| e.amount.0).sum::<i64>(), 0);
        // Interest only, no fee: two lines.
        let bare_rente = build_claim_voucher(
            "GL",
            date(2026, 2, 1),
            Step::CollectionNotice,
            7,
            "10000",
            "1500",
            "3950",
            0,
            "8050",
            500,
        )
        .unwrap();
        assert_eq!(bare_rente.entries.len(), 2);
    }

    fn document(step: Step) -> ReminderDocument {
        ReminderDocument {
            step,
            company: "Demo AS".into(),
            orgnumber: "999888777".into(),
            customer_name: "Kari Kunde".into(),
            customer_no: "10000".into(),
            invoice_no: 7,
            invoice_date: date(2025, 6, 1),
            due_date: date(2025, 6, 15),
            sent_date: date(2025, 7, 15),
            grace_date: date(2025, 7, 29),
            remaining_amount_ore: 1_000_000,
            earlier_claims_ore: 0,
            interest: late_payment_interest(
                1_000_000,
                date(2025, 6, 15),
                date(2025, 7, 15),
                &rates(),
            )
            .unwrap(),
            fee_ore: 3500,
            kid: Some("000000071".into()),
            language: Language::Nb,
        }
    }

    #[test]
    fn the_document_renders_deterministically_with_its_spesifikasjon() {
        let a = render_document(&document(Step::Demand));
        assert_eq!(a, render_document(&document(Step::Demand)));
        assert!(a.starts_with("PURRING\n=======\n"));
        assert!(a.contains("Faktura 7 av 2025-06-01 forfalt 2025-06-15."));
        assert!(a.contains("12,50 %"));
        assert!(a.contains("15 dager"));
        assert!(a.contains("Purregebyr (inkassoforskriften §1-2)"));
        // 10 000,00 + 101,71 interest + 35,00 fee.
        assert!(a.contains("10136,71"));
        assert!(a.contains("KID:            000000071"));
        assert!(
            !a.contains("inkassoloven"),
            "purring er ikke et inkassovarsel"
        );
    }

    #[test]
    fn the_inkassovarsel_carries_the_statutory_text_and_stops_there() {
        let text = render_document(&document(Step::CollectionNotice));
        assert!(text.starts_with("INKASSOVARSEL\n=============\n"));
        assert!(text.contains("inkassoloven §9"));
        assert!(text.contains("regnmed utfører ikke inkasso"));
    }

    #[test]
    fn earlier_claims_still_unpaid_are_part_of_what_is_due() {
        let mut doc = document(Step::CollectionNotice);
        doc.earlier_claims_ore = 5_000;
        let text = render_document(&doc);
        for expected in [
            "Tidligere krevd gebyr og rente:                 50,00 kr",
            "Å betale:                                    10186,71 kr",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in\n{text}");
        }
    }

    /// 10 000 kr due 15 June 2025: 4 000 paid 25 June, the rest 5 July.
    #[test]
    fn interest_after_payment_follows_what_was_unpaid_each_day() {
        let due = date(2025, 6, 15);
        let interest = interest_on_parts(
            &[(400_000, date(2025, 6, 25)), (600_000, date(2025, 7, 5))],
            due,
            &rates(),
        )
        .unwrap();
        // 4000 × 12,50 % × 10/365 + 6000 × 12,50 % × 15/365 + 6000 × 12,25 % × 5/365.
        assert_eq!(
            interest
                .periods
                .iter()
                .map(|p| (p.principal_ore, p.days, p.interest_ore))
                .collect::<Vec<_>>(),
            [(400_000, 10, 1370), (600_000, 15, 3082), (600_000, 5, 1007)]
        );
        // Paid on the due date: nothing.
        assert!(
            interest_on_parts(&[(400_000, due)], due, &rates())
                .unwrap()
                .periods
                .is_empty()
        );

        let mut doc = document(Step::InterestClaim);
        doc.remaining_amount_ore = 0;
        doc.fee_ore = 0;
        doc.interest = interest;
        let text = render_document(&doc);
        assert!(text.starts_with("KRAV OM FORSINKELSESRENTE\n"));
        for expected in [
            "forfalt 2025-06-15 og ble betalt for sent.",
            "  Av 4000,00 kr:\n  2025-06-16 – 2025-06-25",
            "  Av 6000,00 kr:\n  2025-06-16 – 2025-06-30",
            "Å betale:                                       54,59 kr",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in\n{text}");
        }
        assert!(!text.contains("Utestående"));
    }

    /// The claim comes after any step, and never holds a later one back.
    #[test]
    fn an_interest_claim_is_outside_the_ladder() {
        let (due, sent) = (date(2026, 1, 1), date(2026, 3, 1));
        let step = |step, fee_ore| PreviousStep { step, fee_ore };
        let check = |s, fee, history: &[PreviousStep]| {
            validate_step(s, sent, date(2026, 3, 20), due, fee, 3800, history)
        };
        let notice = [step(Step::CollectionNotice, 0)];
        assert_eq!(check(Step::InterestClaim, 0, &notice), Ok(()));
        let claimed = [step(Step::InterestClaim, 0)];
        assert_eq!(check(Step::Reminder, 0, &claimed), Ok(()));
        assert_eq!(
            check(Step::InterestClaim, 3800, &[]),
            Err(ReminderError::FeeOnReminder)
        );
    }

    /// The bokmål columns are pinned exactly: stored reminders are
    /// reissued from their text, and a new one must line up like them.
    #[test]
    fn the_bokmal_amount_column_is_unchanged() {
        let text = render_document(&document(Step::Demand));
        for expected in [
            "Utestående beløp:                            10000,00 kr",
            "Purregebyr (inkassoforskriften §1-2):           35,00 kr",
            "Å betale:                                    10136,71 kr",
            "Betales innen:  2025-07-29",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in\n{text}");
        }
    }

    /// #92: an English reminder, with the statutory notice introduced in
    /// English and given in Norwegian — never translated.
    #[test]
    fn an_english_reminder_reads_in_english_and_keeps_the_law_norwegian() {
        let mut doc = document(Step::Demand);
        doc.language = Language::En;
        let text = render_document(&doc);
        assert!(text.starts_with("PAYMENT DEMAND\n==============\n"));
        for expected in [
            "From:   Demo AS (999888777)",
            "To:     Kari Kunde (customer 10000)",
            "Invoice 7 of 2025-06-01 fell due on 2025-06-15.",
            "Outstanding amount:                          10000.00 NOK",
            "12.50 %",
            "15 days",
            "Reminder fee (inkassoforskriften §1-2):         35.00 NOK",
            "Amount due:                                  10136.71 NOK",
            "Pay by:         2025-07-29",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in\n{text}");
        }
        assert!(!text.contains(" kr\n"));

        doc.step = Step::CollectionNotice;
        let text = render_document(&doc);
        assert!(text.starts_with("DEBT COLLECTION NOTICE\n"));
        assert!(text.contains("The binding text follows in Norwegian"));
        assert!(text.contains("Dette er et inkassovarsel etter inkassoloven §9."));
    }
}
