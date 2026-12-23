//! The skattemelding with næringsspesifikasjon filed by a person
//! (docs/skattemelding.md, «Godkjenn og send»): Skatteetaten's Altinn app
//! `skd/formueinntekt-skattemelding-v2` on the person's ID-porten token,
//! the way the årsregnskap is filed (`annual_accounts_filing`), with
//! Skatteetaten's control first and its answer collected afterwards, the
//! way the mva-melding's is (`vat_filing`).
//!
//! The same rule holds: **what is sent is stored before it is sent, and an
//! uncertain step is never repeated blindly.** The person approves the
//! næringsspesifikasjon (`grunnlag`). Only their token can fetch the
//! skattemelding Skatteetaten drafted, so the worker builds the envelope,
//! has Skatteetaten control it, and stores both before an instance exists.
//! The instance id is committed before anything is put into it. Confirming
//! is the one step that files: it is noted before it is sent, and a confirm
//! without a definite answer is never sent again.
//!
//! The filing is «ikke komplett»: the skattemelding goes back with only the
//! income filled in from the ledger, and the person finishes it on
//! skatteetaten.no, where the næringsspesifikasjon
//! stands locked because it came from an accounting system.

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use regnmed_core::secret::{SealingKey, open, seal};
use regnmed_core::tax_return::BusinessSpecification;
use regnmed_gov::altinn_app::{AppClient, FilingError, Owner, token_expiry};
use regnmed_gov::tax_return::{self as app, TaxReturnClient};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::pool::PoolConnection;
use sqlx::{PgConnection, PgExecutor, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::job::{Claimed, RetryLater, Runtime};
pub use crate::vat_filing::{ApprovalOutcome, Event, Finding, closing};
use crate::vat_filing::{bind_identity, closed_as_delivered};

const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
const LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// `opprettetAv` in the envelope: «system navn brukt for å gjøre
/// innsendingen» (Skatteetaten's text).
pub const SYSTEM_NAME: &str = "regnmed";

pub const NEEDS_RIGHT: &str = "Personen som godkjente har ikke rett til å sende inn skattemeldingen \
    for selskapet i Altinn. Daglig leder, styreleder eller en annen med rett til å levere \
    skattemeldingen for selskapet kan godkjenne. En regnskapsfører må ha tilgang til klientens \
    skattemelding.";

/// The worker's connections and the key its tokens are sealed with.
pub struct Rail {
    pub client: AppClient,
    pub tax: TaxReturnClient,
    pub key: SealingKey,
    /// How long a job waits for a run that already holds the filing.
    pub lock_wait: std::time::Duration,
}

impl Rail {
    /// On when `SKATTEMELDING_APP_URL` is set, which needs
    /// `IDPORTEN_SEALING_KEY` too.
    pub fn from_env() -> Result<Option<Self>> {
        let Some(instances) = app::instances_url_from_env() else {
            return Ok(None);
        };
        let key = std::env::var("IDPORTEN_SEALING_KEY")
            .context("SKATTEMELDING_APP_URL needs IDPORTEN_SEALING_KEY")?;
        let platform = std::env::var("ALTINN_PLATFORM_URL")
            .unwrap_or_else(|_| "https://platform.tt02.altinn.no".into());
        Ok(Some(Self {
            client: AppClient::new(platform, instances),
            tax: TaxReturnClient::from_env(),
            key: SealingKey::from_hex(&key)?,
            lock_wait: LOCK_WAIT,
        }))
    }
}

/// The næringsspesifikasjon as the ledger stands.
pub async fn business_specification(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
) -> Result<BusinessSpecification> {
    let (start, end) = regnmed_core::fiscal_year::period(year).context("invalid year")?;
    let mut income = crate::balance_lines(pool, company_id, Some(start), end, None, None).await?;
    // An åpningsbalanse dated inside the year (manual, or a SAF-T history
    // starting after 1.1) is where the balance sheet stood, not a change
    // in it: without this the egenkapitalavstemming reads opening equity
    // as kontantinnskudd or an unexplained change. Only classes 1–2 move;
    // from_ledger reads the year's result from 3–8 untouched.
    let opening: Vec<(String, i64)> = sqlx::query_as(
        "select a.number, sum(e.amount_ore)::bigint
           from entry e
           join voucher v on v.id = e.voucher_id
           join account a on a.id = e.account_id
          where v.company_id = $1 and v.voucher_date between $2 and $3
            and v.description like 'Åpningsbalanse%'
            and left(a.number, 1) in ('1', '2')
          group by a.number",
    )
    .bind(company_id)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await?;
    for (number, ore) in opening {
        if let Some(line) = income.iter_mut().find(|l| l.number == number) {
            line.balance_ore -= ore;
        }
    }
    let balance = crate::balance_lines(pool, company_id, None, end, None, None).await?;
    if is_sole_proprietorship(pool, company_id).await? {
        // A purring's forsinkelsesrente is interest on a kundefordring,
        // which stays in the personinntekt; the rest of 80xx comes out.
        // Only the rente line booked on a finansinntekt account (80xx)
        // counts: a purring may book its interest elsewhere, and then it
        // was never in the finansinntekt it would be taken out of.
        let late_interest: i64 = sqlx::query_scalar(
            "select coalesce(-sum(e.amount_ore), 0)::bigint
               from invoice_reminder r
               join voucher v on v.id = r.voucher_id
               join entry e on e.voucher_id = v.id
               join account a on a.id = e.account_id
              where v.company_id = $1 and v.voucher_date between $2 and $3
                and a.number like '80%' and e.description = $4",
        )
        .bind(company_id)
        .bind(start)
        .bind(end)
        .bind(regnmed_core::reminders::INTEREST_LINE)
        .fetch_one(pool)
        .await?;
        return Ok(BusinessSpecification::for_sole_proprietor(
            year,
            &income,
            &balance,
            late_interest,
        ));
    }
    let dividends =
        crate::year_end::dividends_for_the_year(pool, company_id, year, &income).await?;
    let mut spec = BusinessSpecification::from_ledger(year, &income, &balance, &dividends);
    // from_ledger files aksjekapital and overkurs paid in as
    // kontantinnskudd. That holds only for money: capital credited in a
    // voucher with no 19xx line is converted debt, a tinginnskudd or a
    // fondsemisjon, each its own egenkapitalendringstype.
    let not_money: i64 = sqlx::query_scalar(
        "select coalesce(sum(e.amount_ore), 0)::bigint
           from entry e
           join voucher v on v.id = e.voucher_id
           join account a on a.id = e.account_id
          where v.company_id = $1 and v.voucher_date between $2 and $3
            and v.description not like 'Åpningsbalanse%'
            and left(a.number, 4) in ('2000', '2020')
            and not exists (
                select 1 from entry m join account b on b.id = m.account_id
                 where m.voucher_id = v.id and b.number like '19%')",
    )
    .bind(company_id)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await?;
    if not_money != 0 {
        spec.obstacles.push(format!(
            "Aksjekapital eller overkurs endret seg med {} kr i {year} uten innbetaling til bank \
             (for eksempel gjeld konvertert til egenkapital, tinginnskudd eller fondsemisjon). regnmed \
             fyller ikke ut egenkapitalavstemmingen for slike endringer ennå; lever skattemeldingen på \
             skatteetaten.no.",
            -not_money / 100
        ));
    }
    Ok(spec)
}

/// An enkeltpersonforetak files with its owner's skattemelding.
pub async fn is_sole_proprietorship(pool: &PgPool, company_id: Uuid) -> Result<bool> {
    let form: Option<String> = sqlx::query_scalar("select orgform from company where id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    Ok(form.as_deref() == Some("ENK"))
}

fn render(
    spec: &BusinessSpecification,
    party_number: i64,
    small_company: bool,
) -> Result<String, String> {
    regnmed_core::tax_return::render_business_specification(&regnmed_core::tax_return::Filing {
        spec,
        party_number,
        small_company,
    })
}

/// What the person approves: the næringsspesifikasjon with partsreferanse
/// 0, since only their token can fetch the real one, and the årsregnskap
/// rules they stated. Err holds why it cannot be filed, in the user's
/// language.
pub fn approved_basis(spec: &BusinessSpecification, small_company: bool) -> Result<String, String> {
    render(spec, 0, small_company)
}

/// The årsregnskap rules the person stated when the filing was created.
/// None for a filing from before the question was asked.
fn small_company(events: &[Event]) -> Option<bool> {
    events
        .iter()
        .find(|e| e.kind == "opprettet")
        .and_then(|e| e.detail["smaaforetak"].as_bool())
}

/// Whether the person made every statement in [`STATEMENTS`] when the
/// filing was created: what the ledger cannot show and a komplett
/// skattemelding would otherwise leave out or answer wrong. False for a
/// filing from before a statement was asked for.
fn stated(events: &[Event]) -> bool {
    events
        .iter()
        .find(|e| e.kind == "opprettet")
        .is_some_and(|e| {
            statements(e.detail["personlig"].as_bool() == Some(true))
                .iter()
                .all(|s| e.detail[*s].as_bool() == Some(true))
        })
}

/// No loss carried forward and no konsernbidrag; not børsnotert (or wholly
/// owned by a listed company); no ytelser between the company and a
/// personal shareholder or related party to report.
/// `fill_corporate_return` answers the last two in the skattemelding.
pub const STATEMENTS: [&str; 3] = [
    "uten_underskudd_og_konsernbidrag",
    "ikke_boersnotert",
    "uten_ytelser_mellom_aksjonaer_og_selskap",
];

/// An enkeltpersonforetak's owner states instead: no regnskapsplikt (rskl.
/// § 1-2 første ledd nr. 9: eiendeler under 20 millioner kroner and at
/// most 20 årsverk); annen næring, not jordbruk, skogbruk, fiske,
/// reindrift, familiebarnehage or skiferproduksjon; the whole income goes
/// to the owner, none to a spouse; the business ran the whole year, since
/// the skjermingsfradrag is cut by the months it did not
/// (`antallMaanederDrevetIAar`); and that sending replaces changes they
/// have saved but not sent on skatteetaten.no (Skatteetaten: «Mellomlagret
/// endringer i skattemeldingen vil bli overskrevet»).
pub const SOLE_PROPRIETOR_STATEMENTS: [&str; 5] = [
    "uten_regnskapsplikt",
    "annen_naering",
    "hele_inntekten_til_innehaveren",
    "drevet_hele_aaret",
    "erstatter_mellomlagrede_endringer",
];

pub fn statements(personal: bool) -> &'static [&'static str] {
    if personal {
        &SOLE_PROPRIETOR_STATEMENTS
    } else {
        &STATEMENTS
    }
}

#[derive(Debug, Clone)]
pub struct Filing {
    pub id: Uuid,
    pub company_id: Uuid,
    pub year: i32,
    pub requested_by: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct FileMeta {
    #[serde(rename = "navn")]
    pub name: String,
    #[serde(rename = "sendt")]
    pub sent: bool,
    pub content_type: String,
    pub sha256: String,
    #[serde(rename = "bytes")]
    pub size: i64,
}

/// Status is the latest event. The control and the confirm are noted
/// before they are acted on, so the notes only help the work along.
pub fn status(events: &[Event]) -> &str {
    events
        .iter()
        .rev()
        .find(|e| {
            !matches!(
                e.kind.as_str(),
                "kontrollert" | "bekrefter" | "bekreftelse_avvist" | "bekreftelse_godtatt"
            )
        })
        .map_or("opprettet", |e| e.kind.as_str())
}

pub fn instance_url(events: &[Event]) -> Option<&str> {
    events
        .iter()
        .rev()
        .find(|e| e.kind == "instans_opprettet")
        .and_then(|e| e.detail["url"].as_str())
}

/// The draft in Altinn of the filing this one replaced, if any.
fn predecessor_draft(events: &[Event]) -> Option<String> {
    events
        .iter()
        .find(|e| e.kind == "opprettet")
        .and_then(|e| e.detail["utkast"].as_str())
        .map(str::to_string)
}

/// An instance create that was sent and never accounted for.
fn create_unaccounted(events: &[Event]) -> bool {
    events
        .iter()
        .rev()
        .find(|e| {
            matches!(
                e.kind.as_str(),
                "oppretter_instans" | "instans_opprettet" | "feilet"
            )
        })
        .is_some_and(|e| e.kind == "oppretter_instans")
}

pub fn may_have_reached_altinn(events: &[Event]) -> bool {
    instance_url(events).is_some() || create_unaccounted(events)
}

fn sent(events: &[Event]) -> bool {
    events.iter().any(|e| e.kind == "sendt")
}

/// Altinn's answer to the latest confirm: `bekrefter` alone means none came.
fn last_confirm(events: &[Event]) -> Option<&str> {
    events
        .iter()
        .rev()
        .find(|e| {
            matches!(
                e.kind.as_str(),
                "bekrefter" | "bekreftelse_avvist" | "bekreftelse_godtatt"
            )
        })
        .map(|e| e.kind.as_str())
}

/// A confirm was sent and Altinn has not definitely refused that very call,
/// so it may still land, or (accepted) has landed.
fn confirm_unsettled(events: &[Event]) -> bool {
    matches!(
        last_confirm(events),
        Some("bekrefter" | "bekreftelse_godtatt")
    )
}

fn step_unsettled(events: &[Event]) -> bool {
    events.iter().any(|e| e.kind == "uavklart") || confirm_unsettled(events)
}

/// Who stands behind the filing: the person whose token confirmed, once a
/// confirm has been sent, and until then the latest approval.
pub fn approved_by(events: &[Event]) -> Option<&Event> {
    let kind = if sent(events) || confirm_unsettled(events) {
        "bekrefter"
    } else {
        "godkjent"
    };
    events.iter().rev().find(|e| e.kind == kind)
}

/// Whether a person may sign in to take this filing further. `sendt` too:
/// a new sign-in collects an answer the held token ran out before.
pub fn can_authorize(events: &[Event], job_open: bool) -> bool {
    match status(events) {
        // Not yet controlled: it goes out komplett, so the statement on
        // losses must be there. Older filings are abandoned or replaced.
        "opprettet" | "feilet" | "ma_godkjennes" => !job_open && stated(events),
        "sendt" => !job_open,
        "godkjent" | "oppretter_instans" | "instans_opprettet" => !job_open,
        // Without an instance there is nothing to read back.
        "uavklart" => !job_open && instance_url(events).is_some(),
        _ => false,
    }
}

pub fn can_abandon(events: &[Event], job_open: bool) -> bool {
    !job_open
        && !may_have_reached_altinn(events)
        && matches!(status(events), "opprettet" | "feilet" | "ma_godkjennes")
}

pub fn can_close_unresolved(events: &[Event], job_open: bool) -> bool {
    !job_open && status(events) == "uavklart"
}

fn filing_from(row: &sqlx::postgres::PgRow) -> Filing {
    Filing {
        id: row.get("id"),
        company_id: row.get("company_id"),
        year: row.get("year"),
        requested_by: row.get("requested_by"),
        created_at: row.get("created_at"),
    }
}

const COLUMNS: &str = "id, company_id, year, requested_by, created_at";

pub async fn get(pool: &PgPool, company_id: Uuid, id: Uuid) -> Result<Option<Filing>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select {COLUMNS} from tax_return_filing where id = $1 and company_id = $2"
    )))
    .bind(id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.as_ref().map(filing_from))
}

