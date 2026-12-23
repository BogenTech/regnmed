//! The årsregnskap filed by a person (docs/aarsregnskap.md, «Godkjenn og
//! send»): Brønnøysundregistrenes Altinn app on the person's ID-porten
//! token, the way the mva-melding is filed (`vat_filing`).
//!
//! The same rule holds: **what is sent is stored before it is sent, and an
//! uncertain step is never repeated blindly.** Every file goes in with the
//! filing, hashed by the database. The instance id is committed before
//! anything is put into it. Signing is the one step that files: it is
//! noted before it is sent, and a sign without a definite answer is never
//! sent again; the draft is deleted instead, or the filing is left for a
//! person to settle in Altinn.

use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use regnmed_core::annual_accounts::{SubForm, Year};
use regnmed_core::secret::{SealingKey, open};
use regnmed_gov::altinn_app::{AppClient, FilingError, Instance};
use regnmed_gov::annual_accounts as app;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::pool::PoolConnection;
use sqlx::{PgConnection, PgExecutor, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::job::{Claimed, RetryLater, Runtime};
pub use crate::vat_filing::{ApprovalOutcome, Event, Finding, closing};
use crate::vat_filing::{bind_identity, closed_as_delivered, corrects};

const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
const LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// `systemNavn`: «a constant set by the organization operating the
/// software» (the app's own text).
pub const SYSTEM_NAME: &str = "regnmed";

pub const NEEDS_RIGHT: &str = "Personen som godkjente har ikke rett til å sende inn årsregnskapet \
    for selskapet i Altinn. Daglig leder, et styremedlem eller en annen med rett til å sende \
    inn årsregnskap for selskapet kan godkjenne.";

/// The files a filing sends, in the order they are put into the instance.
pub const SENT: [&str; 4] = ["hovedskjema", "underskjema", "noter", "revisjonsberetning"];

/// The worker's connection to the app and the key its tokens are sealed with.
pub struct Rail {
    pub client: AppClient,
    pub key: SealingKey,
    /// How long a job waits for a run that already holds the filing.
    pub lock_wait: std::time::Duration,
    /// `noteMaskinellBehandling`, required by the app and «10» or «20»,
    /// meaning NOT published (docs/aarsregnskap.md). None until a person
    /// sets it from Brønnøysundregistrene's answer, and then nothing is
    /// filed: the value is never guessed.
    pub machine_note_code: Option<String>,
    /// The day a correction is judged by. A field so the tests outlive the
    /// limit.
    pub today: fn() -> NaiveDate,
}

impl Rail {
    /// On when `AARSREGNSKAP_APP_URL` is set, which needs
    /// `IDPORTEN_SEALING_KEY` too.
    pub fn from_env() -> Result<Option<Self>> {
        let Some(instances) = app::instances_url_from_env() else {
            return Ok(None);
        };
        let key = std::env::var("IDPORTEN_SEALING_KEY")
            .context("AARSREGNSKAP_APP_URL needs IDPORTEN_SEALING_KEY")?;
        let platform = std::env::var("ALTINN_PLATFORM_URL")
            .unwrap_or_else(|_| "https://platform.tt02.altinn.no".into());
        Ok(Some(Self {
            client: AppClient::new(platform, instances),
            key: SealingKey::from_hex(&key)?,
            lock_wait: LOCK_WAIT,
            machine_note_code: machine_note_code(
                std::env::var("AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING").ok(),
            )?,
            today: || Utc::now().date_naive(),
        }))
    }
}

fn machine_note_code(value: Option<String>) -> Result<Option<String>> {
    match value.map(|v| v.trim().to_string()) {
        None => Ok(None),
        Some(v) if v == "10" || v == "20" => Ok(Some(v)),
        Some(v) => {
            anyhow::bail!("AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING must be 10 or 20, not {v:?}")
        }
    }
}

/// One year's figures as the ledger stands.
async fn year_figures(pool: &PgPool, company_id: Uuid, year: i32) -> Result<Year> {
    let (start, end) = regnmed_core::fiscal_year::period(year).context("invalid year")?;
    let income = crate::balance_lines(pool, company_id, Some(start), end, None, None).await?;
    let balance = crate::balance_lines(pool, company_id, None, end, None, None).await?;
    let dividends =
        crate::year_end::dividends_for_the_year(pool, company_id, year, &income).await?;
    Ok(Year::from_ledger(year, &income, &balance, &dividends))
}

/// The underskjema as the ledger stands on `today`, with last year's
/// comparative figures when the ledger has them (rskl. § 6-6).
pub async fn sub_form(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    today: NaiveDate,
    employees_fte: Option<String>,
) -> Result<SubForm> {
    let (_, end) = regnmed_core::fiscal_year::period(year).context("invalid year")?;
    let mut this_year = year_figures(pool, company_id, year).await?;
    if today <= end {
        this_year
            .obstacles
            .insert(0, format!("Regnskapsåret {year} er ikke over."));
    }
    // Kept when it has obstacles even if nothing could be placed, so an
    // unplaced balance last year is shown rather than dropped.
    let last_year = Some(year_figures(pool, company_id, year - 1).await?)
        .filter(|l| !l.is_empty() || !l.obstacles.is_empty());
    Ok(SubForm {
        this_year,
        last_year,
        employees_fte,
    })
}

#[derive(Debug, Clone)]
pub struct Filing {
    pub id: Uuid,
    pub company_id: Uuid,
    pub year: i32,
    pub employees_fte: String,
    pub requested_by: String,
    pub created_at: DateTime<Utc>,
}

/// A file to send, as the person approves it.
pub struct SentFile {
    pub name: &'static str,
    pub content_type: &'static str,
    pub content: Vec<u8>,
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

/// Status is the latest event. Signing is noted before it is sent, so the
/// note and Altinn's answer to it only help the work along.
pub fn status(events: &[Event]) -> &str {
    events
        .iter()
        .rev()
        .find(|e| {
            !matches!(
                e.kind.as_str(),
                "signerer" | "signering_avvist" | "signering_godtatt"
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

/// Altinn's answer to the latest sign: `signerer` alone means none came.
fn last_sign(events: &[Event]) -> Option<&str> {
    events
        .iter()
        .rev()
        .find(|e| {
            matches!(
                e.kind.as_str(),
                "signerer" | "signering_avvist" | "signering_godtatt"
            )
        })
        .map(|e| e.kind.as_str())
}

/// A sign was sent and Altinn has not definitely refused that very call,
/// so it may still land, or (accepted) has landed. No later read or
/// failure changes that.
fn sign_unsettled(events: &[Event]) -> bool {
    matches!(last_sign(events), Some("signerer" | "signering_godtatt"))
}

fn step_unsettled(events: &[Event]) -> bool {
    events.iter().any(|e| e.kind == "uavklart") || sign_unsettled(events)
}

/// Who stands behind the filing: the person whose token signed, once a
/// sign has been sent, and until then the latest approval.
pub fn approved_by(events: &[Event]) -> Option<&Event> {
    let kind = if events.iter().any(|e| e.kind == "signert") || sign_unsettled(events) {
        "signerer"
    } else {
        "godkjent"
    };
    events.iter().rev().find(|e| e.kind == kind)
}

pub fn can_authorize(events: &[Event], job_open: bool) -> bool {
    match status(events) {
        "opprettet" | "feilet" | "ma_godkjennes" => !job_open,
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
        employees_fte: row.get("employees_fte"),
        requested_by: row.get("requested_by"),
        created_at: row.get("created_at"),
    }
}

const COLUMNS: &str = "id, company_id, year, employees_fte, requested_by, created_at";

pub async fn get(pool: &PgPool, company_id: Uuid, id: Uuid) -> Result<Option<Filing>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select {COLUMNS} from annual_accounts_filing where id = $1 and company_id = $2"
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
        "select {COLUMNS} from annual_accounts_filing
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
        "select id, kind, detail, created_at from annual_accounts_filing_event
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

async fn record<'e>(
    executor: impl PgExecutor<'e>,
    filing_id: Uuid,
    kind: &str,
    detail: Value,
) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into annual_accounts_filing_event (id, filing_id, kind, detail, created_at)
         values ($1, $2, $3, $4, clock_timestamp())
         on conflict (filing_id) where kind = 'signert' do nothing",
    )
    .bind(id)
    .bind(filing_id)
    .bind(kind)
    .bind(detail)
    .execute(executor)
    .await?;
    Ok(id)
}

async fn store_file<'e>(
    executor: impl PgExecutor<'e>,
    filing_id: Uuid,
    name: &str,
    content_type: &str,
    content: &[u8],
) -> Result<()> {
    sqlx::query(
        "insert into annual_accounts_filing_file
             (filing_id, name, sent, content_type, content, sha256)
         values ($1, $2, $3, $4, $5, sha256($5)) on conflict do nothing",
    )
    .bind(filing_id)
    .bind(name)
    .bind(SENT.contains(&name))
    .bind(content_type)
    .bind(content)
    .execute(executor)
    .await?;
    Ok(())
}

pub async fn files(pool: &PgPool, filing_id: Uuid) -> Result<Vec<FileMeta>> {
    let rows = sqlx::query(
        "select name, sent, content_type, sha256, octet_length(content)::bigint as size
         from annual_accounts_filing_file where filing_id = $1 order by sent desc, name",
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
        "select content, content_type from annual_accounts_filing_file
         where filing_id = $1 and name = $2",
    )
    .bind(filing_id)
    .bind(name)
    .fetch_optional(executor)
    .await?;
    Ok(row.map(|r| (r.get("content"), r.get("content_type"))))
}

/// The revisjon report's account of the årsregnskap filed from regnmed
/// (docs/revisjon.md): every stored file re-hashed, and its SHA-256 printed
/// so the revisor can compare the download. As `vat_filing::audit_check`.
pub async fn audit_check(pool: &PgPool, company_id: Uuid) -> Result<regnmed_core::audit::Check> {
    let filings = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select {COLUMNS} from annual_accounts_filing
         where company_id = $1 order by year, created_at"
    )))
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let (mut lines, mut problems, mut other) = (Vec::new(), Vec::new(), 0);
    for filing in filings.iter().map(filing_from) {
        let year = filing.year;
        let mut hashes = Vec::new();
        for meta in files(pool, filing.id).await? {
            let (content, _) = file(pool, filing.id, &meta.name)
                .await?
                .context("a listed file is missing")?;
            if hex::encode(regnmed_core::hash::sha256(&content)) != meta.sha256 {
                problems.push(format!(
                    "{year}: {} stemmer ikke med hashen den ble lagret med",
                    meta.name
                ));
            }
            hashes.push(format!("{} sha256 {}", meta.name, meta.sha256));
        }
        let hashes = hashes.join(", ");
        let events = events(pool, filing.id).await?;
        // The last filing for a year is the one that counts.
        let year = match corrects(&events) {
            Some(_) => format!("{year} (korrigert årsregnskap)"),
            None => year.to_string(),
        };
        let by = approved_by(&events)
            .and_then(|e| e.detail["name"].as_str())
            .unwrap_or("ukjent");
        match status(&events) {
            "signert" => lines.push(format!("{year} signert av {by}; {hashes}")),
            "uavklart" => problems.push(format!(
                "{year} er uavklart: ingen vet om årsregnskapet ble signert i Altinn"
            )),
            "lukket_etter_kontroll" if closed_as_delivered(&events) => {
                lines.push(format!(
                    "{year} levert ifølge personens kontroll i Altinn, regnmed har ikke kvitteringen; {hashes}"
                ))
            }
            // Final and not filed.
            "avbrutt" | "lukket_etter_kontroll" => other += 1,
            open if sign_unsettled(&events) => lines.push(format!(
                "{year} står som {open}, men signeringen er sendt uten svar og årsregnskapet kan \
                 være levert; {hashes}"
            )),
            open if may_have_reached_altinn(&events) => lines.push(format!(
                "{year} står som {open} med et usignert utkast i Altinn; {hashes}"
            )),
            _ => other += 1,
        }
    }
    if other > 0 {
        lines.push(format!("{other} forsøk som ikke ble sendt"));
    }
    Ok(regnmed_core::audit::Check {
        name: "Årsregnskap".into(),
        ok: problems.is_empty(),
        detail: if filings.is_empty() {
            "ikke noe årsregnskap er sendt fra regnmed".into()
        } else {
            problems
                .into_iter()
                .chain(lines)
                .collect::<Vec<_>>()
                .join("; ")
        },
    })
}

