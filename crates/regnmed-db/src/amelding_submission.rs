//! The a-melding submission record (migration 0074, docs/lonn.md).
//!
//! The rule the record exists for: **what is sent is stored before it is
//! sent.** Skatteetaten adds meldinger for the same month together, so
//!
//! - a retry of a submission that never got a receipt resends the SAME
//!   body with the SAME idempotency key (Skatteetaten then answers with the
//!   first receipt instead of counting it twice), and
//! - once a submission has a receipt, its run (or month) can only be sent again as an
//!   explicit replacement (`erstatterMeldingsId`), never as a second
//!   melding.
//!
//! Status is computed from the insert-only event log, never stored.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// What an a-melding is built from.
#[derive(Debug, Clone, Copy)]
pub enum Source {
    /// A stored payroll run.
    Run(Uuid),
    /// A month without a payroll run (any day in it): the arbeidsforhold
    /// alone, F108.
    Month(NaiveDate),
}

impl Source {
    fn run_id(self) -> Option<Uuid> {
        match self {
            Self::Run(id) => Some(id),
            Self::Month(_) => None,
        }
    }

    fn period(self) -> Option<String> {
        match self {
            Self::Run(_) => None,
            Self::Month(m) => Some(m.format("%Y-%m").to_string()),
        }
    }
}

/// The submissions for one source: a run's own, or a month's run-less ones.
const FOR_SOURCE: &str = "s.company_id = $1
     and (($2::uuid is not null and s.run_id = $2)
          or ($2::uuid is null and s.run_id is null and s.period = $3))";

/// Skatteetaten has not answered `avvist` on submission `alias`: a rejected
/// melding never counted, so the one before it still stands. One answer
/// covers a month, so the verdict can be stored on another submission.
pub(crate) fn not_rejected(alias: &str) -> String {
    format!(
        "not exists (select 1 from amelding_submission_event fe
                      join amelding_submission fs on fs.id = fe.submission_id
                     where fs.company_id = {alias}.company_id and fe.kind = 'feedback'
                       and jsonb_path_exists(fe.detail,
                           '$.mottak[*].mottattLeveranse[*]
                            ? (@.meldingsId == $id && @.mottakstatus == \"avvist\")',
                           jsonb_build_object('id', {alias}.melding_id)))"
    )
}

/// Skatteetaten holds submission `alias`: delivered, not rejected, and not
/// replaced by another it holds. Every melding of a company that meets this
/// is counted, whichever run it came from.
pub(crate) fn holds(alias: &str) -> String {
    let delivered = |a: &str| {
        format!(
            "exists (select 1 from amelding_submission_event re
                      where re.submission_id = {a}.id and re.kind = 'receipt')"
        )
    };
    format!(
        "({} and {} and not exists (
              select 1 from amelding_submission later
               where later.company_id = {alias}.company_id
                 and later.replaces_melding_id = {alias}.melding_id and {} and {}))",
        delivered(alias),
        not_rejected(alias),
        delivered("later"),
        not_rejected("later")
    )
}

/// The submissions a source's melding answers for, within its month: its
/// own; those of a month without a run; and those of a reversed run no other
/// run paid in the month took over for. $1 company, $2 run, $3 period.
const ANSWERS_FOR: &str = "s.company_id = $1 and s.period = $3
     and (s.run_id is null
          or s.run_id = $2
          or exists (select 1 from payroll_run o join payroll_reversal v on v.run_id = o.id
                      where o.id = s.run_id
                        and not exists (
                            select 1 from active_payroll_run n
                             where n.company_id = o.company_id and n.ar = o.ar
                               and n.maned = o.maned and n.id is distinct from $2
                               and to_char(n.utbetalt_dato, 'YYYY-MM') = s.period)))";

/// Of those, the source's own first, then the run it took over for.
const NEAREST: &str = "order by (s.run_id is not distinct from $2) desc,
              (s.run_id = (select replaces_run_id from payroll_run where id = $2)) desc nulls last,
              s.created_at desc limit 1";

