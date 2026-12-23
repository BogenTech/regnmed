//! Årsavslutning (#84, docs/arsavslutning.md): resultatdisponering og
//! skattekostnad, as an ordinary voucher.
//!
//! The disposition account is 8800, and that is Skatteetatens choice
//! rather than ours — its næringsspesifikasjon code list gives 8800 its
//! own grouping category, separate from every income-statement line
//! (`regnmed_core::statements::ALLOCATION_ACCOUNT`).
//!
//! Ordering: the closing SETS the period lock rather than requiring it,
//! because the voucher is dated 31.12 and the database trigger from
//! migration 0011 refuses postings into a locked period regardless of
//! what the application thinks. Same protection, opposite order — see
//! the migration for the full reasoning.

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use regnmed_core::Ore;
use regnmed_core::statements::{BalanceLine, Dividends, is_allocation};
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// Konti the closing uses. Named here rather than guessed per call:
/// 8300/2500 is the ordinary betalbar-skatt pair, 8800/2050 the
/// disposition, 2800 the proposed dividend.
pub const TAX_EXPENSE_ACCOUNT: &str = "8300";
pub const TAX_PAYABLE_ACCOUNT: &str = "2500";
pub const RETAINED_EARNINGS_ACCOUNT: &str = "2050";

#[derive(Debug)]
pub struct Arsavslutning {
    pub year: i32,
    pub voucher: (i32, i64),
    pub result_before_tax_ore: i64,
    pub tax_expense_ore: i64,
    /// The whole result after tax, the proposed dividend included.
    pub allocated_ore: i64,
    pub proposed_dividend_ore: i64,
    pub created_by: String,
}

/// The fiscal year's span — the calendar-year assumption lives in ONE
/// place (`regnmed_core::fiscal_year`, docs/regelverk.md), and this goes
/// through that seam like the posting and the SAF-T export do.
fn period(year: i32) -> Result<(NaiveDate, NaiveDate)> {
    regnmed_core::fiscal_year::period(year).with_context(|| format!("ugyldig år {year}"))
}

/// The year's result before tax, from the ledger — presentation sign,
/// positive = overskudd. Read here rather than taken from the caller:
/// the number that gets disponert must be the ledger's own.
pub async fn result_for_the_year(pool: &PgPool, company_id: Uuid, year: i32) -> Result<i64> {
    let (from, to) = period(year)?;
    let lines = crate::balance_lines(pool, company_id, Some(from), to, None, None).await?;
    Ok(regnmed_core::statements::result(&lines).annual_result_ore)
}

/// What a closing posts, or would post.
#[derive(Debug)]
pub struct Closing {
    pub closing: Arsavslutning,
    /// (account, amount, text) — the voucher's lines.
    pub lines: Vec<(String, i64, String)>,
    /// The lock that was in place past 31.12 and was put back after the
    /// voucher, when the closing had to reopen the year to post it.
    pub relocked_through: Option<NaiveDate>,
    /// Worth a look, not blocking (Norwegian, shown).
    pub warnings: Vec<String>,
}