async fn lock_year(conn: &mut PgConnection, company_id: Uuid, year: i32) -> Result<()> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("annual_accounts_filing:{company_id}:{year}"))
        .execute(conn)
        .await?;
    Ok(())
}

/// Serializes everything that adds to a filing's history.
async fn lock_writes(conn: &mut PgConnection, filing_id: Uuid) -> Result<()> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("annual_accounts_filing_events:{filing_id}"))
        .execute(conn)
        .await?;
    Ok(())
}

pub fn run_lock_key(filing_id: Uuid) -> String {
    format!("annual_accounts_filing_run:{filing_id}")
}

pub fn dedup_key(filing_id: Uuid) -> String {
    format!("annual_accounts_filing:{filing_id}")
}

pub async fn job_open<'e>(
    executor: impl PgExecutor<'e>,
    company_id: Uuid,
    filing_id: Uuid,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from job
         where company_id = $1 and kind = 'annual_accounts_submit' and dedup_key = $2
           and status in ('queued', 'running'))",
    )
    .bind(company_id)
    .bind(dedup_key(filing_id))
    .fetch_one(executor)
    .await?)
}

/// Whether the filing's files are exactly these.
async fn same_files(conn: &mut PgConnection, filing_id: Uuid, files: &[SentFile]) -> Result<bool> {
    let mut stored: Vec<(String, Vec<u8>)> = sqlx::query_as(
        "select name, sha256 from annual_accounts_filing_file where filing_id = $1 and sent",
    )
    .bind(filing_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut given: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|f| {
            (
                f.name.to_string(),
                regnmed_core::hash::sha256(&f.content).to_vec(),
            )
        })
        .collect();
    stored.sort();
    given.sort();
    Ok(stored == given)
}

