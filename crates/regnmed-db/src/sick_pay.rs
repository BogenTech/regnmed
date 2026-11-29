//! What the inntektsmelding to Nav reads from payroll
//! (docs/inntektsmelding.md, #184). Reads only: nothing about an absence
//! is stored until forespørsler are fetched from Nav.

use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use regnmed_core::sick_pay::{Employment, PaidMonth, reference_months};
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
           from payroll_line l join payroll_run r on r.id = l.run_id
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
