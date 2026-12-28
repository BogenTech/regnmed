//! The inntektsmelding for sykepenger to Nav (docs/inntektsmelding.md,
//! #184): what it reads from payroll, and the rail itself -- forespørsler
//! fetched from Nav, inntektsmeldinger sent, and Nav's answers, all
//! insert-only (migration 0142).
//!
//! Health data (GDPR art. 9). The fødselsnummer is used to find the
//! employee and to send, never returned in a list, and every read of the
//! stored data is logged in `sick_pay_access_log`.

use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, NaiveDate};
use regnmed_core::sick_pay::{Employment, PaidMonth, reference_months};
use regnmed_gov::sick_pay::{
    ChangeReason, EmployerPeriod, Forespoersel, Income, Outcome, Refund, Request, Sender,
    SickPayClient, SubmissionKind,
};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub struct IncomeBasis {
    pub employee_name: String,
    pub employment: Employment,
    /// Fastlønn and timelønn per PAYMENT month (the a-melding's
    /// kalendermaaned) in the three months before `income_date`.
    pub paid: Vec<PaidMonth>,
}

/// `None` when the employee is not the company's.
pub async fn income_basis(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    income_date: NaiveDate,
) -> Result<Option<IncomeBasis>> {
    let Some(employee) = sqlx::query(
        "select navn, ansatt_fra, last_salary_change, manedslonn_ore from employee
          where id = $1 and company_id = $2",
    )
    .bind(employee_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let (year, month) = reference_months(income_date)[0];
    let from = NaiveDate::from_ymd_opt(year, month, 1).expect("a valid month");
    let until = income_date.with_day(1).expect("day 1 exists");
    // brutto_ore is the fastlønn or timelønn the a-melding reports;
    // feriepenger and godtgjørelser are their own columns and do not count,
    // but feriepenger mark the month: the salary there usually carries a
    // ferietrekk.
    let paid = sqlx::query(
        "select extract(year from r.utbetalt_dato)::int as year,
                extract(month from r.utbetalt_dato)::int as month,
                sum(l.brutto_ore)::bigint as pay_ore,
                bool_or(l.feriepenger_ore <> 0) as holiday_pay
           from payroll_line l join active_payroll_run r on r.id = l.run_id
          where r.company_id = $1 and l.employee_id = $2
            and r.utbetalt_dato >= $3 and r.utbetalt_dato < $4
          group by 1, 2",
    )
    .bind(company_id)
    .bind(employee_id)
    .bind(from)
    .bind(until)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| PaidMonth {
        year: r.get("year"),
        month: r.get::<i32, _>("month") as u32,
        pay_ore: r.get("pay_ore"),
        holiday_pay: r.get("holiday_pay"),
    })
    .collect();
    Ok(Some(IncomeBasis {
        employee_name: employee.get("navn"),
        employment: Employment {
            employed_from: employee.get("ansatt_fra"),
            last_salary_change: employee.get("last_salary_change"),
            agreed_monthly_ore: employee.get("manedslonn_ore"),
        },
        paid,
    }))
}

/// Nav's sykepenger API with its own Maskinporten scope (Nav refuses a
/// token with any other scope).
pub struct Rail {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: SickPayClient,
    /// Nav's settlement reports (#490): another API, another scope, on
    /// only when NAV_SETTLEMENT_API_URL is set.
    pub settlement: Option<crate::nav_settlement::Settlement>,
}

impl Rail {
    /// None without MASKINPORTEN_CLIENT_ID: the rail is off, not broken.
    /// Like every other rail, the address defaults to Nav's TEST
    /// environment and production sets it (deploy/prod/gov-addresses.env).
    pub fn from_env() -> Result<Option<Self>> {
        if std::env::var("MASKINPORTEN_CLIENT_ID").is_err() {
            return Ok(None);
        }
        let mut config = regnmed_gov::maskinporten::MaskinportenConfig::from_env()?;
        config.scopes = regnmed_gov::sick_pay::SCOPES.into();
        // Opt-in, unlike the other addresses: until the scope is on the
        // client and the resource on the system user, every fetch would
        // report the settlement call as failed.
        let settlement = match std::env::var("NAV_SETTLEMENT_API_URL") {
            Ok(url) => {
                let mut c = regnmed_gov::maskinporten::MaskinportenConfig::from_env()?;
                c.scopes = regnmed_gov::nav_settlement::SCOPES.into();
                Some(crate::nav_settlement::Settlement {
                    tokens: regnmed_gov::maskinporten::TokenProvider::new(c),
                    client: regnmed_gov::nav_settlement::SettlementClient::new(url),
                })
            }
            Err(_) => None,
        };
        Ok(Some(Self {
            tokens: regnmed_gov::maskinporten::TokenProvider::new(config),
            client: SickPayClient::from_env(),
            settlement,
        }))
    }
}