/// Whether the ledger still produces exactly the stored underskjema.
pub async fn unchanged(pool: &PgPool, filing: &Filing) -> Result<bool> {
    let (stored, _) = file(pool, filing.id, "underskjema")
        .await?
        .context("a filing has an underskjema")?;
    let form = sub_form(
        pool,
        filing.company_id,
        filing.year,
        Utc::now().date_naive(),
        Some(filing.employees_fte.clone()),
    )
    .await?;
    Ok(regnmed_core::annual_accounts::render_sub_form(&form)
        .is_ok_and(|xml| xml.as_bytes() == stored.as_slice()))
}

pub enum Prepared {
    Ready(Filing),
    /// Why this year cannot be filed now, in the user's language.
    Refused(String),
}

/// Signed, or found delivered by a person.
pub fn delivered(events: &[Event]) -> bool {
    status(events) == "signert" || closed_as_delivered(events)
}

/// The last day regnmed sends a correction. Brønnøysundregistrene takes one
/// until five months after the filing deadline (31 July); later they want an
/// explanation, the minutes and a new auditor's report, sent in Altinn.
fn last_correction_day(year: i32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year + 1, 12, 31)
}

/// The latest delivered filing of a year, if any.
async fn delivered_filing(
    conn: &mut PgConnection,
    company_id: Uuid,
    year: i32,
) -> Result<Option<Uuid>> {
    for filing in list(&mut *conn, company_id, year).await? {
        if delivered(&events(&mut *conn, filing.id).await?) {
            return Ok(Some(filing.id));
        }
    }
    Ok(None)
}

