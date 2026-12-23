//! Aksjeeierbok and aksjonærregisteroppgave (docs/aksjonaer.md, #43).
//!
//! The holding is always COMPUTED from the events (migration 0034), the
//! same way balances are computed from bilag. No query here stores an
//! ownership figure, and none updates one.

use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, NaiveDate};
use regnmed_core::Ore;
use regnmed_core::share_register::{ShareEvent, TransactionType, YearMovement};
use regnmed_core::shareholder_return as tax_return;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::ledger::post_voucher_in;

/// Default accounts for the dividend posting. A dividend is a distribution
/// of equity, not a cost: annen egenkapital is debited and the
/// (not yet paid) obligation to the shareholders credited.
pub const ACCOUNT_OTHER_EQUITY: &str = "2050";
pub const ACCOUNT_DIVIDEND_PAYABLE: &str = "2800";

#[derive(Debug, Clone)]
pub struct Shareholder {
    pub id: Uuid,
    pub kind: String,
    pub name: String,
    /// Aksjeloven §4-5 asks for the birth DATE, not the birth number.
    /// Derived from the fødselsnummer we hold for the oppgave; the
    /// number itself never leaves this module.
    pub birth_date: Option<NaiveDate>,
    pub orgnumber: Option<String>,
    pub foreign_id: Option<String>,
    pub address: Option<String>,
    pub postal_code: Option<String>,
    pub postal_city: Option<String>,
    pub country_code: Option<String>,
    pub note: Option<String>,
    /// Holding as of the requested date — computed, never stored.
    pub share_count: i64,
    pub andel_bp: i64,
}

#[derive(Debug, Clone)]
pub struct ShareEventRow {
    pub id: Uuid,
    pub shareholder_id: Uuid,
    pub shareholder: String,
    pub type_: String,
    pub type_name: String,
    pub date: NaiveDate,
    pub quantity: i64,
    pub amount_ore: Option<i64>,
    pub counterparty: Option<String>,
    pub note: Option<String>,
    pub created_by: String,
}

#[derive(Debug, Clone)]
pub struct DividendResolution {
    pub id: Uuid,
    pub decided_date: NaiveDate,
    pub per_share_ore: i64,
    pub total_ore: i64,
    /// `ordinary`, `additional` or `extraordinary` (NRS 8 § 5.3.1).
    pub kind: String,
    /// None when an ordinary dividend was adopted exactly as accrued: the
    /// closing has booked it.
    pub voucher_id: Option<Uuid>,
    /// What the decision booked out of equity. Set by `create_dividend`.
    pub posted_ore: i64,
    pub note: Option<String>,
    pub created_by: String,
    /// Each owner's part on the decision date: (name, shares, øre).
    pub split: Vec<(String, i64, i64)>,
}

#[derive(Debug, Clone)]
pub struct NewShareholder {
    pub kind: String,
    pub name: String,
    pub nin: Option<String>,
    pub orgnumber: Option<String>,
    pub foreign_id: Option<String>,
    pub address: Option<String>,
    pub postal_code: Option<String>,
    pub postal_city: Option<String>,
    pub country_code: Option<String>,
    pub note: Option<String>,
}