/// The melding Skatteetaten holds that a source's next one must replace.
pub(crate) async fn standing(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    source: Source,
) -> Result<Option<String>> {
    let period = source_period(conn, company_id, source).await?;
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select s.melding_id from amelding_submission s
          where {ANSWERS_FOR} and {} {NEAREST}",
        holds("s")
    )))
    .bind(company_id)
    .bind(source.run_id())
    .bind(period)
    .fetch_optional(conn)
    .await?)
}

/// `YYYY-MM`: the month the source is reported for.
async fn source_period(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    source: Source,
) -> Result<String> {
    match source {
        Source::Month(m) => Ok(m.format("%Y-%m").to_string()),
        Source::Run(run_id) => sqlx::query_scalar(
            "select to_char(utbetalt_dato, 'YYYY-MM') from payroll_run
              where id = $1 and company_id = $2",
        )
        .bind(run_id)
        .bind(company_id)
        .fetch_optional(conn)
        .await?
        .context("ukjent lønnskjøring"),
    }
}

/// What is left to report from a REVERSED run, or why nothing is
/// (docs/lonn.md «Rette en lønnskjøring»). The run that took over for it, or
/// the month's own melding, replaces what it sent. Only when another run was
/// paid in the month, so there is no melding of the month's own, does the
/// reversed run send one itself: without pay, to take back what it reported.
pub(crate) async fn reversed_run_hindrance(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<String>> {
    let r = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select to_char(o.utbetalt_dato, 'YYYY-MM') as period,
                exists (select 1 from amelding_submission s where s.run_id = o.id
                           and not exists (select 1 from amelding_submission_event e
                                            where e.submission_id = s.id and e.kind = 'receipt'))
                    as unsettled,
                exists (select 1 from amelding_submission s where s.run_id = o.id and {})
                    as held,
                exists (select 1 from active_payroll_run n
                         where n.company_id = o.company_id and n.ar = o.ar and n.maned = o.maned
                           and date_trunc('month', n.utbetalt_dato)
                             = date_trunc('month', o.utbetalt_dato)) as taken_over,
                exists (select 1 from active_payroll_run n
                         where n.company_id = o.company_id
                           and date_trunc('month', n.utbetalt_dato)
                             = date_trunc('month', o.utbetalt_dato)) as other_run
           from payroll_run o where o.id = $1 and o.company_id = $2",
        holds("s")
    )))
    .bind(run_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let period: String = r.get("period");
    Ok(if r.get("unsettled") {
        // Its fate is unknown, and only sending it again settles that.
        None
    } else if !r.get::<bool, _>("held") {
        Some(
            "lønnskjøringen er tilbakeført, og Skatteetaten har ingen a-melding fra den som \
             gjelder"
                .into(),
        )
    } else if r.get("taken_over") {
        Some("lønnskjøringen er tilbakeført — send a-meldingen fra den rettede kjøringen".into())
    } else if !r.get::<bool, _>("other_run") {
        Some(format!(
            "lønnskjøringen er tilbakeført — send a-meldingen for {period} uten lønnskjøring, \
             eller kjør lønnen på nytt først"
        ))
    } else {
        None
    })
}

#[derive(Debug, Clone)]
pub struct Submission {
    pub id: Uuid,
    /// `None` for a month without a payroll run.
    pub run_id: Option<Uuid>,
    pub melding_id: String,
    pub idempotency_key: Uuid,
    pub period: String,
    pub replaces_melding_id: Option<String>,
    /// The exact JSON to send (and that was sent).
    pub body: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

/// Where a submission stands, derived from its events.
#[derive(Debug, Clone, PartialEq)]
pub enum SubmissionStatus {
    /// Stored, not (yet) taken by Skatteetaten. `last_error` is the latest
    /// failed attempt, if any.
    NotDelivered { last_error: Option<String> },
    /// Receipt received; Skatteetaten has not answered on the content yet.
    Delivered {
        dialog_id: String,
        forsendelse_id: String,
    },
    /// Skatteetaten's tilbakemelding, verbatim.
    Feedback {
        dialog_id: String,
        forsendelse_id: String,
        feedback: serde_json::Value,
    },
}

impl SubmissionStatus {
    pub fn slug(&self) -> &'static str {
        match self {
            Self::NotDelivered { .. } => "ikke_levert",
            Self::Delivered { .. } => "levert",
            Self::Feedback { .. } => "tilbakemelding",
        }
    }
}