/// Why a year takes no correction from regnmed any more, if it does not.
async fn correction_closed(
    conn: &mut PgConnection,
    company_id: Uuid,
    year: i32,
    today: NaiveDate,
) -> Result<Option<String>> {
    if last_correction_day(year).is_none_or(|last| today > last) {
        return Ok(Some(format!(
            "Fristen for å korrigere årsregnskapet for {year} uten begrunnelse gikk ut 31.12.{}. \
             Send korrigeringen i Altinn med begrunnelse og ny protokoll fra generalforsamlingen.",
            year + 1
        )));
    }
    if delivered_filing(&mut *conn, company_id, year + 1)
        .await?
        .is_some()
    {
        return Ok(Some(format!(
            "Årsregnskapet for {} er sendt inn, så {year} kan ikke korrigeres fra regnmed. \
             Kontakt Brønnøysundregistrene.",
            year + 1
        )));
    }
    Ok(None)
}

/// Why a stored correction may not be signed now: one that stood open while
/// the limit passed. A sign already sent is let through, since the next
/// sign-in only reads what became of it and never signs again.
pub async fn correction_refused(
    pool: &PgPool,
    filing: &Filing,
    events: &[Event],
    today: NaiveDate,
) -> Result<Option<String>> {
    if corrects(events).is_none() || delivered(events) || sign_unsettled(events) {
        return Ok(None);
    }
    let mut conn = pool.acquire().await?;
    correction_closed(&mut conn, filing.company_id, filing.year, today).await
}

/// The delivered filing a correction may replace, or why there is none.
async fn correctable(
    conn: &mut PgConnection,
    company_id: Uuid,
    year: i32,
    files: &[SentFile],
    today: NaiveDate,
) -> Result<std::result::Result<Uuid, String>> {
    let Some(earlier) = delivered_filing(&mut *conn, company_id, year).await? else {
        return Ok(Err(format!(
            "Årsregnskapet for {year} er ikke sendt fra regnmed, så det er ingenting å korrigere her."
        )));
    };
    if let Some(why) = correction_closed(&mut *conn, company_id, year, today).await? {
        return Ok(Err(why));
    }
    if same_files(&mut *conn, earlier, files).await? {
        return Ok(Err(
            "Årsregnskapet og vedleggene er like dem som er sendt inn, så det er ingenting å korrigere."
                .into(),
        ));
    }
    Ok(Ok(earlier))
}

