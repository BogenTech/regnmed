//! Lønnskjøring (docs/lonn.md, #46 første del).
//!
//! A run is ONE bilag, posted in the same transaction that stores the run
//! and its lines. The lines exist for the payslip and for the a-melding
//! later; the numbers in the hovedbok are the bilag, not the lines.

use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, NaiveDate};
use regnmed_core::Ore;
use regnmed_core::payroll::{
    self, PayrollBasis, PayrollCalculation, PayrollTotals, Withholding, Zone,
};
use regnmed_core::rates::RatePeriod;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::ledger::post_voucher_in;

/// NS 4102 accounts for payroll. Overridable per run.
pub const ACCOUNT_SALARY: &str = "5000";
pub const ACCOUNT_HOLIDAY_PAY_COST: &str = "5090";
pub const ACCOUNT_EMPLOYER_CONTRIBUTION_COST: &str = "5400";
pub const ACCOUNT_WITHHOLDING: &str = "2600";
pub const ACCOUNT_HOLIDAY_PAY_OWED: &str = "2940";
pub const ACCOUNT_EMPLOYER_CONTRIBUTION_PAYABLE: &str = "2770";
pub const ACCOUNT_SALARY_PAYABLE: &str = "2930";
/// Aga on feriepenger that are accrued but not paid out. The account
/// numbers are chosen so the SAF-T grouping lands correctly: the code
/// list names 5400 and 2770, and the nearest-neighbour lookup puts 5405
/// on 5400 (Arbeidsgiveravgift) and 2780 on 2770 (Skyldig
/// arbeidsgiveravgift). 2785 would have landed on 2790 "Andre offentlige
/// avgifter" instead.
pub const ACCOUNT_EMPLOYER_CONTRIBUTION_HOLIDAY_PAY_COST: &str = "5405";
pub const ACCOUNT_ACCRUED_EMPLOYER_CONTRIBUTION_HOLIDAY_PAY: &str = "2780";

/// The arbeidsforhold facts the a-melding requires (F290/F291,
/// migration 0073). Every field is optional in the register; the
/// a-melding refuses a missing one by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmploymentDetails {
    /// The underenhet (virksomhet) the employee works at.
    pub business_unit_orgnumber: Option<String>,
    pub occupation_code: Option<String>,
    pub position_percent_bp: Option<i32>,
    pub full_time_hours_per_week_hundredths: Option<i32>,
    pub working_hours_scheme: Option<String>,
    pub employment_form: Option<String>,
    pub last_salary_change: Option<NaiveDate>,
}

/// Checks what the DB constraints cannot say in words, and what they
/// cannot check at all: MOD11, the half-yearly code lists, and that the
/// virksomhet is an underenhet rather than the company itself.
fn validate_details(d: &EmploymentDetails, company_orgnumber: &str) -> Result<()> {
    use regnmed_core::amelding::{EMPLOYMENT_FORMS, WORKING_HOURS_SCHEMES};
    if let Some(n) = &d.business_unit_orgnumber {
        ensure!(
            regnmed_core::orgnumber::is_valid(n),
            "virksomhetens organisasjonsnummer «{n}» er ugyldig"
        );
        // Enhetsregisteret suggests the unit in the form, but saving does
        // not depend on it: a registry outage must not block registration.
        ensure!(
            n != company_orgnumber,
            "virksomheten skal være underenheten i Enhetsregisteret der den ansatte jobber, \
             ikke selskapets eget organisasjonsnummer (a-meldingen, F290)"
        );
    }
    if let Some(code) = &d.occupation_code {
        // Format only: the vendored STYRK-08 catalogue is for search.
        ensure!(
            code.len() == 7 && code.bytes().all(|b| b.is_ascii_digit()),
            "yrkeskoden skal være 7 siffer fra SSBs yrkeskatalog (STYRK-08)"
        );
    }
    if let Some(bp) = d.position_percent_bp {
        ensure!(
            (0..=10000).contains(&bp),
            "stillingsprosenten må være mellom 0 og 100"
        );
    }
    if let Some(h) = d.full_time_hours_per_week_hundredths {
        ensure!(
            (1..=16800).contains(&h),
            "timer per uke for full stilling må være mellom 0 og 168"
        );
    }
    if let Some(code) = &d.working_hours_scheme {
        ensure!(
            WORKING_HOURS_SCHEMES.contains(&code.as_str()),
            "ukjent arbeidstidsordning «{code}»"
        );
    }
    if let Some(code) = &d.employment_form {
        ensure!(
            EMPLOYMENT_FORMS.contains(&code.as_str()),
            "ukjent ansettelsesform «{code}»"
        );
    }
    Ok(())
}

/// What a person may set by hand. A frikort or a 12-month percentage only
/// comes from a fetched skattekort, which carries the limit and the terms.
fn validate_withholding(kind: &str, percent_bp: Option<i32>, table: Option<i32>) -> Result<()> {
    match kind {
        "prosent" => ensure!(
            percent_bp.is_some_and(|bp| (0..=10000).contains(&bp)),
            "trekkprosenten må være mellom 0 og 100"
        ),
        "tabell" => ensure!(
            table.is_some_and(|n| regnmed_core::withholding_table::Table::lookup(n).is_some()),
            "ukjent tabellnummer: bruk nummeret som står på skattekortet"
        ),
        "ingen" => {}
        other => bail!("ukjent trekktype «{other}»"),
    }
    Ok(())
}

pub struct WithholdingChange {
    pub kind: String,
    pub percent_bp: Option<i32>,
    pub table: Option<i32>,
    pub reason: String,
}