/// Closes a year: accrues the tax, transfers the result to equity, and
/// locks the year — one voucher, one transaction.
///
/// `skattekostnad_ore` is the CALLER'S number, not a percentage of the
/// accounting profit. Taxable income is not accounting income
/// (permanent and temporary differences; `balance_report` already
/// computes the latter for anleggsmidler), so deriving it here would be
/// inventing a tax return. Zero is a legitimate answer and must be
/// stated, never assumed.
///
/// `proposed_dividend_ore` is what the board proposes for the year. It is
/// debt at 31.12 though the general meeting adopts it later (NRS 8
/// § 5.3.1), and may not exceed the free equity (asl. § 8-1).
///
/// The closing is done in spring, when the first months of the new year
/// are usually locked already for VAT. The voucher is dated 31.12, so it
/// then has to go into a locked period: with `allow_reopen` (admin) the
/// lock is moved back to 30.12, the voucher posted, and the lock put
/// back — three rows in the insert-only history, one transaction, so no
/// other posting ever sees the year open.
///
/// `preview` posts and rolls back, so the voucher numbering keeps no gap.
/// `expected_result_ore` is the result the person saw in the preview; a
/// ledger that has moved since is refused rather than closed on a number
/// nobody looked at.
#[allow(clippy::too_many_arguments)]
pub async fn close_year(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    tax_expense_ore: i64,
    proposed_dividend_ore: i64,
    created_by: &str,
    allow_reopen: bool,
    preview: bool,
    expected_result_ore: Option<i64>,
) -> Result<Closing> {
    ensure!(
        tax_expense_ore >= 0,
        "Skattekostnaden kan ikke være negativ. En skattefordel er utsatt skatt, som ikke er bygget ennå."
    );
    ensure!(
        proposed_dividend_ore >= 0,
        "Foreslått utbytte kan ikke være negativt."
    );
    let (start_of_year, end_of_year) = period(year)?;

    let mut tx = pool.begin().await?;
    // The owner of an ENK is taxed, not the business: tax paid from its
    // account is a private withdrawal (#97).
    let enk = crate::is_sole_proprietor(&mut *tx, company_id).await?;
    ensure!(
        proposed_dividend_ore == 0 || !enk,
        "Et enkeltpersonforetak deler ikke ut utbytte. Det innehaveren tar ut, er et privatuttak."
    );
    ensure!(
        tax_expense_ore == 0 || !enk,
        "Et enkeltpersonforetak har ingen egen skattekostnad. Skatten er innehaverens; \
         betales den fra foretakets konto, er det et privatuttak. Oppgi 0."
    );
    crate::period::lock_period_changes(&mut tx, company_id).await?;

    let today: NaiveDate = sqlx::query_scalar("select current_date")
        .fetch_one(&mut *tx)
        .await?;
    ensure!(
        end_of_year < today,
        "{year} er ikke over ennå. Året kan avsluttes fra 1. januar {}.",
        year + 1
    );

    let alt_avsluttet: Option<i32> =
        sqlx::query_scalar("select ar from arsavslutning where company_id = $1 and ar = $2")
            .bind(company_id)
            .bind(year)
            .fetch_optional(&mut *tx)
            .await?;
    ensure!(
        alt_avsluttet.is_none(),
        "{year} er allerede avsluttet. En korreksjon er et reverserende bilag, ikke en ny avslutning."
    );

    // A lock on or past 31.12 would refuse our own voucher. Moving it
    // back is a reopening, so it takes the same right as any reopening.
    let las: Option<NaiveDate> = sqlx::query_scalar("select current_period_lock($1)")
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await?;
    let relock = las.filter(|l| *l >= end_of_year);
    if let Some(l) = relock {
        ensure!(
            allow_reopen,
            "Perioden er låst til og med {}, så bilaget for {year} (datert {}) må føres i en låst \
             periode. Bare en administrator kan avslutte året: låsen flyttes tilbake mens bilaget \
             føres og settes på plass igjen, og begge deler logges.",
            crate::period::display_date(l),
            crate::period::display_date(end_of_year)
        );
    }

    let income = crate::balance_lines(
        pool,
        company_id,
        Some(start_of_year),
        end_of_year,
        None,
        None,
    )
    .await?;
    // Imported books, or a manual voucher, may have allocated it already;
    // a second allocation would take the result out twice.
    if let Some(l) = income
        .iter()
        .find(|l| is_allocation(&l.number) && l.balance_ore != 0)
    {
        anyhow::bail!(
            "Resultatet for {year} er alt disponert i hovedboken (konto {} {}). Året skal ikke \
             avsluttes på nytt; lås det under Periodelås.",
            l.number,
            l.name
        );
    }
    let result_before_tax_ore = regnmed_core::statements::result(&income).annual_result_ore;
    if let Some(expected) = expected_result_ore {
        ensure!(
            expected == result_before_tax_ore,
            "Resultatet for {year} har endret seg siden du så over avslutningen. Se over den på nytt."
        );
    }
    let allocated_ore = result_before_tax_ore - tax_expense_ore;
    if proposed_dividend_ore > 0 {
        let balance = crate::balance_lines(pool, company_id, None, end_of_year, None, None).await?;
        let free_ore = free_equity_ore(&balance) - tax_expense_ore;
        ensure!(
            proposed_dividend_ore <= free_ore,
            "Foreslått utbytte er {} kr, men selskapet har bare {} kr i fri egenkapital per 31.12.{year} \
             etter skatt (asl. § 8-1).",
            proposed_dividend_ore / 100,
            free_ore.max(0) / 100
        );
    }
    // NRS 8 § 5.3.3: decided after 31.12 but before the general meeting
    // that adopts this year's accounts, it is debt in THIS year.
    let decided_since: Vec<NaiveDate> = sqlx::query_scalar(
        "select besluttet_dato from dividend
         where company_id = $1 and kind <> 'ordinary' and besluttet_dato > $2
         order by besluttet_dato",
    )
    .bind(company_id)
    .bind(end_of_year)
    .fetch_all(&mut *tx)
    .await?;
    let warnings = decided_since
        .iter()
        .map(|d| {
            format!(
                "Utbyttet vedtatt {} er ført i {}. Er det vedtatt før generalforsamlingen som \
                 behandler årsregnskapet for {year}, skal det stå som gjeld i årsregnskapet for {year}.",
                crate::period::display_date(*d),
                regnmed_core::fiscal_year::of(*d)
            )
        })
        .collect();

    let linje = |account: &str, amount: i64, text: &str| EntryDraft {
        account_number: account.to_string(),
        amount: Ore(amount),
        vat_code: None,
        description: Some(text.to_string()),
        party_no: None,
        department: None,
        project: None,
        currency: None,
    };
    let mut entries = Vec::with_capacity(5);
    if tax_expense_ore != 0 {
        entries.push(linje(TAX_EXPENSE_ACCOUNT, tax_expense_ore, "Skattekostnad"));
        entries.push(linje(
            TAX_PAYABLE_ACCOUNT,
            -tax_expense_ore,
            "Betalbar skatt",
        ));
    }
    // A zero result still closes the year — the year happened, and the
    // arsavslutning row is what says so. The voucher just has no
    // disposition lines then.
    if allocated_ore != 0 {
        entries.push(linje(
            regnmed_core::statements::ALLOCATION_ACCOUNT,
            allocated_ore,
            "Disponering av årets resultat",
        ));
    }
    if proposed_dividend_ore != 0 {
        entries.push(linje(
            crate::share_register::ACCOUNT_DIVIDEND_PAYABLE,
            -proposed_dividend_ore,
            "Avsatt utbytte",
        ));
    }
    let retained_ore = allocated_ore - proposed_dividend_ore;
    if retained_ore != 0 {
        entries.push(linje(
            RETAINED_EARNINGS_ACCOUNT,
            -retained_ore,
            if retained_ore > 0 {
                "Overført til annen egenkapital"
            } else {
                "Overført fra annen egenkapital"
            },
        ));
    }
    ensure!(
        !entries.is_empty(),
        "{year} har verken resultat eller skattekostnad å disponere."
    );
    let lines = entries
        .iter()
        .map(|e| {
            (
                e.account_number.clone(),
                e.amount.0,
                e.description.clone().unwrap_or_default(),
            )
        })
        .collect();

    for (number, name) in [
        (TAX_EXPENSE_ACCOUNT, "Skattekostnad"),
        (TAX_PAYABLE_ACCOUNT, "Betalbar skatt"),
        (
            regnmed_core::statements::ALLOCATION_ACCOUNT,
            "Disponering av årets resultat",
        ),
        (RETAINED_EARNINGS_ACCOUNT, "Annen egenkapital"),
        (
            crate::share_register::ACCOUNT_DIVIDEND_PAYABLE,
            "Avsatt utbytte",
        ),
    ] {
        sqlx::query(
            "insert into account (id, company_id, number, name) values ($1, $2, $3, $4)
             on conflict (company_id, number) do nothing",
        )
        .bind(Uuid::now_v7())
        .bind(company_id)
        .bind(number)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    }

    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: end_of_year,
        description: format!("Årsavslutning {year}"),
        reverses: None,
        entries,
    };

    let insert_lock = |through: NaiveDate, by: String| {
        sqlx::query(
            "insert into period_lock (id, company_id, locked_through, set_by)
             values ($1,$2,$3,$4)",
        )
        .bind(Uuid::now_v7())
        .bind(company_id)
        .bind(through)
        .bind(by)
    };
    if relock.is_some() {
        insert_lock(
            end_of_year.pred_opt().expect("31.12 has a day before it"),
            format!("årsavslutning {year}, gjenåpnet for bilaget ({created_by})"),
        )
        .execute(&mut *tx)
        .await?;
    }
    let posted = crate::post_voucher_in(&mut tx, company_id, &draft, created_by).await?;
    sqlx::query(
        "insert into arsavslutning
             (id, company_id, ar, voucher_id, resultat_for_skatt_ore,
              skattekostnad_ore, disponert_ore, created_by, proposed_dividend_ore)
         values ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(year)
    .bind(posted.id)
    .bind(result_before_tax_ore)
    .bind(tax_expense_ore)
    .bind(allocated_ore)
    .bind(created_by)
    .bind(proposed_dividend_ore)
    .execute(&mut *tx)
    .await?;
    // The lock is part of the same act: after this, the year is both
    // disponert and closed to new postings — and a lock that reached
    // past it is back where it was.
    insert_lock(
        relock.unwrap_or(end_of_year),
        format!("årsavslutning {year} ({created_by})"),
    )
    .execute(&mut *tx)
    .await?;

    if preview {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }

    Ok(Closing {
        closing: Arsavslutning {
            year,
            voucher: (posted.fiscal_year, posted.voucher_number),
            result_before_tax_ore,
            tax_expense_ore,
            allocated_ore,
            proposed_dividend_ore,
            created_by: created_by.to_string(),
        },
        lines,
        relocked_through: relock,
        warnings,
    })
}

