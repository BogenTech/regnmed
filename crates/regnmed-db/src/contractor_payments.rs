//! Payments to self-employed people without a fixed place of business
//! (third-party report, formerly RF-1321; migration 0112,
//! docs/selvstendig.md, #363).
//!
//! Three things:
//!
//! - **The assessment** (`contractor_assessment`): the customer's own
//!   judgement, per supplier. Skatteetaten leaves it to the payer, so
//!   regnmed never infers it. Only a supplier marked yes is reported;
//!   suppliers nobody has assessed are listed as a warning, never silently
//!   in or out.
//! - **The figures**, read from the supplier ledger: what each supplier
//!   invoiced in the year excluding VAT, net of credit notes (skfvf.
//!   § 7-10-24 (1)). Payments are not counted. See [`report`].
//! - **The submission record**: what is sent is stored before it is sent,
//!   with the key it is always sent with (the 0076 rule).

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use regnmed_core::contractor_payments::{
    self as core, Contact, Delivery, Recipient, RecipientId, VoucherShare,
};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// `kildesystem` in every delivery.
const SOURCE_SYSTEM: &str = "regnmed";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Assessment {
    pub self_employed: bool,
    /// Only for a supplier without an orgnr.
    pub nin: Option<String>,
    pub decided_by: String,
    pub created_at: DateTime<Utc>,
}

/// Records the customer's judgement on one supplier. A fødselsnummer (or
/// D-nummer) is taken only for a supplier marked yes that has no orgnr:
/// the rettledning says the orgnr is used when there is one.
pub async fn assess(
    pool: &PgPool,
    company_id: Uuid,
    party_id: Uuid,
    self_employed: bool,
    nin: Option<&str>,
    by: &str,
) -> Result<()> {
    let row = sqlx::query("select kind, orgnr from party where id = $1 and company_id = $2")
        .bind(party_id)
        .bind(company_id)
        .fetch_optional(pool)
        .await?
        .context("ukjent leverandør")?;
    ensure!(
        row.get::<String, _>("kind") == "leverandor",
        "bare leverandører vurderes som selvstendig næringsdrivende"
    );
    let nin = nin.map(str::trim).filter(|n| !n.is_empty());
    if let Some(n) = nin {
        ensure!(
            self_employed,
            "fødselsnummer lagres bare for en leverandør som er selvstendig næringsdrivende"
        );
        ensure!(
            row.get::<Option<String>, _>("orgnr").is_none(),
            "leverandøren har organisasjonsnummer, og det er det som rapporteres"
        );
        ensure!(
            regnmed_core::nin::is_valid(n),
            "«{n}» er ikke et gyldig fødselsnummer eller D-nummer"
        );
    }
    // A yes without a number keeps the one already given: the portal asks
    // for it again only to change it, and a person's number does not move.
    let nin = match nin {
        Some(n) => Some(n.to_string()),
        None if self_employed && row.get::<Option<String>, _>("orgnr").is_none() => {
            sqlx::query_scalar(
                "select nin from contractor_assessment
                 where company_id = $1 and party_id = $2 and nin is not null
                 order by created_at desc, id desc limit 1",
            )
            .bind(company_id)
            .bind(party_id)
            .fetch_optional(pool)
            .await?
        }
        None => None,
    };
    sqlx::query(
        "insert into contractor_assessment
             (id, company_id, party_id, self_employed, nin, decided_by)
         values ($1,$2,$3,$4,$5,$6)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(party_id)
    .bind(self_employed)
    .bind(nin)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(())
}

/// Every judgement on the supplier, newest first: the first one applies.
pub async fn assessments(
    pool: &PgPool,
    company_id: Uuid,
    party_id: Uuid,
) -> Result<Vec<Assessment>> {
    let rows = sqlx::query(
        "select self_employed, nin, decided_by, created_at from contractor_assessment
         where company_id = $1 and party_id = $2 order by created_at desc, id desc",
    )
    .bind(company_id)
    .bind(party_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Assessment {
            self_employed: r.get("self_employed"),
            nin: r.get("nin"),
            decided_by: r.get("decided_by"),
            created_at: r.get("created_at"),
        })
        .collect())
}

/// One supplier with invoices in the year.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Line {
    pub party_id: Uuid,
    pub party_no: String,
    pub name: String,
    pub orgnumber: Option<String>,
    /// Never serialized: the portal shows the birth date, the download
    /// carries the number.
    #[serde(skip)]
    pub nin: Option<String>,
    /// Invoiced excluding VAT, net of credit notes, øre.
    pub invoiced_ore: i64,
}

