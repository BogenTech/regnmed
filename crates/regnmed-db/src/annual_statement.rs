//! The yearly statement to each employee (skatteforvaltningsforskriften
//! § 7-13-2; docs/lonn.md «Sammenstillingen til de ansatte», #367).
//!
//! Read from the a-meldinger Skatteetaten TOOK: a stored body with a
//! receipt, not rejected in the feedback, and not replaced by a later
//! melding that was itself taken. Never recomputed from payroll: the
//! statement says what was reported, and only the stored body knows that.
//! The holiday pay basis is the one exception -- the a-melding does not
//! carry it -- and comes from the insert-only payroll lines.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use regnmed_core::annual_statement::{self as core, Statement};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// One employee's statement and what is needed to hand it over.
#[derive(Debug, Clone)]
pub struct EmployeeStatement {
    pub employee_id: Uuid,
    pub statement: Statement,
    /// The linked portal user's address: the only one a statement carrying
    /// the fødselsnummer is sent to.
    pub email: Option<String>,
    /// (to, sent_by, sent_at) of every e-mailed statement.
    pub sent: Vec<(String, String, DateTime<Utc>)>,
    /// The figures differ from the last statement sent (a melding taken,
    /// rejected or replaced since, a new run): Skatteetaten asks for an
    /// updated statement then. The letterhead changing does not count.
    pub changed_since_sent: bool,
    /// The employment has ended. The linked address may be a work mailbox
    /// the person no longer reads, so the portal asks before sending.
    pub has_left: bool,
}

#[derive(Debug, Clone)]
pub struct YearStatements {
    pub statements: Vec<EmployeeStatement>,
    /// Payment dates of runs paid in the year with no melding taken: their
    /// pay is in no statement, so the statements are incomplete until they
    /// are reported.
    pub unreported_runs: Vec<chrono::NaiveDate>,
}

/// Every income recipient in a stored a-melding JSON body.
fn reported(body: &str) -> Result<Vec<core::Reported>, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("a-meldingen er ikke JSON: {e}"))?;
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let text = |v: &serde_json::Value, what: &str| {
        v.as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("a-meldingen mangler {what}"))
    };
    let mut out = Vec::new();
    for business in list(&v["leveranse"]["oppgave"]["virksomhet"]) {
        for r in list(&business["inntektsmottaker"]) {
            let nin = text(&r["norskIdentifikator"], "norskIdentifikator")?;
            let employment_id = text(
                &r["arbeidsforhold"][0]["arbeidsforholdId"],
                "arbeidsforholdId",
            )?;
            let mut income = Vec::new();
            for i in list(&r["inntekt"]) {
                let raw = text(&i["beloep"], "beløp på en inntekt")?;
                income.push(core::IncomeLine {
                    description: text(&i["loennsinntekt"]["beskrivelse"], "beskrivelse")?,
                    benefit: text(&i["fordel"], "fordel")?,
                    withholdable: i["inngaarIGrunnlagForTrekk"].as_bool().unwrap_or(false),
                    amount_ore: regnmed_core::money::parse_kroner(&raw)
                        .ok_or_else(|| format!("ugyldig beløp {raw}"))?,
                });
            }
            let whole = |v: &serde_json::Value| {
                v.as_i64()
                    .ok_or_else(|| "a-meldingen har et trekk uten heltallsbeløp".to_string())
            };
            let mut withholding_kr = 0;
            for t in list(&r["forskuddstrekk"]) {
                withholding_kr -= whole(&t["beloep"])?;
            }
            let mut garnishments = Vec::new();
            for t in list(&r["utleggstrekk"]) {
                garnishments.push((
                    text(&t["beskrivelse"], "beskrivelse")?,
                    -whole(&t["beloep"])?,
                ));
            }
            out.push(core::Reported {
                employment_id,
                nin,
                income,
                withholding_kr,
                garnishments,
            });
        }
    }
    Ok(out)
}

/// Every melding Skatteetaten answered `avvist` in a tilbakemelding. One
/// answer covers the whole month, so a verdict on a melding can arrive in
/// the feedback stored on another one.
fn collect_rejected(feedback: &serde_json::Value, out: &mut HashSet<String>) {
    for l in feedback["mottak"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["mottattLeveranse"].as_array().into_iter().flatten())
        .filter(|l| l["mottakstatus"] == "avvist")
    {
        if let Some(id) = l["meldingsId"].as_str() {
            out.insert(id.to_string());
        }
    }
}

struct Counted {
    run_id: Option<Uuid>,
    period: String,
    body: String,
}

