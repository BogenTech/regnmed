//! Justering av inngående mva for kapitalvarer (mval. kap. 9, #86,
//! docs/anlegg.md). A capital good hangs on an asset in the register;
//! the deduction share is recorded per year; adjustments are ordinary
//! vouchers (2710 against a cost account), and the mva-melding reports
//! them as `justering` on code 1 (`vat::vat_specification`, rule R040).
//!
//! Every amount is derived from the register by
//! `regnmed_core::capital_goods`; nothing here stores a computed sum
//! except what a voucher posted.

use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, NaiveDate};
use regnmed_core::Ore;
use regnmed_core::capital_goods::{CapitalGood, Kind, sale_cap_ore};
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgConnection, PgPool, Row};
use uuid::Uuid;

use crate::asset::adopt_account;
use crate::ledger::post_voucher_in;
use crate::receivable_loss::INPUT_VAT_ACCOUNT;

/// Default contra account: Andre kostnader. An increase in the deduction
/// reduces the cost the VAT was once part of, and the other way round.
pub const CAPITAL_GOOD_CONTRA_ACCOUNT: &str = "7700";

/// What happened on a samlet justering (§ 9-2, § 9-5 (2)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapitalGoodEvent {
    /// A driftsmiddel sold with VAT: fully deductible from then on,
    /// capped at 25 % of the consideration (§ 9-2 (2)).
    Sale,
    /// Fast eiendom transferred. The sale is outside the VAT act, so the
    /// rest of the period counts as not deductible (§ 9-2 (3)).
    Transfer,
    /// The VAT-registered business stops: not deductible from then on.
    Cessation,
}

impl CapitalGoodEvent {
    pub fn from_slug(slug: &str) -> Option<CapitalGoodEvent> {
        match slug {
            "salg" => Some(CapitalGoodEvent::Sale),
            "overdragelse" => Some(CapitalGoodEvent::Transfer),
            "opphor" => Some(CapitalGoodEvent::Cessation),
            _ => None,
        }
    }

    fn db(self) -> &'static str {
        match self {
            CapitalGoodEvent::Sale => "sale",
            CapitalGoodEvent::Transfer => "transfer",
            CapitalGoodEvent::Cessation => "cessation",
        }
    }
}

struct Loaded {
    good: CapitalGood,
    name: String,
}

async fn load(conn: &mut PgConnection, company_id: Uuid, id: Uuid) -> Result<Loaded> {
    // `for update` serializes every write on one capital good.
    let row = sqlx::query(
        "select g.kind, g.start_date, g.total_vat_ore, g.initial_bp, a.navn
         from capital_good g join asset a on a.id = g.asset_id
         where g.id = $1 and g.company_id = $2 for update of g",
    )
    .bind(id)
    .bind(company_id)
    .fetch_optional(&mut *conn)
    .await?
    .context("Fant ikke kapitalvaren")?;
    Ok(Loaded {
        good: CapitalGood {
            kind: Kind::from_slug(row.get("kind")).context("unknown capital good kind")?,
            first_year: row.get::<NaiveDate, _>("start_date").year(),
            total_vat_ore: row.get("total_vat_ore"),
            initial_bp: row.get("initial_bp"),
        },
        name: row.get("navn"),
    })
}

/// Adjustments still standing: their voucher is not reversed. A samlet
/// justering without a voucher (it came to zero) always stands.
macro_rules! standing {
    () => {
        "not exists (select 1 from voucher r where r.reverses_voucher_id = adj.voucher_id)"
    };
}

/// The year a standing samlet justering starts, if any: from then on the
/// period is closed for annual adjustments and new use.
async fn lump_sum_year(conn: &mut PgConnection, id: Uuid) -> Result<Option<i32>> {
    Ok(sqlx::query_scalar(concat!(
        "select min(year) from capital_good_adjustment adj
         where capital_good_id = $1 and kind = 'lump_sum' and ",
        standing!()
    ))
    .bind(id)
    .fetch_one(&mut *conn)
    .await?)
}