pub async fn list<'e>(
    executor: impl PgExecutor<'e>,
    company_id: Uuid,
    year: i32,
) -> Result<Vec<Filing>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select {COLUMNS} from tax_return_filing
         where company_id = $1 and year = $2 order by created_at desc"
    )))
    .bind(company_id)
    .bind(year)
    .fetch_all(executor)
    .await?;
    Ok(rows.iter().map(filing_from).collect())
}

pub async fn events<'e>(executor: impl PgExecutor<'e>, filing_id: Uuid) -> Result<Vec<Event>> {
    let rows = sqlx::query(
        "select id, kind, detail, created_at from tax_return_filing_event
         where filing_id = $1 order by created_at, id",
    )
    .bind(filing_id)
    .fetch_all(executor)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Event {
            id: r.get("id"),
            kind: r.get("kind"),
            detail: r.get("detail"),
            created_at: r.get("created_at"),
        })
        .collect())
}

/// A second `sendt` or answer is dropped by its unique index, and then no
/// id comes back: nothing was written.
async fn record<'e>(
    executor: impl PgExecutor<'e>,
    filing_id: Uuid,
    kind: &str,
    detail: Value,
) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "insert into tax_return_filing_event (id, filing_id, kind, detail, created_at)
         values ($1, $2, $3, $4, clock_timestamp())
         on conflict do nothing returning id",
    )
    .bind(Uuid::now_v7())
    .bind(filing_id)
    .bind(kind)
    .bind(detail)
    .fetch_optional(executor)
    .await?)
}