/// The filing to approve for a year: the open one if its files are
/// unchanged, otherwise a new one. A year whose last attempt may have been
/// filed is refused; a filed year takes only a stated correction, a new
/// complete årsregnskap.
#[allow(clippy::too_many_arguments)]
pub async fn prepare(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    employees_fte: &str,
    files: &[SentFile],
    correct: bool,
    today: NaiveDate,
    person_id: Uuid,
    requested_by: &str,
) -> Result<Prepared> {
    let mut tx = pool.begin().await?;
    // Two clicks at once must not store two filings for the same year.
    lock_year(&mut tx, company_id, year).await?;
    let mut created = json!({});
    if correct {
        match correctable(&mut tx, company_id, year, files, today).await? {
            Ok(earlier) => created["korrigerer"] = json!(earlier),
            Err(why) => return Ok(Prepared::Refused(why)),
        }
    } else if delivered_filing(&mut tx, company_id, year).await?.is_some() {
        return Ok(Prepared::Refused(format!(
            "Årsregnskapet for {year} er sendt inn. Vil du endre det, sender du et korrigert årsregnskap."
        )));
    }
    let earlier = list(&mut *tx, company_id, year).await?;
    if let Some(latest) = earlier.first() {
        lock_writes(&mut tx, latest.id).await?;
        let past = events(&mut *tx, latest.id).await?;
        match status(&past) {
            "godkjent" | "oppretter_instans" | "instans_opprettet" | "uavklart" => {
                return Ok(Prepared::Refused(
                    "Årsregnskapet for året er under innsending. Se status under.".into(),
                ));
            }
            "opprettet" | "feilet" | "ma_godkjennes" => {
                if latest.employees_fte == employees_fte
                    && same_files(&mut tx, latest.id, files).await?
                {
                    tx.commit().await?;
                    return Ok(Prepared::Ready(latest.clone()));
                }
                // Never filed: a sign was never sent, or it would stand as
                // uavklart. The new filing's worker deletes the old draft
                // with its own token before it creates anything, so old
                // notes are never signed in place of new ones.
                // A filing replaced before its worker ran still owes its own
                // predecessor's draft: pass that on, or it is forgotten.
                let draft = instance_url(&past)
                    .map(str::to_string)
                    .or_else(|| predecessor_draft(&past));
                // A refused sign cannot land; only one without an answer, or
                // one Altinn accepted, keeps the draft out of reach.
                if draft.is_some() && sign_unsettled(&past) {
                    return Ok(Prepared::Refused(
                        "Den forrige innsendingen ble sendt til signering i Altinn. Sjekk \
                         Altinn før du starter en ny."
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
                    created["erstatter"] = json!(latest.id);
                    created["utkast"] = json!(url);
                }
                sqlx::query("delete from annual_accounts_filing_grant where filing_id = $1")
                    .bind(latest.id)
                    .execute(&mut *tx)
                    .await?;
            }
            _ => {}
        }
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into annual_accounts_filing
             (id, company_id, year, employees_fte, requested_by_person, requested_by)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(company_id)
    .bind(year)
    .bind(employees_fte)
    .bind(person_id)
    .bind(requested_by)
    .execute(&mut *tx)
    .await?;
    for f in files {
        store_file(&mut *tx, id, f.name, f.content_type, &f.content).await?;
    }
    record(&mut *tx, id, "opprettet", created).await?;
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
    sqlx::query("delete from annual_accounts_filing_grant where expires_at <= now()")
        .execute(pool)
        .await?;
    sqlx::query(
        "insert into annual_accounts_filing_grant
             (filing_id, person_id, kind, state_sha256, sealed, expires_at)
         values ($1, $2, 'innlogging', $3, $4, $5)
         on conflict (filing_id) do update
         set person_id = excluded.person_id, kind = excluded.kind,
             state_sha256 = excluded.state_sha256, sealed = excluded.sealed,
             expires_at = excluded.expires_at",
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
        "delete from annual_accounts_filing_grant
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
        "insert into annual_accounts_filing_grant (filing_id, person_id, kind, sealed, expires_at)
         values ($1, $2, 'idporten', $3, $4)
         on conflict (filing_id) do update
         set person_id = excluded.person_id, kind = 'idporten', state_sha256 = null,
             sealed = excluded.sealed, expires_at = excluded.expires_at",
    )
    .bind(filing.id)
    .bind(approver.person_id)
    .bind(sealed_token)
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
        crate::job::Kind::AnnualAccountsSubmit,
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
    sqlx::query("delete from annual_accounts_filing_grant where filing_id = $1")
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
    sqlx::query("delete from annual_accounts_filing_grant where filing_id = $1")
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

/// One worker's turn with a filing, as `vat_filing`'s: a session lock on its
/// own connection, and every write first checks that nothing was added
/// since the run's last one.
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
            "select id from annual_accounts_filing_event where filing_id = $1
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

    async fn note(&mut self, kind: &str, detail: Value) -> Result<()> {
        let mut tx = self.guarded().await?;
        let id = record(&mut *tx, self.filing.id, kind, detail).await?;
        tx.commit().await?;
        self.last = Some(id);
        self.past = events(self.pool, self.filing.id).await?;
        Ok(())
    }

    /// Ends this run's use of the token with this status.
    async fn close(&mut self, kind: &str, detail: Value) -> Result<String> {
        let mut tx = self.guarded().await?;
        let id = record(&mut *tx, self.filing.id, kind, detail).await?;
        sqlx::query("delete from annual_accounts_filing_grant where filing_id = $1")
            .bind(self.filing.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.last = Some(id);
        Ok(kind.to_string())
    }

    async fn clear_grant(&self) -> Result<()> {
        let mut tx = self.guarded().await?;
        sqlx::query("delete from annual_accounts_filing_grant where filing_id = $1")
            .bind(self.filing.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

async fn usable_grant(pool: &PgPool, key: &SealingKey, filing_id: Uuid) -> Result<Option<String>> {
    let sealed: Option<Vec<u8>> = sqlx::query_scalar(
        "select sealed from annual_accounts_filing_grant
         where filing_id = $1 and kind = 'idporten' and expires_at > now()",
    )
    .bind(filing_id)
    .fetch_optional(pool)
    .await?;
    sealed
        .map(|s| Ok(String::from_utf8(open(key, &s)?)?))
        .transpose()
}

const CREATE_UNKNOWN: &str =
    "Vi vet ikke om Altinn opprettet innsendingen. Sjekk Altinn før du starter på nytt.";
const STANDING_UNKNOWN: &str = "Vi vet ikke hvor innsendingen står i Altinn. Sjekk Altinn før du \
    gjør noe annet.";
const SIGN_UNKNOWN: &str = "Signeringen fikk ikke sikkert svar, så utkastet er slettet i Altinn \
    og ingenting ble sendt inn. Godkjenn årsregnskapet på nytt.";
const SIGNED_NOT_ENDED: &str = "Altinn godtok signeringen, men innsendingen står ikke som \
    avsluttet. Sjekk årsregnskapet i Altinn før du gjør noe annet.";
const REFUSED_DRAFT: &str = "Altinn avviste et steg i innsendingen, så utkastet er slettet og \
    ingenting ble sendt inn. Rett det som er feil og start en ny innsending.";
const LEDGER_CHANGED: &str = "Regnskapet er endret, så årsregnskapet ble ikke sendt inn. \
    Godkjenn det på nytt.";

/// Ends the run on a failed call. Only a step that changes something can
/// leave the filing uncertain; a refusal or a failed read cannot.
async fn stop(run: &mut Run<'_>, error: FilingError, changes_state: bool) -> Result<String> {
    eprintln!("annual accounts filing {}: {error}", run.filing.id);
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

/// Closes a filing whose instance is not signed. If an earlier step may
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
                    "annual accounts filing {}: draft not removed: {e}",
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
            "annual accounts filing {}: draft not removed: {e}",
            run.filing.id
        );
    }
    Ok(closed)
}

/// Puts the stored files into the instance. The forms replace what the app
/// created; an attachment is added only when the instance does not already
/// carry one by that name, so a retry does not add it twice.
async fn fill(
    run: &mut Run<'_>,
    altinn: &str,
    url: &str,
    instance: &Instance,
) -> Result<Result<(), FilingError>> {
    let client = &run.rail.client;
    for (data_type, name) in [
        (app::DATA_TYPE_MAIN_FORM, "hovedskjema"),
        (app::DATA_TYPE_SUB_FORM, "underskjema"),
    ] {
        let Some(element) = instance.element(data_type) else {
            return Ok(Err(FilingError::Refused {
                status: 422,
                body: format!("the instance has no {data_type} element"),
            }));
        };
        let (bytes, content_type) = file(run.pool, run.filing.id, name)
            .await?
            .with_context(|| format!("a filing has a {name}"))?;
        let element_id = element.id.clone();
        run.ensure_live().await?;
        if let Err(e) = client
            .put_data(altinn, url, &element_id, &content_type, bytes)
            .await
        {
            return Ok(Err(e));
        }
    }
    for name in ["noter", "revisjonsberetning"] {
        let Some((bytes, content_type)) = file(run.pool, run.filing.id, name).await? else {
            continue;
        };
        let filename = format!("{name}.pdf");
        if instance.data.iter().any(|d| {
            d.data_type == app::DATA_TYPE_ATTACHMENT && d.filename.as_deref() == Some(&filename)
        }) {
            continue;
        }
        run.ensure_live().await?;
        if let Err(e) = client
            .post_data(
                altinn,
                url,
                app::DATA_TYPE_ATTACHMENT,
                &content_type,
                &filename,
                bytes,
            )
            .await
        {
            return Ok(Err(e));
        }
    }
    Ok(Ok(()))
}

/// The form is signed: keep what Altinn holds of it, then close. A file
/// that cannot be read now is named as missing; the filing is signed
/// either way. The signature document names the signer by national ID, so
/// only its hash is kept, on the event.
async fn finish(run: &mut Run<'_>, altinn: &str, url: &str) -> Result<String> {
    let client = &run.rail.client;
    let mut missing = Vec::new();
    let mut signature = None;
    match client.instance_raw(altinn, url).await {
        Ok((instance, raw)) => {
            store_file(
                run.pool,
                run.filing.id,
                "kvittering",
                "application/json",
                raw.as_bytes(),
            )
            .await?;
            let read = |data_type| {
                let element = instance.element(data_type).cloned();
                async move {
                    match element {
                        Some(element) => client.document(altinn, url, &element).await.ok(),
                        None => None,
                    }
                    .filter(|(bytes, _)| !bytes.is_empty())
                }
            };
            match read(app::DATA_TYPE_PDF).await {
                Some((bytes, content_type)) => {
                    store_file(run.pool, run.filing.id, "skjema_pdf", &content_type, &bytes).await?
                }
                None => missing.push("skjema_pdf"),
            }
            match read(app::DATA_TYPE_SIGNATURE).await {
                Some((bytes, _)) => {
                    signature = Some(hex::encode(regnmed_core::hash::sha256(&bytes)))
                }
                None => missing.push("signatur"),
            }
        }
        Err(e) => {
            eprintln!(
                "annual accounts filing {}: receipt not read: {e}",
                run.filing.id
            );
            missing.extend(["kvittering", "skjema_pdf", "signatur"]);
        }
    }
    let signer = approved_by(&run.past).map(|e| e.detail["name"].clone());
    run.close(
        "signert",
        json!({ "name": signer, "signatur_sha256": signature, "mangler": missing }),
    )
    .await
}

/// Does what is left of an approved filing.
async fn advance(run: &mut Run<'_>) -> Result<String> {
    let (pool, rail, filing) = (run.pool, run.rail, run.filing);
    let current = status(&run.past).to_string();
    if matches!(
        current.as_str(),
        "signert" | "avvik" | "avbrutt" | "lukket_etter_kontroll"
    ) {
        return Ok(current);
    }
    let Some(token) = usable_grant(pool, &rail.key, filing.id).await? else {
        return needs_new_approval(run).await;
    };
    let altinn = match rail.client.altinn_token(&token).await {
        Ok(t) => t,
        Err(e) => {
            eprintln!(
                "annual accounts filing {}: token exchange failed: {e}",
                filing.id
            );
            return needs_new_approval(run).await;
        }
    };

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
            // The draft of the filing this one replaced goes first, so its
            // old files can never be signed. Gone already is fine.
            if let Some(old) = predecessor_draft(&run.past) {
                run.ensure_live().await?;
                match rail.client.delete_instance(&altinn, &old).await {
                    Ok(()) | Err(FilingError::Refused { status: 404, .. }) => {}
                    Err(e) => return stop(run, e, false).await,
                }
            }
            let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
                .bind(filing.company_id)
                .fetch_one(pool)
                .await?;
            run.ensure_live().await?;
            run.note("oppretter_instans", json!({})).await?;
            run.ensure_live().await?;
            let instance = match rail.client.create_instance(&altinn, &orgnumber).await {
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
    if instance.has_ended() {
        return finish(run, &altinn, &url).await;
    }

    if instance.task() == Some(app::TASK_FILLING) {
        if let Err(e) = fill(run, &altinn, &url, &instance).await? {
            return stop(run, e, false).await;
        }
        // The app's own rules, read-only: a refusal here leaves nothing sent.
        let errors = match rail.client.validate(&altinn, &url).await {
            Ok(errors) => errors,
            Err(e) => return stop(run, e, false).await,
        };
        if !errors.is_empty() {
            return abort_unsent(run, &altinn, &url, "avvik", json!({ "avvik": errors })).await;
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
        run.ensure_live().await?;
        // Confirming only moves the form to signing; nothing is filed yet,
        // and a later run reads where it ended up.
        if let Err(e) = rail
            .client
            .process_action(&altinn, &url, app::ACTION_CONFIRM)
            .await
        {
            let unresolved = matches!(e, FilingError::Unresolved(_));
            return stop(run, e, unresolved).await;
        }
        instance = match rail.client.instance(&altinn, &url).await {
            Ok(instance) => instance,
            Err(e) => return stop(run, FilingError::Unresolved(e.to_string()), true).await,
        };
    }

    if instance.task() != Some(app::TASK_SIGNING) {
        return stop(
            run,
            FilingError::Unresolved("the process is not in a documented state".into()),
            true,
        )
        .await;
    }
    // Altinn said yes to a sign: the form is not a draft to delete, even
    // though it does not read as ended. Only a person can settle it.
    if last_sign(&run.past) == Some("signering_godtatt") {
        return run
            .close("uavklart", json!({ "melding": SIGNED_NOT_ENDED }))
            .await;
    }
    // Reading `Signering` does not prove an earlier sign is dead, so it is
    // never sent again: the draft must go first.
    if sign_unsettled(&run.past) {
        return abort_unsent(
            run,
            &altinn,
            &url,
            "avbrutt",
            json!({ "melding": SIGN_UNKNOWN }),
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
    let signing = json!({
        "person_id": approval.detail["person_id"],
        "name": approval.detail["name"],
    });
    // From here the signature may land even if its answer is lost.
    run.note("signerer", signing).await?;
    run.ensure_live().await?;
    match rail
        .client
        .process_action(&altinn, &url, app::ACTION_SIGN)
        .await
    {
        Ok(()) => run.note("signering_godtatt", json!({})).await?,
        Err(FilingError::Refused { status, body }) => {
            // Altinn refused this very sign, so it can no longer land.
            run.note("signering_avvist", json!({ "status": status }))
                .await?;
            return stop(run, FilingError::Refused { status, body }, false).await;
        }
        Err(e) => return stop(run, e, true).await,
    }
    let ended = match rail.client.instance(&altinn, &url).await {
        Ok(instance) => instance.has_ended(),
        Err(_) => false,
    };
    if !ended {
        eprintln!(
            "annual accounts filing {}: signed, but the process has not been read as ended",
            filing.id
        );
        return run
            .close("uavklart", json!({ "melding": SIGNED_NOT_ENDED }))
            .await;
    }
    finish(run, &altinn, &url).await
}

pub(crate) async fn run_submit(pool: &PgPool, job: &Claimed, runtime: &Runtime) -> Result<Value> {
    let rail = runtime
        .annual_accounts
        .as_deref()
        .context("innsending av årsregnskap er ikke slått på i arbeideren")?;
    let input: SubmitInput = crate::job::json_input(pool, job.id).await?;
    let filing = get(pool, job.company_id, input.filing_id)
        .await?
        .context("ukjent innsending av årsregnskap")?;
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_sign_without_an_answer_is_never_sent_again() {
        let sent = events(&[
            "opprettet",
            "godkjent",
            "instans_opprettet",
            "signerer",
            "uavklart",
        ]);
        assert!(sign_unsettled(&sent));
        assert_eq!(status(&sent), "uavklart");
        assert!(
            can_authorize(&sent, false),
            "a new sign-in may read it back"
        );
        assert!(!can_abandon(&sent, false), "it may be filed");
        assert_eq!(approved_by(&sent).unwrap().kind, "signerer");

        let refused = events(&[
            "opprettet",
            "godkjent",
            "instans_opprettet",
            "signerer",
            "signering_avvist",
            "feilet",
        ]);
        assert!(!sign_unsettled(&refused), "a refused sign cannot land");
        let accepted = events(&[
            "opprettet",
            "godkjent",
            "instans_opprettet",
            "signerer",
            "signering_godtatt",
            "uavklart",
        ]);
        assert!(
            sign_unsettled(&accepted),
            "an accepted sign is never undone"
        );
        assert_eq!(last_sign(&accepted), Some("signering_godtatt"));
        assert_eq!(status(&accepted), "uavklart");
        assert!(step_unsettled(&sent) && !step_unsettled(&refused));
    }

    #[test]
    fn only_an_unsent_filing_can_be_abandoned() {
        assert!(can_abandon(&events(&["opprettet"]), false));
        // A definite refusal of the create accounts for it.
        assert!(can_abandon(
            &events(&["opprettet", "godkjent", "oppretter_instans", "feilet"]),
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
        assert!(!can_abandon(
            &events(&["opprettet", "godkjent", "instans_opprettet", "feilet"]),
            false
        ));
        for done in ["signert", "avvik", "avbrutt", "lukket_etter_kontroll"] {
            assert!(
                !can_authorize(&events(&["opprettet", done]), false),
                "{done}"
            );
        }
        assert!(
            !can_authorize(
                &events(&["opprettet", "oppretter_instans", "uavklart"]),
                false
            ),
            "nothing to read back without an instance"
        );
    }

    #[test]
    fn the_note_code_is_never_guessed() {
        assert_eq!(machine_note_code(None).unwrap(), None);
        assert_eq!(
            machine_note_code(Some(" 20 ".into())).unwrap().as_deref(),
            Some("20")
        );
        assert!(machine_note_code(Some("30".into())).is_err());
        assert!(machine_note_code(Some(String::new())).is_err());
    }
}
