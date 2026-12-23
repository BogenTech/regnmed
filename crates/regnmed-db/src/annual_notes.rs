//! The notes to the annual accounts (docs/aarsregnskap.md): the books read
//! for `regnmed_core::annual_notes`, and the draft the person keeps.

use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use regnmed_core::annual_notes::{AssetYear, Books, Note, Optional, OwnShares, suggest};
use sqlx::types::Json;
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub struct Saved {
    pub notes: Vec<Note>,
    pub saved_by: String,
    pub saved_at: DateTime<Utc>,
    /// Suggestions that have changed since: the figures moved.
    pub outdated: Vec<String>,
}

pub struct Notes {
    pub suggested: Vec<Note>,
    pub optional: Vec<Optional>,
    pub saved: Option<Saved>,
}

/// Stored as `["title", "text"]`, since the core has no serde.
type Pair = (String, String);

fn stored(notes: &[Note]) -> Json<Vec<Pair>> {
    Json(
        notes
            .iter()
            .map(|n| (n.title.clone(), n.text.clone()))
            .collect(),
    )
}

fn restored(rows: Json<Vec<Pair>>) -> Vec<Note> {
    rows.0
        .into_iter()
        .map(|(title, text)| Note { title, text })
        .collect()
}

async fn books(pool: &PgPool, company_id: Uuid, year: i32) -> Result<Books> {
    let (start, end) = regnmed_core::fiscal_year::period(year).context("invalid year")?;
    let (last_start, last_end) =
        regnmed_core::fiscal_year::period(year - 1).context("invalid year")?;
    let lines = async |from, to| crate::balance_lines(pool, company_id, from, to, None, None).await;

    let had_employees: bool = sqlx::query_scalar(
        "select exists (select 1 from employee where company_id = $1
           and ansatt_fra <= $3 and (ansatt_til is null or ansatt_til >= $2))",
    )
    .bind(company_id)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await?;

    let assets = sqlx::query(
        "select a.balansekonto, a.anskaffelsesdato, a.avhendet_dato, a.kostpris_ore,
                a.levetid_maneder,
                coalesce(sum(d.amount_ore) filter (where d.period <= $3), 0)::bigint as total,
                coalesce(sum(d.amount_ore) filter (where d.period between $2 and $3), 0)::bigint
                    as this_year
         from asset a
         left join asset_depreciation d on d.asset_id = a.id and d.voucher_id is not null
         where a.company_id = $1
         group by a.id order by a.anskaffelsesdato, a.id",
    )
    .bind(company_id)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| AssetYear {
        balance_account: r.get("balansekonto"),
        acquired: r.get("anskaffelsesdato"),
        disposed: r.get::<Option<NaiveDate>, _>("avhendet_dato"),
        cost_ore: r.get("kostpris_ore"),
        lifetime_months: r.get("levetid_maneder"),
        depreciated_ore: r.get("total"),
        depreciated_this_year_ore: r.get("this_year"),
    })
    .collect();

    let orgnumber = crate::payroll::company_orgnumber(pool, company_id).await?;
    let register = crate::share_register::aksjeeierbok(pool, company_id, end).await?;
    let mut own_shares = OwnShares::default();
    for own in register
        .iter()
        .filter(|s| s.orgnumber.as_deref() == Some(orgnumber.as_str()))
    {
        for e in crate::share_register::hendelser_for(pool, own.id).await? {
            let in_year = e.date >= start && e.date <= end;
            match (in_year, e.type_.is_acquisition()) {
                (true, true) => {
                    own_shares.acquired += e.quantity;
                    own_shares.acquired_for_ore += e.consideration_ore.unwrap_or(0);
                }
                (true, false) => {
                    own_shares.disposed += e.quantity;
                    own_shares.disposed_for_ore += e.consideration_ore.unwrap_or(0);
                }
                (false, _) if e.date < start => own_shares.opening += e.delta(),
                _ => {}
            }
        }
    }

    Ok(Books {
        year,
        income: lines(Some(start), end).await?,
        income_last_year: lines(Some(last_start), last_end).await?,
        balance: lines(None, end).await?,
        balance_last_year: lines(None, last_end).await?,
        had_employees,
        assets,
        shareholders: register
            .into_iter()
            .map(|s| (s.name, s.share_count))
            .collect(),
        own_shares,
    })
}

pub async fn load(pool: &PgPool, company_id: Uuid, year: i32) -> Result<Notes> {
    let (suggested, optional) = suggest(&books(pool, company_id, year).await?);
    let saved = sqlx::query(
        "select notes, basis, saved_by, saved_at from annual_accounts_notes
         where company_id = $1 and year = $2",
    )
    .bind(company_id)
    .bind(year)
    .fetch_optional(pool)
    .await?
    .map(|r| {
        let basis = restored(r.get("basis"));
        Saved {
            notes: restored(r.get("notes")),
            saved_by: r.get("saved_by"),
            saved_at: r.get("saved_at"),
            // Both ways: a note the books no longer call for counts too.
            outdated: suggested
                .iter()
                .filter(|n| !basis.contains(n))
                .chain(
                    basis
                        .iter()
                        .filter(|n| !suggested.iter().any(|s| s.title == n.title)),
                )
                .map(|n| n.title.clone())
                .collect(),
        }
    });
    Ok(Notes {
        suggested,
        optional,
        saved,
    })
}

/// Keeps the person's notes. `shown` is the suggestion they had in front of
/// them, not today's: books that moved while they wrote must still show.
pub async fn save(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    notes: &[Note],
    shown: &[Note],
    saved_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into annual_accounts_notes (company_id, year, notes, basis, saved_by)
         values ($1, $2, $3, $4, $5)
         on conflict (company_id, year) do update
           set notes = excluded.notes, basis = excluded.basis,
               saved_by = excluded.saved_by, saved_at = now()",
    )
    .bind(company_id)
    .bind(year)
    .bind(stored(notes))
    .bind(stored(shown))
    .bind(saved_by)
    .execute(pool)
    .await?;
    Ok(())
}