/// The meldinger for the year's months that Skatteetaten holds: per run,
/// the NEWEST melding taken (receipt) and not rejected -- every later
/// melding for a run is a replacement of an earlier one, so only one can
/// stand, and a rejected replacement leaves the one before it standing.
/// Likewise per month without a run, unless a run's melding for the month
/// counts: the run's first melding replaced it (F108). In period order, so
/// the statement's lines come out the same every time.
async fn counted(pool: &PgPool, company_id: Uuid, year: i32) -> Result<Vec<Counted>> {
    let (from, to) = (format!("{year:04}-01"), format!("{year:04}-12"));
    let feedback: Vec<serde_json::Value> = sqlx::query_scalar(
        "select e.detail from amelding_submission_event e
         join amelding_submission s on s.id = e.submission_id
         where s.company_id = $1 and s.period between $2 and $3 and e.kind = 'feedback'",
    )
    .bind(company_id)
    .bind(&from)
    .bind(&to)
    .fetch_all(pool)
    .await?;
    let mut rejected = HashSet::new();
    feedback
        .iter()
        .for_each(|f| collect_rejected(f, &mut rejected));

    let rows = sqlx::query(
        "select s.run_id, s.melding_id, s.replaces_melding_id, s.period, s.body
         from amelding_submission s
         where s.company_id = $1 and s.period between $2 and $3
           and exists (select 1 from amelding_submission_event r
                        where r.submission_id = s.id and r.kind = 'receipt')
         order by s.period, s.created_at, s.id",
    )
    .bind(company_id)
    .bind(&from)
    .bind(&to)
    .fetch_all(pool)
    .await?;
    // (run, period) -> the newest standing melding; ascending order, so the
    // last write wins.
    let mut standing: Vec<((Option<Uuid>, String), Counted)> = Vec::new();
    let held = || {
        rows.iter()
            .filter(|r| !rejected.contains(&r.get::<String, _>("melding_id")))
    };
    // A corrected run's melding replaces the reversed run's.
    let replaced: HashSet<String> = held()
        .filter_map(|r| r.get::<Option<String>, _>("replaces_melding_id"))
        .collect();
    for r in held().filter(|r| !replaced.contains(&r.get::<String, _>("melding_id"))) {
        let c = Counted {
            run_id: r.get("run_id"),
            period: r.get("period"),
            body: r.get("body"),
        };
        let key = (c.run_id, c.period.clone());
        match standing.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = c,
            None => standing.push((key, c)),
        }
    }
    let run_periods: HashSet<String> = standing
        .iter()
        .filter(|(k, _)| k.0.is_some())
        .map(|(k, _)| k.1.clone())
        .collect();
    Ok(standing
        .into_iter()
        .map(|(_, c)| c)
        .filter(|c| c.run_id.is_some() || !run_periods.contains(&c.period))
        .collect())
}