/// The company's phone number, `arbeidsgiverTlf` in every inntektsmelding.
pub async fn company_phone(pool: &PgPool, company_id: Uuid) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("select phone from company where id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await?,
    )
}

/// Sets (or with an empty string clears) the company's phone number,
/// checked by Nav's own rule.
pub async fn set_company_phone(pool: &PgPool, company_id: Uuid, phone: &str) -> Result<()> {
    let phone = regnmed_core::sick_pay::normalize_phone(phone);
    ensure!(
        phone.is_empty() || regnmed_core::sick_pay::is_valid_phone(&phone),
        "Telefonnummeret skal ha 8–15 siffer, eller 10–17 med +/00 foran."
    );
    let updated = sqlx::query("update company set phone = $2 where id = $1")
        .bind(company_id)
        .bind((!phone.is_empty()).then_some(phone))
        .execute(pool)
        .await?;
    ensure!(updated.rows_affected() == 1, "no such company");
    Ok(())
}

/// Every read of the stored forespørsler and inntektsmeldinger.
pub async fn log_read(pool: &PgPool, company_id: Uuid, person_id: Uuid, what: &str) -> Result<()> {
    sqlx::query(
        "insert into sick_pay_access_log (id, company_id, person_id, what) values ($1, $2, $3, $4)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(person_id)
    .bind(what)
    .execute(pool)
    .await?;
    Ok(())
}

/// The underenheter Nav is asked about: every unit an employee is
/// reported on, ended employees included for a year (a forespørsel can
/// come for an absence before the end).
pub async fn business_units(pool: &PgPool, company_id: Uuid) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "select distinct business_unit_orgnumber from employee
          where company_id = $1 and business_unit_orgnumber is not null
            and (ansatt_til is null or ansatt_til > current_date - 365)
          order by 1",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?)
}

/// What one fetch stored.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FetchSummary {
    pub units: usize,
    /// Forespørsler in the lists.
    pub listed: usize,
    /// Forespørsler that were new, or whose content Nav changed.
    pub new: usize,
    /// Units, and submissions whose status call failed, with the reason.
    pub failed: Vec<String>,
    /// Submissions whose status changed when asked again.
    pub statuses: usize,
    /// Refund claims booked for months that have ended (#490).
    pub refund_claims: usize,
    /// Nav's settlement reports fetched and booked (#490).
    pub settlements: usize,
    /// Reports kept without booking: before the start, or refused.
    pub settlements_not_booked: usize,
}