async fn store_file<'e>(
    executor: impl PgExecutor<'e>,
    filing_id: Uuid,
    name: &str,
    content_type: &str,
    content: &[u8],
) -> Result<()> {
    sqlx::query(
        "insert into tax_return_filing_file
             (filing_id, name, sent, content_type, content, sha256)
         values ($1, $2, $3, $4, $5, sha256($5)) on conflict do nothing",
    )
    .bind(filing_id)
    .bind(name)
    .bind(name == "konvolutt")
    .bind(content_type)
    .bind(content)
    .execute(executor)
    .await?;
    Ok(())
}

pub async fn files(pool: &PgPool, filing_id: Uuid) -> Result<Vec<FileMeta>> {
    let rows = sqlx::query(
        "select name, sent, content_type, sha256, octet_length(content)::bigint as size
         from tax_return_filing_file where filing_id = $1 order by sent desc, name",
    )
    .bind(filing_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| FileMeta {
            name: r.get("name"),
            sent: r.get("sent"),
            content_type: r.get("content_type"),
            sha256: hex::encode(r.get::<Vec<u8>, _>("sha256")),
            size: r.get("size"),
        })
        .collect())
}

pub async fn file<'e>(
    executor: impl PgExecutor<'e>,
    filing_id: Uuid,
    name: &str,
) -> Result<Option<(Vec<u8>, String)>> {
    let row = sqlx::query(
        "select content, content_type from tax_return_filing_file
         where filing_id = $1 and name = $2",
    )
    .bind(filing_id)
    .bind(name)
    .fetch_optional(executor)
    .await?;
    Ok(row.map(|r| (r.get("content"), r.get("content_type"))))
}

async fn lock_year(conn: &mut PgConnection, company_id: Uuid, year: i32) -> Result<()> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("tax_return_filing:{company_id}:{year}"))
        .execute(conn)
        .await?;
    Ok(())
}

/// Serializes everything that adds to a filing's history.
async fn lock_writes(conn: &mut PgConnection, filing_id: Uuid) -> Result<()> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("tax_return_filing_events:{filing_id}"))
        .execute(conn)
        .await?;
    Ok(())
}

pub fn run_lock_key(filing_id: Uuid) -> String {
    format!("tax_return_filing_run:{filing_id}")
}

pub fn dedup_key(filing_id: Uuid) -> String {
    format!("tax_return_filing:{filing_id}")
}

pub async fn job_open<'e>(
    executor: impl PgExecutor<'e>,
    company_id: Uuid,
    filing_id: Uuid,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from job
         where company_id = $1 and kind = 'tax_return_submit' and dedup_key = $2
           and status in ('queued', 'running'))",
    )
    .bind(company_id)
    .bind(dedup_key(filing_id))
    .fetch_one(executor)
    .await?)
}

/// Whether the ledger still produces exactly the approved næringsspesifikasjon.
pub async fn unchanged(pool: &PgPool, filing: &Filing) -> Result<bool> {
    let (stored, _) = file(pool, filing.id, "grunnlag")
        .await?
        .context("a filing has a grunnlag")?;
    let Some(small) = small_company(&events(pool, filing.id).await?) else {
        return Ok(false);
    };
    let spec = business_specification(pool, filing.company_id, filing.year).await?;
    Ok(approved_basis(&spec, small).is_ok_and(|xml| xml.as_bytes() == stored.as_slice()))
}

pub enum Prepared {
    Ready(Filing),
    /// Why this year cannot be filed now, in the user's language.
    Refused(String),
}