/// Every statement for the year: one per person the taken meldinger
/// reported income or trekk for, including those who have left.
pub async fn year(pool: &PgPool, company_id: Uuid, year: i32) -> Result<YearStatements> {
    let meldinger = counted(pool, company_id, year).await?;
    let settings = crate::company_settings(pool, company_id).await?;

    let mut by_employee: HashMap<Uuid, Statement> = HashMap::new();
    let mut runs_with_pay: Vec<Uuid> = Vec::new();
    for m in &meldinger {
        let body: serde_json::Value = serde_json::from_str(&m.body)?;
        // The payer as reported, not as the company is named today.
        let orgnumber = body["leveranse"]["opplysningspliktig"]["norskIdentifikator"]
            .as_str()
            .context("en lagret a-melding mangler opplysningspliktig")?
            .to_string();
        for r in reported(&m.body).map_err(anyhow::Error::msg)? {
            if r.income.is_empty() && r.withholding_kr == 0 && r.garnishments.is_empty() {
                continue; // the arbeidsforhold alone: nothing to state
            }
            runs_with_pay.extend(m.run_id);
            let employee_id: Uuid = r
                .employment_id
                .parse()
                .context("en arbeidsforholdId i en lagret a-melding er ikke en ansatt")?;
            by_employee
                .entry(employee_id)
                .or_insert_with(|| Statement {
                    payer_name: settings.name.clone(),
                    payer_orgnumber: orgnumber.clone(),
                    payer_address: settings.address.clone(),
                    year,
                    ..Default::default()
                })
                .add(&m.period, &r);
        }
    }

    let ids: Vec<Uuid> = by_employee.keys().copied().collect();
    let employees = sqlx::query(
        "select e.id, e.navn, p.email, e.ansatt_til < current_date as has_left,
                (select coalesce(sum(l.brutto_ore), 0)::bigint
                   from payroll_line l join active_payroll_run r on r.id = l.run_id
                  where l.employee_id = e.id
                    and r.utbetalt_dato >= make_date($3, 1, 1)
                    and r.utbetalt_dato < make_date($3 + 1, 1, 1)) as holiday_basis
         from employee e left join person p on p.id = e.person_id
         where e.company_id = $1 and e.id = any($2)",
    )
    .bind(company_id)
    .bind(&ids)
    .bind(year)
    .fetch_all(pool)
    .await?;
    let sent = sqlx::query(
        "select statement_employee_id, statement_figures_sha256, to_email, sent_by, created_at
         from utsendelse
         where company_id = $1 and statement_year = $2 order by created_at",
    )
    .bind(company_id)
    .bind(year)
    .fetch_all(pool)
    .await?;

    let mut statements = Vec::new();
    for e in &employees {
        let employee_id: Uuid = e.get("id");
        let mut statement = by_employee.remove(&employee_id).expect("queried by id");
        statement.employee_name = e.get("navn");
        statement.holiday_pay_basis_ore = e.get("holiday_basis");
        let mine: Vec<_> = sent
            .iter()
            .filter(|r| r.get::<Uuid, _>("statement_employee_id") == employee_id)
            .collect();
        let changed_since_sent = mine.last().is_some_and(|r| {
            r.get::<Vec<u8>, _>("statement_figures_sha256") != statement.figures_digest()
        });
        let sent: Vec<(String, String, DateTime<Utc>)> = mine
            .iter()
            .map(|r| (r.get("to_email"), r.get("sent_by"), r.get("created_at")))
            .collect();
        statements.push(EmployeeStatement {
            employee_id,
            changed_since_sent,
            has_left: e.get::<Option<bool>, _>("has_left").unwrap_or(false),
            statement,
            email: e
                .get::<Option<String>, _>("email")
                .filter(|m| !m.trim().is_empty()),
            sent,
        });
    }
    anyhow::ensure!(
        by_employee.is_empty(),
        "en lagret a-melding rapporterer et arbeidsforhold som ikke er en ansatt i selskapet"
    );
    statements.sort_by(|a, b| a.statement.employee_name.cmp(&b.statement.employee_name));

    let reported_runs: Vec<Uuid> = meldinger.iter().filter_map(|m| m.run_id).collect();
    let unreported_runs = sqlx::query_scalar(
        "select r.utbetalt_dato from payroll_run r
         where r.company_id = $1
           and (case when exists (select 1 from payroll_reversal v where v.run_id = r.id)
                     then r.id = any($4) else not (r.id = any($3)) end)
           and r.utbetalt_dato >= make_date($2, 1, 1) and r.utbetalt_dato < make_date($2 + 1, 1, 1)
         order by r.utbetalt_dato",
    )
    .bind(company_id)
    .bind(year)
    .bind(&reported_runs)
    // A reversed run whose pay still counts: the correction is not sent.
    .bind(&runs_with_pay)
    .fetch_all(pool)
    .await?;
    Ok(YearStatements {
        statements,
        unreported_runs,
    })
}

/// One employee's statement. None: nothing was reported about them that year.
pub async fn statement(
    pool: &PgPool,
    company_id: Uuid,
    year_: i32,
    employee_id: Uuid,
) -> Result<Option<EmployeeStatement>> {
    Ok(year(pool, company_id, year_)
        .await?
        .statements
        .into_iter()
        .find(|s| s.employee_id == employee_id))
}

pub fn filename(s: &Statement) -> String {
    format!("sammenstilling-{}-{}.pdf", s.year, s.employment_id)
}

/// The mail carrying the statement to the employee's own portal address.
pub fn email_payload(
    s: &EmployeeStatement,
    reply_to: Option<String>,
) -> Result<crate::EmailPayload> {
    let st = &s.statement;
    let to = s.email.clone().with_context(|| {
        format!(
            "{} er ikke koblet til en portalbruker med e-postadresse. Sammenstillingen inneholder \
             fødselsnummeret og sendes bare til den ansattes egen innlogging — koble den ansatte, \
             eller last ned PDF-en og gi den til vedkommende selv",
            st.employee_name
        )
    })?;
    let (payer, year) = (&st.payer_name, st.year);
    Ok(crate::EmailPayload {
        to,
        subject: format!("Sammenstilling for {year} fra {payer}"),
        text: format!(
            "Hei,\n\nVedlagt er sammenstillingen av det {payer} har rapportert om deg i \
             a-meldingene for {year} (skatteforvaltningsforskriften § 7-13-2). Opplysningene er \
             sendt Skatteetaten. Sammenlign med skattemeldingen din.\n\nEr noe feil, ta kontakt \
             med {payer}.\n\nHilsen\n{payer}\n"
        ),
        reply_to: reply_to.filter(|e| !e.is_empty()),
        attachment: Some(crate::MailDocument {
            filename: filename(st),
            pdf: core::render_pdf(st),
        }),
        invoice_id: None,
        reminder_id: None,
        invitation_id: None,
    })
}