impl Line {
    fn id(&self) -> Option<RecipientId> {
        match (&self.orgnumber, &self.nin) {
            (Some(o), _) => Some(RecipientId::Orgnumber(o.clone())),
            (None, Some(n)) => Some(RecipientId::Nin(n.clone())),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Withdrawn {
    pub name: String,
    /// Already sent with 0 in an earlier correction: it is sent with 0
    /// again (every delivery is the whole set) but is nothing new.
    pub already_zero: bool,
    /// May be a fødselsnummer, so never serialized.
    #[serde(skip)]
    pub id: RecipientId,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Report {
    pub income_year: i32,
    /// Marked self-employed, with a net to report.
    pub recipients: Vec<Line>,
    /// Records an earlier delivery made that the ledger no longer
    /// supports (marked no since, or credited to nothing): sent with 0,
    /// which is how Skatteetaten deletes one, in every later delivery.
    pub withdrawn: Vec<Withdrawn>,
    /// Suppliers with invoices in the year nobody has assessed. A warning:
    /// the decision on 2026-11-28 was to warn, not to block.
    pub unassessed: Vec<Line>,
    /// What stops the report from being delivered.
    pub hindrances: Vec<String>,
}

/// Every supplier's invoiced amount in the year excluding VAT, from the
/// supplier ledger (docs/selvstendig.md, «Tallene»):
///
/// - An entry crediting the supplier is an invoice when the same voucher
///   charges something outside class 2 (a cost, an asset, VAT) and no
///   money came in (an account 19xx: that is a refund). The open-items
///   migration charges 2050 and is history, not an invoice of the year.
/// - An entry debiting the supplier is a credit note only when the same
///   voucher credits a cost or income account (class 3–8, agio excepted)
///   or VAT, and no money went out. Anything else is a payment, also one
///   through a credit card, a clearing account or set-off.
/// - The VAT is the voucher's own on 2700–2719, shared pro rata if the
///   voucher holds several suppliers.
async fn invoiced(pool: &PgPool, company_id: Uuid, year: i32) -> Result<Vec<(Uuid, i64)>> {
    let start = NaiveDate::from_ymd_opt(year, 1, 1).context("ugyldig år")?;
    let end = NaiveDate::from_ymd_opt(year, 12, 31).context("ugyldig år")?;
    let rows = sqlx::query(
        "with sup as (
             select e.voucher_id, e.party_id, e.amount_ore
             from entry e
             join voucher v on v.id = e.voucher_id
             join account a on a.id = e.account_id
             where v.company_id = $1 and v.voucher_date between $2 and $3
               and a.reskontro_kind = 'leverandor'
         ), vo as (
             select e.voucher_id,
                    coalesce(sum(e.amount_ore) filter (where a.number like '19%'), 0) as money,
                    coalesce(sum(e.amount_ore)
                             filter (where a.number between '2700' and '2719'), 0) as vat,
                    -- Something was credited back against costs or VAT: what
                    -- makes a debit on the supplier a credit note rather than
                    -- a payment through some other account. Agio is not.
                    coalesce(bool_or(e.amount_ore < 0
                        and ((a.number >= '3000' and a.number not in ('8060', '8160'))
                             or a.number between '2700' and '2719')), false) as reversed,
                    -- Something was charged outside class 2 (VAT aside): what
                    -- makes a credit on the supplier an invoice. The open-items
                    -- migration (against 2050) and a move between suppliers
                    -- charge nothing and are not invoices of the year.
                    coalesce(bool_or(e.amount_ore > 0
                        and (a.number not like '2%' or a.number between '2700' and '2719')),
                        false) as charged
             from entry e
             join account a on a.id = e.account_id
             where e.voucher_id in (select voucher_id from sup)
             group by e.voucher_id
         )
         select s.voucher_id, s.party_id, -sum(s.amount_ore)::bigint as gross, vo.vat::bigint as vat
         from sup s join vo on vo.voucher_id = s.voucher_id
         where (s.amount_ore < 0 and vo.money <= 0 and vo.charged)
            or (s.amount_ore > 0 and vo.money >= 0 and vo.reversed)
         group by s.voucher_id, s.party_id, vo.vat",
    )
    .bind(company_id)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await?;
    let shares: Vec<VoucherShare<Uuid>> = rows
        .iter()
        .map(|r| VoucherShare {
            voucher: r.get("voucher_id"),
            party: r.get("party_id"),
            gross_ore: r.get("gross"),
            voucher_vat_ore: r.get("vat"),
        })
        .collect();
    Ok(core::invoiced_excl_vat(&shares))
}

/// The year's report as the ledger and the assessments stand now.
pub async fn report(pool: &PgPool, company_id: Uuid, year: i32) -> Result<Report> {
    let invoiced = invoiced(pool, company_id, year).await?;
    let ids: Vec<Uuid> = invoiced.iter().map(|(p, _)| *p).collect();
    let rows = sqlx::query(
        "select p.id, p.party_no, p.name, p.orgnr, a.self_employed, a.nin
         from party p
         left join lateral (
             select self_employed, nin from contractor_assessment c
             where c.company_id = p.company_id and c.party_id = p.id
             order by c.created_at desc, c.id desc limit 1
         ) a on true
         where p.company_id = $1 and p.id = any($2)",
    )
    .bind(company_id)
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let mut report = Report {
        income_year: year,
        recipients: Vec::new(),
        withdrawn: Vec::new(),
        unassessed: Vec::new(),
        hindrances: Vec::new(),
    };
    for (party, ore) in invoiced {
        let r = rows
            .iter()
            .find(|r| r.get::<Uuid, _>("id") == party)
            .context("leverandøren finnes ikke")?;
        let line = Line {
            party_id: party,
            party_no: r.get("party_no"),
            name: r.get("name"),
            orgnumber: r.get("orgnr"),
            nin: r.get("nin"),
            invoiced_ore: ore,
        };
        match r.get::<Option<bool>, _>("self_employed") {
            None if ore > 0 => report.unassessed.push(line),
            // Nothing is reported at a net of 0 or below, and an amount
            // that rounds to 0 kroner is no record either.
            Some(true) if core::kroner(ore) > 0 => {
                if line.id().is_none() {
                    report.hindrances.push(format!(
                        "{} ({}) mangler organisasjonsnummer og fødselsnummer",
                        line.name, line.party_no
                    ));
                }
                report.recipients.push(line);
            }
            _ => {}
        }
    }
    let by_name = |a: &Line, b: &Line| a.name.cmp(&b.name).then(a.party_no.cmp(&b.party_no));
    report.recipients.sort_by(by_name);
    report.unassessed.sort_by(by_name);

    // What the newest delivery reported that is no longer here.
    if let Some(doc) = newest_delivered_document(pool, company_id, year).await? {
        let now: Vec<RecipientId> = report.recipients.iter().filter_map(Line::id).collect();
        for (id, name, amount) in records_in(&doc)? {
            if !now.contains(&id) {
                report.withdrawn.push(Withdrawn {
                    name,
                    id,
                    already_zero: amount == 0,
                });
            }
        }
    }
    if report.recipients.is_empty() && report.withdrawn.is_empty() {
        report.hindrances.push(format!(
            "ingen selvstendig næringsdrivende å rapportere for {year}"
        ));
    }
    // Whatever else the renderer refuses (an orgnr failing its check
    // digits, a name too long) is named here too, so the preview never
    // offers a file the download then refuses.
    if report.hindrances.is_empty() {
        let settings = crate::company_settings(pool, company_id).await?;
        if let Err(e) = core::render(&delivery(&report, settings, "preview")) {
            report.hindrances.push(e.to_string());
        }
    }
    Ok(report)
}

/// (identifier, name, amount in kroner) of every record in a delivered
/// document.
fn records_in(document: &str) -> Result<Vec<(RecipientId, String, i64)>> {
    let v: serde_json::Value = serde_json::from_str(document)?;
    let mut out = Vec::new();
    for o in v["leveranse"]["oppgave"].as_array().into_iter().flatten() {
        let owner = &o["oppgaveeier"];
        let id = match (
            owner["organisasjonsnummer"].as_str(),
            owner["foedselsnummer"].as_str(),
        ) {
            (Some(org), _) => RecipientId::Orgnumber(org.into()),
            (None, Some(n)) => RecipientId::Nin(n.into()),
            _ => bail!("en levert oppgave mangler identifikator"),
        };
        out.push((
            id,
            owner["navn"].as_str().unwrap_or_default().to_string(),
            o["betaltBeloep"].as_i64().unwrap_or_default(),
        ));
    }
    Ok(out)
}

/// The JSON for the year with this delivery reference. Refuses, naming
/// every hindrance, a report that cannot be delivered.
pub async fn document(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    reference: &str,
) -> Result<String> {
    let report = report(pool, company_id, year).await?;
    ensure!(
        report.hindrances.is_empty(),
        "oppgaven over betalinger til selvstendig næringsdrivende kan ikke leveres: {}",
        report.hindrances.join("; ")
    );
    let settings = crate::company_settings(pool, company_id).await?;
    Ok(core::render(&delivery(&report, settings, reference))?)
}

fn delivery(report: &Report, settings: crate::CompanySettings, reference: &str) -> Delivery {
    let mut recipients: Vec<Recipient> = report
        .recipients
        .iter()
        .filter_map(|l| {
            Some(Recipient {
                id: l.id()?,
                name: l.name.clone(),
                paid_ore: l.invoiced_ore,
            })
        })
        .collect();
    for w in &report.withdrawn {
        recipients.push(Recipient {
            id: w.id.clone(),
            name: w.name.clone(),
            paid_ore: 0,
        });
    }
    Delivery {
        income_year: report.income_year,
        payer_orgnumber: settings.orgnumber,
        reference: reference.to_string(),
        source_system: SOURCE_SYSTEM.into(),
        // The company, not the person: a retry by someone else must render
        // the same bytes.
        contact: Contact {
            name: Some(settings.name),
            phone: None,
            email: settings.email,
        },
        recipients,
    }
}

async fn newest_delivered_document(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select s.document from contractor_report_submission s
         where s.company_id = $1 and s.income_year = $2
           and exists (select 1 from contractor_report_submission_event e
                       where e.submission_id = s.id and e.kind = 'receipt')
           -- A rejected delivery counts as not delivered.
           and not exists (select 1 from contractor_report_submission_event o
                           where o.submission_id = s.id and o.kind = 'outcome'
                             and o.detail->>'kind' = 'Rejection')
         order by s.created_at desc limit 1",
    )
    .bind(company_id)
    .bind(year)
    .fetch_optional(pool)
    .await?)
}

// --- Submission --------------------------------------------------------------

pub struct Rail {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: regnmed_gov::contractor_payments::ContractorPaymentsClient,
}

impl Rail {
    /// None without MASKINPORTEN_CLIENT_ID: the rail is off, not broken.
    pub fn from_env() -> Result<Option<Self>> {
        if std::env::var("MASKINPORTEN_CLIENT_ID").is_err() {
            return Ok(None);
        }
        let mut config = regnmed_gov::maskinporten::MaskinportenConfig::from_env()?;
        config.scopes = regnmed_gov::contractor_payments::SCOPES.into();
        Ok(Some(Self {
            tokens: regnmed_gov::maskinporten::TokenProvider::new(config),
            client: regnmed_gov::contractor_payments::ContractorPaymentsClient::from_env(),
        }))
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Submission {
    pub id: Uuid,
    #[serde(rename = "inntektsar")]
    pub income_year: i32,
    #[serde(rename = "antall_oppgaver")]
    pub records: usize,
    #[serde(rename = "opprettet_av")]
    pub created_by: String,
    #[serde(rename = "opprettet")]
    pub created_at: DateTime<Utc>,
    #[serde(skip)]
    pub document: String,
    #[serde(skip)]
    pub idempotency_key: Uuid,
    /// `ikke_levert`, `levert`, `godkjent`, `avvist`, `behandlet`, or
    /// `lastet_ned`: a file downloaded to file by hand, never sent by us.
    pub status: &'static str,
    #[serde(rename = "siste_feil")]
    pub last_error: Option<String>,
    pub forsendelse_id: Option<String>,
    #[serde(skip)]
    pub dialog_id: Option<String>,
    /// Skatteetaten's answer (`regnmed_gov::shareholder_return::Outcome`).
    #[serde(rename = "svar")]
    pub outcome: Option<serde_json::Value>,
}

/// The year's submissions, newest first.
pub async fn submissions(pool: &PgPool, company_id: Uuid, year: i32) -> Result<Vec<Submission>> {
    let rows = sqlx::query(
        "select s.id, s.income_year, s.document, s.idempotency_key, s.created_by, s.created_at,
                r.dialog_id, r.forsendelse_id, o.detail as outcome,
                exists(select 1 from contractor_report_submission_event d
                        where d.submission_id = s.id and d.kind = 'downloaded') as downloaded,
                (select f.detail->>'error' from contractor_report_submission_event f
                  where f.submission_id = s.id and f.kind = 'failed'
                  order by f.created_at desc limit 1) as last_error
         from contractor_report_submission s
         left join contractor_report_submission_event r
                on r.submission_id = s.id and r.kind = 'receipt'
         left join contractor_report_submission_event o
                on o.submission_id = s.id and o.kind = 'outcome'
         where s.company_id = $1 and s.income_year = $2
         order by s.created_at desc",
    )
    .bind(company_id)
    .bind(year)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            let document: String = r.get("document");
            let forsendelse_id: Option<String> = r.get("forsendelse_id");
            let outcome: Option<serde_json::Value> = r.get("outcome");
            let status = match (&forsendelse_id, &outcome) {
                (None, _) if r.get::<bool, _>("downloaded") => "lastet_ned",
                (None, _) => "ikke_levert",
                (Some(_), None) => "levert",
                (Some(_), Some(o)) => match o["kind"].as_str() {
                    Some("Acceptance") => "godkjent",
                    Some("Rejection") => "avvist",
                    _ => "behandlet",
                },
            };
            Ok(Submission {
                id: r.get("id"),
                income_year: r.get("income_year"),
                records: records_in(&document)?.len(),
                created_by: r.get("created_by"),
                created_at: r.get("created_at"),
                document,
                idempotency_key: r.get("idempotency_key"),
                status,
                last_error: r.get("last_error"),
                forsendelse_id,
                dialog_id: r.get("dialog_id"),
                outcome,
            })
        })
        .collect()
}

/// The delivery to send for `year` now: the newest undelivered one when
/// the report still renders the same (a retry: same bytes, same key),
/// otherwise a new one. A report identical to the newest delivered one is
/// refused: there is nothing to correct. Anything else after a delivery is
/// a correction, and Skatteetaten replaces record by record.
async fn prepare(pool: &PgPool, company_id: Uuid, year: i32, by: &str) -> Result<Submission> {
    let mut tx = pool.begin().await?;
    // Two clicks at once must not store two deliveries.
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("contractor_payments:{company_id}:{year}"))
        .execute(&mut *tx)
        .await?;
    let existing = submissions(pool, company_id, year).await?;
    // The stored id is the reference inside the stored document, so
    // re-rendering with it shows whether anything has changed since.
    let unchanged = async |s: &Submission| -> Result<bool> {
        Ok(document(pool, company_id, year, &s.id.to_string()).await? == s.document)
    };
    // A download in between is no attempt: the retry is still the newest
    // stored one that was meant to be sent.
    if let Some(s) = existing
        .iter()
        .find(|s| s.status != "lastet_ned")
        .filter(|s| s.status == "ikke_levert")
        && unchanged(s).await?
    {
        return Ok(s.clone());
    }
    // A rejected report counts as not delivered (the rettledning), so the
    // same one may go again; a downloaded file is not known to be filed.
    if let Some(d) = existing
        .iter()
        .find(|s| !matches!(s.status, "ikke_levert" | "avvist" | "lastet_ned"))
        && unchanged(d).await?
    {
        bail!(
            "oppgaven for {year} er allerede levert slik den står nå. Rett leverandørene \
             eller bilagene først om noe er feil"
        );
    }
    let id = Uuid::now_v7();
    let doc = document(pool, company_id, year, &id.to_string()).await?;
    sqlx::query(
        "insert into contractor_report_submission
             (id, company_id, income_year, document, idempotency_key, created_by)
         values ($1,$2,$3,$4,$5,$6)",
    )
    .bind(id)
    .bind(company_id)
    .bind(year)
    .bind(&doc)
    .bind(Uuid::new_v4())
    .bind(by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    submissions(pool, company_id, year)
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .context("the delivery just stored")
}

/// What the person filing is told when a delivery got no receipt. A fault
/// in the content is refused again on a resend; anything else may pass.
fn refusal_message(e: &anyhow::Error) -> String {
    match e.downcast_ref::<regnmed_gov::contractor_payments::CallRefused>() {
        Some(r) if r.is_content_error() => format!(
            "Skatteetaten avviste oppgaven, og den er ikke levert: {}. Feilen ligger i \
             innholdet, så å sende den samme oppgaven igjen hjelper ikke. Rett det feilen \
             peker på, og send på nytt.",
            r.message
        ),
        Some(r) => format!(
            "Skatteetaten tok ikke imot oppgaven (HTTP {}): {}. Den er lagret og sendes \
             uendret (samme idempotensnøkkel) neste gang du sender, så lenge tallene ikke er \
             endret — den leveres ikke to ganger.",
            r.status.as_u16(),
            r.message
        ),
        None => format!(
            "Skatteetaten tok ikke imot oppgaven: {e:#}. Den er lagret og sendes uendret \
             (samme idempotensnøkkel) neste gang du sender, så lenge tallene ikke er endret \
             — den leveres ikke to ganger."
        ),
    }
}

/// Files the year's report with Skatteetaten: stored first, sent second.
/// Refused unless the company has accepted the terms in force. `acting` is
/// the person filing, who picks the system user (`altinn_agent::route`).
pub async fn submit(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    year: i32,
    by: &str,
    acting: crate::altinn_agent::Acting,
) -> Result<Submission> {
    ensure!(
        crate::terms::may_file(&crate::terms::acceptances(pool, company_id).await?),
        "selskapet har ikke godtatt gjeldende kundevilkår for kall mot myndighetene, så \
         oppgaven sendes ikke. En administrator godtar dem under Administrasjon → \
         Firmaopplysninger."
    );
    let s = prepare(pool, company_id, year, by).await?;
    let orgnumber = crate::company_settings(pool, company_id).await?.orgnumber;
    let route =
        crate::altinn_agent::route(pool, company_id, acting, "contractor_report", s.id).await?;
    match rail
        .client
        .submit(
            &rail.tokens.via(&route),
            &orgnumber,
            year,
            &s.document,
            s.idempotency_key,
        )
        .await
    {
        Ok(receipt) => {
            record(
                pool,
                s.id,
                "receipt",
                Some((&receipt.dialog_id, &receipt.forsendelse_id)),
                None,
                by,
            )
            .await?
        }
        Err(e) => {
            let refused = e.downcast_ref::<regnmed_gov::contractor_payments::CallRefused>();
            // `error` is what the portal shows; the answer itself stays as evidence.
            let detail = match refused {
                Some(r) => serde_json::json!({
                    "error": r.message,
                    "status": r.status.as_u16(),
                    "response": r.body,
                }),
                None => serde_json::json!({ "error": format!("{e:#}") }),
            };
            record(pool, s.id, "failed", None, Some(detail), by).await?;
            bail!(refusal_message(&e));
        }
    }
    submissions(pool, company_id, year)
        .await?
        .into_iter()
        .find(|x| x.id == s.id)
        .context("the delivery just sent")
}

/// Fetches Skatteetaten's answer for a delivered submission that waits for
/// one, and stores it when it exists. `false`: no such submission.
pub async fn fetch_outcome(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    submission_id: Uuid,
    by: &str,
    acting: crate::altinn_agent::Acting,
) -> Result<bool> {
    let Some(year): Option<i32> = sqlx::query_scalar(
        "select income_year from contractor_report_submission where id = $1 and company_id = $2",
    )
    .bind(submission_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(false);
    };
    let s = submissions(pool, company_id, year)
        .await?
        .into_iter()
        .find(|s| s.id == submission_id)
        .context("ukjent innsending")?;
    let (Some(dialog), Some(forsendelse), None) = (&s.dialog_id, &s.forsendelse_id, &s.outcome)
    else {
        return Ok(true);
    };
    let orgnumber = crate::company_settings(pool, company_id).await?.orgnumber;
    let route =
        crate::altinn_agent::route(pool, company_id, acting, "contractor_report", s.id).await?;
    if let Some(o) = rail
        .client
        .outcome(&rail.tokens.via(&route), &orgnumber, dialog, forsendelse)
        .await?
    {
        record(
            pool,
            s.id,
            "outcome",
            None,
            Some(serde_json::to_value(o)?),
            by,
        )
        .await?;
    }
    Ok(true)
}

/// Feedback document `index` of the stored answer to `submission_id`:
/// (file name, Skatteetaten's document). `None` when the company has no
/// such filing, or the filing no such document.
pub async fn feedback_document(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    submission_id: Uuid,
    index: usize,
    acting: crate::altinn_agent::Acting,
) -> Result<Option<(String, regnmed_gov::contractor_payments::Document)>> {
    feedback_document_by(pool, company_id, rail, submission_id, acting, |docs| {
        docs.into_iter().nth(index)
    })
    .await
}

/// Skatteetaten's deviation list for a filing, read from the feedback XML;
/// `None` while there is no answer, or no XML in it.
pub async fn feedback(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    submission_id: Uuid,
    acting: crate::altinn_agent::Acting,
) -> Result<Option<regnmed_core::contractor_payments::Feedback>> {
    let xml = feedback_document_by(pool, company_id, rail, submission_id, acting, |docs| {
        docs.into_iter().find(|(name, _)| name.ends_with(".xml"))
    })
    .await?;
    let Some((_, doc)) = xml else { return Ok(None) };
    let text = String::from_utf8_lossy(&doc.bytes);
    regnmed_core::contractor_payments::parse_feedback(&text)
        .map(Some)
        .map_err(|e| anyhow::anyhow!("tilbakemeldingen kunne ikke leses: {e}"))
}

async fn feedback_document_by(
    pool: &PgPool,
    company_id: Uuid,
    rail: &Rail,
    submission_id: Uuid,
    acting: crate::altinn_agent::Acting,
    pick: impl FnOnce(Vec<(String, String)>) -> Option<(String, String)>,
) -> Result<Option<(String, regnmed_gov::contractor_payments::Document)>> {
    let Some(year): Option<i32> = sqlx::query_scalar(
        "select income_year from contractor_report_submission where id = $1 and company_id = $2",
    )
    .bind(submission_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let Some(s) = submissions(pool, company_id, year)
        .await?
        .into_iter()
        .find(|s| s.id == submission_id)
    else {
        return Ok(None);
    };
    let Some(outcome) = s.outcome else {
        return Ok(None);
    };
    let outcome: regnmed_gov::contractor_payments::Outcome = serde_json::from_value(outcome)?;
    let Some((name, url)) = pick(outcome.documents) else {
        return Ok(None);
    };
    let orgnumber = crate::company_settings(pool, company_id).await?.orgnumber;
    let route =
        crate::altinn_agent::route(pool, company_id, acting, "contractor_report", s.id).await?;
    let doc = rail
        .client
        .document(&rail.tokens.via(&route), &orgnumber, year, &url)
        .await?;
    Ok(Some((name, doc)))
}

async fn record(
    pool: &PgPool,
    submission_id: Uuid,
    kind: &str,
    receipt: Option<(&str, &str)>,
    detail: Option<serde_json::Value>,
    by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into contractor_report_submission_event
             (id, submission_id, kind, dialog_id, forsendelse_id, detail, created_by)
         values ($1,$2,$3,$4,$5,$6,$7)
         on conflict do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(submission_id)
    .bind(kind)
    .bind(receipt.map(|r| r.0))
    .bind(receipt.map(|r| r.1))
    .bind(detail)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(())
}

// --- The recipient's copy (skatteforvaltningsloven § 7-14 (3), #364) ---------

/// The file to file by hand, stored like a submission (marked
/// `downloaded`) so the recipients' copies are made from the bytes handed
/// out. Each download is its own delivery reference.
pub async fn download(pool: &PgPool, company_id: Uuid, year: i32, by: &str) -> Result<String> {
    let id = Uuid::now_v7();
    let doc = document(pool, company_id, year, &id.to_string()).await?;
    let mut tx = pool.begin().await?;
    sqlx::query(
        "insert into contractor_report_submission
             (id, company_id, income_year, document, idempotency_key, created_by)
         values ($1,$2,$3,$4,$5,$6)",
    )
    .bind(id)
    .bind(company_id)
    .bind(year)
    .bind(&doc)
    .bind(Uuid::new_v4())
    .bind(by)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "insert into contractor_report_submission_event
             (id, submission_id, kind, detail, created_by)
         values ($1,$2,'downloaded','{}'::jsonb,$3)",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(doc)
}

/// One record of a stored delivery, as its recipient's copy shows it.
#[derive(Debug, Clone)]
pub struct Copy {
    /// Position in the stored document, which never changes.
    pub record: usize,
    pub name: String,
    /// As delivered; may be a fødselsnummer, so only the copy itself
    /// prints it.
    pub id: RecipientId,
    /// `betaltBeloep` as delivered. 0 withdraws an earlier record.
    pub amount_kr: i64,
    /// The supplier the record belongs to, found by its identifier, and
    /// that supplier's e-mail address today.
    pub party_id: Option<Uuid>,
    pub email: Option<String>,
    /// (to, sent_by, sent_at) of every copy sent by e-mail.
    pub sent: Vec<(String, String, DateTime<Utc>)>,
}

/// The stored delivery copies are made from: delivered (and not rejected)
/// or downloaded. None: no such submission in this company.
async fn copy_source(
    pool: &PgPool,
    company_id: Uuid,
    submission_id: Uuid,
) -> Result<Option<Submission>> {
    let Some(year): Option<i32> = sqlx::query_scalar(
        "select income_year from contractor_report_submission where id = $1 and company_id = $2",
    )
    .bind(submission_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let s = submissions(pool, company_id, year)
        .await?
        .into_iter()
        .find(|s| s.id == submission_id)
        .context("ukjent innsending")?;
    ensure!(
        !matches!(s.status, "ikke_levert" | "avvist"),
        "kopi til mottakerne lages bare av en oppgave som er levert eller lastet ned"
    );
    Ok(Some(s))
}

/// Every record in a stored delivery, with what is needed to send its copy.
pub async fn copies(
    pool: &PgPool,
    company_id: Uuid,
    submission_id: Uuid,
) -> Result<Option<Vec<Copy>>> {
    let Some(s) = copy_source(pool, company_id, submission_id).await? else {
        return Ok(None);
    };
    Ok(Some(copies_of(pool, company_id, &s).await?))
}

async fn copies_of(pool: &PgPool, company_id: Uuid, s: &Submission) -> Result<Vec<Copy>> {
    let sent = sqlx::query(
        "select contractor_record, to_email, sent_by, created_at from utsendelse
         where contractor_submission_id = $1 order by created_at",
    )
    .bind(s.id)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for (record, (id, name, amount_kr)) in records_in(&s.document)?.into_iter().enumerate() {
        let party = match &id {
            RecipientId::Orgnumber(o) => {
                // Each supplier with this orgnr, and whether its current
                // judgement is self-employed.
                let rows = sqlx::query(
                    "select p.id, p.email,
                            coalesce((select a.self_employed from contractor_assessment a
                                      where a.company_id = p.company_id and a.party_id = p.id
                                      order by a.created_at desc, a.id desc limit 1), false)
                              as self_employed
                     from party p
                     where p.company_id = $1 and p.kind = 'leverandor' and p.orgnr = $2",
                )
                .bind(company_id)
                .bind(o)
                .fetch_all(pool)
                .await?;
                let assessed: Vec<_> = rows
                    .iter()
                    .filter(|r| r.get::<bool, _>("self_employed"))
                    .collect();
                // Never guess between two suppliers: no party, so no address.
                let pick = match (assessed.as_slice(), rows.as_slice()) {
                    ([one], _) => Some(*one),
                    ([], [one]) => Some(one),
                    _ => None,
                };
                pick.map(|r| (r.get("id"), r.get("email")))
            }
            RecipientId::Nin(n) => sqlx::query(
                "select p.id, p.email from contractor_assessment a
                     join party p on p.company_id = a.company_id and p.id = a.party_id
                     where a.company_id = $1 and a.nin = $2
                     order by a.created_at desc, a.id desc limit 1",
            )
            .bind(company_id)
            .bind(n)
            .fetch_optional(pool)
            .await?
            .map(|r| (r.get("id"), r.get("email"))),
        };
        let party: Option<(Uuid, Option<String>)> = party;
        out.push(Copy {
            record,
            name,
            id,
            amount_kr,
            party_id: party.as_ref().map(|p| p.0),
            email: party.and_then(|p| p.1).filter(|e| !e.trim().is_empty()),
            sent: sent
                .iter()
                .filter(|r| r.get::<i32, _>("contractor_record") as usize == record)
                .map(|r| (r.get("to_email"), r.get("sent_by"), r.get("created_at")))
                .collect(),
        });
    }
    Ok(out)
}

/// The payer as reported: (name, orgnr) from the stored document. The
/// name falls back to today's settings for a document without contact
/// details.
fn reported_payer(s: &Submission, settings: &crate::CompanySettings) -> Result<(String, String)> {
    let doc: serde_json::Value = serde_json::from_str(&s.document)?;
    let payer = &doc["leveranse"]["oppgavegiver"];
    let orgnumber = payer["organisasjonsnummer"]
        .as_str()
        .context("levert oppgave mangler oppgavegiver")?
        .to_string();
    let name = payer["kontaktinformasjon"]["navn"]
        .as_str()
        .map_or_else(|| settings.name.clone(), str::to_string);
    Ok((name, orgnumber))
}

fn render_copy_file(
    s: &Submission,
    settings: &crate::CompanySettings,
    record: usize,
    recipient_id: RecipientId,
    recipient_name: String,
    amount_kr: i64,
) -> Result<(String, Vec<u8>)> {
    let (payer_name, payer_orgnumber) = reported_payer(s, settings)?;
    let pdf = core::render_copy(&core::CopyInput {
        payer_name,
        payer_orgnumber,
        // Not in the stored document: the company's address today.
        payer_address: settings.address.clone(),
        income_year: s.income_year,
        recipient_name,
        recipient_id,
        amount_kr,
    });
    Ok((
        format!(
            "arsoppgave-selvstendig-{}-{}.pdf",
            s.income_year,
            record + 1
        ),
        pdf,
    ))
}

/// One recipient's copy as (filename, PDF). None: no such submission or
/// record.
pub async fn copy_pdf(
    pool: &PgPool,
    company_id: Uuid,
    submission_id: Uuid,
    record: usize,
) -> Result<Option<(String, Vec<u8>)>> {
    let Some(s) = copy_source(pool, company_id, submission_id).await? else {
        return Ok(None);
    };
    let Some((id, name, amount_kr)) = records_in(&s.document)?.into_iter().nth(record) else {
        return Ok(None);
    };
    let settings = crate::company_settings(pool, company_id).await?;
    render_copy_file(&s, &settings, record, id, name, amount_kr).map(Some)
}

/// The mail carrying one recipient's copy to the supplier's stored
/// address. None: no such submission or record.
pub async fn copy_email_payload(
    pool: &PgPool,
    company_id: Uuid,
    submission_id: Uuid,
    record: usize,
) -> Result<Option<crate::EmailPayload>> {
    let Some(s) = copy_source(pool, company_id, submission_id).await? else {
        return Ok(None);
    };
    let Some(copy) = copies_of(pool, company_id, &s)
        .await?
        .into_iter()
        .nth(record)
    else {
        return Ok(None);
    };
    let to = copy.email.with_context(|| {
        format!(
            "{} har ingen e-postadresse. Legg den inn på leverandøren, eller last ned kopien \
             og send den selv",
            copy.name
        )
    })?;
    let settings = crate::company_settings(pool, company_id).await?;
    let (payer, _) = reported_payer(&s, &settings)?;
    let (filename, pdf) =
        render_copy_file(&s, &settings, record, copy.id, copy.name, copy.amount_kr)?;
    let year = s.income_year;
    Ok(Some(crate::EmailPayload {
        to,
        subject: format!(
            "Årsoppgave for {year} fra {payer}: betalinger til selvstendig næringsdrivende"
        ),
        text: format!(
            "Hei,\n\nVedlagt er årsoppgaven over det {payer} har rapportert til Skatteetaten om \
             betalinger til deg som selvstendig næringsdrivende i {year}. Det samme er sendt \
             Skatteetaten (skatteforvaltningsloven § 7-14 tredje ledd).\n\nEr noe feil, ta \
             kontakt med {payer}.\n\nHilsen\n{payer}\n"
        ),
        reply_to: settings.email.filter(|e| !e.is_empty()),
        attachment: Some(crate::MailDocument { filename, pdf }),
        invoice_id: None,
        reminder_id: None,
        invitation_id: None,
    }))
}

/// Logs a sent copy; the id is the queue's Nats-Msg-Id, as for every send.
#[allow(clippy::too_many_arguments)]
pub async fn log_copy_dispatch(
    pool: &PgPool,
    id: Uuid,
    company_id: Uuid,
    submission_id: Uuid,
    record: usize,
    to: &str,
    subject: &str,
    sent_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into utsendelse
             (id, company_id, contractor_submission_id, contractor_record, to_email, subject, sent_by)
         values ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(id)
    .bind(company_id)
    .bind(submission_id)
    .bind(i32::try_from(record)?)
    .bind(to)
    .bind(subject)
    .bind(sent_by)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use regnmed_gov::contractor_payments::CallRefused;

    fn refused(status: u16) -> anyhow::Error {
        CallRefused {
            status: reqwest::StatusCode::from_u16(status).unwrap(),
            message: "Feil i metadata: Inntektsår i path og i innsending er ulike (GLD_1052)"
                .into(),
            body: "{}".into(),
        }
        .into()
    }

    #[test]
    fn a_content_error_says_to_fix_it_and_anything_else_to_resend() {
        for status in [400, 422] {
            let content = refusal_message(&refused(status));
            assert!(
                content.contains("ikke levert: Feil i metadata"),
                "{content}"
            );
            assert!(content.contains("Rett det"), "{content}");
            assert!(!content.contains("sendes uendret"), "{content}");
        }
        // The address or the setup, not the data: nothing in it to correct.
        for status in [403, 404, 415, 500] {
            let other = refusal_message(&refused(status));
            assert!(other.contains(&format!("(HTTP {status})")), "{other}");
            assert!(other.contains("sendes uendret"), "{other}");
        }
        let network = refusal_message(&anyhow::anyhow!("connection reset"));
        assert!(network.contains("connection reset") && network.contains("sendes uendret"));
    }
}