fn from_row(r: &sqlx::postgres::PgRow) -> Submission {
    Submission {
        id: r.get("id"),
        run_id: r.get("run_id"),
        melding_id: r.get("melding_id"),
        idempotency_key: r.get("idempotency_key"),
        period: r.get("period"),
        replaces_melding_id: r.get("replaces_melding_id"),
        body: r.get("body"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
    }
}

const COLUMNS: &str = "id, run_id, melding_id, idempotency_key, period, replaces_melding_id, \
                       body, created_by, created_at";

/// The submission to send for a source now: the undelivered one if there
/// is one (a retry — same body, same key), otherwise a new one rendered
/// from the run (or the month) as it stands. A source that already has a
/// delivered submission gets a new one only with `replace`, and then as a
/// replacement of the latest delivered melding Skatteetaten did not reject.
///
/// A source's FIRST melding replaces what Skatteetaten holds for the month
/// and nothing else answers for: a melding without a run (the run reports
/// every arbeidsforhold it did, F108), or one from a run since reversed.
/// Sent alongside, it would be counted twice.
///
/// Refuses, with every hindrance named, a source the a-melding cannot be
/// built from (`payroll::amelding_for_run` / `amelding_for_month`).
pub async fn prepare_submission(
    pool: &PgPool,
    company_id: Uuid,
    source: Source,
    replace: bool,
    created_by: &str,
) -> Result<Submission> {
    let mut tx = pool.begin().await?;
    // Two clicks at once must not create two meldinger, nor two runs replace
    // the same one: every submission of a company, and every run and
    // reversal, goes through this lock.
    sqlx::query("select 1 from company where id = $1 for no key update")
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?
        .context("ukjent selskap")?;
    source_period(&mut tx, company_id, source).await?;

    let latest = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select {COLUMNS},
                exists (select 1 from amelding_submission_event e
                        where e.submission_id = s.id and e.kind = 'receipt') as delivered
         from amelding_submission s
         where {FOR_SOURCE}
         order by s.created_at desc limit 1"
    )))
    .bind(company_id)
    .bind(source.run_id())
    .bind(source.period())
    .fetch_optional(&mut *tx)
    .await?;

    let replaces = match &latest {
        Some(row) if !row.get::<bool, _>("delivered") => {
            // Never delivered: send exactly this again -- a month melding
            // too, even once the month has a run: Skatteetaten may already
            // hold it, and only a retry under the same key settles that
            // without counting it twice. The run waits for it (below).
            let retry = from_row(row);
            tx.commit().await?;
            return Ok(retry);
        }
        // A month whose melding a run replaced, and the run was reversed:
        // the month has nothing of its own at Skatteetaten any more.
        Some(row) if !replace && !superseded(&mut tx, row.get("id")).await? => bail!(
            "a-meldingen er allerede levert (meldingsId {}). En ny melding for samme måned \
             LEGGES TIL den forrige hos Skatteetaten — send den som en erstatning hvis den skal \
             rettes",
            row.get::<String, _>("melding_id")
        ),
        None if replace && standing(&mut tx, company_id, source).await?.is_none() => {
            bail!("det finnes ingen levert a-melding å erstatte")
        }
        _ => standing(&mut tx, company_id, source).await?,
    };

    let mut draft = match source {
        Source::Run(run_id) => {
            crate::payroll::amelding_for_run(pool, company_id, run_id, Utc::now()).await?
        }
        // Refuses a month that has a run: the run's melding reports it.
        Source::Month(month) => {
            crate::payroll::amelding_for_month(pool, company_id, month, Utc::now()).await?
        }
    };
    if !draft.hindrances.is_empty() {
        bail!(
            "a-meldingen kan ikke lages ennå: {}",
            draft.hindrances.join("; ")
        );
    }
    let period = regnmed_core::amelding::period(&draft.melding);
    // A melding this one would replace, whose fate is unknown (stored, no
    // receipt), cannot be replaced, and sending alongside it may count the
    // month twice: it must be settled first.
    let unsettled: Option<Option<Uuid>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select s.run_id from amelding_submission s
          where {ANSWERS_FOR}
            and not exists (select 1 from amelding_submission_event e
                             where e.submission_id = s.id and e.kind = 'receipt')
          limit 1"
    )))
    .bind(company_id)
    .bind(source.run_id())
    .bind(&period)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(run) = unsettled {
        bail!(
            "a-meldingen for {period} {} er lagret, men ikke levert — send den ferdig først (den \
             sendes uendret og telles ikke dobbelt), så erstatter denne meldingen den",
            if run.is_some() {
                "fra den tilbakeførte lønnskjøringen"
            } else {
                "uten lønnskjøring"
            }
        );
    }
    let melding_id = Uuid::new_v4();
    draft.melding.message_id = melding_id.to_string();
    draft.melding.replaces_message_id = replaces.clone();
    let body =
        regnmed_core::amelding::render_json(&draft.melding).map_err(|e| anyhow::anyhow!("{e}"))?;

    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "insert into amelding_submission
             (id, company_id, run_id, melding_id, idempotency_key, period,
              replaces_melding_id, body, created_by)
         values ($1,$2,$3,$4,$5,$6,$7,$8,$9)
         returning {COLUMNS}"
    )))
    .bind(Uuid::new_v4())
    .bind(company_id)
    .bind(source.run_id())
    .bind(melding_id.to_string())
    .bind(Uuid::new_v4())
    .bind(&period)
    .bind(&replaces)
    .bind(&body)
    .bind(created_by)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(from_row(&row))
}