/// Fetches the whole list for every underenhet (§3 step 1) and asks Nav
/// again about every submission still `MOTTATT`. A unit or status call
/// that fails is recorded and reported, and does not stop the others.
pub async fn fetch(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    by: &str,
    acting: crate::altinn_agent::Acting,
) -> Result<FetchSummary> {
    ensure!(
        crate::terms::may_file(&crate::terms::acceptances(pool, company_id).await?),
        "selskapet har ikke godtatt gjeldende kundevilkår for kall mot myndighetene, så \
         forespørsler fra Nav hentes ikke. En administrator godtar dem under Administrasjon → \
         Firmaopplysninger."
    );
    let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    let units = business_units(pool, company_id).await?;
    ensure!(
        !units.is_empty(),
        "Ingen ansatte har en underenhet (virksomhet) registrert, så Nav kan ikke spørres. \
         Legg inn underenheten på de ansatte under Lønn."
    );
    let mut summary = FetchSummary {
        units: units.len(),
        listed: 0,
        new: 0,
        failed: Vec::new(),
        statuses: 0,
        refund_claims: 0,
        settlements: 0,
        settlements_not_booked: 0,
    };
    for unit in &units {
        let fetch_id = Uuid::now_v7();
        sqlx::query(
            "insert into sick_pay_fetch (id, company_id, business_unit, requested_by)
             values ($1, $2, $3, $4)",
        )
        .bind(fetch_id)
        .bind(company_id)
        .bind(unit)
        .bind(by)
        .execute(pool)
        .await?;
        let route =
            crate::altinn_agent::route(pool, company_id, acting, "sick_pay_fetch", fetch_id)
                .await?;
        let answer = rail
            .client
            .forespoersler(&rail.tokens.via(&route), &orgnumber, unit)
            .await
            .and_then(
                |list| match list.iter().find(|f| &f.request.business_unit != unit) {
                    // Never trust a list for another unit into this company.
                    Some(f) => bail!(
                        "Nav svarte med en forespørsel for underenhet {} da {unit} ble spurt",
                        f.request.business_unit
                    ),
                    None => Ok(list),
                },
            );
        match answer {
            Ok(list) => {
                let mut tx = pool.begin().await?;
                // Two fetches at once would both see the same newest row.
                sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 184))")
                    .bind(format!("sick_pay_request:{company_id}"))
                    .execute(&mut *tx)
                    .await?;
                for f in &list {
                    // A new row whenever Nav's content differs from the newest
                    // stored one: same status with new periods, or a return
                    // to an earlier status, must not be lost.
                    let inserted = sqlx::query(
                        "insert into sick_pay_request (id, company_id, fetch_id, nav_reference_id,
                             serial, business_unit, nin, status, raw)
                         select $1, $2, $3, $4, $5, $6, $7, $8, $9
                          where (select raw from sick_pay_request
                                  where company_id = $2 and nav_reference_id = $4
                                  order by created_at desc, id desc limit 1)
                                is distinct from $9::jsonb",
                    )
                    .bind(Uuid::now_v7())
                    .bind(company_id)
                    .bind(fetch_id)
                    .bind(f.request.nav_reference_id)
                    .bind(f.request.serial)
                    .bind(&f.request.business_unit)
                    .bind(&f.request.nin)
                    .bind(status_text(f.request.status))
                    .bind(&f.raw)
                    .execute(&mut *tx)
                    .await?;
                    summary.new += inserted.rows_affected() as usize;
                }
                sqlx::query(
                    "insert into sick_pay_fetch_outcome (fetch_id, ok, listed) values ($1, true, $2)",
                )
                .bind(fetch_id)
                .bind(list.len() as i32)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                summary.listed += list.len();
            }
            Err(e) => {
                let detail = format!("{e:#}");
                sqlx::query(
                    "insert into sick_pay_fetch_outcome (fetch_id, ok, detail) values ($1, false, $2)",
                )
                .bind(fetch_id)
                .bind(&detail)
                .execute(pool)
                .await?;
                summary.failed.push(format!("{unit}: {detail}"));
            }
        }
    }
    let pending: Vec<Uuid> = sqlx::query_scalar(
        "select s.id from sick_pay_submission s
          where s.company_id = $1
            and (select e.status from sick_pay_submission_event e where e.submission_id = s.id
                  order by e.created_at desc, e.id desc limit 1) = 'MOTTATT'",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    for id in pending {
        let before = latest_status(pool, id).await?;
        match refresh_status(pool, company_id, rail, id, by, acting).await {
            Ok(now) if now != before => summary.statuses += 1,
            Ok(_) => {}
            Err(e) => summary.failed.push(format!("innsending {id}: {e:#}")),
        }
    }
    // The money (#490): the claims for months that have ended, then what
    // Nav paid. Each failure is reported with the fetch, never instead of it.
    let today = sqlx::query_scalar("select current_date")
        .fetch_one(pool)
        .await?;
    match crate::sick_pay_refund::book_claims(pool, company_id, today, by).await {
        Ok(run) => {
            summary.refund_claims = run.booked.len();
            summary
                .failed
                .extend(run.failed.into_iter().map(|f| format!("refusjonskrav {f}")));
        }
        Err(e) => summary.failed.push(format!("refusjonskrav: {e:#}")),
    }
    if let Some(settlement) = &rail.settlement {
        match crate::nav_settlement::fetch_and_book(pool, company_id, settlement, by, acting).await
        {
            Ok(run) => {
                summary.settlements = run.booked;
                summary.settlements_not_booked = run.not_booked;
                summary.failed.extend(run.failed);
            }
            Err(e) => summary.failed.push(format!("oppgjørsrapport: {e:#}")),
        }
    }
    Ok(summary)
}