/// Registers a shareholder. The identifier is validated here — a
/// fødselsnummer or orgnr with a broken check digit is a typo we can
/// catch now instead of at filing time, months later.
pub async fn create_shareholder(
    pool: &PgPool,
    company_id: Uuid,
    new: &NewShareholder,
    created_by: &str,
) -> Result<Uuid> {
    match new.kind.as_str() {
        "person" => {
            let nin = new
                .nin
                .as_deref()
                .context("personlig aksjonær må ha fødselsnummer")?;
            ensure!(
                regnmed_core::nin::is_valid(nin),
                "ugyldig fødselsnummer (kontrollsifrene stemmer ikke)"
            );
        }
        "selskap" => {
            let orgnumber = new
                .orgnumber
                .as_deref()
                .context("selskapsaksjonær må ha organisasjonsnummer")?;
            ensure!(
                regnmed_core::orgnumber::is_valid(orgnumber),
                "ugyldig organisasjonsnummer (kontrollsifferet stemmer ikke)"
            );
        }
        "utenlandsk" => {
            let id = new
                .foreign_id
                .as_deref()
                .context("utenlandsk aksjonær må ha aksjonær-ID (UTL…)")?;
            ensure!(
                id.len() == 12
                    && id.starts_with("UTL")
                    && id[3..].chars().all(|c| c.is_ascii_digit()),
                "utenlandsk aksjonær-ID har formen UTL etterfulgt av ni siffer"
            );
        }
        other => bail!("ukjent aksjonærtype «{other}»"),
    }

    let id = Uuid::new_v4();
    let inserted = sqlx::query(
        "insert into shareholder
             (id, company_id, kind, fodselsnummer, orgnr, utenlandsk_id, navn,
              adresse, postnummer, poststed, landkode, note, created_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(id)
    .bind(company_id)
    .bind(&new.kind)
    .bind(&new.nin)
    .bind(&new.orgnumber)
    .bind(&new.foreign_id)
    .bind(&new.name)
    .bind(&new.address)
    .bind(&new.postal_code)
    .bind(&new.postal_city)
    .bind(&new.country_code)
    .bind(&new.note)
    .bind(created_by)
    .execute(pool)
    .await;
    // Only a unique clash means "already here"; anything else is itself.
    if let Err(e) = &inserted
        && e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505")
    {
        bail!("Aksjonæren finnes allerede i denne aksjeeierboken");
    }
    inserted?;
    Ok(id)
}

/// Editable contact data. Identity is not here — the trigger refuses it.
pub async fn update_shareholder_contact(
    pool: &PgPool,
    company_id: Uuid,
    shareholder_id: Uuid,
    name: &str,
    address: Option<&str>,
    postal_code: Option<&str>,
    postal_city: Option<&str>,
    country_code: Option<&str>,
) -> Result<()> {
    ensure!(!name.trim().is_empty(), "navn kan ikke være tomt");
    let done = sqlx::query(
        "update shareholder set navn = $3, adresse = $4, postnummer = $5,
                poststed = $6, landkode = $7
         where id = $1 and company_id = $2",
    )
    .bind(shareholder_id)
    .bind(company_id)
    .bind(name)
    .bind(address)
    .bind(postal_code)
    .bind(postal_city)
    .bind(country_code)
    .execute(pool)
    .await?;
    ensure!(done.rows_affected() == 1, "Fant ikke aksjonæren");
    Ok(())
}

/// The aksjeeierbok as of `dato` — aksjeloven §4-5's register.
///
/// Shareholders with a zero holding are kept: someone who sold out
/// during the year is still part of this year's oppgave, and the book
/// should show that they were once an owner.
pub async fn aksjeeierbok(
    pool: &PgPool,
    company_id: Uuid,
    date: NaiveDate,
) -> Result<Vec<Shareholder>> {
    let rows = sqlx::query(
        "select s.id, s.kind, s.navn, s.fodselsnummer, s.orgnr, s.utenlandsk_id,
                s.adresse, s.postnummer, s.poststed, s.landkode, s.note,
                coalesce((select sum(case when e.type = any($3) then -e.antall else e.antall end)::bigint
                          from share_event e
                          where e.shareholder_id = s.id and e.dato <= $2), 0) as antall
         from shareholder s
         where s.company_id = $1
         order by antall desc, s.navn",
    )
    .bind(company_id)
    .bind(date)
    .bind(avgangstyper())
    .fetch_all(pool)
    .await?;

    let total: i64 = rows.iter().map(|r| r.get::<i64, _>("antall")).sum();
    Ok(rows
        .iter()
        .map(|r| {
            let quantity: i64 = r.get("antall");
            Shareholder {
                id: r.get("id"),
                kind: r.get("kind"),
                name: r.get("navn"),
                birth_date: r
                    .get::<Option<String>, _>("fodselsnummer")
                    .as_deref()
                    .and_then(regnmed_core::nin::birth_date),
                orgnumber: r.get("orgnr"),
                foreign_id: r.get("utenlandsk_id"),
                address: r.get("adresse"),
                postal_code: r.get("postnummer"),
                postal_city: r.get("poststed"),
                country_code: r.get("landkode"),
                note: r.get("note"),
                share_count: quantity,
                // Basispunkter, ingen flyttall.
                andel_bp: if total > 0 {
                    (quantity as i128 * 10_000 / total as i128) as i64
                } else {
                    0
                },
            }
        })
        .collect())
}

/// The avgang type slugs, as SQL needs them to resolve direction.
/// Derived from the core enum so the two can never drift apart.
fn avgangstyper() -> Vec<String> {
    regnmed_core::share_register::ALL
        .iter()
        .filter(|t| !t.is_acquisition())
        .map(|t| t.slug().to_string())
        .collect()
}

pub async fn list_hendelser(
    pool: &PgPool,
    company_id: Uuid,
    year: Option<i32>,
) -> Result<Vec<ShareEventRow>> {
    let rows = sqlx::query(
        "select e.id, e.shareholder_id, s.navn as aksjonaer, e.type, e.dato, e.antall,
                e.belop_ore, e.note, e.created_by,
                (select m.navn from shareholder m where m.id = e.motpart_id) as motpart
         from share_event e
         join shareholder s on s.id = e.shareholder_id
         where e.company_id = $1
           and ($2::int is null or extract(year from e.dato) = $2)
         order by e.dato desc, e.created_at desc",
    )
    .bind(company_id)
    .bind(year)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let slug: String = r.get("type");
            ShareEventRow {
                id: r.get("id"),
                shareholder_id: r.get("shareholder_id"),
                shareholder: r.get("aksjonaer"),
                type_name: TransactionType::from_slug(&slug)
                    .map(|t| t.name().to_string())
                    .unwrap_or_else(|| slug.clone()),
                type_: slug,
                date: r.get("dato"),
                quantity: r.get("antall"),
                amount_ore: r.get("belop_ore"),
                counterparty: r.get("motpart"),
                note: r.get("note"),
                created_by: r.get("created_by"),
            }
        })
        .collect())
}