/// Sets the withholding by hand and records the change in the same
/// transaction. Posted runs keep what they withheld.
pub async fn set_withholding(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    change: &WithholdingChange,
    changed_by: &str,
) -> Result<()> {
    validate_withholding(&change.kind, change.percent_bp, change.table)?;
    let reason = change.reason.trim();
    ensure!(!reason.is_empty(), "skriv hvorfor trekket endres");
    let mut tx = pool.begin().await?;
    let old = sqlx::query(
        "select trekk_type, trekk_prosent_bp, trekk_tabell, withholding_twelve_months,
                tax_free_card_limit_ore
           from employee where id = $1 and company_id = $2 for update",
    )
    .bind(employee_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("ukjent ansatt")?;
    // A table's percentage is printed on its card (§ 5-10-3) and withholds
    // holiday pay, so it survives saving the same table and no other.
    let same_table = old.get::<String, _>("trekk_type") == "tabell"
        && old.get::<Option<i32>, _>("trekk_tabell") == change.table;
    let (percent_bp, table) = match change.kind.as_str() {
        "prosent" => (change.percent_bp, None),
        "tabell" if same_table => (old.get("trekk_prosent_bp"), change.table),
        "tabell" => (None, change.table),
        _ => (None, None),
    };
    sqlx::query(
        "update employee set trekk_type = $3, trekk_prosent_bp = $4, trekk_tabell = $5,
                withholding_twelve_months = false, tax_free_card_limit_ore = null
          where id = $1 and company_id = $2",
    )
    .bind(employee_id)
    .bind(company_id)
    .bind(&change.kind)
    .bind(percent_bp)
    .bind(table)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "insert into employee_withholding_change
             (company_id, employee_id, old_type, old_percent_bp, old_table, old_twelve_months,
              old_tax_free_card_limit_ore, new_type, new_percent_bp, new_table, reason, changed_by)
         values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
    )
    .bind(company_id)
    .bind(employee_id)
    .bind(old.get::<String, _>("trekk_type"))
    .bind(old.get::<Option<i32>, _>("trekk_prosent_bp"))
    .bind(old.get::<Option<i32>, _>("trekk_tabell"))
    .bind(old.get::<bool, _>("withholding_twelve_months"))
    .bind(old.get::<Option<i64>, _>("tax_free_card_limit_ore"))
    .bind(&change.kind)
    .bind(percent_bp)
    .bind(table)
    .bind(reason)
    .bind(changed_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct WithholdingHistory {
    pub old_type: String,
    pub old_percent_bp: Option<i32>,
    pub old_table: Option<i32>,
    pub old_twelve_months: bool,
    pub old_tax_free_card_limit_ore: Option<i64>,
    pub new_type: String,
    pub new_percent_bp: Option<i32>,
    pub new_table: Option<i32>,
    pub reason: String,
    pub changed_by: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub async fn withholding_history(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
) -> Result<Vec<WithholdingHistory>> {
    let rows = sqlx::query(
        "select old_type, old_percent_bp, old_table, old_twelve_months,
                old_tax_free_card_limit_ore, new_type, new_percent_bp, new_table,
                reason, changed_by, created_at
           from employee_withholding_change
          where company_id = $1 and employee_id = $2
          order by created_at desc",
    )
    .bind(company_id)
    .bind(employee_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| WithholdingHistory {
            old_type: r.get("old_type"),
            old_percent_bp: r.get("old_percent_bp"),
            old_table: r.get("old_table"),
            old_twelve_months: r.get("old_twelve_months"),
            old_tax_free_card_limit_ore: r.get("old_tax_free_card_limit_ore"),
            new_type: r.get("new_type"),
            new_percent_bp: r.get("new_percent_bp"),
            new_table: r.get("new_table"),
            reason: r.get("reason"),
            changed_by: r.get("changed_by"),
            created_at: r.get("created_at"),
        })
        .collect())
}

pub async fn company_orgnumber(pool: &PgPool, company_id: Uuid) -> Result<String> {
    sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(company_id)
        .fetch_optional(pool)
        .await?
        .context("no such company")
}

#[derive(Debug, Clone)]
pub struct NewEmployee {
    pub nin: String,
    pub name: String,
    pub stilling: Option<String>,
    pub employed_from: NaiveDate,
    pub monthly_salary_ore: Option<i64>,
    pub hourly_wage_ore: Option<i64>,
    pub withholding_type: String,
    pub withholding_percent_bp: Option<i32>,
    pub withholding_table: Option<i32>,
    pub holiday_pay_bp: i32,
    pub bank_account: Option<String>,
    pub note: Option<String>,
    pub details: EmploymentDetails,
}

#[derive(Debug, Clone)]
pub struct Employee {
    pub id: Uuid,
    pub name: String,
    pub stilling: Option<String>,
    /// Ferieloven §4-5 has no parallel here, but the privacy concern is
    /// the same as in the aksjeeierbok: the list carries the birth date,
    /// not the fødselsnummer. The number is fetched only when the
    /// a-melding is to be built.
    pub birth_date: Option<NaiveDate>,
    pub employed_from: NaiveDate,
    pub employed_to: Option<NaiveDate>,
    /// Why it ended, one of `amelding::END_REASONS` (migration 0135).
    pub end_reason: Option<String>,
    pub monthly_salary_ore: Option<i64>,
    pub hourly_wage_ore: Option<i64>,
    pub withholding_type: String,
    pub withholding_percent_bp: Option<i32>,
    pub withholding_table: Option<i32>,
    /// A percentage card spread over 12 months (migration 0080).
    pub withholding_twelve_months: bool,
    /// The frikort's beløpsgrense for this employer, for trekk_type
    /// 'frikort' (migration 0080).
    pub tax_free_card_limit_ore: Option<i64>,
    pub holiday_pay_bp: i32,
    pub bank_account: Option<String>,
    pub note: Option<String>,
    /// The linked portal user (migration 0036/0050), if any — who may
    /// see this employee's payslip and whose hours become timelønn.
    pub person_id: Option<Uuid>,
    pub person_name: Option<String>,
    pub person_email: Option<String>,
    pub details: EmploymentDetails,
}

impl Employee {
    /// What the a-melding would refuse for this employee, by the same
    /// names its errors use. Empty means the arbeidsforhold is complete.
    pub fn amelding_missing(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.details.business_unit_orgnumber.is_none() {
            missing.push("virksomhet");
        }
        missing.extend(self.employment().missing());
        missing
    }

    /// The arbeidsforhold as the a-melding renderer takes it. The id is
    /// the employee id: stable across months (F108).
    fn employment(&self) -> regnmed_core::amelding::Employment {
        let d = &self.details;
        regnmed_core::amelding::Employment {
            id: self.id.to_string(),
            start_date: self.employed_from,
            end_date: self.employed_to,
            end_reason: self.end_reason.clone(),
            full_time_hours_per_week_hundredths: d
                .full_time_hours_per_week_hundredths
                .map(i64::from),
            occupation_code: d.occupation_code.clone(),
            working_hours_scheme: d.working_hours_scheme.clone(),
            position_percent_bp: d.position_percent_bp.map(i64::from),
            last_salary_change: d.last_salary_change,
            employment_form: d.employment_form.clone(),
        }
    }

    fn withholding(&self) -> Withholding {
        match self.withholding_type.as_str() {
            "prosent" if self.withholding_twelve_months => {
                Withholding::PercentTwelveMonths(self.withholding_percent_bp.unwrap_or(0) as i64)
            }
            "prosent" => Withholding::Percent(self.withholding_percent_bp.unwrap_or(0) as i64),
            "tabell" => Withholding::Table(self.withholding_table.unwrap_or(0)),
            "frikort" => Withholding::TaxFreeCard {
                limit_ore: self.tax_free_card_limit_ore.unwrap_or(0),
            },
            _ => Withholding::None,
        }
    }

    fn employed_in(&self, month_end: NaiveDate, maned_start: NaiveDate) -> bool {
        self.employed_from <= month_end && self.employed_to.is_none_or(|t| t >= maned_start)
    }
}

pub async fn create_employee(
    pool: &PgPool,
    company_id: Uuid,
    new: &NewEmployee,
    created_by: &str,
) -> Result<Uuid> {
    ensure!(
        regnmed_core::nin::is_valid(&new.nin),
        "ugyldig fødselsnummer (kontrollsifrene stemmer ikke)"
    );
    validate_withholding(
        &new.withholding_type,
        new.withholding_percent_bp,
        new.withholding_table,
    )?;
    validate_details(&new.details, &company_orgnumber(pool, company_id).await?)?;
    let bank_account = valid_bank_account(new.bank_account.as_deref())?;
    let d = &new.details;
    let id = Uuid::new_v4();
    // The package may cap employees in payroll; checked under a company lock.
    let mut tx = pool.begin().await?;
    crate::plans::ensure_room(&mut tx, company_id, crate::plans::Capped::Employees).await?;
    sqlx::query(
        "insert into employee
             (id, company_id, fodselsnummer, navn, stilling, ansatt_fra,
              manedslonn_ore, timelonn_ore, trekk_type, trekk_prosent_bp,
              trekk_tabell, feriepenger_bp, bank_account, note, created_by,
              business_unit_orgnumber, occupation_code, position_percent_bp,
              full_time_hours_per_week_hundredths, working_hours_scheme,
              employment_form, last_salary_change)
         values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,
                 $16,$17,$18,$19,$20,$21,$22)",
    )
    .bind(id)
    .bind(company_id)
    .bind(&new.nin)
    .bind(&new.name)
    .bind(&new.stilling)
    .bind(new.employed_from)
    .bind(new.monthly_salary_ore)
    .bind(new.hourly_wage_ore)
    .bind(&new.withholding_type)
    // On a table, this column is the percent printed on its card (§ 5-10-3).
    .bind(
        (new.withholding_type == "prosent")
            .then_some(new.withholding_percent_bp)
            .flatten(),
    )
    .bind(new.withholding_table)
    .bind(new.holiday_pay_bp)
    .bind(&bank_account)
    .bind(&new.note)
    .bind(created_by)
    .bind(&d.business_unit_orgnumber)
    .bind(&d.occupation_code)
    .bind(d.position_percent_bp)
    .bind(d.full_time_hours_per_week_hundredths)
    .bind(&d.working_hours_scheme)
    .bind(&d.employment_form)
    .bind(d.last_salary_change)
    .execute(&mut *tx)
    .await
    .context("den ansatte finnes allerede i dette registeret")?;
    tx.commit().await?;
    Ok(id)
}

/// Replaces the employee's arbeidsforhold details (all seven, so a field
/// can be cleared). Payroll lines already run are untouched: the
/// a-melding for a past month reads what is true when it is built.
pub async fn update_employment_details(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    d: &EmploymentDetails,
) -> Result<()> {
    validate_details(d, &company_orgnumber(pool, company_id).await?)?;
    let updated = sqlx::query(
        "update employee set
             business_unit_orgnumber = $3, occupation_code = $4,
             position_percent_bp = $5, full_time_hours_per_week_hundredths = $6,
             working_hours_scheme = $7, employment_form = $8, last_salary_change = $9
         where id = $1 and company_id = $2",
    )
    .bind(employee_id)
    .bind(company_id)
    .bind(&d.business_unit_orgnumber)
    .bind(&d.occupation_code)
    .bind(d.position_percent_bp)
    .bind(d.full_time_hours_per_week_hundredths)
    .bind(&d.working_hours_scheme)
    .bind(&d.employment_form)
    .bind(d.last_salary_change)
    .execute(pool)
    .await?;
    ensure!(updated.rows_affected() == 1, "ukjent ansatt");
    Ok(())
}

/// Changes the employee's holiday pay rate from the next run. Lines already
/// run keep the rate they carry.
pub async fn update_holiday_rate(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    rate_bp: i32,
) -> Result<()> {
    ensure!(
        (0..=5000).contains(&rate_bp),
        "feriepengesatsen må være mellom 0 og 50 %"
    );
    let updated =
        sqlx::query("update employee set feriepenger_bp = $3 where id = $1 and company_id = $2")
            .bind(employee_id)
            .bind(company_id)
            .bind(rate_bp)
            .execute(pool)
            .await?;
    ensure!(updated.rows_affected() == 1, "ukjent ansatt");
    Ok(())
}

/// The account as stored, None when the text is blank.
fn valid_bank_account(raw: Option<&str>) -> Result<Option<String>> {
    use regnmed_core::pain001::{is_valid_account_number, normalize_account_number};
    let account = raw.map(normalize_account_number).filter(|a| !a.is_empty());
    ensure!(
        account.as_deref().is_none_or(is_valid_account_number),
        "ugyldig kontonummer (kontrollsifferet stemmer ikke)"
    );
    Ok(account)
}

/// Sets the account an employee's pay goes to, and records who changed it in
/// the same transaction. A payment list keeps the account it was made with.
pub async fn set_bank_account(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    account: Option<&str>,
    changed_by: &str,
) -> Result<()> {
    let account = valid_bank_account(account)?;
    let mut tx = pool.begin().await?;
    let old: Option<String> = sqlx::query_scalar(
        "select bank_account from employee where id = $1 and company_id = $2 for update",
    )
    .bind(employee_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("ukjent ansatt")?;
    if old == account {
        return Ok(());
    }
    sqlx::query("update employee set bank_account = $2 where id = $1")
        .bind(employee_id)
        .bind(&account)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "insert into employee_bank_account_change
             (company_id, employee_id, old_account, new_account, changed_by)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(company_id)
    .bind(employee_id)
    .bind(&old)
    .bind(&account)
    .bind(changed_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Sets (or corrects, or clears) the day the employment ends. The
/// a-melding reports an arbeidsforhold every month until the month its
/// sluttdato is reported (F108), so without this an employee who left
/// would be reported as employed forever. Pay after the end date --
/// feriepenger paid the year after, say -- still runs and is reported
/// with the sluttdato. The last day and its reason are one value because
/// the a-melding takes neither without the other (F297).
pub async fn end_employment(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    end: Option<(NaiveDate, &str)>,
) -> Result<()> {
    let from: Option<NaiveDate> =
        sqlx::query_scalar("select ansatt_fra from employee where id = $1 and company_id = $2")
            .bind(employee_id)
            .bind(company_id)
            .fetch_optional(pool)
            .await?;
    let from = from.context("ukjent ansatt")?;
    if let Some((end, reason)) = end {
        ensure!(
            end >= from,
            "sluttdatoen ({end}) kan ikke være før arbeidsforholdet startet ({from})"
        );
        ensure!(
            regnmed_core::amelding::END_REASONS.contains(&reason),
            "ukjent årsak til sluttdato «{reason}»"
        );
    }
    sqlx::query(
        "update employee set ansatt_til = $3, end_reason = $4 where id = $1 and company_id = $2",
    )
    .bind(employee_id)
    .bind(company_id)
    .bind(end.map(|(date, _)| date))
    .bind(end.map(|(_, reason)| reason))
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_ansatte(pool: &PgPool, company_id: Uuid) -> Result<Vec<Employee>> {
    let rows = sqlx::query(
        "select e.id, e.fodselsnummer, e.navn, e.stilling, e.ansatt_fra, e.ansatt_til, e.end_reason,
                e.manedslonn_ore, e.timelonn_ore, e.trekk_type, e.trekk_prosent_bp,
                e.trekk_tabell, e.feriepenger_bp, e.bank_account, e.note,
                e.withholding_twelve_months, e.tax_free_card_limit_ore,
                e.business_unit_orgnumber, e.occupation_code, e.position_percent_bp,
                e.full_time_hours_per_week_hundredths, e.working_hours_scheme,
                e.employment_form, e.last_salary_change,
                e.person_id,
                coalesce(p.name, p.oidc_sub) as person_navn,
                p.email as person_epost
         from employee e
         left join person p on p.id = e.person_id
         where e.company_id = $1 order by e.navn",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(employee_from_row).collect())
}

fn employee_from_row(r: &sqlx::postgres::PgRow) -> Employee {
    Employee {
        id: r.get("id"),
        name: r.get("navn"),
        stilling: r.get("stilling"),
        birth_date: r
            .get::<String, _>("fodselsnummer")
            .as_str()
            .pipe_birth_date(),
        employed_from: r.get("ansatt_fra"),
        employed_to: r.get("ansatt_til"),
        end_reason: r.get("end_reason"),
        monthly_salary_ore: r.get("manedslonn_ore"),
        hourly_wage_ore: r.get("timelonn_ore"),
        withholding_type: r.get("trekk_type"),
        withholding_percent_bp: r.get("trekk_prosent_bp"),
        withholding_table: r.get("trekk_tabell"),
        withholding_twelve_months: r.get("withholding_twelve_months"),
        tax_free_card_limit_ore: r.get("tax_free_card_limit_ore"),
        holiday_pay_bp: r.get("feriepenger_bp"),
        bank_account: r.get("bank_account"),
        note: r.get("note"),
        person_id: r.get("person_id"),
        person_name: r.get("person_navn"),
        person_email: r.get("person_epost"),
        details: EmploymentDetails {
            business_unit_orgnumber: r.get("business_unit_orgnumber"),
            occupation_code: r.get("occupation_code"),
            position_percent_bp: r.get("position_percent_bp"),
            full_time_hours_per_week_hundredths: r.get("full_time_hours_per_week_hundredths"),
            working_hours_scheme: r.get("working_hours_scheme"),
            employment_form: r.get("employment_form"),
            last_salary_change: r.get("last_salary_change"),
        },
    }
}

trait BirthDate {
    fn pipe_birth_date(&self) -> Option<NaiveDate>;
}
impl BirthDate for &str {
    fn pipe_birth_date(&self) -> Option<NaiveDate> {
        regnmed_core::nin::birth_date(self)
    }
}

/// What one employee gets this month, decided by the caller.
#[derive(Debug, Clone)]
pub struct PayrollEntry {
    pub employee_id: Uuid,
    /// Ordinary pay. None uses the employee's månedslønn, unless
    /// `from_timesheet` asks for the timesheet instead.
    pub gross_ore: Option<i64>,
    /// Feriepenger paid out this month (drawn from the liability).
    pub holiday_pay_ore: i64,
    /// How much of `holiday_pay_ore` is the over-60 supplement. None lets
    /// the run work it out, which it can only for last year's whole accrual.
    pub holiday_pay_supplement_ore: Option<i64>,
    /// Compute pay from hours logged this month × the employee's
    /// timelønn. Requires the timesheet month to be locked.
    pub from_timesheet: bool,
    /// The operator states the payout is exempt whatever the history says:
    /// on death, or paid regularly with each wage payment under an
    /// agreement (skattebetalingsforskriften § 5-7-1 (1) c and d).
    pub holiday_pay_exempt: bool,
    /// Final settlement: pay everything owed, this run's own accrual
    /// included, instead of `holiday_pay_ore`. Only for someone who leaves
    /// before the next payday (ferieloven § 11 nr. 3).
    pub settle_holiday_pay: bool,
}

#[derive(Debug, Clone)]
pub struct PayrollRun {
    pub id: Uuid,
    pub year: i32,
    pub month: u32,
    pub paid_date: NaiveDate,
    pub zone: String,
    pub sum: PayrollTotals,
    pub voucher_id: Uuid,
    /// Set when the run was undone. It counts in nothing after that.
    pub reversal: Option<RunReversal>,
    /// The reversed run for the same month this one took over for.
    pub replaces_run_id: Option<Uuid>,
    pub lines: Vec<Lonnslinje>,
    /// (employee_id, navn) for the run's lines — enough for the portal
    /// to offer a payslip per person without asking again.
    pub employees: Vec<(Uuid, String)>,
    /// The trekkpålegg this run withholds: (registration, version) or
    /// (trekkid, trekkversjon). The preview returns it and the booking must send it back unchanged
    /// (docs/trekkpalegg.md §3 point 2).
    pub garnishment_set: Vec<crate::garnishment::Key>,
    /// Where the trekk is credited, when anything is withheld.
    pub garnishment_account: Option<String>,
    /// Things worth saying out loud about the run. Never fatal — a
    /// payroll run that balances is still a valid payroll run.
    pub warnings: Vec<String>,
}

/// How a run was undone (docs/lonn.md «Rette en lønnskjøring»).
#[derive(Debug, Clone)]
pub struct RunReversal {
    pub voucher_id: Uuid,
    pub note: String,
    pub created_by: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// Skatteetaten still counts the a-melding this run sent: the
    /// correction has not been reported.
    pub still_reported: bool,
}

/// One employee's line in a run.
#[derive(Debug, Clone)]
pub struct Lonnslinje {
    pub employee_id: Uuid,
    pub name: String,
    pub calculation: PayrollCalculation,
    pub holiday_pay_accrual_ore: i64,
    /// The rate this line was accrued at.
    pub holiday_pay_bp: i32,
    /// What the 6 G cap took off the accrual in this run (ferieloven § 10
    /// nr. 3). Negative when a higher G gives some of it back, or when a
    /// raised rate catches up the addition on earlier pay.
    pub holiday_pay_cap_cut_ore: i64,
    /// The payout's part that is this year's holiday pay, paid on leaving.
    pub holiday_pay_earning_year_ore: i64,
    /// The operator marked this payout exempt, and the card honours it.
    pub holiday_pay_exempt: bool,
    /// This run's change to the accrued aga on the employee's unpaid
    /// feriepenger — positive when new feriepenger were earned, negative
    /// when they were paid out.
    pub employer_contribution_holiday_pay_ore: i64,
    /// `fixed` or `hourly` (migration 0073) — the a-melding reports them
    /// under different descriptions. None when the run could not tell.
    pub pay_kind: Option<&'static str>,
    /// Trekkpålegg on this employee, in the order the cap was spent.
    pub garnishments: Vec<Withheld>,
}

/// One trekkpålegg in a run: what it asked for and what could be taken.
#[derive(Debug, Clone)]
pub struct Withheld {
    pub order: crate::garnishment::Effective,
    pub wanted_ore: i64,
    pub withheld_ore: i64,
}

/// Feriepenger owed and aga already accrued for one employee, derived
/// from the payroll history. Neither is stored: both are folds over
/// insert-only lines, so they cannot drift from what was booked.
#[derive(Debug, Clone, Copy, Default)]
struct Feriepengehistorikk {
    skyldig_ore: i64,
    avsatt_aga_ore: i64,
}

/// Holiday pay each employee has earned in regnmed and not been paid.
/// An opening balance is not in it: the history cannot see one.
pub async fn holiday_pay_owed(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<std::collections::HashMap<Uuid, i64>> {
    Ok(feriepengehistorikk(pool, company_id)
        .await?
        .into_iter()
        .map(|(id, h)| (id, h.skyldig_ore))
        .collect())
}

async fn feriepengehistorikk(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<std::collections::HashMap<Uuid, Feriepengehistorikk>> {
    let rows = sqlx::query(
        "select l.employee_id,
                coalesce(sum(l.feriepengeavsetning_ore - l.feriepenger_ore), 0)::bigint as skyldig,
                coalesce(sum(l.aga_feriepenger_ore), 0)::bigint as avsatt
         from payroll_line l
         join active_payroll_run r on r.id = l.run_id
         where r.company_id = $1
         group by l.employee_id",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get("employee_id"),
                Feriepengehistorikk {
                    skyldig_ore: r.get("skyldig"),
                    avsatt_aga_ore: r.get("avsatt"),
                },
            )
        })
        .collect())
}

/// Per employee: the pay in the earning year that counts towards 6 G, what the
/// cap has already cut from it, and how much of it was accrued at an ordinary
/// rate without the over-60 addition. Pay at any other rate is an agreement
/// without a cap, so it does not count. Ferieloven § 10 nr. 1 counts pay by
/// when it was PAID, so December's pay paid in January belongs to January's year.
async fn earning_year_totals(
    executor: impl sqlx::PgExecutor<'_>,
    company_id: Uuid,
    earning_year: i32,
) -> Result<std::collections::HashMap<Uuid, (i64, i64, i64)>> {
    let rows = sqlx::query(
        "select l.employee_id,
                coalesce(sum(l.brutto_ore) filter (
                    where line.rate = any($3) or line.rate = any($4)
                ), 0)::bigint as basis,
                coalesce(sum(l.holiday_pay_cap_cut_ore), 0)::bigint as cut,
                coalesce(sum(l.brutto_ore) filter (where line.rate = any($3)), 0)::bigint
                    as without_addition
         from payroll_line l
         join active_payroll_run r on r.id = l.run_id
         join employee e on e.id = l.employee_id
         cross join lateral (
             select coalesce(l.holiday_pay_bp, e.legacy_holiday_pay_bp, e.feriepenger_bp)::bigint
                 as rate
         ) line
         where r.company_id = $1
           and r.utbetalt_dato >= make_date($2, 1, 1)
           and r.utbetalt_dato < make_date($2 + 1, 1, 1)
         group by l.employee_id",
    )
    .bind(company_id)
    .bind(earning_year)
    .bind(&payroll::RATES_WITHOUT_OVER_60_ADDITION[..])
    .bind(&payroll::RATES_WITH_OVER_60_ADDITION[..])
    .fetch_all(executor)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get("employee_id"),
                (r.get("basis"), r.get("cut"), r.get("without_addition")),
            )
        })
        .collect())
}

/// Per employee: every year of payroll lines, by payment date, which is
/// what ferieloven § 10 nr. 1 counts. Grouped by the rate each line was
/// accrued at, because the exempt limit depends on that rate.
async fn holiday_pay_years(
    pool: &PgPool,
    company_id: Uuid,
    employees: &[Employee],
) -> Result<std::collections::HashMap<Uuid, Vec<payroll::HolidayPayYear>>> {
    let rows = sqlx::query(
        "select l.employee_id,
                extract(year from r.utbetalt_dato)::int as year,
                coalesce(l.holiday_pay_bp, e.legacy_holiday_pay_bp, e.feriepenger_bp)::bigint
                    as rate,
                sum(l.brutto_ore)::bigint as basis,
                sum(l.feriepengeavsetning_ore)::bigint as accrued,
                sum(l.feriepenger_ore)::bigint as paid,
                sum(l.holiday_pay_earning_year_ore
                    + case when l.holiday_pay_exempt then l.feriepenger_ore else 0 end
                )::bigint as own_year
         from payroll_line l
         join active_payroll_run r on r.id = l.run_id
         join employee e on e.id = l.employee_id
         where r.company_id = $1
         group by l.employee_id, 2, 3",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut years: std::collections::HashMap<Uuid, Vec<payroll::HolidayPayYear>> =
        Default::default();
    for r in &rows {
        let employee_id: Uuid = r.get("employee_id");
        let (year, accrued): (i32, i64) = (r.get("year"), r.get("accrued"));
        let birth = employees
            .iter()
            .find(|e| e.id == employee_id)
            .and_then(|e| e.birth_date);
        let over_60 =
            birth.is_some_and(|b| payroll::has_over_60_addition(r.get("rate"), b.year(), year));
        let employee_years = years.entry(employee_id).or_default();
        let index = employee_years
            .iter()
            .position(|y| y.year == year)
            .unwrap_or_else(|| {
                employee_years.push(payroll::HolidayPayYear {
                    year,
                    ..Default::default()
                });
                employee_years.len() - 1
            });
        let y = &mut employee_years[index];
        y.accrued_ore += accrued;
        y.paid_ore += r.get::<i64, _>("paid");
        y.own_year_paid_ore += r.get::<i64, _>("own_year");
        y.exempt_ceiling_ore +=
            payroll::holiday_pay_exempt_ceiling(r.get("basis"), accrued, over_60);
        match payroll::over_60_supplement_accrued(
            r.get("basis"),
            accrued,
            r.get("rate"),
            birth.map(|b| b.year()),
            year,
        ) {
            Some(supplement) => y.over_60_supplement_ore += supplement,
            None => y.unknown_addition = true,
        }
    }
    Ok(years)
}

/// Per employee: ordinary pay and the number of months in `year`'s pay periods
/// before December, and whether a half trekk was already paid in `paid_year`.
/// Periods rather than payment dates, so December paid in January still
/// averages its own year. A month with feriepenger is left out: ferietrekk
/// would make an employee on steady pay look as if December exceeded the
/// average.
///
/// shortcut: ferietrekk taken in another month than the feriepenger stays in
/// the average, which lowers the exemption; store ferietrekk to separate it.
async fn december_history(
    executor: impl sqlx::PgExecutor<'_>,
    company_id: Uuid,
    year: i32,
    paid_year: i32,
) -> Result<std::collections::HashMap<Uuid, (i64, i64, bool)>> {
    let rows = sqlx::query(
        "select l.employee_id,
                coalesce(sum(l.brutto_ore + l.taxable_allowance_ore) filter (where counted), 0)
                    ::bigint as earned,
                count(*) filter (where counted) as months,
                bool_or(l.halv_trekk and l.forskuddstrekk_ore > 0
                        and r.utbetalt_dato >= make_date($3, 1, 1)
                        and r.utbetalt_dato < make_date($3 + 1, 1, 1)) as given
         from payroll_line l
         join active_payroll_run r on r.id = l.run_id
         cross join lateral (
             select r.ar = $2 and r.maned < 12 and l.brutto_ore > 0 and l.feriepenger_ore = 0
                 as counted
         ) c
         where r.company_id = $1
         group by l.employee_id",
    )
    .bind(company_id)
    .bind(year)
    .bind(paid_year)
    .fetch_all(executor)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get("employee_id"),
                (r.get("earned"), r.get("months"), r.get("given")),
            )
        })
        .collect())
}