fn status_text(status: regnmed_gov::sick_pay::ForespoerselStatus) -> &'static str {
    use regnmed_gov::sick_pay::ForespoerselStatus::*;
    match status {
        Active => "AKTIV",
        Answered => "BESVART",
        Discarded => "FORKASTET",
    }
}

async fn latest_status(pool: &PgPool, submission_id: Uuid) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select status from sick_pay_submission_event where submission_id = $1
          order by created_at desc, id desc limit 1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await?)
}

/// Whether a submission is the company's: anything else is a 404.
pub async fn is_company_submission(
    pool: &PgPool,
    company_id: Uuid,
    submission_id: Uuid,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from sick_pay_submission where id = $1 and company_id = $2)",
    )
    .bind(submission_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?)
}

/// A call to Nav other than the list fetch and the submission, written
/// BEFORE the call (terms §7.1). Returns its id, the subject of the route.
async fn lookup(
    pool: &PgPool,
    company_id: Uuid,
    what: &str,
    reference: Uuid,
    by: &str,
) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into sick_pay_lookup (id, company_id, what, reference, requested_by)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(company_id)
    .bind(what)
    .bind(reference)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn lookup_outcome(pool: &PgPool, lookup_id: Uuid, ok: bool) -> Result<()> {
    sqlx::query("insert into sick_pay_lookup_outcome (lookup_id, ok) values ($1, $2)")
        .bind(lookup_id)
        .bind(ok)
        .execute(pool)
        .await?;
    Ok(())
}

/// Nav's own income figures for a draft (§3 step 2).
pub async fn nav_income(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    person_id: Uuid,
    by: &str,
    nav_reference_id: Uuid,
    income_date: NaiveDate,
) -> Result<regnmed_gov::sick_pay::NavIncome> {
    let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    let lookup_id = lookup(pool, company_id, "inntekt", nav_reference_id, by).await?;
    let answer = async {
        let route = crate::altinn_agent::route(
            pool,
            company_id,
            crate::altinn_agent::Acting::Person(person_id),
            "sick_pay_income",
            lookup_id,
        )
        .await?;
        rail.client
            .nav_income(
                &rail.tokens.via(&route),
                &orgnumber,
                nav_reference_id,
                income_date,
            )
            .await
    }
    .await;
    lookup_outcome(pool, lookup_id, answer.is_ok()).await?;
    answer
}