/// Another melding Skatteetaten holds has replaced this one.
async fn superseded(conn: &mut sqlx::PgConnection, submission_id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select {} and not {} from amelding_submission s where s.id = $1",
        not_rejected("s"),
        holds("s")
    )))
    .bind(submission_id)
    .fetch_one(conn)
    .await?)
}

async fn insert_event(
    pool: &PgPool,
    submission_id: Uuid,
    kind: &str,
    receipt: Option<(&str, &str)>,
    detail: Option<serde_json::Value>,
    created_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into amelding_submission_event
             (id, submission_id, kind, dialog_id, forsendelse_id, detail, created_by)
         values ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(Uuid::new_v4())
    .bind(submission_id)
    .bind(kind)
    .bind(receipt.map(|r| r.0))
    .bind(receipt.map(|r| r.1))
    .bind(detail)
    .bind(created_by)
    .execute(pool)
    .await?;
    Ok(())
}

/// Skatteetaten took the melding.
pub async fn record_receipt(
    pool: &PgPool,
    submission_id: Uuid,
    dialog_id: &str,
    forsendelse_id: &str,
    created_by: &str,
) -> Result<()> {
    insert_event(
        pool,
        submission_id,
        "receipt",
        Some((dialog_id, forsendelse_id)),
        None,
        created_by,
    )
    .await
}

/// The call got no receipt. The submission stays undelivered and is
/// retried as it is.
pub async fn record_failure(
    pool: &PgPool,
    submission_id: Uuid,
    error: &str,
    created_by: &str,
) -> Result<()> {
    insert_event(
        pool,
        submission_id,
        "failed",
        None,
        Some(serde_json::json!({ "error": error })),
        created_by,
    )
    .await
}

/// Skatteetaten's tilbakemelding. Once per submission (unique index); a
/// second arrival is ignored rather than an error, since it is the same
/// answer fetched twice.
pub async fn record_feedback(
    pool: &PgPool,
    submission_id: Uuid,
    feedback: serde_json::Value,
    created_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into amelding_submission_event
             (id, submission_id, kind, detail, created_by)
         values ($1,$2,'feedback',$3,$4)
         on conflict (submission_id) where kind = 'feedback' do nothing",
    )
    .bind(Uuid::new_v4())
    .bind(submission_id)
    .bind(feedback)
    .bind(created_by)
    .execute(pool)
    .await?;
    Ok(())
}