async fn account_balance(pool: &PgPool, company_id: Uuid, account: &str) -> Result<i64> {
    let balance: i64 = sqlx::query_scalar(
        "select coalesce(sum(e.amount_ore), 0)::bigint
         from entry e join account a on a.id = e.account_id
         where a.company_id = $1 and a.number = $2",
    )
    .bind(company_id)
    .bind(account)
    .fetch_one(pool)
    .await?;
    Ok(balance)
}

async fn rates(pool: &PgPool) -> Result<Vec<RatePeriod>> {
    let rows = sqlx::query("select domene, valid_from, verdi from sats")
        .fetch_all(pool)
        .await?;
    Ok(rows
        .iter()
        .map(|r| RatePeriod {
            domain: r.get("domene"),
            valid_from: r.get("valid_from"),
            value: r.get("verdi"),
        })
        .collect())
}

/// An approved travel claim (diett) a run pays, with its a-melding lines
/// worked out from the døgn stored at submission.
#[derive(Debug, Clone)]
struct TravelPaid {
    employee_id: Uuid,
    expense_id: Uuid,
    contra_account: String,
    amount_ore: i64,
    tax_free_ore: i64,
    taxable_ore: i64,
    reports: Vec<(regnmed_core::travel::Report, i64, i64)>,
}

/// The employee's approved, unpaid travel claims whose trip STARTED on or
/// before the payment date.
async fn travel_claims(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    person_id: Option<Uuid>,
    paid_date: NaiveDate,
) -> Result<Vec<TravelPaid>> {
    let Some(person_id) = person_id else {
        return Ok(Vec::new());
    };
    let rows = sqlx::query(
        "select id, motkonto, belop_ore, trekkfri_ore, trekkpliktig_ore, travel_lines
         from expense
         where company_id = $1 and person_id = $2 and kind = 'reise' and status = 'godkjent'
           and dato <= $3
         order by dato, id",
    )
    .bind(company_id)
    .bind(person_id)
    .bind(paid_date)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            let id: Uuid = r.get("id");
            let lines: Vec<crate::travel::TravelLine> = serde_json::from_value(
                r.get::<Option<serde_json::Value>, _>("travel_lines")
                    .context("godkjent reise uten døgnlinjer")?,
            )?;
            let core: Vec<_> = lines.iter().map(crate::travel::TravelLine::core).collect();
            // One row per description: the døgn add up, like the amounts.
            let mut summed = std::collections::BTreeMap::new();
            for (report, amount, days) in regnmed_core::travel::report_lines(&core) {
                let e: &mut (i64, i64) = summed.entry(report).or_default();
                e.0 += amount;
                e.1 += days;
            }
            let reports: Vec<_> = summed
                .into_iter()
                .map(|(report, (amount, days))| (report, amount, days))
                .collect();
            let amount: i64 = r.get("belop_ore");
            let tax_free: i64 = r.get::<Option<i64>, _>("trekkfri_ore").unwrap_or(0);
            let taxable: i64 = r.get::<Option<i64>, _>("trekkpliktig_ore").unwrap_or(0);
            // The reported lines must add up to what was approved — a claim
            // whose parts disagree is not paid at all.
            let reported: i64 = reports.iter().map(|(_, a, _)| a).sum();
            let reported_taxable: i64 = reports
                .iter()
                .filter(|(rep, ..)| rep.is_taxable())
                .map(|(_, a, _)| a)
                .sum();
            ensure!(
                tax_free + taxable == amount && reported == amount && reported_taxable == taxable,
                "diettkravet {id} går ikke opp: døgnlinjene, trekkfri og trekkpliktig del er ikke \
                 beløpet"
            );
            Ok(TravelPaid {
                employee_id,
                expense_id: id,
                contra_account: r
                    .get::<Option<String>, _>("motkonto")
                    .context("godkjent krav uten mellomregningskonto")?,
                amount_ore: amount,
                tax_free_ore: tax_free,
                taxable_ore: taxable,
                reports,
            })
        })
        .collect()
}

/// An approved kjøring claim a run pays, split the way the a-melding
/// reports it.
#[derive(Debug, Clone)]
struct MileagePaid {
    employee_id: Uuid,
    expense_id: Uuid,
    contra_account: String,
    amount_ore: i64,
    car: bool,
    km: i64,
    passenger_km: i64,
    vehicle_tax_free_ore: i64,
    passenger_tax_free_ore: i64,
    taxable_ore: i64,
}

/// The employee's approved, unpaid kjøring claims dated on or before the
/// payment date — the run pays them. Claims are filed by people, so an
/// employee without a linked portal user has none.
async fn mileage_claims(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    person_id: Option<Uuid>,
    paid_date: NaiveDate,
    rates: &[RatePeriod],
) -> Result<Vec<MileagePaid>> {
    let Some(person_id) = person_id else {
        return Ok(Vec::new());
    };
    let rows = sqlx::query(
        "select id, motkonto, belop_ore, vehicle, km, passengers, trekkfri_ore, trekkpliktig_ore,
                dato
         from expense
         where company_id = $1 and person_id = $2 and kind = 'kjoring' and status = 'godkjent'
           and dato <= $3
         order by dato, id",
    )
    .bind(company_id)
    .bind(person_id)
    .bind(paid_date)
    .fetch_all(pool)
    .await?;
    let (_, passenger_tax_free_domain) = regnmed_core::expenses::PASSENGER_RATE_DOMAINS;
    rows.iter()
        .map(|r| {
            let date: NaiveDate = r.get("dato");
            let km: i64 = r.get::<Option<i64>, _>("km").unwrap_or(0);
            let tax_free: i64 = r.get::<Option<i64>, _>("trekkfri_ore").unwrap_or(0);
            let taxable: i64 = r.get::<Option<i64>, _>("trekkpliktig_ore").unwrap_or(0);
            let amount: i64 = r.get("belop_ore");
            ensure!(
                tax_free + taxable == amount,
                "kjøregodtgjørelsen {} går ikke opp: trekkfri + trekkpliktig er ikke beløpet",
                r.get::<Uuid, _>("id")
            );
            let passenger_km = km * r.get::<Vec<String>, _>("passengers").len() as i64;
            // The claim stores the trekkfri total; the passenger share of it
            // is the trekkfri supplement on the trip's date, which the
            // append-only register still answers.
            let passenger_tax_free = if passenger_km > 0 {
                let rate = regnmed_core::rates::value_on(rates, passenger_tax_free_domain, date)
                    .with_context(|| {
                        format!(
                            "ingen sats «{passenger_tax_free_domain}» for {date} i satsregisteret"
                        )
                    })?;
                (passenger_km * rate).min(tax_free)
            } else {
                0
            };
            Ok(MileagePaid {
                employee_id,
                expense_id: r.get("id"),
                contra_account: r
                    .get::<Option<String>, _>("motkonto")
                    .context("godkjent krav uten mellomregningskonto")?,
                amount_ore: amount,
                car: matches!(
                    r.get::<Option<String>, _>("vehicle").as_deref(),
                    None | Some("bil" | "bil_utslippsfri")
                ),
                km,
                passenger_km,
                vehicle_tax_free_ore: tax_free - passenger_tax_free,
                passenger_tax_free_ore: passenger_tax_free,
                taxable_ore: taxable,
            })
        })
        .collect()
}

/// Runs payroll for one month and posts it as one voucher, in one
/// transaction.
///
/// **Arbeidsgiveravgift is computed on what is actually paid out** —
/// ordinary pay plus any feriepenger paid this month — because that is
/// when the avgift falls due.
///
/// On top of that, the run trues up the **accrual** on feriepenger that
/// are owed but not yet paid: the obligation arises with the earning
/// even though the payment is next year. Per employee, `skyldige
/// feriepenger` and `already accrued` are folded out of the insert-only
/// payroll lines, and the run books the difference needed to reach
/// `sats × skyldig`. Because it targets a balance rather than adding
/// increments, a payout, a rate change or a first run on an existing
/// liability all settle themselves rather than leaving a residue.
#[allow(clippy::too_many_arguments)]
pub async fn run_payroll(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    month: u32,
    paid_date: NaiveDate,
    zone_slug: &str,
    poster: &[PayrollEntry],
    created_by: &str,
) -> Result<PayrollRun> {
    run_payroll_as_previewed(
        pool, company_id, year, month, paid_date, zone_slug, poster, created_by, None,
    )
    .await
}

/// [`run_payroll`] with the trekkpålegg set the preview returned. The run
/// is refused when the set it would use differs — an order came, changed
/// or was attested after the preview — and when an order applies and no
/// set is sent (docs/trekkpalegg.md §3 point 2).
#[allow(clippy::too_many_arguments)]
pub async fn run_payroll_as_previewed(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    month: u32,
    paid_date: NaiveDate,
    zone_slug: &str,
    poster: &[PayrollEntry],
    created_by: &str,
    garnishment_set: Option<&[crate::garnishment::Key]>,
) -> Result<PayrollRun> {
    payroll_run(
        pool,
        company_id,
        year,
        month,
        paid_date,
        zone_slug,
        poster,
        created_by,
        Some(garnishment_set),
    )
    .await
}