/// Logs a sent statement with the digest of its figures; the id is the
/// queue's Nats-Msg-Id, as for every send.
#[allow(clippy::too_many_arguments)]
pub async fn log_dispatch(
    pool: &PgPool,
    id: Uuid,
    company_id: Uuid,
    employee_id: Uuid,
    year: i32,
    figures_sha256: [u8; 32],
    to: &str,
    subject: &str,
    sent_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into utsendelse
             (id, company_id, statement_employee_id, statement_year, statement_figures_sha256,
              to_email, subject, sent_by)
         values ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(id)
    .bind(company_id)
    .bind(employee_id)
    .bind(year)
    .bind(figures_sha256.to_vec())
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
    use regnmed_core::amelding::{Employment, Garnishment, Income, IncomeKind, Melding, Recipient};
    use regnmed_core::payroll::Zone;

    fn d(y: i32, m: u32, day: u32) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    /// What `render_json` writes is what `reported` reads back: øre in
    /// the decimal strings, trekk turned positive, the trekkfri part apart.
    #[test]
    fn a_rendered_melding_reads_back_as_reported() {
        let m = Melding {
            message_id: "9b8f6c1e-0d2a-4f3b-8e7c-6a5b4c3d2e1f".into(),
            replaces_message_id: None,
            delivered_at: d(2026, 4, 2).and_hms_opt(8, 0, 0).unwrap().and_utc(),
            source_system: "regnmed".into(),
            orgnumber: "935115086".into(),
            business_orgnumber: Some("974760673".into()),
            month: d(2026, 3, 1),
            payment_date: Some(d(2026, 3, 25)),
            zone: Zone::I,
            employer_contribution_rate_bp: 1410,
            // 14,1 % of 40 000,50 + 10 = 5 641,48 -> 5 641 kr.
            employer_contribution_ore: 564_100,
            refund_deduction_ore: 0,
            pension_premium_ore: 0,
            pension_providers: Vec::new(),
            recipients: vec![Recipient {
                name: "Kari Nordmann".into(),
                nin: "26829398612".into(),
                employment: Employment {
                    id: "3f1c2a9e-7b4d-4e8a-9c0f-1a2b3c4d5e6f".into(),
                    start_date: d(2024, 8, 1),
                    end_date: None,
                    end_reason: None,
                    full_time_hours_per_week_hundredths: Some(3750),
                    occupation_code: Some("2512101".into()),
                    working_hours_scheme: Some("ikkeSkift".into()),
                    position_percent_bp: Some(10_000),
                    last_salary_change: Some(d(2026, 1, 1)),
                    employment_form: Some("fast".into()),
                },
                income: vec![
                    Income {
                        kind: IncomeKind::FixedSalary,
                        amount_ore: 4_000_050,
                    },
                    Income {
                        kind: IncomeKind::MileageCar {
                            km: 100,
                            taxable: false,
                        },
                        amount_ore: 35_000,
                    },
                    Income {
                        kind: IncomeKind::MileageCar {
                            km: 100,
                            taxable: true,
                        },
                        amount_ore: 1_000,
                    },
                ],
                withholding_ore: 1_400_000,
                garnishments: vec![Garnishment {
                    kind: regnmed_core::garnishment::Kind::Tax,
                    amount_ore: 100_000,
                }],
            }],
        };
        let body = regnmed_core::amelding::render_json(&m).unwrap();
        let r = reported(&body).unwrap();
        assert_eq!(r.len(), 1);
        let r = &r[0];
        assert_eq!(r.nin, "26829398612");
        assert_eq!(r.employment_id, "3f1c2a9e-7b4d-4e8a-9c0f-1a2b3c4d5e6f");
        assert_eq!(r.withholding_kr, 14_000);
        assert_eq!(r.garnishments, [("utleggstrekkSkatt".to_string(), 1_000)]);
        let got: Vec<_> = r
            .income
            .iter()
            .map(|i| (i.description.as_str(), i.withholdable, i.amount_ore))
            .collect();
        assert_eq!(
            got,
            [
                ("fastloenn", true, 4_000_050),
                ("kilometergodtgjoerelseBil", false, 35_000),
                ("kilometergodtgjoerelseBil", true, 1_000),
            ]
        );
    }

    #[test]
    fn only_the_avvist_meldinger_are_rejected() {
        let f = serde_json::json!({"mottak": [{"mottattLeveranse": [
            {"meldingsId": "a", "mottakstatus": "avvist"},
            {"meldingsId": "b", "mottakstatus": "mottatt"}
        ]}]});
        let mut out = HashSet::new();
        collect_rejected(&f, &mut out);
        assert_eq!(out, HashSet::from(["a".to_string()]));
    }
}