/// Asks Nav about one of the company's submissions and records the answer
/// when it differs from the last one. Returns the status now.
pub async fn refresh_status(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    submission_id: Uuid,
    by: &str,
    acting: crate::altinn_agent::Acting,
) -> Result<Option<String>> {
    ensure!(
        is_company_submission(pool, company_id, submission_id).await?,
        "no such submission"
    );
    let row = sqlx::query(
        "select e.nav_submission_id, c.orgnr from sick_pay_submission s
           join company c on c.id = s.company_id
           join sick_pay_submission_event e on e.submission_id = s.id
          where s.id = $1 and s.company_id = $2 and e.nav_submission_id is not null
          order by e.created_at limit 1",
    )
    .bind(submission_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        // Never reached Nav: nothing to ask about.
        return latest_status(pool, submission_id).await;
    };
    let nav_id: String = row.get("nav_submission_id");
    let orgnumber: String = row.get("orgnr");
    let lookup_id = lookup(pool, company_id, "status", submission_id, by).await?;
    let answer = async {
        let route =
            crate::altinn_agent::route(pool, company_id, acting, "sick_pay_status", lookup_id)
                .await?;
        rail.client
            .status(&rail.tokens.via(&route), &orgnumber, &nav_id)
            .await
    }
    .await;
    lookup_outcome(pool, lookup_id, answer.is_ok()).await?;
    let answer = answer.context("Nav ga ikke status for inntektsmeldingen")?;
    let status = match answer.status {
        Outcome::Received => "MOTTATT",
        Outcome::Approved => "GODKJENT",
        Outcome::Failed => "FEILET",
    };
    let before = latest_status(pool, submission_id).await?;
    if before.as_deref() != Some(status) {
        sqlx::query(
            "insert into sick_pay_submission_event
                 (id, submission_id, status, nav_submission_id, error_code, detail)
             values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(submission_id)
        .bind(status)
        .bind(&nav_id)
        .bind(answer.error.as_ref().map(|e| e.code.as_str()))
        .bind(answer.error.as_ref().and_then(|e| e.message.as_deref()))
        .execute(pool)
        .await?;
        // A refund claim exists from the moment Nav approves it (#490). A
        // failure here is the daily job's to report; the status stands.
        if status == "GODKJENT" {
            let today = sqlx::query_scalar("select current_date")
                .fetch_one(pool)
                .await?;
            match crate::sick_pay_refund::book_claims(pool, company_id, today, by).await {
                Ok(run) => {
                    for failed in run.failed {
                        eprintln!("sick pay refund claim for company {company_id}: {failed}");
                    }
                }
                Err(e) => eprintln!("sick pay refund claims for company {company_id}: {e:#}"),
            }
        }
    }
    Ok(Some(status.to_string()))
}

/// The newest stored version of one forespørsel.
pub async fn request(
    pool: &PgPool,
    company_id: Uuid,
    nav_reference_id: Uuid,
) -> Result<Option<Forespoersel>> {
    let raw: Option<serde_json::Value> = sqlx::query_scalar(
        "select raw from sick_pay_request where company_id = $1 and nav_reference_id = $2
          order by created_at desc, id desc limit 1",
    )
    .bind(company_id)
    .bind(nav_reference_id)
    .fetch_optional(pool)
    .await?;
    raw.map(|raw| {
        serde_json::from_value::<Forespoersel>(raw).context("a stored forespørsel no longer parses")
    })
    .transpose()
}

/// The employee a forespørsel is about: same fødselsnummer AND same
/// underenhet, the two keys Nav sends.
pub async fn employee_for(
    pool: &PgPool,
    company_id: Uuid,
    request: &Forespoersel,
) -> Result<Option<(Uuid, String)>> {
    Ok(sqlx::query(
        "select id, navn from employee
          where company_id = $1 and fodselsnummer = $2 and business_unit_orgnumber = $3",
    )
    .bind(company_id)
    .bind(&request.nin)
    .bind(&request.business_unit)
    .fetch_optional(pool)
    .await?
    .map(|r| (r.get("id"), r.get("navn"))))
}

/// One submission as the portal shows it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SubmissionView {
    pub id: Uuid,
    pub kind: String,
    pub submitted_by: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub status: Option<String>,
    pub error_code: Option<String>,
    pub detail: Option<String>,
}

/// One forespørsel as the portal shows it: never the fødselsnummer.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RequestView {
    pub nav_reference_id: Uuid,
    pub status: String,
    pub business_unit: String,
    pub employee: Option<(Uuid, String)>,
    pub income_date: NaiveDate,
    pub sick_leave: Vec<(NaiveDate, NaiveDate)>,
    pub self_certified: Vec<(NaiveDate, NaiveDate)>,
    pub employer_period_required: bool,
    pub income_required: bool,
    pub submissions: Vec<SubmissionView>,
}

pub async fn submissions(
    pool: &PgPool,
    company_id: Uuid,
    nav_reference_id: Uuid,
) -> Result<Vec<SubmissionView>> {
    Ok(sqlx::query(
        "select s.id, s.kind, s.submitted_by, s.created_at, e.status, e.error_code, e.detail
           from sick_pay_submission s
           left join lateral (select status, error_code, detail from sick_pay_submission_event
                               where submission_id = s.id
                               order by created_at desc, id desc limit 1) e on true
          where s.company_id = $1 and s.nav_reference_id = $2
          order by s.created_at desc",
    )
    .bind(company_id)
    .bind(nav_reference_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| SubmissionView {
        id: r.get("id"),
        kind: r.get("kind"),
        submitted_by: r.get("submitted_by"),
        created_at: r.get("created_at"),
        status: r.get("status"),
        error_code: r.get("error_code"),
        detail: r.get("detail"),
    })
    .collect())
}