/// The source's submissions, newest first, each with its computed status.
pub async fn list_submissions(
    pool: &PgPool,
    company_id: Uuid,
    source: Source,
) -> Result<Vec<(Submission, SubmissionStatus)>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select {COLUMNS} from amelding_submission s
         where {FOR_SOURCE} order by created_at desc"
    )))
    .bind(company_id)
    .bind(source.run_id())
    .bind(source.period())
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for row in &rows {
        let s = from_row(row);
        let status = status(pool, s.id).await?;
        out.push((s, status));
    }
    Ok(out)
}

pub async fn submission(
    pool: &PgPool,
    company_id: Uuid,
    submission_id: Uuid,
) -> Result<(Submission, SubmissionStatus)> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select {COLUMNS} from amelding_submission where id = $1 and company_id = $2"
    )))
    .bind(submission_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("ukjent innsending")?;
    let s = from_row(&row);
    let status = status(pool, s.id).await?;
    Ok((s, status))
}

async fn status(pool: &PgPool, submission_id: Uuid) -> Result<SubmissionStatus> {
    let events = sqlx::query(
        "select kind, dialog_id, forsendelse_id, detail from amelding_submission_event
         where submission_id = $1 order by created_at",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await?;
    let receipt = events
        .iter()
        .find(|e| e.get::<String, _>("kind") == "receipt");
    let feedback = events
        .iter()
        .find(|e| e.get::<String, _>("kind") == "feedback");
    Ok(match (receipt, feedback) {
        (Some(r), Some(f)) => SubmissionStatus::Feedback {
            dialog_id: r.get("dialog_id"),
            forsendelse_id: r.get("forsendelse_id"),
            feedback: f.get("detail"),
        },
        (Some(r), None) => SubmissionStatus::Delivered {
            dialog_id: r.get("dialog_id"),
            forsendelse_id: r.get("forsendelse_id"),
        },
        (None, _) => SubmissionStatus::NotDelivered {
            last_error: events
                .iter()
                .rev()
                .find(|e| e.get::<String, _>("kind") == "failed")
                .and_then(|e| e.get::<Option<serde_json::Value>, _>("detail"))
                .and_then(|d| d["error"].as_str().map(str::to_string)),
        },
    })
}

/// Skatteetaten's latest word on each month, keyed by `kalendermaaned`.
/// One tilbakemelding can cover several months: a melding for October can
/// put a new avvik on November, and that answer is stored on October's
/// submission. The newest SUBMISSION decides, not the newest fetch, so an
/// old answer fetched late cannot overrule a newer one.
pub async fn latest_month_feedback(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<std::collections::BTreeMap<String, serde_json::Value>> {
    let rows = sqlx::query(
        "select distinct on (month) block ->> 'kalendermaaned' as month, block
         from (select s.created_at, jsonb_path_query(e.detail, '$.mottak[*]') as block
               from amelding_submission_event e
               join amelding_submission s on s.id = e.submission_id
               where s.company_id = $1 and e.kind = 'feedback') f
         where block ->> 'kalendermaaned' is not null
         order by month, created_at desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| (r.get("month"), r.get("block")))
        .collect())
}

/// The arbeidsforhold Skatteetaten holds OPEN after `period`: reported
/// without a sluttdato in a melding delivered for that month (and not
/// replaced by another delivered one). F108 requires each of them again
/// the next month -- with its sluttdato if it has since ended, which is
/// how an end date entered late still reaches Skatteetaten.
pub async fn open_after(
    pool: &PgPool,
    company_id: Uuid,
    period: &str,
) -> Result<std::collections::HashSet<String>> {
    let bodies: Vec<String> = sqlx::query_scalar(
        "select s.body from amelding_submission s
          where s.company_id = $1 and s.period = $2
            and exists (select 1 from amelding_submission_event e
                         where e.submission_id = s.id and e.kind = 'receipt')
            and not exists (select 1 from amelding_submission r
                             join amelding_submission_event e
                               on e.submission_id = r.id and e.kind = 'receipt'
                            where r.replaces_melding_id = s.melding_id)",
    )
    .bind(company_id)
    .bind(period)
    .fetch_all(pool)
    .await?;
    let mut open = std::collections::HashSet::new();
    for body in &bodies {
        let json: serde_json::Value =
            serde_json::from_str(body).context("a stored a-melding body is not JSON")?;
        collect_open(&json, &mut open);
    }
    Ok(open)
}

/// Every object carrying an arbeidsforholdId and no sluttdato, wherever
/// it sits: the body is our own rendering, but walking it whole keeps
/// this independent of how deep the arbeidsforhold are nested.
fn collect_open(v: &serde_json::Value, open: &mut std::collections::HashSet<String>) {
    match v {
        serde_json::Value::Object(o) => {
            if let Some(id) = o.get("arbeidsforholdId").and_then(|i| i.as_str())
                && !o.contains_key("sluttdato")
            {
                open.insert(id.to_string());
            }
            o.values().for_each(|c| collect_open(c, open));
        }
        serde_json::Value::Array(a) => a.iter().for_each(|c| collect_open(c, open)),
        _ => {}
    }
}

/// Delivered submissions still waiting for feedback whose receipt names
/// this Dialogporten dialog — what an incoming event points at. The
/// event itself is untrusted; this is the only thing taken from it.
pub async fn awaiting_feedback_for_dialog(
    pool: &PgPool,
    dialog_id: &str,
) -> Result<Vec<(Uuid, Submission)>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select s.company_id, {} from amelding_submission s
         join amelding_submission_event r
           on r.submission_id = s.id and r.kind = 'receipt' and r.dialog_id = $1
         where not exists (select 1 from amelding_submission_event f
                           where f.submission_id = s.id and f.kind = 'feedback')",
        COLUMNS
            .split(", ")
            .map(|c| format!("s.{}", c.trim()))
            .collect::<Vec<_>>()
            .join(", ")
    )))
    .bind(dialog_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| (r.get("company_id"), from_row(r)))
        .collect())
}