async fn annual_posted(conn: &mut PgConnection, id: Uuid, year: i32) -> Result<bool> {
    Ok(sqlx::query_scalar(concat!(
        "select exists (select 1 from capital_good_adjustment adj
         where capital_good_id = $1 and kind = 'annual' and year = $2 and ",
        standing!(),
        ")"
    ))
    .bind(id)
    .bind(year)
    .fetch_one(&mut *conn)
    .await?)
}

/// Registers the asset as a capital good. Refused when the VAT is under
/// the statute's threshold: then it is not a capital good, and there is
/// nothing to adjust.
#[allow(clippy::too_many_arguments)]
pub async fn register_capital_good(
    pool: &PgPool,
    company_id: Uuid,
    asset_id: Uuid,
    kind: Kind,
    start_date: Option<NaiveDate>,
    total_vat_ore: i64,
    initial_bp: i32,
    created_by: &str,
) -> Result<Uuid> {
    ensure!(
        (0..=10_000).contains(&initial_bp),
        "Fradragsandelen må være mellom 0 og 100 %"
    );
    ensure!(
        total_vat_ore >= kind.threshold_ore(),
        "Inngående mva på {} kr er under {} kr, så dette er ikke en kapitalvare (mval. § 9-1 annet ledd)",
        total_vat_ore / 100,
        kind.threshold_ore() / 100
    );
    let asset = sqlx::query(
        "select anskaffelsesdato, kostpris_ore, avhendet_dato from asset
         where id = $1 and company_id = $2",
    )
    .bind(asset_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("Fant ikke driftsmidlet")?;
    ensure!(
        asset.get::<Option<NaiveDate>, _>("avhendet_dato").is_none(),
        "Driftsmidlet er avhendet"
    );
    let start_date = start_date.unwrap_or_else(|| asset.get("anskaffelsesdato"));
    ensure!(
        start_date >= NaiveDate::from_ymd_opt(2008, 1, 1).unwrap(),
        "Kapitalvarer anskaffet før 2008 justeres ikke (mval. § 9-1 første ledd)"
    );
    let good = CapitalGood {
        kind,
        first_year: start_date.year(),
        total_vat_ore,
        initial_bp,
    };
    // The non-deductible VAT is part of the asset's cost price, so the
    // cost excluding VAT (FMVA § 9-1-2 (1) c) is what is left without it.
    ensure!(
        asset.get::<i64, _>("kostpris_ore") - (total_vat_ore - good.deducted_ore()) > 0,
        "Kostprisen på driftsmidlet er lavere enn mva-en som ikke ble fradragsført. Sjekk beløpene."
    );
    let id = Uuid::now_v7();
    let inserted = sqlx::query(
        "insert into capital_good (id, company_id, asset_id, kind, start_date, total_vat_ore,
                                   initial_bp, created_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(company_id)
    .bind(asset_id)
    .bind(kind.slug())
    .bind(start_date)
    .bind(total_vat_ore)
    .bind(initial_bp)
    .bind(created_by)
    .execute(pool)
    .await;
    match inserted {
        Ok(_) => Ok(id),
        Err(e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505") => {
            bail!("Driftsmidlet er allerede registrert som kapitalvare")
        }
        Err(e) => Err(e.into()),
    }
}

/// Records the deduction share for one year of the period (FMVA
/// § 9-1-3). Refused once that year is adjusted: reverse the adjustment
/// voucher first.
pub async fn record_use(
    pool: &PgPool,
    company_id: Uuid,
    id: Uuid,
    year: i32,
    deduction_bp: i32,
    note: &str,
    created_by: &str,
) -> Result<()> {
    ensure!(
        (0..=10_000).contains(&deduction_bp),
        "Fradragsandelen må være mellom 0 og 100 %"
    );
    let mut tx = pool.begin().await?;
    let loaded = load(&mut tx, company_id, id).await?;
    let good = loaded.good;
    ensure!(
        good.in_period(year),
        "{year} er utenfor justeringsperioden {}–{}",
        good.first_year,
        good.last_year()
    );
    if let Some(from) = lump_sum_year(&mut tx, id).await? {
        ensure!(
            year < from,
            "Resten av perioden fra {from} er justert samlet"
        );
    }
    ensure!(
        !annual_posted(&mut tx, id, year).await?,
        "Justeringen for {year} er bokført. Tilbakefør bilaget før du endrer bruken."
    );
    sqlx::query(
        "insert into capital_good_use (id, capital_good_id, year, deduction_bp, note, created_by)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(year)
    .bind(deduction_bp)
    .bind(note.trim())
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug)]
pub struct CapitalGoodYear {
    pub year: i32,
    /// The recorded share; None means unchanged from the start.
    pub deduction_bp: Option<i32>,
    pub amount_ore: i64,
    /// `year-number` of the standing voucher that adjusted this year.
    pub voucher: Option<String>,
    /// Covered by a samlet justering.
    pub lump_sum: bool,
}

#[derive(Debug)]
pub struct LumpSum {
    pub event: String,
    pub event_date: NaiveDate,
    pub year: i32,
    pub years: i32,
    pub deduction_bp: i32,
    pub amount_ore: i64,
    pub voucher: Option<String>,
}

/// One line of the oppstilling FMVA § 9-1-2 (1) requires, a to g.
#[derive(Debug)]
pub struct CapitalGoodReport {
    pub id: Uuid,
    pub asset_id: Uuid,
    pub name: String,
    pub kind: Kind,
    pub start_date: NaiveDate,
    pub last_year: i32,
    pub cost_ex_vat_ore: i64,
    pub total_vat_ore: i64,
    pub deducted_ore: i64,
    pub initial_bp: i32,
    pub years: Vec<CapitalGoodYear>,
    pub lump_sum: Option<LumpSum>,
    /// The asset is disposed and no samlet justering is posted.
    pub disposed_without_lump_sum: bool,
}

pub async fn list_capital_goods(pool: &PgPool, company_id: Uuid) -> Result<Vec<CapitalGoodReport>> {
    let goods = sqlx::query(
        "select g.id, g.asset_id, g.kind, g.start_date, g.total_vat_ore, g.initial_bp,
                a.navn, a.kostpris_ore, a.avhendet_dato
         from capital_good g join asset a on a.id = g.asset_id
         where g.company_id = $1 order by g.start_date, g.created_at",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let uses = sqlx::query(
        "select distinct on (u.capital_good_id, u.year) u.capital_good_id, u.year, u.deduction_bp
         from capital_good_use u join capital_good g on g.id = u.capital_good_id
         where g.company_id = $1
         order by u.capital_good_id, u.year, u.created_at desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let adjustments = sqlx::query(concat!(
        "select adj.capital_good_id, adj.kind, adj.year, adj.years, adj.deduction_bp, adj.event,
                adj.event_date, adj.amount_ore,
                v.fiscal_year || '-' || v.voucher_number as voucher
         from capital_good_adjustment adj
         join capital_good g on g.id = adj.capital_good_id
         left join voucher v on v.id = adj.voucher_id
         where g.company_id = $1 and ",
        standing!()
    ))
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::new();
    for g in &goods {
        let id: Uuid = g.get("id");
        let kind = Kind::from_slug(g.get("kind")).context("unknown capital good kind")?;
        let start_date: NaiveDate = g.get("start_date");
        let good = CapitalGood {
            kind,
            first_year: start_date.year(),
            total_vat_ore: g.get("total_vat_ore"),
            initial_bp: g.get("initial_bp"),
        };
        let mine = |r: &&sqlx::postgres::PgRow| r.get::<Uuid, _>("capital_good_id") == id;
        let lump_sum = adjustments
            .iter()
            .filter(mine)
            .find(|r| r.get::<String, _>("kind") == "lump_sum")
            .map(|r| LumpSum {
                event: r.get("event"),
                event_date: r.get("event_date"),
                year: r.get("year"),
                years: r.get("years"),
                deduction_bp: r.get("deduction_bp"),
                amount_ore: r.get("amount_ore"),
                voucher: r.get("voucher"),
            });
        let years = (good.first_year..=good.last_year())
            .map(|year| {
                let posted = adjustments.iter().filter(mine).find(|r| {
                    r.get::<String, _>("kind") == "annual" && r.get::<i32, _>("year") == year
                });
                let deduction_bp = uses
                    .iter()
                    .filter(mine)
                    .find(|r| r.get::<i32, _>("year") == year)
                    .map(|r| r.get::<i32, _>("deduction_bp"));
                let covered = lump_sum.as_ref().is_some_and(|l| year >= l.year);
                CapitalGoodYear {
                    year,
                    deduction_bp,
                    amount_ore: match posted {
                        Some(r) => r.get("amount_ore"),
                        None if covered => 0,
                        None => deduction_bp.map_or(0, |bp| good.adjustment_ore(bp, 1)),
                    },
                    voucher: posted.and_then(|r| r.get("voucher")),
                    lump_sum: covered,
                }
            })
            .collect();
        out.push(CapitalGoodReport {
            id,
            asset_id: g.get("asset_id"),
            name: g.get("navn"),
            kind,
            start_date,
            last_year: good.last_year(),
            cost_ex_vat_ore: g.get::<i64, _>("kostpris_ore")
                - (good.total_vat_ore - good.deducted_ore()),
            total_vat_ore: good.total_vat_ore,
            deducted_ore: good.deducted_ore(),
            initial_bp: good.initial_bp,
            years,
            disposed_without_lump_sum: lump_sum.is_none()
                && g.get::<Option<NaiveDate>, _>("avhendet_dato").is_some()
                && good.remaining_years(
                    g.get::<Option<NaiveDate>, _>("avhendet_dato")
                        .map_or(0, |d| d.year()),
                ) > 0,
            lump_sum,
        })
    }
    Ok(out)
}

#[derive(Debug)]
pub struct AdjustmentOutcome {
    pub capital_good_id: Uuid,
    pub name: String,
    pub amount_ore: i64,
    pub voucher: Option<String>,
}

async fn post(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    date: NaiveDate,
    description: String,
    amount_ore: i64,
    contra_account: &str,
    created_by: &str,
) -> Result<crate::ledger::PostedVoucher> {
    ensure!(
        contra_account != INPUT_VAT_ACCOUNT,
        "Motkontoen kan ikke være {INPUT_VAT_ACCOUNT}; velg kostnadskontoen mva-en hører til"
    );
    adopt_account(tx, company_id, contra_account).await?;
    let line = |account: &str, amount: i64| EntryDraft {
        account_number: account.to_string(),
        amount: Ore(amount),
        vat_code: None,
        description: Some("Justering inngående mva, kapitalvare".into()),
        party_no: None,
        department: None,
        project: None,
        currency: None,
    };
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: date,
        description,
        reverses: None,
        entries: vec![
            line(INPUT_VAT_ACCOUNT, amount_ore),
            line(contra_account, -amount_ore),
        ],
    };
    draft.validate().map_err(|e| anyhow::anyhow!("{e}"))?;
    post_voucher_in(tx, company_id, &draft, created_by).await
}

#[allow(clippy::too_many_arguments)]
async fn insert_adjustment(
    tx: &mut PgConnection,
    id: Uuid,
    kind: &str,
    year: i32,
    years: i32,
    deduction_bp: i32,
    event: Option<(CapitalGoodEvent, NaiveDate, Option<i64>)>,
    amount_ore: i64,
    voucher_id: Option<Uuid>,
    created_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into capital_good_adjustment
             (id, capital_good_id, kind, year, years, deduction_bp, event, event_date,
              consideration_ore, amount_ore, voucher_id, created_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(kind)
    .bind(year)
    .bind(years)
    .bind(deduction_bp)
    .bind(event.map(|(e, _, _)| e.db()))
    .bind(event.map(|(_, d, _)| d))
    .bind(event.and_then(|(_, _, c)| c))
    .bind(amount_ore)
    .bind(voucher_id)
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Posts the annual adjustment for `year` on every capital good with a
/// change of at least ten points, one voucher each, dated 31 December:
/// it belongs in the return for the sixth term (FMVA § 9-5-1 (1)). One
/// transaction; `preview` rolls it back, so a locked period shows before
/// anyone confirms.
pub async fn adjust_year(
    pool: &PgPool,
    company_id: Uuid,
    year: i32,
    contra_account: &str,
    preview: bool,
    created_by: &str,
) -> Result<Vec<AdjustmentOutcome>> {
    crate::ensure_account(
        pool,
        company_id,
        INPUT_VAT_ACCOUNT,
        "Inngående merverdiavgift",
    )
    .await?;
    let date = NaiveDate::from_ymd_opt(year, 12, 31).context("invalid year")?;
    let mut tx = pool.begin().await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "select id from capital_good where company_id = $1 order by start_date, created_at",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut outcomes = Vec::new();
    for id in ids {
        let loaded = load(&mut tx, company_id, id).await?;
        let good = loaded.good;
        if !good.in_period(year)
            || lump_sum_year(&mut tx, id)
                .await?
                .is_some_and(|from| year >= from)
            || annual_posted(&mut tx, id, year).await?
        {
            continue;
        }
        let bp: Option<i32> = sqlx::query_scalar(
            "select deduction_bp from capital_good_use where capital_good_id = $1 and year = $2
             order by created_at desc limit 1",
        )
        .bind(id)
        .bind(year)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(bp) = bp else { continue };
        let amount = good.adjustment_ore(bp, 1);
        if amount == 0 {
            continue;
        }
        let posted = post(
            &mut tx,
            company_id,
            date,
            format!("Justering inngående mva {year}: {}", loaded.name),
            amount,
            contra_account,
            created_by,
        )
        .await
        .with_context(|| format!("Justeringen av {} kunne ikke bokføres", loaded.name))?;
        insert_adjustment(
            &mut tx,
            id,
            "annual",
            year,
            1,
            bp,
            None,
            amount,
            Some(posted.id),
            created_by,
        )
        .await?;
        outcomes.push(AdjustmentOutcome {
            capital_good_id: id,
            name: loaded.name,
            amount_ore: amount,
            voucher: Some(format!("{}-{}", posted.fiscal_year, posted.voucher_number)),
        });
    }
    if preview {
        tx.rollback().await?;
        for o in &mut outcomes {
            o.voucher = None;
        }
    } else {
        tx.commit().await?;
    }
    Ok(outcomes)
}

/// The samlet justering for the rest of the period when the capital good
/// is sold, transferred or the business stops (§ 9-5 (2)), reported in
/// the term of the event (FMVA § 9-5-1 (2)). The event year must not be
/// adjusted on its own: it belongs to the rest of the period.
///
/// Not covered, refused by the event list: a transfer where the buyer
/// takes over the obligation (§ 9-3) and a transfer of a whole business
/// (§ 9-2 (4)). Those need an agreement with the buyer, not a voucher.
#[allow(clippy::too_many_arguments)]
pub async fn lump_sum(
    pool: &PgPool,
    company_id: Uuid,
    id: Uuid,
    event: CapitalGoodEvent,
    date: NaiveDate,
    consideration_ex_vat_ore: Option<i64>,
    contra_account: &str,
    preview: bool,
    created_by: &str,
) -> Result<AdjustmentOutcome> {
    crate::ensure_account(
        pool,
        company_id,
        INPUT_VAT_ACCOUNT,
        "Inngående merverdiavgift",
    )
    .await?;
    let mut tx = pool.begin().await?;
    let loaded = load(&mut tx, company_id, id).await?;
    let good = loaded.good;
    let year = date.year();
    ensure!(
        year >= good.first_year,
        "Datoen er før justeringsperioden starter ({})",
        good.first_year
    );
    let years = good.remaining_years(year);
    ensure!(
        years > 0,
        "Justeringsperioden sluttet i {}; det er ingenting å justere",
        good.last_year()
    );
    ensure!(
        lump_sum_year(&mut tx, id).await?.is_none(),
        "Kapitalvaren er allerede justert samlet"
    );
    for y in year..=good.last_year() {
        ensure!(
            !annual_posted(&mut tx, id, y).await?,
            "Årsjusteringen for {y} er bokført, men det året hører til den samlede justeringen. Tilbakefør bilaget først."
        );
    }
    let (bp, consideration) = match (event, good.kind) {
        (CapitalGoodEvent::Sale, Kind::Movable) => {
            let consideration = consideration_ex_vat_ore
                .context("Oppgi vederlaget uten mva; justeringen kan ikke overstige 25 % av det")?;
            ensure!(consideration >= 0, "Vederlaget kan ikke være negativt");
            (10_000, Some(consideration))
        }
        (CapitalGoodEvent::Sale, Kind::Property) => {
            bail!("Fast eiendom selges uten mva; bruk overdragelse")
        }
        (CapitalGoodEvent::Transfer, Kind::Movable) => {
            bail!(
                "Et driftsmiddel som selges med mva er et salg; uten mva gjelder § 9-2 fjerde ledd, som regnmed ikke beregner"
            )
        }
        (CapitalGoodEvent::Transfer, Kind::Property) | (CapitalGoodEvent::Cessation, _) => {
            (0, None)
        }
    };
    let mut amount = good.adjustment_ore(bp, years);
    if let Some(consideration) = consideration {
        amount = amount.min(sale_cap_ore(consideration));
    }
    let voucher = if amount == 0 {
        None
    } else {
        Some(
            post(
                &mut tx,
                company_id,
                date,
                format!("Samlet justering inngående mva: {}", loaded.name),
                amount,
                contra_account,
                created_by,
            )
            .await?,
        )
    };
    insert_adjustment(
        &mut tx,
        id,
        "lump_sum",
        year,
        years,
        bp,
        Some((event, date, consideration)),
        amount,
        voucher.as_ref().map(|v| v.id),
        created_by,
    )
    .await?;
    let label = voucher.map(|v| format!("{}-{}", v.fiscal_year, v.voucher_number));
    if preview {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }
    Ok(AdjustmentOutcome {
        capital_good_id: id,
        name: loaded.name,
        amount_ore: amount,
        voucher: if preview { None } else { label },
    })
}

/// Whether disposing of `asset_id` on `date` leaves a capital good with
/// years of its period left and no samlet justering standing.
pub async fn lump_sum_due(
    pool: &PgPool,
    company_id: Uuid,
    asset_id: Uuid,
    date: NaiveDate,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let id: Option<Uuid> =
        sqlx::query_scalar("select id from capital_good where asset_id = $1 and company_id = $2")
            .bind(asset_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(id) = id else { return Ok(false) };
    let good = load(&mut tx, company_id, id).await?.good;
    Ok(good.remaining_years(date.year()) > 0 && lump_sum_year(&mut tx, id).await?.is_none())
}

/// The `justering` total in a period: the 2710 lines of standing and
/// reversed adjustment vouchers alike, so a reversal lands in the term
/// it is posted in, like any other correction.
pub(crate) async fn adjustment_vat_in(
    pool: &PgPool,
    company_id: Uuid,
    start: NaiveDate,
    end: NaiveDate,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "select coalesce(sum(e.amount_ore), 0)::bigint
         from entry e
         join account a on a.id = e.account_id
         join voucher v on v.id = e.voucher_id
         where v.company_id = $1 and v.voucher_date between $2 and $3
           and a.number = $4
           and exists (select 1 from capital_good_adjustment adj
                       where adj.voucher_id in (v.id, v.reverses_voucher_id))",
    )
    .bind(company_id)
    .bind(start)
    .bind(end)
    .bind(INPUT_VAT_ACCOUNT)
    .fetch_one(pool)
    .await?)
}