/// The run [`run_payroll`] WOULD book, computed the same way and with the
/// same refusals, but with nothing written: no voucher, no voucher
/// number, no payroll row. `id` and `voucher_id` are nil. This is what a
/// person reads before an irreversible posting.
pub async fn preview_payroll(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    month: u32,
    paid_date: NaiveDate,
    zone_slug: &str,
    poster: &[PayrollEntry],
) -> Result<PayrollRun> {
    // The real run is refused by the unique index inside its transaction;
    // the preview has no transaction, so it asks first.
    ensure!(
        !kjort_maned(pool, company_id, year, month).await?,
        "lønn for {month:02}/{year} er allerede kjørt"
    );
    // Nor would it pass the posting's period lock; say so now rather
    // than after the person has read and accepted the figures. A corrected
    // run is booked in the first open period instead, as its reversal was.
    if replaced_run(pool, company_id, year, month).await?.is_none()
        && let Some(lock) = crate::period::current_period_lock(pool, company_id).await?
    {
        ensure!(
            paid_date > lock,
            "regnskapsperioden er låst til og med {lock}, så lønn med utbetalingsdato \
             {paid_date} kan ikke bokføres — velg en dato etter låsen"
        );
    }
    payroll_run(
        pool, company_id, year, month, paid_date, zone_slug, poster, "", None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn payroll_run(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    month: u32,
    paid_date: NaiveDate,
    zone_slug: &str,
    poster: &[PayrollEntry],
    created_by: &str,
    // None = preview; Some(set) = book, with the set the caller previewed.
    previewed: Option<Option<&[crate::garnishment::Key]>>,
) -> Result<PayrollRun> {
    let preview = previewed.is_none();
    ensure!((1..=12).contains(&month), "måned må være 1-12");
    ensure!(!poster.is_empty(), "lønnskjøringen har ingen ansatte");
    let zone = Zone::from_slug(zone_slug)
        .with_context(|| format!("ukjent arbeidsgiveravgiftssone «{zone_slug}»"))?;

    // Sone Ia is refused BEFORE the rate lookup. Otherwise the error
    // would read "the rate is missing — add it", which is the exact
    // opposite of the right advice: entering 10,6 % as a flat rate is
    // precisely the mistake the fribeløp rule exists to prevent.
    payroll::employer_contribution(0, zone, 0).map_err(|e| anyhow::anyhow!("{e}"))?;

    let alle_satser = rates(pool).await?;
    let aga_domene = zone.rate_domain();
    let aga_bp =
        regnmed_core::rates::value_on(&alle_satser, &aga_domene, paid_date).ok_or_else(|| {
            anyhow::anyhow!(
                "{}",
                payroll::PayrollError::MissingRate(aga_domene.clone(), paid_date)
            )
        })?;

    let employees = list_ansatte(pool, company_id).await?;
    let maned_start = NaiveDate::from_ymd_opt(year, month, 1).context("ugyldig måned")?;
    let month_end = maned_start
        .checked_add_months(chrono::Months::new(1))
        .and_then(|d| d.pred_opt())
        .context("ugyldig måned")?;

    let history = feriepengehistorikk(pool, company_id).await?;
    let earning_year = paid_date.year();
    let year_totals = earning_year_totals(pool, company_id, earning_year).await?;
    // shortcut: simultaneous runs can classify the same holiday pay, and no
    // later run corrects it; take a company lock if runs ever become jobs.
    let holiday_years = holiday_pay_years(pool, company_id, &employees).await?;
    // Ferieloven § 11 nr. 3: due on the last ordinary payday before leaving.
    let next_payday = payroll::next_monthly_payday(paid_date).context("ugyldig dato")?;
    let mut cap_warnings = Vec::new();
    let mut holiday_pay_warnings = Vec::new();
    let december_earlier = if month == 12 {
        december_history(pool, company_id, year, paid_date.year()).await?
    } else {
        Default::default()
    };
    let mut december_warnings = Vec::new();

    let mut sum = PayrollTotals::default();
    let mut contribution_basis_ore = 0i64;
    let mut lines = Vec::new();
    let mut frikort_warnings = Vec::new();
    let (orders, mut garnishment_warnings) =
        crate::garnishment::effective(&mut *pool.acquire().await?, company_id, paid_date).await?;
    let mut mileage = Vec::new();
    let mut travel = Vec::new();

    for post in poster {
        let employee = employees
            .iter()
            .find(|a| a.id == post.employee_id)
            .with_context(|| format!("ukjent ansatt {}", post.employee_id))?;
        ensure!(
            employee.employed_from <= month_end,
            "{} var ikke ansatt i {month}/{year}",
            employee.name
        );
        // A settlement can come after the last month, but ordinary pay for
        // a month nobody worked must be someone's explicit figure.
        ensure!(
            employee.employed_in(month_end, maned_start) || post.gross_ore.is_some(),
            "{} sluttet før {month:02}/{year} — oppgi brutto, eller 0 når bare feriepenger \
             skal utbetales",
            employee.name
        );
        // Decided here, where it is known, and stored: inferring it later
        // from which wage the employee happens to have would be a guess.
        let pay_kind = if post.from_timesheet {
            Some("hourly")
        } else if post.gross_ore.is_none() {
            Some("fixed") // the employee's månedslønn
        } else {
            match (employee.monthly_salary_ore, employee.hourly_wage_ore) {
                (Some(_), None) => Some("fixed"),
                (None, Some(_)) => Some("hourly"),
                _ => None,
            }
        };
        let gross = if post.from_timesheet {
            let basis = hour_basis(pool, company_id, employee.id, year, month).await?;
            // The hours must be LOCKED before they are paid. A payroll
            // run is insert-only; if the hours change afterwards the two
            // diverge forever with no way to reconcile them.
            ensure!(
                basis.locked,
                "timelisten for {month:02}/{year} er ikke låst — lås måneden før timelønn \
 \
                 utbetales, ellers kan timene endres etter at lønnen er bokført ({})",
                employee.name
            );
            ensure!(
                basis.minutes > 0,
                "{} har ingen førte timer i {month:02}/{year}",
                employee.name
            );
            basis.amount_ore
        } else {
            post.gross_ore
                .or(employee.monthly_salary_ore)
                .with_context(|| {
                    format!(
                        "{} har verken månedslønn eller oppgitt beløp",
                        employee.name
                    )
                })?
        };
        ensure!(gross >= 0, "brutto kan ikke være negativ");
        ensure!(
            post.holiday_pay_ore >= 0,
            "feriepenger kan ikke være negative"
        );

        // Only a frikort counts what was paid before; skip the query for
        // everyone else.
        // shortcut: two runs for the same company at the same moment
        // would each miss the other's pay; runs are a person's deliberate
        // monthly act, not concurrent jobs.
        let paid_earlier_this_year_ore = match employee.withholding() {
            Withholding::TaxFreeCard { .. } => {
                let year = paid_date.year();
                // The count starts at zero each year: last year's limit
                // in January would hand out the whole limit again.
                ensure!(
                    crate::tax_card::has_tax_free_card(pool, company_id, employee.id, year).await?,
                    "{} har frikort, men ikke et hentet frikort for {year} — hent årets \
 \
                     skattekort før lønnen utbetales",
                    employee.name
                );
                let paid = paid_this_year(pool, company_id, employee.id, year).await?;
                let month_start = paid_date.with_day(1).context("ugyldig dato")?;
                if paid == 0 && employee.employed_from < month_start && paid_date.month() > 1 {
                    frikort_warnings.push(format!(
                        "{}: frikortet telles fra lønnen regnmed har utbetalt i {year}, og det \
                         er ingen før denne kjøringen. Er det utbetalt lønn i {year} i et annet \
                         system, er den ikke trukket fra beløpsgrensen — trekket må da \
                         rettes for hånd.",
                        employee.name
                    ));
                }
                paid
            }
            _ => 0,
        };

        // Kjøregodtgjørelse is paid with pay: the excess over the trekkfri
        // rate needs trekk, which only this run can take.
        let claims = mileage_claims(
            pool,
            company_id,
            employee.id,
            employee.person_id,
            paid_date,
            &alle_satser,
        )
        .await?;
        // Diett likewise: the excess over the trekkfri rate is pay.
        let trips =
            travel_claims(pool, company_id, employee.id, employee.person_id, paid_date).await?;
        let taxable_allowance: i64 = claims.iter().map(|c| c.taxable_ore).sum::<i64>()
            + trips.iter().map(|t| t.taxable_ore).sum::<i64>();
        let tax_free_allowance: i64 = claims
            .iter()
            .map(|c| c.vehicle_tax_free_ore + c.passenger_tax_free_ore)
            .sum::<i64>()
            + trips.iter().map(|t| t.tax_free_ore).sum::<i64>();
        mileage.extend(claims);
        travel.extend(trips);

        let withholding = employee.withholding();
        let december = (month == 12
            && withholding != Withholding::None
            && matches!(payroll::counts_all_holiday_pay(&withholding), Ok(false)))
        .then(|| {
            let (earned, months, given) = december_earlier
                .get(&employee.id)
                .copied()
                .unwrap_or_default();
            payroll::december_average(pay_kind, earned, months, given)
        });

        // The feriepenger base is what is paid out as pay; feriepenger
        // do not earn new feriepenger.
        let holiday_rate = employee.holiday_pay_bp as i64;
        if gross > 0
            && let Some(due) = employee
                .birth_date
                .and_then(|b| payroll::over_60_rate_due(holiday_rate, b.year(), earning_year))
        {
            let percent = |bp: i64| format!("{},{}", bp / 100, bp % 100 / 10);
            cap_warnings.push(format!(
                "{}: feriepengesatsen er {} %, men ferieloven § 10 nr. 3 krever {} % fra \
                 opptjeningsåret arbeidstakeren fyller 59. Hev satsen under Ansatte, så tar \
                 neste kjøring igjen tillegget for hele {earning_year}. Et tidligere år med for \
                 lav sats må rettes for hånd.",
                employee.name,
                percent(holiday_rate),
                percent(due),
            ));
        }
        // The cut is a target for the whole earning year minus what earlier
        // lines already took, so a new G in May corrects itself on the next
        // run and no posted line is touched. Pay accrued before a raise counts
        // towards 6 G, and its missing addition is caught up here.
        let cap_cut = if employee
            .birth_date
            .is_some_and(|b| payroll::has_over_60_addition(holiday_rate, b.year(), earning_year))
        {
            let g_date = payroll::basic_amount_date(earning_year, employee.employed_to);
            let g =
                regnmed_core::rates::value_on(&alle_satser, payroll::BASIC_AMOUNT_DOMAIN, g_date)
                    .ok_or_else(|| {
                    anyhow::anyhow!(
                        "{}",
                        payroll::PayrollError::MissingRate(
                            payroll::BASIC_AMOUNT_DOMAIN.into(),
                            g_date
                        )
                    )
                })?;
            let (basis_before, cut_before, without_addition) =
                year_totals.get(&employee.id).copied().unwrap_or_default();
            let cut = payroll::over_60_cap_cut(basis_before + gross, g)
                - payroll::over_60_catch_up(without_addition)
                - cut_before;
            if cut < 0 && without_addition > 0 {
                cap_warnings.push(format!(
                    "{}: avsetningen er rettet opp med {} kr, så tillegget på 2,3 prosentpoeng \
                     stemmer for hele {earning_year}, også lønn utbetalt før satsen ble hevet.",
                    employee.name,
                    kroner(-cut),
                ));
            }
            if cut > 0 {
                cap_warnings.push(format!(
                    "{}: tillegget på 2,3 prosentpoeng for arbeidstakere over 60 er begrenset \
                     til 6G ({} kr), jf. ferieloven § 10 nr. 3. Gir tariffavtalen eller \
                     arbeidsavtalen høyere grunnlag, må {} kr avsettes for hånd.",
                    employee.name,
                    kroner(6 * g),
                    kroner(cut),
                ));
                if regnmed_core::rates::stale_domains(&alle_satser, paid_date)
                    .iter()
                    .any(|s| s.domain == payroll::BASIC_AMOUNT_DOMAIN)
                {
                    cap_warnings.push(format!(
                        "{}: grunnbeløpet i satsregisteret er utdatert, så taket på 6G kan være \
                         for lavt. Registrer gjeldende grunnbeløp, så retter neste kjøring \
                         avsetningen.",
                        employee.name,
                    ));
                }
            }
            cut
        } else {
            0
        };
        let avsetning = payroll::holiday_pay_accrual(gross, holiday_rate) - cap_cut;

        let leaving = employee.employed_to.is_some_and(|d| d < next_payday);
        let owed_before_run_ore = history.get(&employee.id).map_or(0, |h| h.skyldig_ore);
        let owed_before_payout_ore = owed_before_run_ore + avsetning;
        let holiday_pay_ore = if post.settle_holiday_pay {
            ensure!(
                leaving,
                "{}: alle feriepenger kan bare gjøres opp for den som slutter før neste \
                 lønningsdag",
                employee.name
            );
            ensure!(
                post.holiday_pay_ore == 0,
                "{}: velg enten et beløp eller alle feriepenger",
                employee.name
            );
            // More paid than earned here: the rest was earned before regnmed,
            // and how much of it remains is not something to guess.
            ensure!(
                owed_before_run_ore >= 0,
                "{}: det er utbetalt {} kr mer i feriepenger enn det som er opptjent i regnmed, \
                 så resten kan ikke regnes ut — oppgi beløpet",
                employee.name,
                kroner(-owed_before_run_ore),
            );
            owed_before_payout_ore.max(0)
        } else {
            post.holiday_pay_ore
        };
        if leaving && owed_before_payout_ore > holiday_pay_ore {
            holiday_pay_warnings.push(format!(
                "{}: har {} kr i opptjente feriepenger som ikke er med i denne kjøringen. Den \
                 som slutter, skal ha alle feriepenger siste vanlige lønningsdag før fratreden \
                 (ferieloven § 11 nr. 3).",
                employee.name,
                kroner(owed_before_payout_ore - holiday_pay_ore),
            ));
        }
        let card_counts_all = payroll::counts_all_holiday_pay(&withholding)
            .map_err(|e| anyhow::anyhow!("{}: {e}", employee.name))?;
        // A 12-month card and a frikort withhold on all holiday pay, so the
        // mark would state an exemption the run does not apply.
        let exempt = post.holiday_pay_exempt && holiday_pay_ore > 0 && !card_counts_all;
        let mut split = payroll::split_holiday_pay(
            holiday_years
                .get(&employee.id)
                .map_or(&[][..], Vec::as_slice),
            paid_date.year(),
            avsetning,
            holiday_pay_ore,
            leaving,
        );
        // Only a card that exempts holiday pay needs the supplement; on the
        // others a stated value is still checked.
        let exempts_holiday_pay = withholding != Withholding::None && !card_counts_all;
        // § 5-6-1 (1) b has no exception, so a payment marked exempt under
        // § 5-7-1 (1) c or d still withholds on the supplement. This year's
        // part is otherwise already withheld on in full.
        let not_withheld = split.prior_year_ore
            + split.unexplained_ore
            + if exempt { split.earning_year_ore } else { 0 };
        let supplement = payroll::over_60_supplement_paid(
            not_withheld,
            if exempts_holiday_pay {
                post.holiday_pay_supplement_ore
            } else {
                post.holiday_pay_supplement_ore.or(Some(0))
            },
            split.owed_from_earlier_years_ore,
            holiday_rate,
            employee.birth_date.map(|b| b.year()),
            paid_date.year(),
            holiday_years
                .get(&employee.id)
                .map_or(&[][..], Vec::as_slice),
        )
        .map_err(|e| anyhow::anyhow!("{}: {e}", employee.name))?;
        let supplement = if exempts_holiday_pay { supplement } else { 0 };
        if exempt && supplement > 0 {
            holiday_pay_warnings.push(format!(
                "{}: det trekkes skatt av {} kr selv om utbetalingen er merket trekkfri, fordi \
                 tillegget for arbeidstakere over 60 år er trekkpliktig \
                 (skattebetalingsforskriften § 5-6-1). Har Skatteetaten sagt at det er \
                 fritatt, oppgi 0 som tillegg.",
                employee.name,
                kroner(supplement),
            ));
        }
        // The supplement is what lies above the ordinary rate, so it must
        // not be withheld on a second time as excess.
        // shortcut: nets only this payment's supplement, so an agreed rate
        // above the limit paid in parts can be over-withheld until the
        // skatteoppgjør; store the supplement per line if that shows up.
        split.excess_ore = (split.excess_ore - supplement).max(0);
        if exempt {
            split = payroll::HolidayPaySplit::default();
        }
        let mut calculation = payroll::calculate(
            &PayrollBasis {
                gross_ore: gross,
                holiday_pay_ore,
                holiday_pay_card_percent_ore: split.card_percent_ore(),
                holiday_pay_supplement_ore: supplement,
                table_percent_bp: employee.withholding_percent_bp.map(i64::from),
                withholding,
                paid_earlier_this_year_ore,
                taxable_allowance_ore: taxable_allowance,
                tax_free_allowance_ore: tax_free_allowance,
                december_average_ore: december.and_then(Result::ok),
            },
            // Pay is taxed in the year it is paid, so December's pay paid
            // in January takes January's tables -- like the aga rate. The
            // month stays the pay month: the half-month exemption is for
            // a pay period (skattebetalingsforskriften § 5-7-2 (1)).
            paid_date.year(),
            month,
        )
        .map_err(|e| anyhow::anyhow!("{}: {e}", employee.name))?;
        // Ordinary pay only: holiday pay outside the exemption is never halved.
        let basis_ore = calculation.withholding_basis_ore - split.card_percent_ore() - supplement;
        const REFUND: &str = "For mye trekk kommer tilbake i skatteoppgjøret.";
        match december {
            Some(Ok(average)) if basis_ore > average => december_warnings.push(format!(
                "{}: {} kr av desemberlønnen er over gjennomsnittsfortjenesten på {} kr og er \
                 trukket fullt (skattebetalingsforskriften § 5-7-2 fjerde ledd).",
                employee.name,
                kroner(basis_ore - average),
                kroner(average),
            )),
            Some(Err(reason)) if basis_ore > 0 => december_warnings.push(match reason {
                payroll::NoDecemberHalf::HourlyPay => format!(
                    "{}: timelønn er trukket fullt i desember. Fritaket for timelønn gjelder to \
                     bestemte uker (skattebetalingsforskriften § 5-7-2 annet ledd), og en \
                     månedskjøring kan ikke skille dem ut. {REFUND}",
                    employee.name,
                ),
                payroll::NoDecemberHalf::UnknownPayKind => format!(
                    "{}: regnmed kan ikke se om beløpet er månedslønn, så desember er trukket \
                     fullt. {REFUND}",
                    employee.name,
                ),
                payroll::NoDecemberHalf::NoEarlierPay => format!(
                    "{}: regnmed har ingen tidligere lønnsmåned uten feriepenger for {year} å \
                     regne gjennomsnittsfortjenesten av (skattebetalingsforskriften § 5-7-2 fjerde \
                     ledd), så desember er trukket fullt. {REFUND}",
                    employee.name,
                ),
                payroll::NoDecemberHalf::AlreadyGiven => format!(
                    "{}: har allerede fått halvt trekk på en lønn utbetalt i {}. Skattekortet \
                     regner med ett, så denne desemberlønnen er trukket fullt for å unngå \
                     restskatt. {REFUND}",
                    employee.name,
                    paid_date.year(),
                ),
            }),
            _ => {}
        }
        if exempt {
            // On the stored line and the payslip, so the claim stays visible.
            calculation.method.push_str(if supplement > 0 {
                ", feriepenger merket trekkfrie unntatt tillegget over 60 år"
            } else {
                ", feriepenger merket trekkfrie"
            });
        }
        if post.holiday_pay_exempt && holiday_pay_ore > 0 && card_counts_all {
            holiday_pay_warnings.push(format!(
                "{}: skattekortet gir trekk i alle feriepenger, så merkingen som trekkfri har \
                 ingen virkning.",
                employee.name,
            ));
        }
        let card_withholds = !matches!(
            employee.withholding(),
            Withholding::None | Withholding::TaxFreeCard { .. }
        );
        if card_withholds && split.earning_year_ore > 0 {
            let exception = if card_counts_all {
                ""
            } else {
                " Gjelder utbetalingen dødsfall eller løpende utbetaling etter avtale, skal den \
                 merkes som trekkfri."
            };
            holiday_pay_warnings.push(format!(
                "{}: {} kr av feriepengene er opptjent i år og utbetalt ved fratreden, så det \
                 trekkes skatt av dem (skattebetalingsforskriften § 5-6-1).{exception}",
                employee.name,
                kroner(split.earning_year_ore),
            ));
        }
        if card_withholds && split.excess_ore > 0 {
            holiday_pay_warnings.push(format!(
                "{}: {} kr av feriepengene er over grensen på 21 prosent over ferielovens beløp, \
                 så det trekkes skatt av dem (skattebetalingsforskriften § 5-7-1).",
                employee.name,
                kroner(split.excess_ore),
            ));
        }
        if leaving && split.unexplained_ore > 0 {
            holiday_pay_warnings.push(format!(
                "{}: {} kr av feriepengene finnes ikke i lønnshistorikken og er behandlet som \
                 trekkfrie. Er de opptjent i år, må trekket rettes for hånd.",
                employee.name,
                kroner(split.unexplained_ore),
            ));
        }

        // Trekkpålegg come after forskuddstrekk and never reach the
        // trekkfri allowances (docs/trekkpalegg.md §3).
        let basis = regnmed_core::garnishment::Basis {
            pay_ore: gross,
            holiday_pay_ore,
            taxable_allowance_ore: taxable_allowance,
            benefits_in_kind_ore: 0,
        };
        let mine: Vec<&crate::garnishment::Effective> = orders
            .iter()
            .filter(|o| o.employee_id == employee.id)
            .collect();
        let wanted: Vec<i64> = mine
            .iter()
            .map(|o| regnmed_core::garnishment::wanted_ore(o.size, basis.for_kind(o.kind)))
            .collect();
        let taken = regnmed_core::garnishment::withhold(
            regnmed_core::garnishment::cap_ore(calculation.net_ore, tax_free_allowance),
            &wanted,
        );
        let mut garnishments = Vec::new();
        for ((order, &wanted_ore), &withheld_ore) in mine.into_iter().zip(&wanted).zip(&taken) {
            if withheld_ore < wanted_ore {
                garnishment_warnings.push(format!(
                    "{}: trekkpålegget ({}) skulle trukket {} kr, men lønnen etter \
                     forskuddstrekk rakk bare til {} kr. Det som er trukket, bokføres og \
                     rapporteres; resten føres ikke over til neste måned. Er årsaken ikke synlig \
                     i a-meldingen (sykdom og permisjon er det), må selskapet kontakte \
                     innkrevingsmyndigheten.",
                    employee.name,
                    order.kind.label(),
                    kroner(wanted_ore),
                    kroner(withheld_ore),
                ));
            }
            garnishments.push(Withheld {
                order: order.clone(),
                wanted_ore,
                withheld_ore,
            });
        }
        calculation.net_ore -= taken.iter().sum::<i64>();

        // The avgift falls on what is actually paid out, and is computed
        // once on the run's whole basis below.
        contribution_basis_ore += gross + holiday_pay_ore + taxable_allowance;

        sum.gross_ore += calculation.gross_ore;
        sum.holiday_pay_paid_ore += calculation.holiday_pay_ore;
        sum.withholding_ore += calculation.withholding_ore;
        sum.allowance_ore += calculation.allowance_ore;
        sum.net_ore += calculation.net_ore;
        // The accrual on unpaid feriepenger is a TARGET, not an
        // increment: after the run, the employee's accrued aga should be
        // the rate times what they actually have coming. The difference
        // is what the run books — which is also why a feriepenger
        // liability earned before this function existed is caught up on
        // the first run instead of standing uncovered.
        let hist = history.get(&employee.id).copied().unwrap_or_default();
        let owed_after = owed_before_payout_ore - holiday_pay_ore;
        let employer_contribution_holiday_pay =
            payroll::employer_contribution_accrual_target(owed_after, aga_bp) - hist.avsatt_aga_ore;

        sum.holiday_pay_accrual_ore += avsetning;
        sum.employer_contribution_holiday_pay_ore += employer_contribution_holiday_pay;

        lines.push(Lonnslinje {
            employee_id: employee.id,
            name: employee.name.clone(),
            calculation,
            holiday_pay_accrual_ore: avsetning,
            holiday_pay_bp: employee.holiday_pay_bp,
            holiday_pay_cap_cut_ore: cap_cut,
            holiday_pay_earning_year_ore: split.earning_year_ore,
            holiday_pay_exempt: exempt,
            employer_contribution_holiday_pay_ore: employer_contribution_holiday_pay,
            pay_kind,
            garnishments,
        });
    }

    for o in &orders {
        if !lines.iter().any(|l| l.employee_id == o.employee_id) {
            let name = employees
                .iter()
                .find(|e| e.id == o.employee_id)
                .map_or("En ansatt", |e| e.name.as_str());
            garnishment_warnings.push(format!(
                "{name}: har et trekkpålegg ({}) som gjelder {paid_date}, men er ikke med i \
                 kjøringen, så ingenting trekkes.",
                o.kind.label()
            ));
        }
    }
    let mut garnishment_set: Vec<crate::garnishment::Key> = lines
        .iter()
        .flat_map(|l| &l.garnishments)
        .map(|w| w.order.key())
        .collect();
    garnishment_set.sort();
    if let Some(sent) = previewed {
        let mut sent = sent.map(<[_]>::to_vec);
        if let Some(s) = sent.as_mut() {
            s.sort();
        }
        ensure!(
            sent.as_ref() == Some(&garnishment_set)
                || (garnishment_set.is_empty() && sent.as_ref().is_none_or(Vec::is_empty)),
            "trekkpåleggene er endret siden forhåndsvisningen — forhåndsvis lønnen på nytt, så det \
             som bokføres er det som ble vist"
        );
    }

    // One zone and one rate per run, so the claim is one product, rounded
    // down to whole kroner (skattebetalingsforskriften § 10-4-4) — the
    // number the a-melding reports and F185 checks.
    sum.employer_contribution_ore =
        payroll::employer_contribution(contribution_basis_ore, zone, aga_bp)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

    // Each line is omitted when it is zero. A month with only holiday
    // taken — feriepenger paid out, no ordinary pay — has neither a pay
    // cost nor withholding, and a zero line is rejected by bilag
    // validation. Without this, that month could not be run at all.
    let mut entries = Vec::new();
    if sum.gross_ore != 0 {
        entries.push(EntryDraft {
            account_number: ACCOUNT_SALARY.into(),
            amount: Ore(sum.gross_ore),
            vat_code: None,
            description: Some(format!("Lønn {month:02}/{year}")),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }
    if sum.withholding_ore != 0 {
        entries.push(EntryDraft {
            account_number: ACCOUNT_WITHHOLDING.into(),
            amount: Ore(-sum.withholding_ore),
            vat_code: None,
            description: Some("Forskuddstrekk".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }
    if sum.net_ore != 0 {
        entries.push(EntryDraft {
            account_number: ACCOUNT_SALARY_PAYABLE.into(),
            amount: Ore(-sum.net_ore),
            vat_code: None,
            description: Some("Netto til utbetaling".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }

    // The allowance was expensed when the claim was approved; paying it
    // settles the debt to the employee on the account the approval
    // credited.
    let mut owed_by_account = std::collections::BTreeMap::<&str, i64>::new();
    for (account, amount) in mileage
        .iter()
        .map(|m| (m.contra_account.as_str(), m.amount_ore))
        .chain(
            travel
                .iter()
                .map(|t| (t.contra_account.as_str(), t.amount_ore)),
        )
    {
        *owed_by_account.entry(account).or_default() += amount;
    }
    for (account, amount) in owed_by_account {
        entries.push(EntryDraft {
            account_number: account.to_string(),
            amount: Ore(amount),
            vat_code: None,
            description: Some("Kjøregodtgjørelse og diett utbetalt med lønn".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }

    // Feriepenger paid out are NOT a new cost — they draw down the
    // liability accrued in the year they were earned.
    if sum.holiday_pay_paid_ore != 0 {
        entries.push(EntryDraft {
            account_number: ACCOUNT_HOLIDAY_PAY_OWED.into(),
            amount: Ore(sum.holiday_pay_paid_ore),
            vat_code: None,
            description: Some("Utbetalte feriepenger".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }
    if sum.holiday_pay_accrual_ore != 0 {
        entries.push(EntryDraft {
            account_number: ACCOUNT_HOLIDAY_PAY_COST.into(),
            amount: Ore(sum.holiday_pay_accrual_ore),
            vat_code: None,
            description: Some("Feriepengeavsetning".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
        entries.push(EntryDraft {
            account_number: ACCOUNT_HOLIDAY_PAY_OWED.into(),
            amount: Ore(-sum.holiday_pay_accrual_ore),
            vat_code: None,
            description: Some("Avsatte feriepenger".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }
    if sum.employer_contribution_ore != 0 {
        entries.push(EntryDraft {
            account_number: ACCOUNT_EMPLOYER_CONTRIBUTION_COST.into(),
            amount: Ore(sum.employer_contribution_ore),
            vat_code: None,
            description: Some(format!("Arbeidsgiveravgift sone {zone_slug}")),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
        entries.push(EntryDraft {
            account_number: ACCOUNT_EMPLOYER_CONTRIBUTION_PAYABLE.into(),
            amount: Ore(-sum.employer_contribution_ore),
            vat_code: None,
            description: Some("Skyldig arbeidsgiveravgift".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }

    // The avgift on feriepenger not yet paid out. The amount is a
    // difference and can go either way: if feriepenger were paid out this
    // month, the accrual is reversed — the cost was taken in the year
    // they were earned, and the avgift on what was paid out is already in
    // the aga line above.
    if sum.employer_contribution_holiday_pay_ore != 0 {
        entries.push(EntryDraft {
            account_number: ACCOUNT_EMPLOYER_CONTRIBUTION_HOLIDAY_PAY_COST.into(),
            amount: Ore(sum.employer_contribution_holiday_pay_ore),
            vat_code: None,
            description: Some("Arbeidsgiveravgift av påløpne feriepenger".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
        entries.push(EntryDraft {
            account_number: ACCOUNT_ACCRUED_EMPLOYER_CONTRIBUTION_HOLIDAY_PAY.into(),
            amount: Ore(-sum.employer_contribution_holiday_pay_ore),
            vat_code: None,
            description: Some("Påløpt arbeidsgiveravgift av feriepenger".into()),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }

    // Trekkpålegg (docs/trekkpalegg.md §2 step 5, §6): one supplier post
    // per samordnet or øvrige order, one for all skatt together, each with
    // its KID and due date, so the payment list pays them.
    let mut conn = pool.acquire().await?;
    let settings = crate::garnishment::settings_on(&mut conn, company_id, paid_date).await?;
    let withheld: Vec<&Withheld> = lines.iter().flat_map(|l| &l.garnishments).collect();
    let mut payees = Vec::new();
    if withheld
        .iter()
        .any(|w| w.order.kind == regnmed_core::garnishment::Kind::Tax)
    {
        let s = settings.clone().unwrap_or_default();
        let missing: Vec<&str> = [
            (s.tax_kid.is_none(), "KID"),
            (s.tax_account.is_none(), "kontonummer"),
            (
                s.tax_payee_orgnumber.is_none(),
                "mottakerens organisasjonsnummer",
            ),
        ]
        .into_iter()
        .filter_map(|(m, f)| m.then_some(f))
        .collect();
        ensure!(
            missing.is_empty(),
            "Utleggstrekk skatt betales med selskapets egen KID for utleggstrekk skatt, og \
             lønnsinnstillingene mangler {}. Legg dem inn fra Skatteetatens \
             betalingsinformasjon under Lønn → Trekkpålegg før lønnen kjøres.",
            missing.join(", ")
        );
        let total: i64 = withheld
            .iter()
            .filter(|w| w.order.kind == regnmed_core::garnishment::Kind::Tax)
            .map(|w| w.withheld_ore)
            .sum();
        if total > 0 {
            payees.push((
                total,
                s.tax_payee_orgnumber.unwrap_or_default(),
                s.tax_account.unwrap_or_default(),
                s.tax_kid.unwrap_or_default(),
                paid_date,
            ));
        }
    }
    for w in withheld
        .iter()
        .filter(|w| w.order.kind != regnmed_core::garnishment::Kind::Tax && w.withheld_ore > 0)
    {
        let o = &w.order;
        payees.push((
            w.withheld_ore,
            o.payee_orgnumber.clone().unwrap_or_default(),
            o.payee_account.clone().unwrap_or_default(),
            o.kid.clone().unwrap_or_default(),
            paid_date + chrono::Days::new(o.due_days.unwrap_or(0) as u64),
        ));
    }
    let garnishment_account = if payees.is_empty() {
        None
    } else {
        let choice =
            crate::garnishment::resolve_account(&mut conn, company_id, settings.as_ref()).await?;
        if choice.create {
            garnishment_warnings.push(format!(
                "Konto {} Utleggstrekk opprettes som leverandørreskontro og brukes for \
                 utleggstrekk heretter.",
                choice.number
            ));
        }
        Some(choice)
    };
    let mut payee_lines = Vec::new();
    for (amount, orgnumber, bank_account, _, _) in &payees {
        if preview {
            crate::garnishment::supplier(
                &mut conn,
                company_id,
                orgnumber,
                bank_account,
                false,
                &mut garnishment_warnings,
            )
            .await?;
        }
        payee_lines.push(entries.len());
        entries.push(EntryDraft {
            account_number: garnishment_account
                .as_ref()
                .map(|c| c.number.clone())
                .unwrap_or_default(),
            amount: Ore(-amount),
            vat_code: None,
            // Never the employee's name: anyone reading the ledger sees it
            // (docs/trekkpalegg.md §3 point 4).
            description: Some(format!("Utleggstrekk {month:02}/{year}")),
            party_no: None,
            department: None,
            project: None,
            currency: None,
        });
    }
    drop(conn);

    let mut draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: paid_date,
        description: format!("Lønnskjøring {month:02}/{year}"),
        reverses: None,
        entries,
    };
    draft.validate().map_err(|e| anyhow::anyhow!("{e}"))?;

    // The accounts for the feriepenger avgift are new in this function,
    // so a company that has run payroll before does not have them. They
    // are created on demand — letting the run fail on "unknown account"
    // would have been a regression for every company already using
    // payroll.
    if sum.employer_contribution_holiday_pay_ore != 0 {
        crate::ledger::ensure_account(
            pool,
            company_id,
            ACCOUNT_EMPLOYER_CONTRIBUTION_HOLIDAY_PAY_COST,
            "Arbeidsgiveravgift av påløpne feriepenger",
        )
        .await?;
        crate::ledger::ensure_account(
            pool,
            company_id,
            ACCOUNT_ACCRUED_EMPLOYER_CONTRIBUTION_HOLIDAY_PAY,
            "Påløpt arbeidsgiveravgift av feriepenger",
        )
        .await?;
    }

    // The ledger would refuse the first missing account on its own, in
    // English and one at a time; the user needs every missing one, in
    // Norwegian, with where to fix it.
    let mut wanted: Vec<&str> = draft
        .entries
        .iter()
        .map(|e| e.account_number.as_str())
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    wanted.retain(|n| {
        garnishment_account
            .as_ref()
            .is_none_or(|c| !(c.create && c.number == *n))
    });
    let active: Vec<String> = sqlx::query_scalar(
        "select number from account where company_id = $1 and active and number = any($2)",
    )
    .bind(company_id)
    .bind(&wanted)
    .fetch_all(pool)
    .await?;
    let missing: Vec<&str> = wanted
        .into_iter()
        .filter(|n| !active.iter().any(|a| a == n))
        .collect();
    ensure!(
        missing.is_empty(),
        "Lønnskjøringen bokfører på konto {}, som selskapet ikke har som aktiv konto. \
 \
         Legg {} til under Hovedbok → Kontoplan og kjør lønnen på nytt.",
        missing.join(", "),
        if missing.len() == 1 { "den" } else { "dem" }
    );

    let (run_id, voucher_id, replaces) = if preview {
        let replaces = replaced_run(pool, company_id, year, month).await?;
        (Uuid::nil(), Uuid::nil(), replaces)
    } else {
        let mut tx = pool.begin().await?;
        // The accruals were computed from these totals, so a run that landed
        // in between would make both post the same over-60 catch-up.
        sqlx::query("select 1 from company where id = $1 for no key update")
            .bind(company_id)
            .execute(&mut *tx)
            .await?;
        ensure!(
            earning_year_totals(&mut *tx, company_id, earning_year).await? == year_totals,
            "en annen lønnskjøring ble bokført samtidig — kjør denne på nytt"
        );
        // The December half was decided from this history.
        ensure!(
            month != 12
                || december_history(&mut *tx, company_id, year, paid_date.year()).await?
                    == december_earlier,
            "en annen lønnskjøring ble bokført samtidig — kjør denne på nytt"
        );
        // Registrations take the same company lock, so this is the set
        // the bilag is built from.
        ensure!(
            crate::garnishment::effective(&mut tx, company_id, paid_date)
                .await?
                .0
                == orders,
            "trekkpåleggene ble endret mens lønnen ble kjørt — forhåndsvis lønnen på nytt"
        );
        if let Some(choice) = &garnishment_account {
            crate::garnishment::establish_account(
                &mut tx,
                company_id,
                choice,
                settings.as_ref(),
                paid_date,
                created_by,
            )
            .await?;
        }
        for (&line, (_, orgnumber, bank_account, _, _)) in payee_lines.iter().zip(&payees) {
            draft.entries[line].party_no = Some(
                crate::garnishment::supplier(
                    &mut tx,
                    company_id,
                    orgnumber,
                    bank_account,
                    true,
                    &mut garnishment_warnings,
                )
                .await?,
            );
        }
        let replaces = replaced_run(&mut *tx, company_id, year, month).await?;
        if replaces.is_some() {
            draft.voucher_date = crate::period::open_date(&mut tx, company_id, paid_date).await?;
            draft.description.push_str(" (rettet)");
        }
        let posted = post_voucher_in(&mut tx, company_id, &draft, created_by).await?;
        for (&line, (_, _, _, kid, due)) in payee_lines.iter().zip(&payees) {
            let entry_id: Uuid =
                sqlx::query_scalar("select id from entry where voucher_id = $1 and line_no = $2")
                    .bind(posted.id)
                    .bind(line as i32 + 1)
                    .fetch_one(&mut *tx)
                    .await?;
            crate::payments::insert_terms(
                &mut *tx,
                company_id,
                entry_id,
                Some(*due),
                Some(kid),
                created_by,
            )
            .await?;
        }

        let run_id = Uuid::new_v4();
        sqlx::query(
            "insert into payroll_run
             (id, company_id, ar, maned, utbetalt_dato, sone, brutto_ore,
              feriepenger_utbetalt_ore, forskuddstrekk_ore, netto_ore,
              feriepengeavsetning_ore, aga_ore, aga_feriepenger_ore, voucher_id, created_by,
              allowance_ore, replaces_run_id)
         values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(year)
        .bind(month as i32)
        .bind(paid_date)
        .bind(zone_slug)
        .bind(sum.gross_ore)
        .bind(sum.holiday_pay_paid_ore)
        .bind(sum.withholding_ore)
        .bind(sum.net_ore)
        .bind(sum.holiday_pay_accrual_ore)
        .bind(sum.employer_contribution_ore)
        .bind(sum.employer_contribution_holiday_pay_ore)
        .bind(posted.id)
        .bind(created_by)
        .bind(sum.allowance_ore)
        .bind(replaces)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if e.to_string()
                .contains("payroll_run_company_id_ar_maned_key")
            {
                anyhow::anyhow!("lønn for {month:02}/{year} er allerede kjørt")
            } else {
                anyhow::anyhow!("{e}")
            }
        })?;

        for l in &lines {
            let b = &l.calculation;
            sqlx::query(
                "insert into payroll_line
                 (id, run_id, employee_id, brutto_ore, feriepenger_ore,
                  trekkgrunnlag_ore, forskuddstrekk_ore, netto_ore,
                  feriepengeavsetning_ore, aga_ore, aga_feriepenger_ore, halv_trekk,
                  pay_kind, withholding_method, allowance_ore, taxable_allowance_ore,
                  holiday_pay_cap_cut_ore, holiday_pay_bp,
                  holiday_pay_earning_year_ore, holiday_pay_exempt)
             values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)",
            )
            .bind(Uuid::new_v4())
            .bind(run_id)
            .bind(l.employee_id)
            .bind(b.gross_ore)
            .bind(b.holiday_pay_ore)
            .bind(b.withholding_basis_ore)
            .bind(b.withholding_ore)
            .bind(b.net_ore)
            .bind(l.holiday_pay_accrual_ore)
            // The employee's share, rounded down on its own: read by nothing
            // today, and NOT the claim -- the run's aga_ore is, computed once on
            // the summed basis, so these may sum to a few kroner less.
            .bind(
                payroll::employer_contribution(
                    b.gross_ore + b.holiday_pay_ore + b.taxable_allowance_ore,
                    zone,
                    aga_bp,
                )
                .unwrap_or(0),
            )
            .bind(l.employer_contribution_holiday_pay_ore)
            .bind(b.half_withholding)
            .bind(l.pay_kind)
            .bind(&b.method)
            .bind(b.allowance_ore)
            .bind(b.taxable_allowance_ore)
            .bind(l.holiday_pay_cap_cut_ore)
            .bind(l.holiday_pay_bp)
            .bind(l.holiday_pay_earning_year_ore)
            .bind(l.holiday_pay_exempt)
            .execute(&mut *tx)
            .await?;
        }
        for l in &lines {
            for w in &l.garnishments {
                sqlx::query(
                    "insert into payroll_garnishment
                     (id, run_id, employee_id, garnishment_id, fetched_id, version, kind,
                      wanted_ore, withheld_ore, kid)
                     values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
                )
                .bind(Uuid::now_v7())
                .bind(run_id)
                .bind(l.employee_id)
                .bind(match &w.order.source {
                    crate::garnishment::Source::Registered { id, .. } => Some(*id),
                    crate::garnishment::Source::Fetched { .. } => None,
                })
                .bind(match &w.order.source {
                    crate::garnishment::Source::Fetched { id, .. } => Some(*id),
                    crate::garnishment::Source::Registered { .. } => None,
                })
                .bind(w.order.version)
                .bind(w.order.kind.slug())
                .bind(w.wanted_ore)
                .bind(w.withheld_ore)
                .bind(&w.order.kid)
                .execute(&mut *tx)
                .await?;
            }
        }
        for m in &mileage {
            sqlx::query(
                "insert into payroll_expense
                 (id, run_id, employee_id, expense_id, car, km, passenger_km,
                  vehicle_tax_free_ore, passenger_tax_free_ore, taxable_ore)
             values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
            )
            .bind(Uuid::now_v7())
            .bind(run_id)
            .bind(m.employee_id)
            .bind(m.expense_id)
            .bind(m.car)
            .bind(m.km)
            .bind(m.passenger_km)
            .bind(m.vehicle_tax_free_ore)
            .bind(m.passenger_tax_free_ore)
            .bind(m.taxable_ore)
            .execute(&mut *tx)
            .await?;
            // `status = 'godkjent'` in the WHERE: a claim paid some other way
            // since it was read is not paid twice — the run fails instead.
            let paid = sqlx::query(
                "update expense set status = 'utbetalt', utbetalt_voucher_id = $2,
                                utbetalt_at = now()
             where id = $1 and status = 'godkjent'",
            )
            .bind(m.expense_id)
            .bind(posted.id)
            .execute(&mut *tx)
            .await?;
            ensure!(
                paid.rows_affected() == 1,
                "et kjøregodtgjørelseskrav ble utbetalt mens lønnen ble kjørt — kjør lønnen på nytt"
            );
        }
        for t in &travel {
            for (report, amount, days) in &t.reports {
                sqlx::query(
                    "insert into payroll_travel (id, run_id, employee_id, expense_id, report,
                                             amount_ore, days)
                 values ($1, $2, $3, $4, $5, $6, $7)",
                )
                .bind(Uuid::now_v7())
                .bind(run_id)
                .bind(t.employee_id)
                .bind(t.expense_id)
                .bind(report.slug())
                .bind(amount)
                .bind(days)
                .execute(&mut *tx)
                .await?;
            }
            let paid = sqlx::query(
                "update expense set status = 'utbetalt', utbetalt_voucher_id = $2,
                                utbetalt_at = now()
             where id = $1 and status = 'godkjent'",
            )
            .bind(t.expense_id)
            .bind(posted.id)
            .execute(&mut *tx)
            .await?;
            ensure!(
                paid.rows_affected() == 1,
                "et diettkrav ble utbetalt mens lønnen ble kjørt — kjør lønnen på nytt"
            );
        }
        // Nav's refund or a pension premium may have been paid before the run.
        crate::nav_refund_contribution::settle(&mut tx, pool, company_id, paid_date, created_by)
            .await?;
        tx.commit().await?;
        (run_id, posted.id, replaces)
    };

    let employees: Vec<(Uuid, String)> = lines
        .iter()
        .map(|l| (l.employee_id, l.name.clone()))
        .collect();
    let warnings = feriepengeavvik(pool, company_id)
        .await?
        .into_iter()
        .chain(
            crate::tax_card::unapplied_warnings(pool, company_id, paid_date.year(), &employees)
                .await?,
        )
        .chain(frikort_warnings)
        .chain(cap_warnings)
        .chain(holiday_pay_warnings)
        .chain(december_warnings)
        .chain(garnishment_warnings)
        .fold(Vec::new(), |mut all, w| {
            // A payee shared by several orders would say the same twice.
            if !all.contains(&w) {
                all.push(w);
            }
            all
        });
    Ok(PayrollRun {
        id: run_id,
        year,
        month,
        paid_date,
        zone: zone_slug.to_string(),
        sum,
        voucher_id,
        reversal: None,
        replaces_run_id: replaces,
        employees,
        lines,
        warnings,
        garnishment_set,
        garnishment_account: garnishment_account.map(|c| c.number),
    })
}

/// Says so when the ledger's feriepengegjeld is larger than what the
/// payroll history accounts for.
///
/// The accrual is derived per employee from payroll lines, so
/// feriepenger that reached 2940 some other way — an opening balance, a
/// SAF-T import, a manual voucher — carry no accrual and never will.
/// That is a real gap, and the honest handling is to name it rather than
/// either ignoring it or inventing an accrual for a liability we cannot
/// attribute to anyone.
async fn feriepengeavvik(pool: &PgPool, company_id: Uuid) -> Result<Option<String>> {
    let i_hovedboken = -account_balance(pool, company_id, ACCOUNT_HOLIDAY_PAY_OWED).await?;
    let from_payroll: i64 = feriepengehistorikk(pool, company_id)
        .await?
        .values()
        .map(|h| h.skyldig_ore)
        .sum();
    if i_hovedboken == from_payroll {
        return Ok(None);
    }
    Ok(Some(format!(
        "Konto {ACCOUNT_HOLIDAY_PAY_OWED} viser {} kr skyldige feriepenger, men \
         lønnshistorikken forklarer {} kr. Differansen på {} kr har ingen ansatt å \
         knyttes til, så det er ikke beregnet arbeidsgiveravgift på den — \
         avsetningen på konto {ACCOUNT_ACCRUED_EMPLOYER_CONTRIBUTION_HOLIDAY_PAY} må i så fall føres manuelt.",
        kroner(i_hovedboken),
        kroner(from_payroll),
        kroner(i_hovedboken - from_payroll),
    )))
}

fn kroner(ore: i64) -> String {
    format!("{},{:02}", ore / 100, (ore % 100).abs())
}

/// The reversed run for a month that no run has taken over for yet: the
/// one the month's next run corrects.
async fn replaced_run(
    executor: impl sqlx::PgExecutor<'_>,
    company_id: Uuid,
    year: i32,
    month: u32,
) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "select r.id from payroll_run r join payroll_reversal v on v.run_id = r.id
          where r.company_id = $1 and r.ar = $2 and r.maned = $3
            and not exists (select 1 from payroll_run n where n.replaces_run_id = r.id)",
    )
    .bind(company_id)
    .bind(year)
    .bind(month as i32)
    .fetch_optional(executor)
    .await?)
}

/// Undoes a payroll run (docs/lonn.md «Rette en lønnskjøring»): its voucher
/// is mirrored, the claims it paid are due again, the month's change for a
/// refund from Nav or a pension premium is settled without it, and from then
/// on it counts in no sum. The month can then be run again. In one
/// transaction; nothing already stored is changed.
///
/// Later runs are not recomputed: their figures were what was paid. The
/// accrued avgift on holiday pay targets a balance, so the next run evens it
/// out by itself.
pub async fn reverse_payroll_run(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    note: &str,
    created_by: &str,
) -> Result<crate::Reversal> {
    let note = note.trim();
    ensure!(!note.is_empty(), "skriv hvorfor kjøringen tilbakeføres");
    let mut tx = pool.begin().await?;
    // The lock every run takes, so none is computed from a half-undone month.
    sqlx::query("select 1 from company where id = $1 for no key update")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    let run = sqlx::query(
        "select r.voucher_id, r.utbetalt_dato, v.voucher_date,
                exists (select 1 from payroll_reversal x where x.run_id = r.id) as reversed
           from payroll_run r join voucher v on v.id = r.voucher_id
          where r.id = $1 and r.company_id = $2",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("ukjent lønnskjøring")?;
    ensure!(
        !run.get::<bool, _>("reversed"),
        "lønnskjøringen er allerede tilbakeført"
    );
    // An approved list may already be paid by the bank, so it does not stop
    // a correction: the new run is payable, for the difference, once that
    // list is recorded as paid (`payments::payable_salaries`).
    let in_draft: bool = sqlx::query_scalar(
        "select exists (select 1 from payment_run_item i
                        join payment_run p on p.id = i.run_id
                        join payroll_line l on l.id = i.payroll_line_id
                        where l.run_id = $1 and p.status = 'utkast')",
    )
    .bind(run_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        !in_draft,
        "nettolønnen ligger i en betalingsliste som venter på godkjenning. \
         Annuller listen under Bank → Betalinger først"
    );
    let voucher_id: Uuid = run.get("voucher_id");
    let date = crate::period::open_date(&mut tx, company_id, run.get("voucher_date")).await?;
    let reversal = crate::chart_of_accounts::reverse_voucher_in(
        &mut tx, company_id, voucher_id, date, created_by, true,
    )
    .await?;
    sqlx::query(
        "insert into payroll_reversal (id, company_id, run_id, voucher_id, note, created_by)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(run_id)
    .bind(reversal.posted.id)
    .bind(note)
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    // Kjøregodtgjørelse and diett the run paid go out with the next one.
    sqlx::query(
        "update expense set status = 'godkjent', utbetalt_voucher_id = null, utbetalt_at = null
          where company_id = $1 and utbetalt_voucher_id = $2",
    )
    .bind(company_id)
    .bind(voucher_id)
    .execute(&mut *tx)
    .await?;
    crate::nav_refund_contribution::settle(
        &mut tx,
        pool,
        company_id,
        run.get("utbetalt_dato"),
        created_by,
    )
    .await?;
    tx.commit().await?;
    Ok(reversal)
}

pub async fn list_kjoringer(
    pool: &PgPool,
    company_id: Uuid,
    year: Option<i32>,
) -> Result<Vec<PayrollRun>> {
    let rows = sqlx::query(
        "select id, ar, maned, utbetalt_dato, sone, brutto_ore,
                feriepenger_utbetalt_ore, forskuddstrekk_ore, netto_ore,
                feriepengeavsetning_ore, aga_ore, aga_feriepenger_ore, voucher_id, allowance_ore,
                replaces_run_id
         from payroll_run
         where company_id = $1 and ($2::int is null or ar = $2)
         order by ar desc, maned desc, created_at desc",
    )
    .bind(company_id)
    .bind(year)
    .fetch_all(pool)
    .await?;
    let mut out = rows
        .iter()
        .map(|r| PayrollRun {
            id: r.get("id"),
            year: r.get("ar"),
            month: r.get::<i32, _>("maned") as u32,
            paid_date: r.get("utbetalt_dato"),
            zone: r.get("sone"),
            sum: PayrollTotals {
                gross_ore: r.get("brutto_ore"),
                holiday_pay_paid_ore: r.get("feriepenger_utbetalt_ore"),
                withholding_ore: r.get("forskuddstrekk_ore"),
                allowance_ore: r.get("allowance_ore"),
                net_ore: r.get("netto_ore"),
                holiday_pay_accrual_ore: r.get("feriepengeavsetning_ore"),
                employer_contribution_ore: r.get("aga_ore"),
                employer_contribution_holiday_pay_ore: r.get("aga_feriepenger_ore"),
            },
            voucher_id: r.get("voucher_id"),
            reversal: None,
            replaces_run_id: r.get("replaces_run_id"),
            lines: Vec::new(),
            employees: Vec::new(),
            warnings: Vec::new(),
            garnishment_set: Vec::new(),
            garnishment_account: None,
        })
        .collect::<Vec<_>>();

    let reversals = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select v.run_id, v.voucher_id, v.note, v.created_by, v.created_at,
                exists (select 1 from amelding_submission s
                         where s.run_id = v.run_id and {}
                           and jsonb_path_exists(s.body::jsonb, '$.**.inntekt[*]'))
                    as still_reported
           from payroll_reversal v where v.company_id = $1",
        crate::amelding_submission::holds("s")
    )))
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    // Who took part in each run, so the portal can offer a payslip per
    // person without another call.
    for run in &mut out {
        run.reversal = reversals
            .iter()
            .find(|v| v.get::<Uuid, _>("run_id") == run.id)
            .map(|v| RunReversal {
                voucher_id: v.get("voucher_id"),
                note: v.get("note"),
                created_by: v.get("created_by"),
                created_at: v.get("created_at"),
                still_reported: v.get("still_reported"),
            });
        let lines = sqlx::query(
            "select l.employee_id, e.navn from payroll_line l
             join employee e on e.id = l.employee_id
             where l.run_id = $1 order by e.navn",
        )
        .bind(run.id)
        .fetch_all(pool)
        .await?;
        run.employees = lines
            .iter()
            .map(|r| (r.get("employee_id"), r.get("navn")))
            .collect();
    }
    Ok(out)
}

/// Guard used by the API before offering a run: which months already ran.
pub async fn kjort_maned(pool: &PgPool, company_id: Uuid, year: i32, month: u32) -> Result<bool> {
    let n: i64 = sqlx::query_scalar(
        "select count(*) from active_payroll_run where company_id = $1 and ar = $2 and maned = $3",
    )
    .bind(company_id)
    .bind(year)
    .bind(month as i32)
    .fetch_one(pool)
    .await?;
    if n > 1 {
        bail!("flere kjøringer for samme måned — dette skal være umulig");
    }
    Ok(n == 1)
}

/// Builds the payslip for one employee in one run.
///
/// Rendered on demand rather than stored: the payroll line is
/// insert-only, so the slip's own figures never change — and not storing
/// it means one fewer copy of personal data to protect. The year-to-date
/// figures are summed from the runs each time it is rendered.
pub async fn payslip(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    employee_id: Uuid,
) -> Result<regnmed_core::payslip::PayslipInput> {
    use regnmed_core::payslip::{PayslipInput, PayslipLine};

    let row = sqlx::query(
        "select r.ar, r.maned, r.utbetalt_dato,
                exists (select 1 from payroll_reversal v where v.run_id = r.id) as reversed,
                l.brutto_ore, l.feriepenger_ore, l.trekkgrunnlag_ore,
                l.forskuddstrekk_ore, l.netto_ore, l.feriepengeavsetning_ore,
                l.halv_trekk, l.withholding_method, l.allowance_ore, l.taxable_allowance_ore,
                l.holiday_pay_cap_cut_ore,
                e.navn, e.stilling, e.fodselsnummer, e.trekk_type,
                e.trekk_prosent_bp,
                coalesce(l.holiday_pay_bp, e.legacy_holiday_pay_bp, e.feriepenger_bp)
                    as line_holiday_pay_bp,
                c.name as selskap, c.orgnr, c.address
         from payroll_line l
         join payroll_run r on r.id = l.run_id
         join employee e on e.id = l.employee_id
         join company c on c.id = r.company_id
         where r.id = $1 and l.employee_id = $2 and r.company_id = $3",
    )
    .bind(run_id)
    .bind(employee_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("no such lønnslinje")?;

    let year: i32 = row.get("ar");
    let gross: i64 = row.get("brutto_ore");
    let holiday_pay: i64 = row.get("feriepenger_ore");

    // Year to date through this run, by PAYMENT year, like the tax tables
    // and the holiday pay basis (ferieloven § 10 nr. 1).
    let year_to_date = sqlx::query(
        "select coalesce(sum(l.brutto_ore + l.feriepenger_ore + l.taxable_allowance_ore), 0)::bigint as brutto,
                coalesce(sum(l.forskuddstrekk_ore), 0)::bigint as trekk,
                coalesce(sum(l.feriepengeavsetning_ore), 0)::bigint as feriepenger
         from payroll_line l
         join payroll_run r on r.id = l.run_id
         join payroll_run slip on slip.id = $3
         where r.company_id = $1 and l.employee_id = $2
           -- A reversed run's own slip still adds up to itself, not to the
           -- run that took over for it.
           and (r.id = slip.id
                or ((r.ar, r.maned) <> (slip.ar, slip.maned)
                    and exists (select 1 from active_payroll_run a where a.id = r.id)))
           and r.utbetalt_dato >= date_trunc('year', slip.utbetalt_dato)::date
           and (r.utbetalt_dato, r.ar, r.maned) <= (slip.utbetalt_dato, slip.ar, slip.maned)",
    )
    .bind(company_id)
    .bind(employee_id)
    .bind(run_id)
    .fetch_one(pool)
    .await?;

    let mut lines = vec![PayslipLine {
        text: "Fastlønn".into(),
        amount_ore: gross,
    }];
    if holiday_pay != 0 {
        lines.push(PayslipLine {
            text: "Feriepenger".into(),
            amount_ore: holiday_pay,
        });
    }
    let taxable_allowance: i64 = row.get("taxable_allowance_ore");
    if taxable_allowance != 0 {
        lines.push(PayslipLine {
            text: "Kjøregodtgjørelse og diett over trekkfri sats".into(),
            amount_ore: taxable_allowance,
        });
    }
    // The employee's own orders, named by KID and version so they can be
    // matched to the letter (docs/trekkpalegg.md §2 step 4).
    let deductions = run_garnishments(pool, run_id)
        .await?
        .into_iter()
        .filter(|g| g.employee_id == employee_id && g.withheld_ore != 0)
        .map(|g| PayslipLine {
            text: match (&g.kid, &g.external_id) {
                (Some(kid), Some(external_id)) => format!(
                    "Utleggstrekk, {} (trekkpålegg {external_id}, KID {kid}, versjon {})",
                    g.kind.label(),
                    g.version
                ),
                (Some(kid), None) => format!(
                    "Utleggstrekk, {} (KID {kid}, versjon {})",
                    g.kind.label(),
                    g.version
                ),
                (None, _) => format!("Utleggstrekk skatt (versjon {})", g.version),
            },
            amount_ore: -g.withheld_ore,
        })
        .collect();

    Ok(PayslipInput {
        employer_name: row.get("selskap"),
        employer_orgnumber: row.get("orgnr"),
        employer_address: row.get("address"),
        employee_name: row.get("navn"),
        employee_position: row.get("stilling"),
        // Birth date, not fødselsnummer — even on a document sent to the
        // employee themselves.
        employee_birth_date: row
            .get::<String, _>("fodselsnummer")
            .as_str()
            .pipe_birth_date(),
        year,
        month: row.get::<i32, _>("maned") as u32,
        paid_date: row.get("utbetalt_dato"),
        lines,
        gross_ore: gross + holiday_pay + taxable_allowance,
        withholding_basis_ore: row.get("trekkgrunnlag_ore"),
        withholding_ore: row.get("forskuddstrekk_ore"),
        withholding_method: row.get("withholding_method"),
        half_withholding: row.get("halv_trekk"),
        reversed: row.get("reversed"),
        tax_free_allowance_ore: row.get::<i64, _>("allowance_ore") - taxable_allowance,
        deductions,
        net_ore: row.get("netto_ore"),
        holiday_pay_accrual_ore: row.get("feriepengeavsetning_ore"),
        holiday_pay_bp: row.get::<i32, _>("line_holiday_pay_bp") as i64,
        holiday_pay_cap_cut_ore: row.get("holiday_pay_cap_cut_ore"),
        year_to_date_gross_ore: year_to_date.get("brutto"),
        year_to_date_withholding_ore: year_to_date.get("trekk"),
        ytd_holiday_pay_ore: year_to_date.get("feriepenger"),
    })
}

/// The portal user an employee record is linked to, if any.
///
/// The link is optional (migration 0036): an employee who never logs in
/// has none, and then nobody can claim to be them.
pub async fn employee_person(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
) -> Result<Option<Uuid>> {
    let p: Option<Option<Uuid>> =
        sqlx::query_scalar("select person_id from employee where id = $1 and company_id = $2")
            .bind(employee_id)
            .bind(company_id)
            .fetch_optional(pool)
            .await?;
    Ok(p.flatten())
}

/// Hours logged by an employee in one month, and what they come to.
#[derive(Debug, Clone, Copy)]
pub struct HourBasis {
    pub minutes: i64,
    pub hourly_rate_ore: i64,
    pub amount_ore: i64,
    /// The timesheet is locked through the end of this month.
    pub locked: bool,
}

/// What an employee's logged hours amount to for one month.
///
/// **Every** entry counts, billable or not: the employer owes pay for
/// work done regardless of whether a client is invoiced for it.
///
/// `laast` reports whether the timesheet month is closed. Running
/// payroll from unlocked hours is refused by [`kjor_lonn`] — a payroll
/// run is insert-only, so if hours change afterwards the two disagree
/// forever with no way to reconcile. The månedslås exists for exactly
/// this order of operations (docs/timer.md: lock for lønn, then bill).
pub async fn hour_basis(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    year: i32,
    month: u32,
) -> Result<HourBasis> {
    let start = NaiveDate::from_ymd_opt(year, month, 1).context("ugyldig måned")?;
    let end = start
        .checked_add_months(chrono::Months::new(1))
        .and_then(|d| d.pred_opt())
        .context("ugyldig måned")?;

    let employee = sqlx::query(
        "select person_id, timelonn_ore, navn from employee where id = $1 and company_id = $2",
    )
    .bind(employee_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("no such ansatt")?;
    let person_id: Option<Uuid> = employee.get("person_id");
    let name: String = employee.get("navn");
    let person_id = person_id.with_context(|| {
        format!("{name} er ikke koblet til en portalbruker — timeføringen vet ikke hvem det er")
    })?;
    let hourly_rate: i64 = employee
        .get::<Option<i64>, _>("timelonn_ore")
        .with_context(|| format!("{name} har ingen timelønn"))?;

    let minutes: Option<i64> = sqlx::query_scalar(
        "select sum(minutter)::bigint from time_entry
 \
         where company_id = $1 and person_id = $2 and dato between $3 and $4",
    )
    .bind(company_id)
    .bind(person_id)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await?;
    let minutes = minutes.unwrap_or(0);

    let locked = crate::timesheet::timesheet_lock(pool, company_id)
        .await?
        .is_some_and(|through| through >= end);

    Ok(HourBasis {
        minutes,
        hourly_rate_ore: hourly_rate,
        amount_ore: regnmed_core::payroll::hourly_pay(minutes, hourly_rate),
        locked,
    })
}

/// Refuses everything that must never be on the other end of the link:
/// a person that does not exist, or a machine identity — an integration
/// with an employee's payslip access would be a leak by construction.
async fn require_linkable_person(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    person_id: Uuid,
) -> Result<()> {
    let kind: Option<String> = sqlx::query_scalar("select kind from person where id = $1")
        .bind(person_id)
        .fetch_optional(&mut **tx)
        .await?;
    match kind.as_deref() {
        None => bail!("ukjent portalbruker"),
        Some("menneske") => Ok(()),
        Some(_) => bail!("en integrasjon kan ikke være lønnsmottaker"),
    }
}

/// Links an employee to a portal user, the manual way (docs/lonn.md).
///
/// The guards are the point: the employee must be UNLINKED (re-linking
/// is a deliberate two-step — unlink first — never a dropdown slip),
/// the person must be a human, and the partial unique index refuses a
/// person who is already another employee in the same company. Every
/// outcome that changes the link leaves an `employee_link_change` row.
pub async fn link_employee_person(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    person_id: Uuid,
    performed_by: Uuid,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let eksisterende: Option<Option<Uuid>> = sqlx::query_scalar(
        "select person_id from employee where id = $1 and company_id = $2 for update",
    )
    .bind(employee_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(eksisterende) = eksisterende else {
        bail!("ukjent ansatt");
    };
    if let Some(p) = eksisterende {
        ensure!(
            p == person_id,
            "den ansatte er alt koblet til en annen portalbruker — koble fra først"
        );
        // Idempotent: linking to the person already linked is a no-op,
        // and writes no audit row pretending something changed.
        return Ok(());
    }
    require_linkable_person(&mut tx, person_id).await?;
    let res = sqlx::query("update employee set person_id = $3 where id = $1 and company_id = $2")
        .bind(employee_id)
        .bind(company_id)
        .bind(person_id)
        .execute(&mut *tx)
        .await;
    if let Err(e) = &res {
        if let Some(db) = e.as_database_error() {
            if db.code().as_deref() == Some("23505") {
                bail!("portalbrukeren er alt koblet til en annen ansatt i selskapet");
            }
        }
    }
    res?;
    log_link(
        &mut tx,
        company_id,
        employee_id,
        person_id,
        "koblet",
        "admin",
        Some(performed_by),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Removes the link. The employee record stands; only who-may-log-in-as
/// them is cleared. Audited like the link itself.
pub async fn unlink_employee_person(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    performed_by: Uuid,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let eksisterende: Option<Option<Uuid>> = sqlx::query_scalar(
        "select person_id from employee where id = $1 and company_id = $2 for update",
    )
    .bind(employee_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(Some(person_id)) = eksisterende else {
        bail!("den ansatte er ikke koblet til noen portalbruker");
    };
    sqlx::query("update employee set person_id = null where id = $1 and company_id = $2")
        .bind(employee_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    log_link(
        &mut tx,
        company_id,
        employee_id,
        person_id,
        "frakoblet",
        "admin",
        Some(performed_by),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn log_link(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    employee_id: Uuid,
    person_id: Uuid,
    change: &str,
    source: &str,
    performed_by: Option<Uuid>,
) -> Result<()> {
    sqlx::query(
        "insert into employee_link_change
             (company_id, employee_id, person_id, endring, kilde, utfort_av)
         values ($1,$2,$3,$4,$5,$6)",
    )
    .bind(company_id)
    .bind(employee_id)
    .bind(person_id)
    .bind(change)
    .bind(source)
    .bind(performed_by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Koblingsendring {
    pub change: String,
    pub source: String,
    pub person_name: String,
    pub performed_by: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// The trail of who linked whom — the question that matters when a
/// payslip was readable by the wrong person.
pub async fn employee_link_history(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
) -> Result<Vec<Koblingsendring>> {
    let rows = sqlx::query(
        "select c.endring, c.kilde, c.created_at,
                coalesce(p.name, p.oidc_sub) as person_navn,
                coalesce(u.name, u.oidc_sub) as utfort_av
         from employee_link_change c
         join person p on p.id = c.person_id
         left join person u on u.id = c.utfort_av
         where c.company_id = $1 and c.employee_id = $2
         order by c.created_at desc",
    )
    .bind(company_id)
    .bind(employee_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Koblingsendring {
            change: r.get("endring"),
            source: r.get("kilde"),
            person_name: r.get("person_navn"),
            performed_by: r.get("utfort_av"),
            created_at: r.get("created_at"),
        })
        .collect())
}

/// One stored payroll run made ready for the a-melding (docs/lonn.md).
///
/// `hindrances` are what stops the melding from being delivered, in
/// words a payroll person can act on — ALL of them at once, not the
/// first one the renderer trips over. `melding` is built regardless, so
/// the caller can still render and show the renderer's own verdict once
/// the list is empty.
pub struct AmeldingDraft {
    pub melding: regnmed_core::amelding::Melding,
    pub hindrances: Vec<String>,
}

/// Builds the a-melding for a stored run. The fødselsnummer is read HERE
/// and nowhere else in the payroll module, as for RF-1086.
pub async fn amelding_for_run(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    delivered_at: chrono::DateTime<chrono::Utc>,
) -> Result<AmeldingDraft> {
    use regnmed_core::amelding::{Income, IncomeKind, Melding, Recipient};

    let run = sqlx::query(
        "select utbetalt_dato, sone, aga_ore,
                exists (select 1 from payroll_reversal v where v.run_id = r.id) as reversed
           from payroll_run r where id = $1 and company_id = $2",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("ukjent lønnskjøring")?;
    let paid_date: NaiveDate = run.get("utbetalt_dato");
    let zone_slug: String = run.get("sone");
    let zone = Zone::from_slug(&zone_slug)
        .with_context(|| format!("ukjent arbeidsgiveravgiftssone «{zone_slug}»"))?;

    let mut hindrances = Vec::new();
    // A reversed run has no pay left to report, only what it sent to take
    // back.
    let reversed: bool = run.get("reversed");
    if reversed {
        hindrances.extend(
            crate::amelding_submission::reversed_run_hindrance(pool, company_id, run_id).await?,
        );
    }
    let rate_bp =
        regnmed_core::rates::value_on(&rates(pool).await?, &zone.rate_domain(), paid_date)
            .unwrap_or_else(|| {
                hindrances.push(format!(
                    "arbeidsgiveravgiftssatsen for sone {zone_slug} på {paid_date} finnes ikke i \
 \
                     satsregisteret"
                ));
                0
            });

    let employees = list_ansatte(pool, company_id).await?;
    let nins = employee_nins(pool, company_id).await?;
    let lines = sqlx::query(
        "select employee_id, brutto_ore, feriepenger_ore, forskuddstrekk_ore, pay_kind
 \
         from payroll_line where run_id = $1 and not $2",
    )
    .bind(run_id)
    .bind(reversed)
    .fetch_all(pool)
    .await?;

    let garnishments = run_garnishments(pool, run_id).await?;
    let mut recipients = Vec::new();
    let mut business_units = std::collections::BTreeSet::new();
    for line in &lines {
        let employee_id: Uuid = line.get("employee_id");
        let employee = employees
            .iter()
            .find(|e| e.id == employee_id)
            .context("lønnslinjen peker på en ansatt som ikke finnes")?;
        let missing = employee.amelding_missing();
        if !missing.is_empty() {
            hindrances.push(format!(
                "{}: arbeidsforholdet mangler {}",
                employee.name,
                missing.join(", ")
            ));
        }
        business_units.extend(employee.details.business_unit_orgnumber.clone());

        let gross: i64 = line.get("brutto_ore");
        let mut income = Vec::new();
        if gross != 0 {
            match line.get::<Option<String>, _>("pay_kind").as_deref() {
                Some("fixed") => income.push(Income {
                    kind: IncomeKind::FixedSalary,
                    amount_ore: gross,
                }),
                Some(_) => income.push(Income {
                    kind: IncomeKind::HourlyWage,
                    amount_ore: gross,
                }),
                // Not stored (a run from before migration 0073, or one
                // that could not tell): never guessed now.
                None => hindrances.push(format!(
                    "{}: det ble ikke lagret om lønnen i denne kjøringen var fastlønn eller \
 \
                     timelønn, og regnmed gjetter det ikke i ettertid",
                    employee.name
                )),
            }
        }
        let holiday_pay: i64 = line.get("feriepenger_ore");
        if holiday_pay != 0 {
            income.push(Income {
                kind: IncomeKind::HolidayPay,
                amount_ore: holiday_pay,
            });
        }
        income.extend(mileage_income(pool, run_id, employee, &mut hindrances).await?);
        income.extend(travel_income(pool, run_id, employee.id).await?);
        recipients.push(Recipient {
            name: employee.name.clone(),
            nin: nins.get(&employee_id).cloned().unwrap_or_default(),
            employment: employee.employment(),
            income,
            withholding_ore: line.get("forskuddstrekk_ore"),
            garnishments: garnishments
                .iter()
                .filter(|g| g.employee_id == employee_id)
                .map(|g| regnmed_core::amelding::Garnishment {
                    kind: g.kind,
                    amount_ore: g.withheld_ore,
                })
                .collect(),
        });
    }

    let month_start = paid_date.with_day(1).context("ugyldig dato")?;
    // Of two runs paid in one month, only one carries the refund from Nav and
    // the pension premium. The provider is named in both.
    let refund = {
        let mut conn = pool.acquire().await?;
        crate::nav_refund_contribution::booked(&mut conn, company_id, month_start)
            .await?
            .filter(|r| r.run_id == Some(run_id))
    };
    let replaces_message_id = crate::amelding_submission::standing(
        &mut *pool.acquire().await?,
        company_id,
        crate::amelding_submission::Source::Run(run_id),
    )
    .await?;
    if reversed {
        // Everyone in it may have left: it is still their virksomhet.
        business_units.extend(
            sqlx::query_scalar::<_, String>(
                "select distinct e.business_unit_orgnumber
                   from payroll_line l join employee e on e.id = l.employee_id
                  where l.run_id = $1 and e.business_unit_orgnumber is not null",
            )
            .bind(run_id)
            .fetch_all(pool)
            .await?,
        );
    }
    let paid: std::collections::HashSet<Uuid> =
        lines.iter().map(|l| l.get("employee_id")).collect();
    add_unpaid_employments(
        pool,
        company_id,
        &employees,
        &nins,
        &paid,
        month_start,
        "uten lønn i kjøringen",
        &mut recipients,
        &mut business_units,
        &mut hindrances,
    )
    .await?;
    one_business_unit(&business_units, &mut hindrances);

    Ok(AmeldingDraft {
        melding: Melding {
            // Both are set again by the submission before anything is sent; a
            // file uploaded by hand needs the one it replaces.
            message_id: run_id.to_string(),
            replaces_message_id,
            delivered_at,
            source_system: "regnmed".into(),
            orgnumber: company_orgnumber(pool, company_id).await?,
            business_orgnumber: business_units.into_iter().next(),
            month: month_start,
            payment_date: (!reversed).then_some(paid_date),
            zone,
            employer_contribution_rate_bp: rate_bp,
            employer_contribution_ore: if reversed {
                0
            } else {
                run.get::<i64, _>("aga_ore")
            } + refund.as_ref().map_or(0, |r| r.contribution_ore),
            refund_deduction_ore: refund.as_ref().map_or(0, |r| r.deduction_ore),
            pension_premium_ore: refund.as_ref().map_or(0, |r| r.pension_ore),
            pension_providers: crate::pension::providers(pool, company_id, month_start).await?,
            recipients,
        },
        hindrances,
    })
}

/// The kjøregodtgjørelse a run paid one employee, as a-melding inntekter:
/// per code, the amount and the kilometres it was paid for.
async fn mileage_income(
    pool: &PgPool,
    run_id: Uuid,
    employee: &Employee,
    hindrances: &mut Vec<String>,
) -> Result<Vec<regnmed_core::amelding::Income>> {
    use regnmed_core::amelding::{Income, IncomeKind};
    let rows = sqlx::query(
        "select car, km, passenger_km, vehicle_tax_free_ore, passenger_tax_free_ore, taxable_ore
         from payroll_expense where run_id = $1 and employee_id = $2",
    )
    .bind(run_id)
    .bind(employee.id)
    .fetch_all(pool)
    .await?;
    // (amount, km) per code.
    let (mut car, mut car_taxable, mut passenger, mut other) = ((0, 0), (0, 0), (0, 0), (0, 0));
    for r in &rows {
        let km: i64 = r.get("km");
        let tax_free: i64 = r.get("vehicle_tax_free_ore");
        let taxable: i64 = r.get("taxable_ore");
        if r.get::<bool, _>("car") {
            car.0 += tax_free;
            car.1 += km;
            if taxable > 0 {
                car_taxable.0 += taxable;
                car_taxable.1 += km;
            }
        } else {
            other.0 += tax_free;
            other.1 += km;
            if taxable > 0 {
                // Combination 153 is for a car only; the 2026 rates for the
                // other vehicles have no excess, so this needs a rate the
                // register does not hold today.
                hindrances.push(format!(
                    "{}: trekkpliktig kjøregodtgjørelse for andre fremkomstmidler enn bil har \
                     ingen inntektskombinasjon regnmed kjenner — meld den særskilt",
                    employee.name
                ));
            }
        }
        let passenger_tax_free: i64 = r.get("passenger_tax_free_ore");
        if passenger_tax_free > 0 {
            passenger.0 += passenger_tax_free;
            passenger.1 += r.get::<i64, _>("passenger_km");
        }
    }
    Ok([
        (
            car,
            IncomeKind::MileageCar {
                km: car.1,
                taxable: false,
            },
        ),
        (
            car_taxable,
            IncomeKind::MileageCar {
                km: car_taxable.1,
                taxable: true,
            },
        ),
        (passenger, IncomeKind::MileagePassenger { km: passenger.1 }),
        (other, IncomeKind::MileageOtherVehicle { km: other.1 }),
    ]
    .into_iter()
    .filter(|((amount, _), _)| *amount > 0)
    .map(|((amount_ore, _), kind)| Income { kind, amount_ore })
    .collect())
}

/// The diett a run paid one employee, as a-melding inntekter: per
/// description, the amount and the døgn.
async fn travel_income(
    pool: &PgPool,
    run_id: Uuid,
    employee_id: Uuid,
) -> Result<Vec<regnmed_core::amelding::Income>> {
    use regnmed_core::amelding::{Income, IncomeKind};
    use regnmed_core::travel::Report;
    let rows = sqlx::query(
        "select report, sum(amount_ore)::bigint as amount, sum(days)::bigint as days
         from payroll_travel where run_id = $1 and employee_id = $2
         group by report order by report",
    )
    .bind(run_id)
    .bind(employee_id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            let slug: String = r.get("report");
            let report =
                Report::from_slug(&slug).with_context(|| format!("unknown report {slug}"))?;
            Ok(Income {
                kind: IncomeKind::Travel {
                    report,
                    days: r.get("days"),
                },
                amount_ore: r.get("amount"),
            })
        })
        .collect()
}

/// The a-melding for a month WITHOUT a payroll run (docs/lonn.md, F108):
/// every arbeidsforhold employed in the month, with no inntekt, no trekk
/// and no avgift. A month that has a run is reported from the run, which
/// already carries the unpaid employments, so it is refused here.
pub async fn amelding_for_month(
    pool: &PgPool,
    company_id: Uuid,
    month: NaiveDate,
    delivered_at: chrono::DateTime<chrono::Utc>,
) -> Result<AmeldingDraft> {
    use regnmed_core::amelding::Melding;

    let month_start = month.with_day(1).context("ugyldig dato")?;
    let month_end = month_start
        .checked_add_months(chrono::Months::new(1))
        .and_then(|d| d.pred_opt())
        .context("ugyldig måned")?;
    let run: Option<NaiveDate> = sqlx::query_scalar(
        "select utbetalt_dato from active_payroll_run
         where company_id = $1 and utbetalt_dato between $2 and $3
         order by utbetalt_dato limit 1",
    )
    .bind(company_id)
    .bind(month_start)
    .bind(month_end)
    .fetch_optional(pool)
    .await?;
    if let Some(paid) = run {
        bail!(
            "lønnskjøringen utbetalt {paid} rapporterer allerede {:02}/{} — send a-meldingen fra \
             den, den tar med arbeidsforholdene uten lønn",
            month_start.month(),
            month_start.year()
        );
    }

    let employees = list_ansatte(pool, company_id).await?;
    let nins = employee_nins(pool, company_id).await?;
    let mut recipients = Vec::new();
    let mut business_units = std::collections::BTreeSet::new();
    let mut hindrances = Vec::new();
    add_unpaid_employments(
        pool,
        company_id,
        &employees,
        &nins,
        &std::collections::HashSet::new(),
        month_start,
        "uten lønnskjøring i måneden",
        &mut recipients,
        &mut business_units,
        &mut hindrances,
    )
    .await?;
    let (refund, deduction, standing) = {
        let mut conn = pool.acquire().await?;
        (
            crate::nav_refund_contribution::booked(&mut conn, company_id, month_start).await?,
            crate::nav_refund_contribution::deduction(&mut conn, company_id, month_start).await?,
            crate::amelding_submission::standing(
                &mut conn,
                company_id,
                crate::amelding_submission::Source::Month(month_start),
            )
            .await?,
        )
    };
    if refund.as_ref().map_or(0, |r| r.deduction_ore) != deduction {
        let ran_before: bool = sqlx::query_scalar(
            "select exists (select 1 from active_payroll_run
                             where company_id = $1 and utbetalt_dato < $2)",
        )
        .bind(company_id)
        .bind(month_start)
        .fetch_one(pool)
        .await?;
        hindrances.push(format!(
            "Nav refunderte lønn for {} kr i måneden, men {}",
            kroner(deduction),
            if ran_before {
                "fradraget i arbeidsgiveravgiften er ikke bokført — trykk «Hent fra Nav nå» under \
                 Inntektsmelding, så får du vite hva som mangler"
            } else {
                "regnmed har ingen lønnskjøring fra før den, så sonen for arbeidsgiveravgiften er \
                 ikke kjent og fradraget er ikke bokført — lever a-meldingen for måneden fra \
                 lønnssystemet lønnen ble kjørt i"
            }
        ));
    } else if recipients.is_empty()
        && refund
            .as_ref()
            .is_some_and(|r| r.deduction_ore != 0 || r.pension_ore != 0 || standing.is_some())
    {
        // Everyone has left, and this is all there is to report: from
        // the virksomhet the last run paid, which is also where the zone is
        // from. Back at zero, it takes back what Skatteetaten already holds.
        business_units.extend(
            sqlx::query_scalar::<_, String>(
                "select distinct e.business_unit_orgnumber
                   from payroll_line l join employee e on e.id = l.employee_id
                  where e.business_unit_orgnumber is not null
                    and l.run_id = (select id from active_payroll_run
                                     where company_id = $1 and utbetalt_dato < $2
                                     order by utbetalt_dato desc, created_at desc limit 1)",
            )
            .bind(company_id)
            .bind(month_start)
            .fetch_all(pool)
            .await?,
        );
    } else if recipients.is_empty() {
        hindrances.push(format!(
            "ingen arbeidsforhold å rapportere for {:02}/{} — uten ansatte og uten utbetalinger \
             skal det ikke leveres a-melding",
            month_start.month(),
            month_start.year()
        ));
    }
    one_business_unit(&business_units, &mut hindrances);

    Ok(AmeldingDraft {
        melding: Melding {
            // Both are set again by the submission before anything is sent.
            message_id: Uuid::new_v4().to_string(),
            replaces_message_id: standing,
            delivered_at,
            source_system: "regnmed".into(),
            orgnumber: company_orgnumber(pool, company_id).await?,
            business_orgnumber: business_units.into_iter().next(),
            month: month_start,
            payment_date: None,
            // Rendered only with a refund from Nav or a pension premium: a
            // melding without inntekt has no avgiftsgrunnlag of its own.
            zone: refund.as_ref().map_or(Zone::I, |r| r.zone),
            employer_contribution_rate_bp: refund.as_ref().map_or(0, |r| r.rate_bp),
            employer_contribution_ore: refund.as_ref().map_or(0, |r| r.contribution_ore),
            refund_deduction_ore: refund.as_ref().map_or(0, |r| r.deduction_ore),
            pension_premium_ore: refund.as_ref().map_or(0, |r| r.pension_ore),
            pension_providers: crate::pension::providers(pool, company_id, month_start).await?,
            recipients,
        },
        hindrances,
    })
}

async fn employee_nins(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<std::collections::HashMap<Uuid, String>> {
    Ok(
        sqlx::query("select id, fodselsnummer from employee where company_id = $1")
            .bind(company_id)
            .fetch_all(pool)
            .await?
            .iter()
            .map(|r| (r.get("id"), r.get("fodselsnummer")))
            .collect(),
    )
}

// shortcut: one virksomhet per melding, as the renderer takes it; group
// per virksomhet (and split the avgift) when a customer has employees on
// two underenheter.
fn one_business_unit(
    business_units: &std::collections::BTreeSet<String>,
    hindrances: &mut Vec<String>,
) {
    if business_units.len() > 1 {
        hindrances.push(format!(
            "de ansatte står på ulike virksomheter ({}) — regnmed lager foreløpig bare \
 \
             a-melding for én virksomhet om gangen",
            business_units
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
}

/// F108: an active arbeidsforhold is reported every month until the month
/// its end date is reported, paid or not -- so everyone employed in the
/// kalendermåned who is not in `paid` goes in with the arbeidsforhold
/// alone (the XSD allows an inntektsmottaker without inntekt). So does an
/// end date entered late: the employee left before this month, but last
/// month's delivered melding still had them open, so this one must report
/// them -- with the sluttdato -- or Skatteetaten flags last month.
#[allow(clippy::too_many_arguments)]
async fn add_unpaid_employments(
    pool: &PgPool,
    company_id: Uuid,
    employees: &[Employee],
    nins: &std::collections::HashMap<Uuid, String>,
    paid: &std::collections::HashSet<Uuid>,
    month_start: NaiveDate,
    why_unpaid: &str,
    recipients: &mut Vec<regnmed_core::amelding::Recipient>,
    business_units: &mut std::collections::BTreeSet<String>,
    hindrances: &mut Vec<String>,
) -> Result<()> {
    let month_end = month_start
        .checked_add_months(chrono::Months::new(1))
        .and_then(|d| d.pred_opt())
        .context("ugyldig måned")?;
    let last_month = month_start
        .checked_sub_months(chrono::Months::new(1))
        .context("ugyldig måned")?
        .format("%Y-%m")
        .to_string();
    let open_last_month =
        crate::amelding_submission::open_after(pool, company_id, &last_month).await?;
    for e in employees {
        let ended_late = e.employed_to.is_some_and(|t| t < month_start)
            && open_last_month.contains(&e.id.to_string());
        if paid.contains(&e.id) || !(e.employed_in(month_end, month_start) || ended_late) {
            continue;
        }
        let missing = e.amelding_missing();
        if !missing.is_empty() {
            hindrances.push(format!(
                "{}: arbeidsforholdet mangler {} (ansatt i {:02}/{}, {why_unpaid}, men \
 \
                 arbeidsforholdet skal rapporteres hver måned — F108)",
                e.name,
                missing.join(", "),
                month_start.month(),
                month_start.year()
            ));
        }
        business_units.extend(e.details.business_unit_orgnumber.clone());
        recipients.push(regnmed_core::amelding::Recipient {
            name: e.name.clone(),
            nin: nins.get(&e.id).cloned().unwrap_or_default(),
            employment: e.employment(),
            income: Vec::new(),
            withholding_ore: 0,
            garnishments: Vec::new(),
        });
    }
    Ok(())
}

/// What a stored run withheld per employee and order (migrations 0110,
/// 0111).
pub struct RunGarnishment {
    pub employee_id: Uuid,
    /// The registration, for a hand entry.
    pub garnishment_id: Option<Uuid>,
    /// The trekkid, for a fetched order.
    pub external_id: Option<String>,
    /// The registration's version, or the trekkversjon.
    pub version: i32,
    pub kind: regnmed_core::garnishment::Kind,
    pub wanted_ore: i64,
    pub withheld_ore: i64,
    pub kid: Option<String>,
}

pub async fn run_garnishments(pool: &PgPool, run_id: Uuid) -> Result<Vec<RunGarnishment>> {
    let rows = sqlx::query(
        "select g.employee_id, g.garnishment_id, f.external_id, g.version, g.kind, g.wanted_ore,
                g.withheld_ore, g.kid
         from payroll_garnishment g left join garnishment_fetched f on f.id = g.fetched_id
         where g.run_id = $1 order by g.id",
    )
    .bind(run_id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            let kind: String = r.get("kind");
            Ok(RunGarnishment {
                employee_id: r.get("employee_id"),
                garnishment_id: r.get("garnishment_id"),
                external_id: r.get("external_id"),
                version: r.get("version"),
                kind: regnmed_core::garnishment::Kind::from_slug(&kind)
                    .context("unknown garnishment kind")?,
                wanted_ore: r.get("wanted_ore"),
                withheld_ore: r.get("withheld_ore"),
                kid: r.get("kid"),
            })
        })
        .collect()
}

/// Trekkpliktig pay (ordinary + feriepenger) this employer has already
/// paid the employee in `year`, by payment date -- what a frikort's
/// beløpsgrense is counted against.
async fn paid_this_year(
    pool: &PgPool,
    company_id: Uuid,
    employee_id: Uuid,
    year: i32,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "select coalesce(sum(l.brutto_ore + l.feriepenger_ore + l.taxable_allowance_ore), 0)::bigint
           from payroll_line l join active_payroll_run r on r.id = l.run_id
          where r.company_id = $1 and l.employee_id = $2
            and extract(year from r.utbetalt_dato) = $3",
    )
    .bind(company_id)
    .bind(employee_id)
    .bind(year)
    .fetch_one(pool)
    .await?)
}