/// Records a movement. A transfer between two shareholders is TWO rows
/// written in ONE transaction — an avgang on the seller and a tilgang on
/// the buyer — so the book can never hold half a sale.
#[allow(clippy::too_many_arguments)]
pub async fn record_hendelse(
    pool: &PgPool,
    company_id: Uuid,
    shareholder_id: Uuid,
    type_slug: &str,
    date: NaiveDate,
    quantity: i64,
    amount_ore: Option<i64>,
    counterparty_id: Option<Uuid>,
    counterparty_type_slug: Option<&str>,
    note: Option<&str>,
    created_by: &str,
) -> Result<Uuid> {
    let type_ = TransactionType::from_slug(type_slug)
        .with_context(|| format!("ukjent transaksjonstype «{type_slug}»"))?;
    ensure!(quantity > 0, "antall aksjer må være positivt");

    let mut tx = pool.begin().await?;
    // Both sides must belong to this company, and both are locked in ONE
    // statement in id order: two opposite transfers at once (A→B, B→A)
    // would otherwise lock in opposite order and deadlock.
    let mut ids = vec![shareholder_id];
    ids.extend(counterparty_id);
    let locked: Vec<Uuid> = sqlx::query_scalar(
        "select id from shareholder where id = any($1) and company_id = $2
         order by id for update",
    )
    .bind(&ids)
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await?;
    ensure!(locked.contains(&shareholder_id), "Fant ikke aksjonæren");

    // A transfer has two sides, both in this book: without the other
    // side a kjøp would mint shares and a salg destroy them, and the
    // company's total would move. Types without a counterpart (stiftelse,
    // emisjon, ...) are the only ones that may change the total.
    let counterparty_type_slug = match (type_.counterpart(), counterparty_id) {
        (Some(other), Some(_)) => {
            if let Some(given) = counterparty_type_slug {
                ensure!(
                    given == other.slug(),
                    "Motparten i «{}» registreres som «{}», ikke «{given}»",
                    type_.name(),
                    other.name()
                );
            }
            Some(other.slug())
        }
        (Some(_), None) => bail!(
            "«{}» må ha en motpart: velg aksjonæren aksjene {}",
            type_.name(),
            if type_.is_acquisition() {
                "kommer fra"
            } else {
                "går til"
            }
        ),
        (None, Some(_)) => bail!("«{}» har ingen motpart", type_.name()),
        (None, None) => None,
    };
    if let Some(counterparty_id) = counterparty_id {
        ensure!(
            counterparty_id != shareholder_id,
            "Motparten kan ikke være den samme aksjonæren"
        );
        // The other side must be in THIS book — its holdings are read by
        // shareholder id alone, so a foreign id would move another
        // company's register.
        ensure!(
            locked.contains(&counterparty_id),
            "Fant ikke motparten i denne aksjeeierboken"
        );
    }

    // An avgang cannot take more shares than the owner holds on the date.
    if !type_.is_acquisition() {
        let holding = beholdning_i_tx(&mut tx, shareholder_id, date).await?;
        ensure!(
            holding >= quantity,
            "aksjonæren har {holding} aksjer den {date} og kan ikke avhende {quantity}"
        );
    }

    let id = Uuid::new_v4();
    insert_event(
        &mut tx,
        id,
        company_id,
        shareholder_id,
        type_.slug(),
        date,
        quantity,
        amount_ore,
        counterparty_id,
        note,
        created_by,
    )
    .await?;

    // The counterparty, when the transfer has a known other side.
    if let (Some(counterparty_id), Some(counterparty_slug)) =
        (counterparty_id, counterparty_type_slug)
    {
        let counterparty_type = TransactionType::from_slug(counterparty_slug)
            .with_context(|| format!("ukjent transaksjonstype «{counterparty_slug}»"))?;
        ensure!(
            counterparty_type.is_acquisition() != type_.is_acquisition(),
            "de to sidene av en overdragelse må gå hver sin vei"
        );
        if !counterparty_type.is_acquisition() {
            let holding = beholdning_i_tx(&mut tx, counterparty_id, date).await?;
            ensure!(
                holding >= quantity,
                "motparten har bare {holding} aksjer den {date}"
            );
        }
        insert_event(
            &mut tx,
            Uuid::new_v4(),
            company_id,
            counterparty_id,
            counterparty_type.slug(),
            date,
            quantity,
            amount_ore,
            Some(shareholder_id),
            note,
            created_by,
        )
        .await?;
    }

    tx.commit().await?;
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
async fn insert_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: Uuid,
    company_id: Uuid,
    shareholder_id: Uuid,
    type_slug: &str,
    date: NaiveDate,
    quantity: i64,
    amount_ore: Option<i64>,
    counterparty_id: Option<Uuid>,
    note: Option<&str>,
    created_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into share_event
             (id, company_id, shareholder_id, type, dato, antall, belop_ore,
              motpart_id, note, created_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(company_id)
    .bind(shareholder_id)
    .bind(type_slug)
    .bind(date)
    .bind(quantity)
    .bind(amount_ore)
    .bind(counterparty_id)
    .bind(note)
    .bind(created_by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn beholdning_i_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    shareholder_id: Uuid,
    date: NaiveDate,
) -> Result<i64> {
    let quantity: Option<i64> = sqlx::query_scalar(
        "select sum(case when type = any($3) then -antall else antall end)::bigint
         from share_event where shareholder_id = $1 and dato <= $2",
    )
    .bind(shareholder_id)
    .bind(date)
    .bind(avgangstyper())
    .fetch_one(tx.as_mut())
    .await?;
    Ok(quantity.unwrap_or(0))
}

/// Every event for one shareholder, as the core fold wants them.
pub(crate) async fn hendelser_for(pool: &PgPool, shareholder_id: Uuid) -> Result<Vec<ShareEvent>> {
    let rows = sqlx::query(
        "select type, dato, antall, belop_ore from share_event
         where shareholder_id = $1 order by dato, created_at",
    )
    .bind(shareholder_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let slug: String = r.get("type");
            Some(ShareEvent {
                date: r.get("dato"),
                type_: TransactionType::from_slug(&slug)?,
                quantity: r.get("antall"),
                consideration_ore: r.get("belop_ore"),
            })
        })
        .collect())
}