/// Every forespørsel, newest status each, newest first.
pub async fn list(pool: &PgPool, company_id: Uuid) -> Result<Vec<RequestView>> {
    let refs: Vec<Uuid> = sqlx::query_scalar(
        "select nav_reference_id from sick_pay_request where company_id = $1
          group by nav_reference_id order by max(serial) desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(refs.len());
    for nav_reference_id in refs {
        let f = request(pool, company_id, nav_reference_id)
            .await?
            .context("a listed forespørsel exists")?;
        let pairs =
            |ps: &[regnmed_gov::sick_pay::Period]| ps.iter().map(|p| (p.from, p.to)).collect();
        out.push(RequestView {
            nav_reference_id,
            status: status_text(f.status).into(),
            business_unit: f.business_unit.clone(),
            employee: employee_for(pool, company_id, &f).await?,
            income_date: f.income_date,
            sick_leave: pairs(&f.sick_leave_periods),
            self_certified: pairs(&f.self_certified_periods),
            employer_period_required: f.employer_period_required,
            income_required: f.income_required,
            submissions: submissions(pool, company_id, nav_reference_id).await?,
        });
    }
    Ok(out)
}

/// Employees Nav can never ask about: no underenhet registered.
pub async fn employees_without_unit(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<(Uuid, String)>> {
    Ok(sqlx::query(
        "select id, navn from employee where company_id = $1
            and business_unit_orgnumber is null and ansatt_til is null order by navn",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| (r.get("id"), r.get("navn")))
    .collect())
}

/// The newest fetch per underenhet and how it went.
pub async fn last_fetches(pool: &PgPool, company_id: Uuid) -> Result<Vec<serde_json::Value>> {
    Ok(sqlx::query(
        "select distinct on (f.business_unit) f.business_unit, f.created_at, o.ok, o.listed, o.detail
           from sick_pay_fetch f left join sick_pay_fetch_outcome o on o.fetch_id = f.id
          where f.company_id = $1
          order by f.business_unit, f.created_at desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| {
        serde_json::json!({
            "underenhet": r.get::<String, _>("business_unit"),
            "tidspunkt": r.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
            "ok": r.get::<Option<bool>, _>("ok"),
            "antall": r.get::<Option<i32>, _>("listed"),
            "feil": r.get::<Option<String>, _>("detail"),
        })
    })
    .collect())
}

/// What a person fills in. Whether each block is SENT follows the
/// forespørsel's own flags, not this input.
#[derive(Debug, Clone)]
pub struct Answer {
    pub employer_period: EmployerPeriod,
    pub income_ore: i64,
    pub reasons: Vec<ChangeReason>,
    /// None: the employer claims no refund.
    pub refund: Option<Refund>,
}

/// `Ny` to an AKTIV forespørsel, `Endring` once one is approved (a
/// `FEILET` submission is followed by a new `Ny`, §1).
fn kind_for(f: &Forespoersel, approved_before: bool) -> Result<SubmissionKind> {
    use regnmed_gov::sick_pay::ForespoerselStatus::*;
    match f.status {
        Discarded => bail!("Nav har trukket forespørselen tilbake, så den kan ikke besvares."),
        Answered => Ok(SubmissionKind::Correction),
        Active if approved_before => Ok(SubmissionKind::Correction),
        Active => Ok(SubmissionKind::New),
    }
}

/// Builds the inntektsmelding a person approved, checks it by Nav's own
/// rules, records it, and sends it. The submission row is written BEFORE
/// the call, so a lost answer still leaves a trace; a call Nav refused is
/// recorded as `ikke_sendt`, one without an answer as `ukjent`.
pub async fn submit(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    person_id: Uuid,
    by: &str,
    nav_reference_id: Uuid,
    answer: Answer,
) -> Result<Uuid> {
    ensure!(
        crate::terms::may_file(&crate::terms::acceptances(pool, company_id).await?),
        "selskapet har ikke godtatt gjeldende kundevilkår for kall mot myndighetene."
    );
    let f = request(pool, company_id, nav_reference_id)
        .await?
        .context("Forespørselen finnes ikke i regnmed. Hent forespørsler fra Nav først.")?;
    let earlier = submissions(pool, company_id, nav_reference_id).await?;
    let kind = kind_for(
        &f,
        earlier
            .iter()
            .any(|s| s.status.as_deref() == Some("GODKJENT")),
    )?;
    let phone = company_phone(pool, company_id).await?.context(
        "Nav krever arbeidsgiverens telefonnummer. Legg det inn under Administrasjon → \
         Firmaopplysninger.",
    )?;
    let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    let request = Request {
        nav_reference_id,
        employer_period: f.employer_period_required.then_some(answer.employer_period),
        income: f.income_required.then_some(Income {
            amount_ore: answer.income_ore,
            income_date: f.income_date,
            reasons: answer.reasons,
        }),
        refund: answer.refund,
        // Payroll has no naturalytelser (docs/lonn.md).
        benefits_in_kind: vec![],
        nin: f.nin.clone(),
        kind,
        contact: regnmed_core::sick_pay::contact_name(by),
        employer_phone: phone,
        sender: Sender {
            system_name: "regnmed".into(),
            system_version: env!("CARGO_PKG_VERSION").into(),
        },
    };
    request.check().map_err(anyhow::Error::msg)?;
    let submission_id = Uuid::now_v7();
    // One send per forespørsel at a time: the check and the insert under
    // one lock, so two clicks cannot both pass the check.
    let mut tx = pool.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 184))")
        .bind(format!(
            "sick_pay_submission:{company_id}:{nav_reference_id}"
        ))
        .execute(&mut *tx)
        .await?;
    // Waiting on Nav: its answer is MOTTATT, or the call is still out (no
    // event yet). A send that died without an event blocks for ten minutes,
    // not for ever.
    let pending: bool = sqlx::query_scalar(
        "select exists (
           select 1 from sick_pay_submission s
            left join lateral (select status from sick_pay_submission_event
                                where submission_id = s.id
                                order by created_at desc, id desc limit 1) e on true
            where s.company_id = $1 and s.nav_reference_id = $2
              and (e.status = 'MOTTATT'
                   or (e.status is null and s.created_at > now() - interval '10 minutes')))",
    )
    .bind(company_id)
    .bind(nav_reference_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        !pending,
        "Nav har ikke svart på den forrige inntektsmeldingen for denne forespørselen ennå. \
         Oppdater statusen før du sender en ny."
    );
    sqlx::query(
        "insert into sick_pay_submission
             (id, company_id, nav_reference_id, kind, request, submitted_by, person_id)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(submission_id)
    .bind(company_id)
    .bind(nav_reference_id)
    .bind(match kind {
        SubmissionKind::New => "Ny",
        SubmissionKind::Correction => "Endring",
    })
    .bind(serde_json::to_value(&request)?)
    .bind(by)
    .bind(person_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let route = crate::altinn_agent::route(
        pool,
        company_id,
        crate::altinn_agent::Acting::Person(person_id),
        "sick_pay_submission",
        submission_id,
    )
    .await?;
    let event = |status: &'static str, nav_id: Option<String>, detail: Option<String>| {
        sqlx::query(
            "insert into sick_pay_submission_event (id, submission_id, status, nav_submission_id, detail)
             values ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::now_v7())
        .bind(submission_id)
        .bind(status)
        .bind(nav_id)
        .bind(detail)
    };
    match rail
        .client
        .submit(&rail.tokens.via(&route), &orgnumber, &request)
        .await
    {
        Ok(receipt) => {
            event("MOTTATT", Some(receipt.submission_id), None)
                .execute(pool)
                .await?;
            Ok(submission_id)
        }
        Err(e) => {
            let detail = format!("{e:#}");
            // Without an answer Nav may have it; a resend that is identical
            // is refused by Nav's own duplicate check (409).
            let uncertain = e
                .downcast_ref::<regnmed_gov::sick_pay::MaybeReceived>()
                .is_some();
            event(
                if uncertain { "ukjent" } else { "ikke_sendt" },
                None,
                Some(detail.clone()),
            )
            .execute(pool)
            .await?;
            if uncertain {
                bail!(
                    "{detail}. Sender du den samme på nytt, avviser Nav den som duplikat \
                     om den alt er mottatt."
                )
            }
            bail!("Nav tok ikke imot inntektsmeldingen: {detail}")
        }
    }
}