/// The filing to approve for a year: the open one if its næringsspesifikasjon
/// is unchanged, otherwise a new one. A year that is filed, or whose last
/// attempt may have been, is refused.
///
/// `stated_all` is whether the person made every statement in
/// [`STATEMENTS`]; it is recorded as given. The API refuses to create a
/// filing without them, so a `false` here would store a filing that can
/// never be authorized.
#[allow(clippy::too_many_arguments)]
pub async fn prepare(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    basis: &str,
    small_company: bool,
    stated_all: bool,
    personal: bool,
    person_id: Uuid,
    requested_by: &str,
) -> Result<Prepared> {
    let mut tx = pool.begin().await?;
    // Two clicks at once must not store two filings for the same year.
    lock_year(&mut tx, company_id, year).await?;
    let earlier = list(&mut *tx, company_id, year).await?;
    for filing in &earlier {
        let past = events(&mut *tx, filing.id).await?;
        // Rejected by Skatteetaten is not filed: the year can be sent again.
        if (sent(&past) && status(&past) != "avvist") || closed_as_delivered(&past) {
            return Ok(Prepared::Refused(format!(
                "Skattemeldingen for {year} er sendt fra regnmed. Endringer gjør du i \
                 skattemeldingen på skatteetaten.no."
            )));
        }
    }
    let mut replaces = json!({});
    if let Some(latest) = earlier.first() {
        lock_writes(&mut tx, latest.id).await?;
        let past = events(&mut *tx, latest.id).await?;
        match status(&past) {
            "godkjent" | "oppretter_instans" | "instans_opprettet" | "uavklart" => {
                return Ok(Prepared::Refused(
                    "Skattemeldingen for året er under innsending. Se status under.".into(),
                ));
            }
            "opprettet" | "feilet" | "ma_godkjennes" => {
                let stored = file(&mut *tx, latest.id, "grunnlag").await?;
                if stored.is_some_and(|(bytes, _)| bytes == basis.as_bytes())
                    && stated(&past) == stated_all
                    && self::personal(&past) == personal
                {
                    tx.commit().await?;
                    return Ok(Prepared::Ready(latest.clone()));
                }
                // Never filed: a confirm was never sent, or it would stand
                // as uavklart. The new filing's worker deletes the old draft
                // before it creates anything, so an old envelope is never
                // confirmed in place of a new one.
                let draft = instance_url(&past)
                    .map(str::to_string)
                    .or_else(|| predecessor_draft(&past));
                if draft.is_some() && confirm_unsettled(&past) {
                    return Ok(Prepared::Refused(
                        "Den forrige innsendingen ble bekreftet i Altinn. Sjekk Altinn før du \
                         starter en ny."
                            .into(),
                    ));
                }
                record(
                    &mut *tx,
                    latest.id,
                    "avbrutt",
                    json!({ "grunn": "erstattet av en ny innsending", "utkast": draft }),
                )
                .await?;
                if let Some(url) = draft {
                    replaces = json!({ "erstatter": latest.id, "utkast": url });
                }
                sqlx::query("delete from tax_return_filing_grant where filing_id = $1")
                    .bind(latest.id)
                    .execute(&mut *tx)
                    .await?;
            }
            _ => {}
        }
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into tax_return_filing
             (id, company_id, year, requested_by_person, requested_by)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(company_id)
    .bind(year)
    .bind(person_id)
    .bind(requested_by)
    .execute(&mut *tx)
    .await?;
    store_file(
        &mut *tx,
        id,
        "grunnlag",
        "application/xml",
        basis.as_bytes(),
    )
    .await?;
    replaces["smaaforetak"] = json!(small_company);
    replaces["personlig"] = json!(personal);
    for statement in statements(personal) {
        replaces[*statement] = json!(stated_all);
    }
    record(&mut *tx, id, "opprettet", replaces).await?;
    tx.commit().await?;
    Ok(Prepared::Ready(
        get(pool, company_id, id)
            .await?
            .context("the filing just stored")?,
    ))
}

/// Remembers a sign-in in progress. A later attempt replaces an earlier one,
/// and every sign-in sweeps away tokens and sign-ins that ran out.
pub async fn save_login(
    pool: &PgPool,
    filing_id: Uuid,
    person_id: Uuid,
    state_sha256: &[u8],
    sealed: &[u8],
    expires_at: DateTime<Utc>,
) -> Result<()> {
    sqlx::query("delete from tax_return_filing_grant where expires_at <= now()")
        .execute(pool)
        .await?;
    sqlx::query(
        "insert into tax_return_filing_grant
             (filing_id, person_id, kind, state_sha256, sealed, expires_at)
         values ($1, $2, 'innlogging', $3, $4, $5)
         on conflict (filing_id) do update
         set person_id = excluded.person_id, kind = excluded.kind,
             state_sha256 = excluded.state_sha256, sealed = excluded.sealed,
             sealed_national_id = null, expires_at = excluded.expires_at",
    )
    .bind(filing_id)
    .bind(person_id)
    .bind(state_sha256)
    .bind(sealed)
    .bind(expires_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// Uses up a sign-in, once, and only for the person who started it.
pub async fn take_login(
    pool: &PgPool,
    filing_id: Uuid,
    person_id: Uuid,
    state_sha256: &[u8],
) -> Result<Option<Vec<u8>>> {
    Ok(sqlx::query_scalar(
        "delete from tax_return_filing_grant
         where filing_id = $1 and person_id = $2 and kind = 'innlogging'
           and state_sha256 = $3 and expires_at > now()
         returning sealed",
    )
    .bind(filing_id)
    .bind(person_id)
    .bind(state_sha256)
    .fetch_optional(pool)
    .await?)
}

/// Who approved. `sub` is ID-porten's pairwise id, not the national ID.
#[derive(Debug, Serialize)]
pub struct Approver {
    pub person_id: Uuid,
    pub name: String,
    pub sub: String,
    pub acr: String,
    pub auth_time: DateTime<Utc>,
}

/// Records the approval, holds the sealed token and queues the work, all
/// or nothing, decided again under the year's lock.
pub async fn approve(
    pool: &PgPool,
    filing: &Filing,
    issuer: &str,
    client_id: &str,
    approver: &Approver,
    sealed_token: &[u8],
    sealed_national_id: Option<&[u8]>,
    expires_at: DateTime<Utc>,
) -> Result<ApprovalOutcome> {
    let mut tx = pool.begin().await?;
    lock_year(&mut tx, filing.company_id, filing.year).await?;
    lock_writes(&mut tx, filing.id).await?;
    let past = events(&mut *tx, filing.id).await?;
    if !can_authorize(
        &past,
        job_open(&mut *tx, filing.company_id, filing.id).await?,
    ) {
        return Ok(ApprovalOutcome::NotApprovable);
    }
    if !bind_identity(
        &mut tx,
        approver.person_id,
        issuer,
        client_id,
        &approver.sub,
        &approver.name,
    )
    .await?
    {
        return Ok(ApprovalOutcome::WrongIdentity);
    }
    sqlx::query(
        "insert into tax_return_filing_grant
             (filing_id, person_id, kind, sealed, sealed_national_id, expires_at)
         values ($1, $2, 'idporten', $3, $4, $5)
         on conflict (filing_id) do update
         set person_id = excluded.person_id, kind = 'idporten', state_sha256 = null,
             sealed = excluded.sealed, sealed_national_id = excluded.sealed_national_id,
             expires_at = excluded.expires_at",
    )
    .bind(filing.id)
    .bind(approver.person_id)
    .bind(sealed_token)
    .bind(sealed_national_id)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;
    record(
        &mut *tx,
        filing.id,
        "godkjent",
        serde_json::to_value(approver)?,
    )
    .await?;
    let job_id = crate::job::insert_open(
        &mut tx,
        filing.company_id,
        crate::job::Kind::TaxReturnSubmit,
        &dedup_key(filing.id),
        &json!({ "filing_id": filing.id }),
        &approver.name,
        Some(approver.person_id),
    )
    .await?;
    tx.commit().await?;
    Ok(ApprovalOutcome::Approved { job_id })
}

/// False when the filing can no longer be abandoned.
pub async fn abandon(pool: &PgPool, filing: &Filing, by: &str) -> Result<bool> {
    let mut tx = pool.begin().await?;
    lock_year(&mut tx, filing.company_id, filing.year).await?;
    lock_writes(&mut tx, filing.id).await?;
    let past = events(&mut *tx, filing.id).await?;
    if !can_abandon(
        &past,
        job_open(&mut *tx, filing.company_id, filing.id).await?,
    ) {
        return Ok(false);
    }
    record(&mut *tx, filing.id, "avbrutt", json!({ "av": by })).await?;
    sqlx::query("delete from tax_return_filing_grant where filing_id = $1")
        .bind(filing.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// A person has checked Altinn and closes an unresolved filing. Only
/// `ikke_levert` lets a new filing start.
pub async fn close_unresolved(
    pool: &PgPool,
    filing: &Filing,
    person_id: Uuid,
    name: &str,
    finding: Finding,
    note: &str,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    lock_year(&mut tx, filing.company_id, filing.year).await?;
    lock_writes(&mut tx, filing.id).await?;
    let past = events(&mut *tx, filing.id).await?;
    if !can_close_unresolved(
        &past,
        job_open(&mut *tx, filing.company_id, filing.id).await?,
    ) {
        return Ok(false);
    }
    record(
        &mut *tx,
        filing.id,
        "lukket_etter_kontroll",
        json!({ "person_id": person_id, "name": name, "funn": finding.slug(), "notat": note }),
    )
    .await?;
    sqlx::query("delete from tax_return_filing_grant where filing_id = $1")
        .bind(filing.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SubmitInput {
    pub filing_id: Uuid,
}

/// This run's view of the history is no longer the latest.
#[derive(Debug)]
struct StaleRun;

impl std::fmt::Display for StaleRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the filing moved on while this run worked")
    }
}

impl std::error::Error for StaleRun {}

/// The run no longer holds its lock, so another run may have the filing.
#[derive(Debug)]
struct LostLock;

impl std::fmt::Display for LostLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the run lost its lock on the filing")
    }
}

impl std::error::Error for LostLock {}

/// One worker's turn with a filing, as `annual_accounts_filing`'s: a session
/// lock on its own connection, and every write first checks that nothing
/// was added since the run's last one.
struct Run<'a> {
    pool: &'a PgPool,
    rail: &'a Rail,
    filing: &'a Filing,
    past: Vec<Event>,
    last: Option<Uuid>,
    has_instance: bool,
    /// The Altinn token and the instance, once the run has read or made it.
    draft: Option<(String, String)>,
    lock: PoolConnection<Postgres>,
}

impl<'a> Run<'a> {
    async fn start(
        pool: &'a PgPool,
        rail: &'a Rail,
        filing: &'a Filing,
        wait: std::time::Duration,
    ) -> Result<Option<Run<'a>>> {
        let mut lock = pool.acquire().await?;
        lock.close_on_drop();
        let deadline = std::time::Instant::now() + wait;
        loop {
            let held: bool =
                sqlx::query_scalar("select pg_try_advisory_lock(hashtextextended($1, 0))")
                    .bind(run_lock_key(filing.id))
                    .fetch_one(&mut *lock)
                    .await?;
            if held {
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            tokio::time::sleep(LOCK_POLL).await;
        }
        let past = events(pool, filing.id).await?;
        Ok(Some(Run {
            pool,
            rail,
            filing,
            last: past.last().map(|e| e.id),
            has_instance: instance_url(&past).is_some(),
            draft: None,
            past,
            lock,
        }))
    }

    /// Called right before every call that changes something in Altinn.
    async fn ensure_live(&mut self) -> Result<()> {
        let held: Result<bool, _> = sqlx::query_scalar(
            "select exists (select 1 from pg_locks
             where locktype = 'advisory' and pid = pg_backend_pid() and granted
               and objsubid = 1
               and ((classid::bigint << 32) | objid::bigint) = hashtextextended($1, 0))",
        )
        .bind(run_lock_key(self.filing.id))
        .fetch_one(&mut *self.lock)
        .await;
        if !matches!(held, Ok(true)) {
            return Err(LostLock.into());
        }
        self.guarded().await?.rollback().await?;
        Ok(())
    }

    async fn guarded(&self) -> Result<Transaction<'a, Postgres>> {
        let mut tx = self.pool.begin().await?;
        lock_writes(&mut tx, self.filing.id).await?;
        let latest: Option<Uuid> = sqlx::query_scalar(
            "select id from tax_return_filing_event where filing_id = $1
             order by created_at desc, id desc limit 1",
        )
        .bind(self.filing.id)
        .fetch_optional(&mut *tx)
        .await?;
        if latest != self.last {
            return Err(StaleRun.into());
        }
        Ok(tx)
    }

    async fn commit_noted(
        &mut self,
        tx: Transaction<'a, Postgres>,
        id: Option<Uuid>,
    ) -> Result<()> {
        tx.commit().await?;
        // A dropped duplicate wrote nothing, so the latest event is unchanged.
        if id.is_some() {
            self.last = id;
        }
        self.past = events(self.pool, self.filing.id).await?;
        Ok(())
    }

    async fn note(&mut self, kind: &str, detail: Value) -> Result<()> {
        let mut tx = self.guarded().await?;
        let id = record(&mut *tx, self.filing.id, kind, detail).await?;
        self.commit_noted(tx, id).await
    }

    /// Ends this run's use of the token with this status.
    async fn close(&mut self, kind: &str, detail: Value) -> Result<String> {
        let mut tx = self.guarded().await?;
        let id = record(&mut *tx, self.filing.id, kind, detail).await?;
        sqlx::query("delete from tax_return_filing_grant where filing_id = $1")
            .bind(self.filing.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        if id.is_some() {
            self.last = id;
        }
        Ok(kind.to_string())
    }

    async fn clear_grant(&self) -> Result<()> {
        let mut tx = self.guarded().await?;
        sqlx::query("delete from tax_return_filing_grant where filing_id = $1")
            .bind(self.filing.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Skatteetaten answers after the person has left, so the Altinn token
    /// is kept sealed until the answer is in or the token runs out.
    async fn hold_for_feedback(&self, altinn: &str) -> Result<()> {
        let expires_at = token_expiry(altinn).unwrap_or_else(|| Utc::now() + Duration::minutes(30));
        let sealed = seal(&self.rail.key, altinn.as_bytes())?;
        let mut tx = self.guarded().await?;
        sqlx::query(
            "update tax_return_filing_grant set kind = 'altinn', state_sha256 = null,
                    sealed = $2, sealed_national_id = null, expires_at = $3
             where filing_id = $1",
        )
        .bind(self.filing.id)
        .bind(sealed)
        .bind(expires_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

/// A usable grant: its kind, the token, and for an enkeltpersonforetak the
/// owner's fødselsnummer while the ID-porten token is still held.
struct Grant {
    kind: String,
    token: String,
    national_id: Option<String>,
}

async fn usable_grant(pool: &PgPool, key: &SealingKey, filing_id: Uuid) -> Result<Option<Grant>> {
    let row = sqlx::query(
        "select kind, sealed, sealed_national_id from tax_return_filing_grant
         where filing_id = $1 and kind <> 'innlogging' and expires_at > now()",
    )
    .bind(filing_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let token = String::from_utf8(open(key, row.get::<&[u8], _>("sealed"))?)?;
    let national_id = row
        .get::<Option<&[u8]>, _>("sealed_national_id")
        .map(|sealed| anyhow::Ok(String::from_utf8(open(key, sealed)?)?))
        .transpose()?;
    Ok(Some(Grant {
        kind: row.get("kind"),
        token,
        national_id,
    }))
}

/// Whether the filing is an enkeltpersonforetak's, filed with the owner's
/// own skattemelding: fixed when it was created.
pub fn personal(events: &[Event]) -> bool {
    events
        .iter()
        .find(|e| e.kind == "opprettet")
        .is_some_and(|e| e.detail["personlig"].as_bool() == Some(true))
}

/// What Skatteetaten and Altinn address the return by: the company's
/// orgnr, or the owner's fødselsnummer.
async fn taxpayer(
    pool: &PgPool,
    filing: &Filing,
    events: &[Event],
    national_id: Option<&str>,
) -> Result<Option<String>> {
    if personal(events) {
        return Ok(national_id.map(str::to_string));
    }
    Ok(Some(
        sqlx::query_scalar("select orgnr from company where id = $1")
            .bind(filing.company_id)
            .fetch_one(pool)
            .await?,
    ))
}

const CREATE_UNKNOWN: &str =
    "Vi vet ikke om Altinn opprettet innsendingen. Sjekk Altinn før du starter på nytt.";
const STANDING_UNKNOWN: &str = "Vi vet ikke hvor innsendingen står i Altinn. Sjekk Altinn før du \
    gjør noe annet.";
const CONFIRM_UNKNOWN: &str = "Bekreftelsen fikk ikke sikkert svar, så utkastet er slettet i \
    Altinn og ingenting ble sendt inn. Godkjenn skattemeldingen på nytt.";
const CONFIRMED_NOT_MOVED: &str = "Altinn godtok bekreftelsen, men innsendingen står ikke som \
    sendt. Sjekk skattemeldingen i Altinn før du gjør noe annet.";
const REFUSED_DRAFT: &str = "Altinn avviste et steg i innsendingen, så utkastet er slettet og \
    ingenting ble sendt inn. Rett det som er feil og start en ny innsending.";
const UNSTATED: &str = "Skattemeldingen sendes nå som komplett, så ingenting ble sendt. Start \
     innsendingen på nytt og bekreft opplysningene om selskapet.";
const WRONG_RETURN: &str = "Skatteetaten svarte med en annen type skattemelding enn ventet, så \
    ingenting ble sendt inn. Kontakt oss.";
const LEDGER_CHANGED: &str = "Regnskapet er endret, så skattemeldingen ble ikke sendt inn. \
    Godkjenn den på nytt.";
/// The skattemelding Skatteetaten holds now. Where the client prepares
/// parties (the test environment), a 403 is answered by preparing the
/// party once and waiting for its draft.
async fn fetch_current(
    tax: &TaxReturnClient,
    token: &str,
    year: i32,
    taxpayer: &str,
) -> anyhow::Result<regnmed_gov::tax_return::Current> {
    let refused = |e: &anyhow::Error| {
        e.downcast_ref::<regnmed_gov::tax_return::Refused>()
            .is_some_and(|r| r.status == 403)
    };
    let first = tax.current(token, year, taxpayer).await;
    match &first {
        Err(e) if tax.prepares_parties && refused(e) => {}
        _ => return first,
    }
    // The fetch's own refusal stays the answer when preparing does not help.
    let status = match tax.prepare_party(token, year, taxpayer).await {
        Ok(status) => status,
        Err(e) => {
            // The taxpayer may be a fødselsnummer, so it is never logged.
            eprintln!("skattemelding {year}: klargjoerpart failed: {e:#}");
            return first;
        }
    };
    if status != "OK" {
        eprintln!("skattemelding {year}: klargjoerpart answered {status:?}");
        // Skatteetaten's verdict (an unsupported year or company type) is
        // the useful half of the answer, so the person sees it too.
        return first.map_err(|e| match e.downcast::<regnmed_gov::tax_return::Refused>() {
            Ok(refused) => regnmed_gov::tax_return::Refused {
                body: format!("{} (klargjoerpart: {status})", refused.body.trim()),
                ..refused
            }
            .into(),
            Err(e) => e,
        });
    }
    // The draft follows the OK by some seconds (about 20 seen elsewhere).
    for _ in 0..PREPARE_POLLS {
        tokio::time::sleep(PREPARE_WAIT).await;
        match tax.current(token, year, taxpayer).await {
            Err(e) if refused(&e) => continue,
            answer => return answer,
        }
    }
    tax.current(token, year, taxpayer).await
}

const PREPARE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
const PREPARE_POLLS: usize = 8;

/// Why the skattemelding was not fetched, with Skatteetaten's own reason
/// when it gave one: «Skatteplikt ikke registrert» is not a missing right.
fn not_fetched(error: &anyhow::Error) -> String {
    let Some(refused) = error.downcast_ref::<regnmed_gov::tax_return::Refused>() else {
        return "Skatteetaten svarte ikke da skattemeldingen skulle hentes. Ingenting er \
                sendt inn. Prøv igjen."
            .into();
    };
    let said: String = refused.body.trim().chars().take(300).collect();
    let mut text = format!(
        "Skatteetaten ga ikke ut skattemeldingen for selskapet og svarte «{said}». \
         Ingenting er sendt inn."
    );
    if matches!(refused.status, 401 | 403) {
        text.push_str(
            " Den som godkjenner må ha rett til å se selskapets skattemelding, og selskapet \
             må være registrert som skattepliktig for året.",
        );
    }
    text
}

const CONTROL_FAILED: &str = "Skatteetatens kontroll svarte ikke. Ingenting er sendt inn. \
    Prøv igjen.";

/// Ends the run on a failed call. Only a step that changes something can
/// leave the filing uncertain; a refusal or a failed read cannot.
async fn stop(run: &mut Run<'_>, error: FilingError, changes_state: bool) -> Result<String> {
    eprintln!("tax return filing {}: {error}", run.filing.id);
    // A definite refusal of a step in a draft: sending the same bytes again
    // would be refused again, so the draft goes and a corrected filing can
    // start. A missing right is kept apart: someone with it can go on.
    if let FilingError::Refused { status, body } = &error
        && !matches!(status, 401 | 403)
        && let Some((altinn, url)) = run.draft.clone()
    {
        let said: String = body.chars().take(500).collect();
        return abort_unsent(
            run,
            &altinn,
            &url,
            "avbrutt",
            json!({ "melding": REFUSED_DRAFT, "avvik": [format!("Altinn svarte {status}: {said}")] }),
        )
        .await;
    }
    let (kind, detail) = match error {
        FilingError::Unresolved(_) if changes_state => (
            "uavklart",
            json!({ "melding": "Altinn svarte ikke sikkert. Innsendingen er stoppet til det er \
                                 avklart om steget gikk gjennom." }),
        ),
        FilingError::Refused {
            status: 401 | 403, ..
        } => (
            "feilet",
            json!({ "melding": NEEDS_RIGHT, "mangler_altinn_rett": true }),
        ),
        _ if run.has_instance => (
            "feilet",
            json!({ "melding": "Altinn kunne ikke fullføre steget. Sjekk Altinn før du gjør noe \
                                 annet, og logg inn for å fortsette." }),
        ),
        _ => (
            "feilet",
            json!({ "melding": "Altinn kunne ikke fullføre steget. Ingenting er sendt inn. \
                                 Prøv igjen." }),
        ),
    };
    run.close(kind, detail).await
}

/// The token could not be used. A filing that may have reached Altinn
/// closes as unresolved, since nothing here says what was sent.
async fn needs_new_approval(run: &mut Run<'_>) -> Result<String> {
    let past = run.past.clone();
    if status(&past) == "uavklart" {
        run.clear_grant().await?;
        return Ok("uavklart".into());
    }
    if instance_url(&past).is_some() {
        return run
            .close("uavklart", json!({ "melding": STANDING_UNKNOWN }))
            .await;
    }
    if create_unaccounted(&past) {
        return run
            .close("uavklart", json!({ "melding": CREATE_UNKNOWN }))
            .await;
    }
    run.close(
        "ma_godkjennes",
        json!({ "melding": "Innloggingen kunne ikke brukes. Logg inn på nytt for å fortsette." }),
    )
    .await
}

/// Closes a filing whose instance is not confirmed. If an earlier step may
/// still be under way, the filing only closes once the draft is gone.
async fn abort_unsent(
    run: &mut Run<'_>,
    altinn: &str,
    url: &str,
    kind: &str,
    detail: Value,
) -> Result<String> {
    run.ensure_live().await?;
    if step_unsettled(&run.past) {
        return match run.rail.client.delete_instance(altinn, url).await {
            Ok(()) => run.close(kind, detail).await,
            Err(e) => {
                eprintln!(
                    "tax return filing {}: draft not removed: {e}",
                    run.filing.id
                );
                run.close("uavklart", json!({ "melding": STANDING_UNKNOWN }))
                    .await
            }
        };
    }
    let closed = run.close(kind, detail).await?;
    if let Err(e) = run.rail.client.delete_instance(altinn, url).await {
        eprintln!(
            "tax return filing {}: draft not removed: {e}",
            run.filing.id
        );
    }
    Ok(closed)
}

/// What Skatteetaten's control objects to, as a person reads it.
fn findings(v: &regnmed_gov::tax_return::Validation) -> Vec<String> {
    v.reasons
        .iter()
        .chain(&v.deviations)
        .chain(&v.guidance)
        .filter(|s| !s.is_empty())
        .cloned()
        .collect()
}

/// Fetches the skattemelding Skatteetaten drafted, builds the envelope with
/// the approved figures and has Skatteetaten control it. The envelope and
/// the answer are stored with the `kontrollert` note, before any instance.
/// Some(status) when it closed the filing instead.
async fn control(run: &mut Run<'_>, token: &str, taxpayer: &str) -> Result<Option<String>> {
    let (pool, rail, filing) = (run.pool, run.rail, run.filing);
    let personal = personal(&run.past);
    let current = match fetch_current(&rail.tax, token, filing.year, taxpayer).await {
        Ok(current) => current,
        Err(e) => {
            eprintln!(
                "tax return filing {}: skattemelding not fetched: {e:#}",
                filing.id
            );
            return run
                .close("feilet", json!({ "melding": not_fetched(&e) }))
                .await
                .map(Some);
        }
    };
    // The owner's skattemelding, not the company's: Skatteetaten answers for
    // the number it was asked about, so this guards against a mix-up.
    if current.personal() != personal {
        return run
            .close("feilet", json!({ "melding": WRONG_RETURN }))
            .await
            .map(Some);
    }
    let spec = business_specification(pool, filing.company_id, filing.year).await?;
    // The approved figures, now with Skatteetaten's partsnummer.
    if !unchanged(pool, filing).await? {
        return run
            .close("avbrutt", json!({ "melding": LEDGER_CHANGED }))
            .await
            .map(Some);
    }
    let small =
        personal || small_company(&run.past).context("an unchanged filing states its rules")?;
    if !stated(&run.past) {
        return run
            .close("avbrutt", json!({ "melding": UNSTATED }))
            .await
            .map(Some);
    }
    let specification = render(&spec, current.party_number, small).map_err(anyhow::Error::msg)?;
    // Skatteetaten's draft with the income from the ledger. The owner's own
    // skattemelding goes back as it is: ikkeKomplett, they finish it.
    let filled = if personal {
        current.return_xml.clone()
    } else {
        match regnmed_core::tax_return::fill_corporate_return(&current.return_xml, &spec) {
            Ok(xml) => xml,
            Err(why) => {
                return run
                    .close("feilet", json!({ "melding": why }))
                    .await
                    .map(Some);
            }
        }
    };
    let current = regnmed_gov::tax_return::Current {
        return_xml: filled,
        ..current
    };
    let envelope =
        regnmed_gov::tax_return::render_request(filing.year, &current, &specification, SYSTEM_NAME);
    let validation = match rail
        .tax
        .validate(token, filing.year, taxpayer, &envelope)
        .await
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!("tax return filing {}: control failed: {e:#}", filing.id);
            return run
                .close("feilet", json!({ "melding": CONTROL_FAILED }))
                .await
                .map(Some);
        }
    };
    let mut tx = run.guarded().await?;
    store_file(
        &mut *tx,
        filing.id,
        "konvolutt",
        "application/xml",
        envelope.as_bytes(),
    )
    .await?;
    store_file(
        &mut *tx,
        filing.id,
        "validering",
        "application/xml",
        validation.response_xml.as_bytes(),
    )
    .await?;
    let id = record(
        &mut *tx,
        filing.id,
        "kontrollert",
        json!({
            "godkjent": validation.ok,
            "dokument": current.document_id,
            "dokumenttype": current.document_type,
        }),
    )
    .await?;
    run.commit_noted(tx, id).await?;
    if !validation.ok {
        return run
            .close("avvik", json!({ "avvik": findings(&validation) }))
            .await
            .map(Some);
    }
    Ok(None)
}

/// Picks up Skatteetaten's answer. Not there yet, or a failed read, leaves
/// the filing `sendt` for the next round.
async fn collect_feedback(run: &mut Run<'_>, altinn: &str) -> Result<String> {
    let Some(url) = instance_url(&run.past).map(str::to_string) else {
        return Ok("sendt".into());
    };
    let client = &run.rail.client;
    let read = async {
        let (instance, raw) = client.instance_raw(altinn, &url).await?;
        let Some(element) = instance.element(app::DATA_TYPE_FEEDBACK).cloned() else {
            return Ok(Err((instance, raw)));
        };
        let (bytes, content_type) = client.document(altinn, &url, &element).await?;
        Ok::<_, FilingError>(Ok((raw, bytes, content_type)))
    }
    .await;
    let (raw, bytes, content_type) = match read {
        Ok(Ok(answer)) => answer,
        // An ikkeKomplett submission gets no answer document: Skatteetaten
        // sets the instance's substatus to «Tilgjengelig» once the draft is
        // ready for the owner (their notebook person-enk-2022.ipynb).
        Ok(Err((instance, raw))) => {
            let label = instance.substatus().unwrap_or_default().to_string();
            if let Some(kind) = personal_answer(&label).filter(|_| personal(&run.past)) {
                store_file(
                    run.pool,
                    run.filing.id,
                    "kvittering",
                    "application/json",
                    raw.as_bytes(),
                )
                .await?;
                return run
                    .close(
                        kind,
                        json!({
                            "godkjent": (kind == "kvittert").then_some(true),
                            "avvik": [],
                            "substatus": label,
                        }),
                    )
                    .await;
            }
            if !label.is_empty() {
                eprintln!(
                    "tax return filing {}: substatus {label:?}, no answer yet",
                    run.filing.id
                );
            }
            return Ok("sendt".into());
        }
        Err(e) => {
            eprintln!("tax return filing {}: answer not read: {e}", run.filing.id);
            return Ok("sendt".into());
        }
    };
    if bytes.is_empty() {
        return Ok("sendt".into());
    }
    store_file(
        run.pool,
        run.filing.id,
        "kvittering",
        "application/json",
        raw.as_bytes(),
    )
    .await?;
    store_file(
        run.pool,
        run.filing.id,
        "tilbakemelding",
        &content_type,
        &bytes,
    )
    .await?;
    // The answer's shape is not published apart from the validation answer;
    // read as one when it is one, and kept whole either way.
    let parsed = regnmed_gov::tax_return::parse_validation(&String::from_utf8_lossy(&bytes)).ok();
    // Only an answer that reads as a rejection is one; anything else is a receipt.
    let kind = if parsed.as_ref().is_some_and(|v| !v.ok) {
        "avvist"
    } else {
        "kvittert"
    };
    run.close(
        kind,
        json!({
            "godkjent": parsed.as_ref().map(|v| v.ok),
            "avvik": parsed.as_ref().map(findings).unwrap_or_default(),
        }),
    )
    .await
}

/// What an ikkeKomplett instance's substatus says, where it says anything:
/// «Tilgjengelig» once the draft is ready for the owner, «Avvist» when
/// Skatteetaten refused it (their notebook person-enk-2022.ipynb).
fn personal_answer(label: &str) -> Option<&'static str> {
    if label.eq_ignore_ascii_case("tilgjengelig") {
        Some("kvittert")
    } else if label.eq_ignore_ascii_case("avvist") {
        Some("avvist")
    } else {
        None
    }
}

/// The confirm went through: the skattemelding is with Skatteetaten.
async fn mark_sent(run: &mut Run<'_>, altinn: &str) -> Result<String> {
    if !sent(&run.past) {
        // Without a confirm of ours standing, someone confirmed in Altinn
        // itself, and regnmed cannot say who.
        let detail = if confirm_unsettled(&run.past) {
            json!({ "name": approved_by(&run.past).map(|e| e.detail["name"].clone()) })
        } else {
            json!({ "name": null, "utenfor_regnmed": true })
        };
        run.note("sendt", detail).await?;
    }
    run.hold_for_feedback(altinn).await?;
    collect_feedback(run, altinn).await
}

/// Does what is left of an approved filing.
async fn advance(run: &mut Run<'_>) -> Result<String> {
    let (pool, rail, filing) = (run.pool, run.rail, run.filing);
    let current = status(&run.past).to_string();
    if matches!(
        current.as_str(),
        "kvittert" | "avvist" | "avvik" | "avbrutt" | "lukket_etter_kontroll"
    ) {
        return Ok(current);
    }
    let was_sent = sent(&run.past);
    let Some(Grant {
        kind,
        token,
        national_id,
    }) = usable_grant(pool, &rail.key, filing.id).await?
    else {
        if was_sent {
            return Ok(current);
        }
        return needs_new_approval(run).await;
    };
    let altinn = if kind == "altinn" {
        token.clone()
    } else {
        match rail.client.altinn_token(&token).await {
            Ok(t) => t,
            Err(e) => {
                eprintln!(
                    "tax return filing {}: token exchange failed: {e}",
                    filing.id
                );
                if was_sent {
                    run.clear_grant().await?;
                    return Ok(current);
                }
                return needs_new_approval(run).await;
            }
        }
    };
    if was_sent {
        run.hold_for_feedback(&altinn).await?;
        return collect_feedback(run, &altinn).await;
    }

    let (url, mut instance) = match instance_url(&run.past).map(str::to_string) {
        Some(url) => match rail.client.instance(&altinn, &url).await {
            Ok(instance) => (url, instance),
            Err(
                e @ FilingError::Refused {
                    status: 401 | 403, ..
                },
            ) => return stop(run, e, false).await,
            // Not knowing where it stands is not the same as not filed.
            Err(e) => return stop(run, FilingError::Unresolved(e.to_string()), true).await,
        },
        None => {
            if create_unaccounted(&run.past) {
                return run
                    .close("uavklart", json!({ "melding": CREATE_UNKNOWN }))
                    .await;
            }
            if !unchanged(pool, filing).await? {
                return run
                    .close("avbrutt", json!({ "melding": LEDGER_CHANGED }))
                    .await;
            }
            // Controlled once: the stored envelope is the one that goes. An
            // unsent filing holds the person's own ID-porten token, which is
            // what the control reads with.
            // An enkeltpersonforetak's owner number is held with the
            // ID-porten token only: without it the filing cannot go on.
            let Some(taxpayer) = taxpayer(pool, filing, &run.past, national_id.as_deref()).await?
            else {
                return needs_new_approval(run).await;
            };
            if !run.past.iter().any(|e| e.kind == "kontrollert")
                && let Some(closed) = control(run, &token, &taxpayer).await?
            {
                return Ok(closed);
            }
            // The draft of the filing this one replaced goes first, so its
            // old envelope can never be confirmed. Gone already is fine.
            if let Some(old) = predecessor_draft(&run.past) {
                run.ensure_live().await?;
                match rail.client.delete_instance(&altinn, &old).await {
                    Ok(()) | Err(FilingError::Refused { status: 404, .. }) => {}
                    Err(e) => return stop(run, e, false).await,
                }
            }
            let owner = if personal(&run.past) {
                Owner::Person(&taxpayer)
            } else {
                Owner::Organisation(&taxpayer)
            };
            run.ensure_live().await?;
            run.note("oppretter_instans", json!({})).await?;
            run.ensure_live().await?;
            let instance = match rail
                .client
                .create_instance_with(
                    &altinn,
                    owner,
                    Some(json!({ "inntektsaar": filing.year.to_string() })),
                )
                .await
            {
                Ok(instance) => instance,
                Err(e) => return stop(run, e, true).await,
            };
            let url = rail.client.instance_url(&instance.id);
            // Committed before the first upload: from here a retry resumes it.
            run.note("instans_opprettet", json!({ "url": url })).await?;
            run.has_instance = true;
            (url, instance)
        }
    };

    run.draft = Some((altinn.clone(), url.clone()));
    if instance.has_ended() || instance.task() == Some(app::TASK_FEEDBACK) {
        return mark_sent(run, &altinn).await;
    }

    if instance.task() == Some(app::TASK_FILLING) {
        if !unchanged(pool, filing).await? {
            return abort_unsent(
                run,
                &altinn,
                &url,
                "avbrutt",
                json!({ "melding": LEDGER_CHANGED }),
            )
            .await;
        }
        // Adding twice adds two, so it goes in only when the instance read
        // back does not carry it.
        if instance.element(app::DATA_TYPE_ENVELOPE).is_none() {
            let (envelope, _) = file(pool, filing.id, "konvolutt")
                .await?
                .context("a controlled filing has an envelope")?;
            run.ensure_live().await?;
            if let Err(e) = rail
                .client
                .post_data(
                    &altinn,
                    &url,
                    app::DATA_TYPE_ENVELOPE,
                    app::ENVELOPE_CONTENT_TYPE,
                    app::ENVELOPE_FILENAME,
                    envelope,
                )
                .await
            {
                return stop(run, e, false).await;
            }
        }
        run.ensure_live().await?;
        // Leaving filling only moves the instance to its confirmation; nothing
        // is filed yet, and a later run reads where it ended up.
        if let Err(e) = rail.client.process_next(&altinn, &url).await {
            let unresolved = matches!(e, FilingError::Unresolved(_));
            return stop(run, e, unresolved).await;
        }
        instance = match rail.client.instance(&altinn, &url).await {
            Ok(instance) => instance,
            Err(e) => return stop(run, FilingError::Unresolved(e.to_string()), true).await,
        };
    }

    if instance.task() != Some(app::TASK_CONFIRM) {
        return stop(
            run,
            FilingError::Unresolved("the process is not in a documented state".into()),
            true,
        )
        .await;
    }
    // Altinn said yes to a confirm: the skattemelding is not a draft to
    // delete, even though it does not read as sent. Only a person can settle it.
    if last_confirm(&run.past) == Some("bekreftelse_godtatt") {
        return run
            .close("uavklart", json!({ "melding": CONFIRMED_NOT_MOVED }))
            .await;
    }
    // Reading `Bekreftelse` does not prove an earlier confirm is dead, so it
    // is never sent again: the draft must go first.
    if confirm_unsettled(&run.past) {
        return abort_unsent(
            run,
            &altinn,
            &url,
            "avbrutt",
            json!({ "melding": CONFIRM_UNKNOWN }),
        )
        .await;
    }
    if !unchanged(pool, filing).await? {
        return abort_unsent(
            run,
            &altinn,
            &url,
            "avbrutt",
            json!({ "melding": LEDGER_CHANGED }),
        )
        .await;
    }
    let approval = run
        .past
        .iter()
        .rev()
        .find(|e| e.kind == "godkjent")
        .context("an approved filing has an approval")?;
    let confirming = json!({
        "person_id": approval.detail["person_id"],
        "name": approval.detail["name"],
    });
    // From here the skattemelding may be filed even if the answer is lost.
    run.note("bekrefter", confirming).await?;
    run.ensure_live().await?;
    match rail
        .client
        .process_action(&altinn, &url, app::ACTION_CONFIRM)
        .await
    {
        Ok(()) => run.note("bekreftelse_godtatt", json!({})).await?,
        Err(FilingError::Refused { status, body }) => {
            // Altinn refused this very confirm, so it can no longer land.
            run.note("bekreftelse_avvist", json!({ "status": status }))
                .await?;
            return stop(run, FilingError::Refused { status, body }, false).await;
        }
        Err(e) => return stop(run, e, true).await,
    }
    let moved = match rail.client.instance(&altinn, &url).await {
        Ok(instance) => instance.has_ended() || instance.task() == Some(app::TASK_FEEDBACK),
        Err(_) => false,
    };
    if !moved {
        eprintln!(
            "tax return filing {}: confirmed, but the process has not been read as sent",
            filing.id
        );
        return run
            .close("uavklart", json!({ "melding": CONFIRMED_NOT_MOVED }))
            .await;
    }
    mark_sent(run, &altinn).await
}

pub(crate) async fn run_submit(pool: &PgPool, job: &Claimed, runtime: &Runtime) -> Result<Value> {
    let rail = runtime
        .tax_return
        .as_deref()
        .context("innsending av skattemelding er ikke slått på i arbeideren")?;
    let input: SubmitInput = crate::job::json_input(pool, job.id).await?;
    let filing = get(pool, job.company_id, input.filing_id)
        .await?
        .context("ukjent innsending av skattemelding")?;
    let Some(mut run) = Run::start(pool, rail, &filing, rail.lock_wait).await? else {
        return Err(RetryLater.into());
    };
    match advance(&mut run).await {
        Ok(status) => Ok(json!({ "filing_id": filing.id, "status": status })),
        Err(e) if e.is::<LostLock>() => Err(RetryLater.into()),
        Err(e) if e.is::<StaleRun>() => {
            let now = events(pool, filing.id).await?;
            Ok(json!({ "filing_id": filing.id, "status": status(&now), "utdatert": true }))
        }
        Err(e) => Err(e),
    }
}

/// Clears tokens that ran out, and collects answers for filings already sent.
pub async fn reconcile(pool: &PgPool, rail: &Rail) -> Result<()> {
    sqlx::query("delete from tax_return_filing_grant where expires_at <= now()")
        .execute(pool)
        .await?;
    let waiting: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "select f.id, f.company_id from tax_return_filing f
         join tax_return_filing_grant g on g.filing_id = f.id
         where g.kind = 'altinn'
         order by f.created_at",
    )
    .fetch_all(pool)
    .await?;
    for (id, company_id) in waiting {
        // One filing's trouble must not stop the others.
        if let Err(e) = reconcile_one(pool, rail, id, company_id).await {
            eprintln!("tax return filing {id}: reconciliation failed: {e:#}");
        }
    }
    Ok(())
}

async fn reconcile_one(pool: &PgPool, rail: &Rail, id: Uuid, company_id: Uuid) -> Result<()> {
    let Some(filing) = get(pool, company_id, id).await? else {
        return Ok(());
    };
    let Some(mut run) = Run::start(pool, rail, &filing, std::time::Duration::ZERO).await? else {
        return Ok(());
    };
    if status(&run.past) != "sendt" {
        return run.clear_grant().await;
    }
    if let Some(Grant { token, .. }) = usable_grant(pool, &rail.key, id).await? {
        collect_feedback(&mut run, &token).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_owners_draft_is_answered_by_the_substatus() {
        assert_eq!(personal_answer("Tilgjengelig"), Some("kvittert"));
        assert_eq!(personal_answer("Avvist"), Some("avvist"));
        assert_eq!(personal_answer("Godkjent"), None);
        assert_eq!(personal_answer(""), None);
    }

    fn events(kinds: &[&str]) -> Vec<Event> {
        kinds
            .iter()
            .map(|kind| Event {
                id: Uuid::now_v7(),
                kind: kind.to_string(),
                detail: if *kind == "instans_opprettet" {
                    json!({ "url": "https://x/instances/1/g" })
                } else {
                    json!({ "name": kind })
                },
                created_at: Utc::now(),
            })
            .collect()
    }

    #[test]
    fn a_confirm_without_an_answer_is_never_sent_again() {
        let sent_once = events(&[
            "opprettet",
            "godkjent",
            "kontrollert",
            "instans_opprettet",
            "bekrefter",
            "uavklart",
        ]);
        assert!(confirm_unsettled(&sent_once));
        assert_eq!(status(&sent_once), "uavklart");
        assert!(
            can_authorize(&sent_once, false),
            "a new sign-in may read it back"
        );
        assert!(!can_abandon(&sent_once, false), "it may be filed");
        assert_eq!(approved_by(&sent_once).unwrap().kind, "bekrefter");

        let refused = events(&[
            "opprettet",
            "godkjent",
            "instans_opprettet",
            "bekrefter",
            "bekreftelse_avvist",
            "feilet",
        ]);
        assert!(
            !confirm_unsettled(&refused),
            "a refused confirm cannot land"
        );
        assert!(step_unsettled(&sent_once) && !step_unsettled(&refused));
    }

    #[test]
    fn the_control_note_never_moves_the_status() {
        assert_eq!(
            status(&events(&["opprettet", "godkjent", "kontrollert"])),
            "godkjent"
        );
    }

    #[test]
    fn a_sent_filing_waits_for_its_answer() {
        let waiting = events(&[
            "opprettet",
            "godkjent",
            "instans_opprettet",
            "bekrefter",
            "bekreftelse_godtatt",
            "sendt",
        ]);
        assert_eq!(status(&waiting), "sendt");
        assert!(
            can_authorize(&waiting, false),
            "a new sign-in collects the answer"
        );
        assert!(!can_abandon(&waiting, false));
        assert!(!can_close_unresolved(&waiting, false));
        for done in [
            "kvittert",
            "avvist",
            "avvik",
            "avbrutt",
            "lukket_etter_kontroll",
        ] {
            assert!(
                !can_authorize(&events(&["opprettet", done]), false),
                "{done}"
            );
        }
    }

    /// Seen in TT02 on 2026-12-04: the reason is Skatteetaten's, not a guess.
    #[test]
    fn a_refused_fetch_says_what_skatteetaten_said() {
        let refused: anyhow::Error = regnmed_gov::tax_return::Refused {
            status: 403,
            body: "Skatteplikt ikke registrert".into(),
        }
        .into();
        let text = not_fetched(&refused);
        assert!(text.contains("«Skatteplikt ikke registrert»"), "{text}");
        assert!(text.contains("registrert som skattepliktig"), "{text}");
        let down = not_fetched(&anyhow::anyhow!("connection reset"));
        assert!(!down.contains("connection reset"), "{down}");
        assert!(down.contains("Prøv igjen"), "{down}");
    }

    #[test]
    fn only_an_unsent_filing_can_be_abandoned() {
        assert!(can_abandon(&events(&["opprettet"]), false));
        assert!(can_abandon(
            &events(&["opprettet", "godkjent", "kontrollert", "feilet"]),
            false
        ));
        assert!(
            !can_abandon(&events(&["opprettet"]), true),
            "a job is on it"
        );
        assert!(!can_abandon(
            &events(&[
                "opprettet",
                "godkjent",
                "oppretter_instans",
                "ma_godkjennes"
            ]),
            false
        ));
        assert!(!can_authorize(
            &events(&["opprettet", "oppretter_instans", "uavklart"]),
            false
        ));
    }
}