/// A dividend a year's accounts set aside that no general meeting has
/// decided on yet.
pub struct OpenAccrual {
    pub year: i32,
    pub amount_ore: i64,
}

/// What `year` set aside and the ledger still shows, or None when there is
/// nothing or it is decided.
async fn open_accrual(pool: &PgPool, company_id: Uuid, year: i32) -> Result<Option<OpenAccrual>> {
    let decided: bool = sqlx::query_scalar(
        "select exists (select 1 from dividend where company_id = $1 and accrual_year = $2)",
    )
    .bind(company_id)
    .bind(year)
    .fetch_one(pool)
    .await?;
    let Some((start, end)) = regnmed_core::fiscal_year::period(year).filter(|_| !decided) else {
        return Ok(None);
    };
    let income = crate::balance_lines(pool, company_id, Some(start), end, None, None).await?;
    let amount_ore = crate::year_end::dividends_for_the_year(pool, company_id, year, &income)
        .await?
        .ordinary_ore;
    Ok((amount_ore > 0).then_some(OpenAccrual { year, amount_ore }))
}

/// The accruals to remind of: every year closed here, and the newest year
/// allocated in imported books, whose decision may still be to come. Older
/// imported years were decided before the books came here.
pub async fn open_accruals(pool: &PgPool, company_id: Uuid) -> Result<Vec<OpenAccrual>> {
    let years: Vec<i32> = sqlx::query_scalar(
        "select ar from arsavslutning where company_id = $1
         union
         select max(v.fiscal_year) from voucher v
         join journal j on j.id = v.journal_id
         join entry e on e.voucher_id = v.id
         join account a on a.id = e.account_id
         where v.company_id = $1 and j.code = 'IMP'
           and (a.number like '88%' or a.number like '89%')
         having max(v.fiscal_year) >= extract(year from current_date) - 2
         order by 1",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut open = Vec::new();
    for year in years {
        open.extend(open_accrual(pool, company_id, year).await?);
    }
    Ok(open)
}

/// Registers an utbytte decision and posts it in ONE transaction.
///
/// The per-shareholder split is never stored: it is the share count on the
/// decision date times utbytte per aksje, so the parts always sum to the
/// whole. `preview` posts too, inside the transaction it rolls back, so
/// a locked period fails before anyone confirms and nothing is kept.
/// `expected_total_ore` is the total a preview showed: when given, the
/// decision is refused if the book has changed since.
///
/// An ordinary dividend decides on what the accounts of the year before set
/// aside, so only a difference is booked; the others are booked whole.
/// Zero per share is the general meeting rejecting the proposal: the whole
/// accrual is booked back. `kind` None picks ordinary while such an accrual
/// is open.
#[allow(clippy::too_many_arguments)]
pub async fn create_dividend(
    pool: &PgPool,
    company_id: Uuid,
    decided_date: NaiveDate,
    per_share_ore: i64,
    kind: Option<&str>,
    note: Option<&str>,
    preview: bool,
    expected_total_ore: Option<i64>,
    created_by: &str,
) -> Result<DividendResolution> {
    ensure!(
        per_share_ore >= 0,
        "Utbytte per aksje kan ikke være negativt"
    );
    let book = aksjeeierbok(pool, company_id, decided_date).await?;
    let quantity: i64 = book.iter().map(|a| a.share_count).sum();
    ensure!(
        quantity > 0 || per_share_ore == 0,
        "aksjeeierboken er tom den {decided_date} — registrer stiftelsen først"
    );
    let total_ore = quantity
        .checked_mul(per_share_ore)
        .context("utbyttebeløpet er urimelig stort")?;
    ensure!(
        expected_total_ore.is_none_or(|e| e == total_ore),
        "Aksjeeierboken har endret seg siden du så over utbyttet. Se over det på nytt."
    );
    let split = book
        .iter()
        .filter(|a| a.share_count > 0)
        .map(|a| (a.name.clone(), a.share_count, a.share_count * per_share_ore))
        .collect();

    let accounts_year = regnmed_core::fiscal_year::of(decided_date) - 1;
    let accrual = open_accrual(pool, company_id, accounts_year).await?;
    let kind = kind.unwrap_or(if accrual.is_some() {
        "ordinary"
    } else {
        "additional"
    });
    let accrual = match kind {
        "ordinary" => Some(accrual.with_context(|| {
            format!(
                "Regnskapet for {accounts_year} har ikke satt av noe utbytte som gjenstår å vedta. \
                 Registrer det som tilleggsutbytte."
            )
        })?),
        "additional" | "extraordinary" => None,
        other => anyhow::bail!("ukjent utbyttetype «{other}»"),
    };
    ensure!(
        per_share_ore > 0 || accrual.is_some(),
        "Utbytte per aksje må være positivt"
    );
    let posted_ore = total_ore - accrual.as_ref().map_or(0, |a| a.amount_ore);
    let draft = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: decided_date,
        description: if per_share_ore == 0 {
            format!("Foreslått utbytte for {accounts_year} ikke vedtatt {decided_date}")
        } else {
            format!("Utbytte, vedtatt {decided_date}")
        },
        reverses: None,
        entries: vec![
            EntryDraft {
                account_number: ACCOUNT_OTHER_EQUITY.into(),
                amount: Ore(posted_ore),
                vat_code: None,
                description: Some(
                    if accrual.is_some() {
                        "Vedtatt utbytte mot avsatt"
                    } else {
                        "Avsatt utbytte"
                    }
                    .into(),
                ),
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: ACCOUNT_DIVIDEND_PAYABLE.into(),
                amount: Ore(-posted_ore),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
        ],
    };
    let mut tx = pool.begin().await?;
    let voucher_id = if posted_ore == 0 {
        None
    } else {
        draft.validate().map_err(|e| anyhow::anyhow!("{e}"))?;
        Some(
            post_voucher_in(&mut tx, company_id, &draft, created_by)
                .await?
                .id,
        )
    };

    let id = Uuid::new_v4();
    sqlx::query(
        "insert into dividend
             (id, company_id, besluttet_dato, per_aksje_ore, note, voucher_id, created_by,
              kind, accrual_year)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(id)
    .bind(company_id)
    .bind(decided_date)
    .bind(per_share_ore)
    .bind(note)
    .bind(voucher_id)
    .bind(created_by)
    .bind(kind)
    .bind(accrual.map(|a| a.year))
    .execute(&mut *tx)
    .await?;
    if preview {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }

    Ok(DividendResolution {
        id,
        decided_date,
        per_share_ore,
        total_ore,
        kind: kind.to_string(),
        voucher_id: voucher_id.filter(|_| !preview),
        posted_ore,
        note: note.map(str::to_string),
        created_by: created_by.to_string(),
        split,
    })
}

pub async fn list_dividends(
    pool: &PgPool,
    company_id: Uuid,
    year: Option<i32>,
) -> Result<Vec<DividendResolution>> {
    let rows = sqlx::query(
        "select id, besluttet_dato, per_aksje_ore, note, voucher_id, created_by, kind
         from dividend
         where company_id = $1 and ($2::int is null or extract(year from besluttet_dato) = $2)
         order by besluttet_dato desc",
    )
    .bind(company_id)
    .bind(year)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let date: NaiveDate = r.get("besluttet_dato");
        let per_aksje: i64 = r.get("per_aksje_ore");
        let quantity: i64 = aksjeeierbok(pool, company_id, date)
            .await?
            .iter()
            .map(|a| a.share_count)
            .sum();
        out.push(DividendResolution {
            id: r.get("id"),
            decided_date: date,
            per_share_ore: per_aksje,
            total_ore: quantity * per_aksje,
            kind: r.get("kind"),
            voucher_id: r.get("voucher_id"),
            posted_ore: 0,
            note: r.get("note"),
            created_by: r.get("created_by"),
            split: Vec::new(),
        });
    }
    Ok(out)
}

// ------------------------------------------------------------- oppgaven

/// Everything the RF-1086 filing needs, built from the aksjeeierbok.
pub struct ReturnSet {
    pub main_form: tax_return::MainForm,
    pub underskjemaer: Vec<(Uuid, tax_return::SubForm)>,
}

/// Builds the year's oppgave. Amounts come from the aksjebok, not from
/// anything the user retypes for the filing.
pub async fn build_return(pool: &PgPool, company_id: Uuid, year: i32) -> Result<ReturnSet> {
    let company = sqlx::query("select orgnr, name, address, email from company where id = $1")
        .bind(company_id)
        .fetch_optional(pool)
        .await?
        .context("no such company")?;
    let orgnumber: String = company.get("orgnr");
    // The address is free text with us; the oppgave wants it split. The
    // same rule EHF uses, in one place.
    let (gate, postal_code, postal_city) = crate::ehf::split_address(company.get("address"));

    // The fiscal year is the calendar year (docs/regelverk.md, #52) — and
    // for the aksjonærregisteroppgave it is the inntektsår that governs
    // anyway.
    let last_this_year = NaiveDate::from_ymd_opt(year, 12, 31).context("ugyldig år")?;

    let book = aksjeeierbok(pool, company_id, last_this_year).await?;
    ensure!(
        !book.is_empty(),
        "aksjeeierboken er tom — registrer aksjonærene og stiftelsen før oppgaven"
    );

    let mut dividend_rows = list_dividends(pool, company_id, Some(year)).await?;
    // A rejected proposal distributed nothing.
    dividend_rows.retain(|d| d.per_share_ore > 0);

    let mut shares_this_year = 0i64;
    let mut shares_last_year = 0i64;
    let mut new_issues: Vec<tax_return::NewIssue> = Vec::new();
    let mut underskjemaer = Vec::new();

    // The nominal value is known through the events only when somebody
    // registered the stiftelse with an amount; otherwise it stands at
    // zero and the company must fill it in. The share capital is derived
    // from count x nominal value.
    let nominal_value_ore = nominal_value_ore(pool, company_id).await?;

    for a in &book {
        let events = hendelser_for(pool, a.id).await?;
        let bevegelse: YearMovement = regnmed_core::share_register::year_movement(&events, year);
        // Registered but no shares at either end of the year and no
        // movement in it: not a shareholder that year, so no underskjema.
        if bevegelse.opening == 0
            && bevegelse.closing == 0
            && !events.iter().any(|h| h.date.year() == year)
        {
            continue;
        }
        shares_this_year += bevegelse.closing;
        shares_last_year += bevegelse.opening;

        // Same rows, same order as `hendelser_for`, so they pair by index.
        let counterparties = counterparties_for(pool, a.id).await?;
        let mut movements = Vec::new();
        for (h, counterparty) in events.iter().zip(&counterparties) {
            if h.date.year() != year {
                continue;
            }
            // Filed only where Skatteetaten requires it (transfers with
            // continuity); the renderer refuses when it is missing.
            let counterparty = match (h.type_.counterparty_required(), counterparty) {
                (Some(_), Some(id)) => filing_id(pool, *id).await?,
                _ => None,
            };
            movements.push(tax_return::ShareMovement {
                date: h.date,
                type_: h.type_,
                quantity: h.quantity,
                amount_ore: h.consideration_ore,
                counterparty,
            });
            // New issues are reported at company level too (post 9).
            if h.type_.is_new_issue() {
                new_issues.push(tax_return::NewIssue {
                    date: h.date,
                    type_: h.type_,
                    new_shares: h.quantity,
                    shares_after: 0, // fylles når totalen er kjent
                    nominal_value_ore,
                    share_premium_ore: 0,
                });
            }
        }

        let dividend = dividend_rows
            .iter()
            .filter_map(|u| {
                let eid = regnmed_core::share_register::holding(&events, u.decided_date);
                (eid > 0).then_some(tax_return::DividendEntry {
                    date: u.decided_date,
                    amount_ore: eid * u.per_share_ore,
                    share_count: eid,
                })
            })
            .collect();

        underskjemaer.push((
            a.id,
            tax_return::SubForm {
                orgnumber: orgnumber.clone(),
                inntektsar: year,
                id: aksjonaerid(pool, a).await?,
                name: a.name.clone(),
                address: a.address.clone(),
                postal_code: a.postal_code.clone(),
                postal_city: a.postal_city.clone(),
                country_code: a.country_code.clone(),
                share_count: tax_return::PriorYear {
                    last_year: bevegelse.opening,
                    this_year: bevegelse.closing,
                },
                dividend,
                movements,
            },
        ));
    }

    // "Antall aksjer etter stiftelse/nyemisjon" is the total ON THE
    // EVENT'S DATE, not at year end. With one emisjon they are the same
    // number; with two, the year-end total would be wrong for the first.
    new_issues.sort_by_key(|n| n.date);
    for n in &mut new_issues {
        n.shares_after = aksjeeierbok(pool, company_id, n.date)
            .await?
            .iter()
            .map(|a| a.share_count)
            .sum();
    }

    let share_capital = tax_return::PriorYear {
        last_year: shares_last_year * nominal_value_ore,
        this_year: shares_this_year * nominal_value_ore,
    };

    Ok(ReturnSet {
        main_form: tax_return::MainForm {
            company: tax_return::Company {
                orgnumber,
                name: company.get("name"),
                address: gate,
                postal_code,
                postal_city,
                contact_name: None,
                contact_email: company.get("email"),
            },
            inntektsar: year,
            share_capital,
            nominal_value_ore: tax_return::PriorYear {
                last_year: nominal_value_ore,
                this_year: nominal_value_ore,
            },
            share_count: tax_return::PriorYear {
                last_year: shares_last_year,
                this_year: shares_this_year,
            },
            paid_in_share_capital: share_capital,
            share_premium: tax_return::PriorYear::default(),
            dividend: dividend_rows
                .iter()
                .map(|u| tax_return::Distribution {
                    date: u.decided_date,
                    per_share_ore: u.per_share_ore,
                    total_ore: u.total_ore,
                })
                .collect(),
            new_issues,
        },
        underskjemaer,
    })
}

/// Resolves the identifier the oppgave files under.
///
/// The fødselsnummer is read HERE, straight from the table, and not
/// carried on [`Aksjonaer`] — that struct is what the aksjeeierbok and
/// the portal show, and per aksjeloven §4-5 it holds only the birth
/// date. The number exists for one purpose, and takes one path.
/// The counterparty of each of the shareholder's events, in
/// `hendelser_for`'s order (including the rows it skips, so the two zip).
async fn counterparties_for(pool: &PgPool, shareholder_id: Uuid) -> Result<Vec<Option<Uuid>>> {
    let rows = sqlx::query(
        "select type, motpart_id from share_event
         where shareholder_id = $1 order by dato, created_at",
    )
    .bind(shareholder_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .filter(|r| TransactionType::from_slug(&r.get::<String, _>("type")).is_some())
        .map(|r| r.get("motpart_id"))
        .collect())
}

/// How the oppgave names a shareholder: organisasjonsnummer, utenlandsk
/// aksjonær-ID or fødselsnummer.
async fn filing_id(
    pool: &PgPool,
    shareholder_id: Uuid,
) -> Result<Option<tax_return::ShareholderId>> {
    let r =
        sqlx::query("select orgnr, utenlandsk_id, fodselsnummer from shareholder where id = $1")
            .bind(shareholder_id)
            .fetch_one(pool)
            .await?;
    Ok(if let Some(o) = r.get::<Option<String>, _>("orgnr") {
        Some(tax_return::ShareholderId::Organisasjonsnummer(o))
    } else if let Some(u) = r.get::<Option<String>, _>("utenlandsk_id") {
        Some(tax_return::ShareholderId::Foreign(u))
    } else {
        r.get::<Option<String>, _>("fodselsnummer")
            .map(tax_return::ShareholderId::Nin)
    })
}

async fn aksjonaerid(pool: &PgPool, a: &Shareholder) -> Result<Option<tax_return::ShareholderId>> {
    filing_id(pool, a.id).await
}

/// Pålydende per aksje, derived from the founding event when it carries
/// an amount. Zero when unknown — better an obvious zero the filer must
/// correct than an invented number.
async fn nominal_value_ore(pool: &PgPool, company_id: Uuid) -> Result<i64> {
    let row = sqlx::query(
        "select antall, belop_ore from share_event
         where company_id = $1 and type = 'stiftelse' and belop_ore is not null
         order by dato limit 1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some(r) => {
            let quantity: i64 = r.get("antall");
            let amount: i64 = r.get("belop_ore");
            if quantity > 0 { amount / quantity } else { 0 }
        }
        None => 0,
    })
}