/// Altinn's id for the company's subscription to `type_filter` events on
/// `resource_filter` delivered to `end_point`, if regnmed has made one: the
/// newest, since a subscription Altinn lost is replaced by a new row.
pub async fn event_subscription(
    pool: &PgPool,
    company_id: Uuid,
    resource_filter: &str,
    type_filter: &str,
    end_point: &str,
    firm_orgnr: Option<&str>,
) -> Result<Option<i64>> {
    // Per system user (migration 0146): another one's subscription is not
    // ours to read or delete, so each route keeps its own.
    Ok(sqlx::query_scalar(
        "select altinn_id from altinn_event_subscription
         where company_id = $1 and resource_filter = $2 and type_filter = $3
           and end_point = $4 and firm_orgnr is not distinct from $5
         order by created_at desc, id desc limit 1",
    )
    .bind(company_id)
    .bind(resource_filter)
    .bind(type_filter)
    .bind(end_point)
    .bind(firm_orgnr)
    .fetch_optional(pool)
    .await?)
}

pub async fn record_event_subscription(
    pool: &PgPool,
    company_id: Uuid,
    altinn_id: i64,
    resource_filter: &str,
    type_filter: &str,
    end_point: &str,
    firm_orgnr: Option<&str>,
    created_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into altinn_event_subscription
             (id, company_id, altinn_id, resource_filter, type_filter, end_point,
              firm_orgnr, created_by)
         values ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(Uuid::new_v4())
    .bind(company_id)
    .bind(altinn_id)
    .bind(resource_filter)
    .bind(type_filter)
    .bind(end_point)
    .bind(firm_orgnr)
    .bind(created_by)
    .execute(pool)
    .await?;
    Ok(())
}