/// The equity a dividend can be taken from: overkurs, annen innskutt and
/// annen egenkapital less own shares, and every result not yet allocated.
/// Share capital and funds (2000, 204x) are bound. asl. § 8-1 deducts more
/// (loans to shareholders, for one), so this is a ceiling, not the answer.
fn free_equity_ore(balance: &[BalanceLine]) -> i64 {
    -balance
        .iter()
        .filter(|l| {
            ["201", "202", "203", "205", "206", "207", "208", "209"]
                .iter()
                .any(|p| l.number.starts_with(p))
                || matches!(regnmed_core::statements::class_of(&l.number), Some(3..=8))
        })
        .map(|l| l.balance_ore)
        .sum::<i64>()
}

/// The year's dividends by kind, for the annual accounts and the tax
/// return. Read from what the ledger moved from equity to 2800, so a
/// correction counts: the register's rows say only which kind each is. The
/// accrual is what an allocation (8800, or 892x in imported books) set
/// aside, with what was corrected after the closing. Imported vouchers that
/// allocate nothing are left out, since nobody can register them now.
pub async fn dividends_for_the_year(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    income: &[BalanceLine],
) -> Result<Dividends> {
    let (start, end) = period(year)?;
    let rows = sqlx::query(
        "select * from (
             select d.kind,
                    bool_or(a.number like '88%' or a.number like '89%') as allocates,
                    j.code = 'IMP' as imported,
                    coalesce(v.created_at > c.created_at, false) as after_closing,
                    -sum(e.amount_ore) filter (where a.number like '28%' or a.number like '892%')
                        ::bigint as ore
             from voucher v
             join journal j on j.id = v.journal_id
             join entry e on e.voucher_id = v.id
             join account a on a.id = e.account_id
             left join dividend d on d.voucher_id = v.id
             left join arsavslutning y on y.company_id = v.company_id and y.ar = $4
             left join voucher c on c.id = y.voucher_id
             where v.company_id = $1 and v.voucher_date between $2 and $3
               and v.description not like 'Åpningsbalanse%'
             group by v.id, d.kind, j.code, c.created_at
             having bool_or(a.number like '28%')
                and bool_or(a.number like '20%' or a.number like '88%' or a.number like '89%')
         ) moved
         where ore <> 0",
    )
    .bind(company_id)
    .bind(start)
    .bind(end)
    .bind(year)
    .fetch_all(pool)
    .await?;
    let mut dividends = Dividends {
        ordinary_ore: income
            .iter()
            .filter(|l| l.number.starts_with("892"))
            .map(|l| l.balance_ore)
            .sum::<i64>(),
        ..Default::default()
    };
    let (decided, other): (Vec<_>, Vec<_>) = rows
        .iter()
        .partition(|r| r.get::<Option<&str>, _>("kind").is_some());
    let mut decided: Vec<(&str, i64)> = decided
        .into_iter()
        .map(|r| (r.get("kind"), r.get("ore")))
        .collect();
    for r in other {
        let ore: i64 = r.get("ore");
        if r.get("allocates") {
            dividends.ordinary_ore += ore;
        } else if r.get("imported") {
            continue;
        } else if let Some(i) = decided.iter().position(|(_, d)| *d == -ore) {
            // The decision's own amount, the other way: it was undone.
            decided.remove(i);
        } else if r.get("after_closing") {
            dividends.ordinary_ore += ore;
        } else {
            dividends.unregistered_ore += ore;
        }
    }
    if dividends.ordinary_ore < 0 {
        dividends.unregistered_ore += std::mem::take(&mut dividends.ordinary_ore);
    }
    for (kind, ore) in decided {
        match kind {
            "ordinary" => dividends.adjustment_ore += ore,
            "additional" => dividends.additional_ore += ore,
            _ => dividends.extraordinary_ore += ore,
        }
    }
    Ok(dividends)
}

/// The closed years, newest first.
pub async fn list_arsavslutninger(pool: &PgPool, company_id: Uuid) -> Result<Vec<Arsavslutning>> {
    Ok(sqlx::query(
        "select a.ar, v.fiscal_year, v.voucher_number, a.resultat_for_skatt_ore,
                a.skattekostnad_ore, a.disponert_ore, a.proposed_dividend_ore, a.created_by
         from arsavslutning a join voucher v on v.id = a.voucher_id
         where a.company_id = $1 order by a.ar desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| Arsavslutning {
        year: r.get("ar"),
        voucher: (r.get("fiscal_year"), r.get("voucher_number")),
        result_before_tax_ore: r.get("resultat_for_skatt_ore"),
        tax_expense_ore: r.get("skattekostnad_ore"),
        allocated_ore: r.get("disponert_ore"),
        proposed_dividend_ore: r.get("proposed_dividend_ore"),
        created_by: r.get("created_by"),
    })
    .collect())
}
