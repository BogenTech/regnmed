//! A firm pays for its clients' subscriptions (#423, docs/abonnement.md §8).
//!
//! Coverage (`abonnement`) still decides whether a company is covered and
//! on which plan; this module only decides WHO IS BILLED. The payer of a
//! month is the one in force on the 1st, which is when the monthly run
//! reads it, so a change of payer mid-month never bills a month twice.
//!
//! Paying gives the firm no rights: nothing here is read by the access
//! guard, and taking over requires an engagement that already exists.

use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, NaiveDate};
use sqlx::{PgConnection, PgPool, Row};
use uuid::Uuid;

use crate::subscription::{
    output_vat, party_by_orgnumber, prepare_ops_company, price_on, subscription_draft,
};

/// The first day of the month after `date`.
pub(crate) fn next_first(date: NaiveDate) -> NaiveDate {
    let (y, m) = if date.month() == 12 {
        (date.year() + 1, 1)
    } else {
        (date.year(), date.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1).expect("the first of a month exists")
}

/// The firm that pays, or will pay, for a company.
#[derive(Debug, Clone)]
pub struct Payer {
    pub firm_id: Uuid,
    pub firm_name: String,
    pub valid_from: NaiveDate,
    /// Set once the firm has let go: the first day it no longer pays.
    pub valid_to: Option<NaiveDate>,
}

/// The payer row in force on `date`, or the next one to start. A row the
/// firm has let go of is still returned until it runs out, so the client
/// can see the date it ends.
pub async fn payer_for<'e>(
    db: impl sqlx::PgExecutor<'e>,
    company_id: Uuid,
    date: NaiveDate,
) -> Result<Option<Payer>> {
    let row = sqlx::query(
        "select p.firm_id, f.name, p.valid_from, p.valid_to
         from subscription_payer p join firm f on f.id = p.firm_id
         where p.company_id = $1 and (p.valid_to is null or p.valid_to > $2)
         order by p.valid_from limit 1",
    )
    .bind(company_id)
    .bind(date)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| Payer {
        firm_id: r.get("firm_id"),
        firm_name: r.get("name"),
        valid_from: r.get("valid_from"),
        valid_to: r.get("valid_to"),
    }))
}

/// Does a firm pay for the company now or from a later date? A company
/// whose payer has let go no longer counts: it may start its own
/// subscription and change plan again.
pub async fn firm_pays(pool: &PgPool, company_id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from subscription_payer
                       where company_id = $1 and valid_to is null)",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?)
}

/// Does the company's coverage go on with no end date? After a firm lets
/// go it does not (the client signs up itself); after the client takes
/// payment back it does (the client is billed).
pub async fn coverage_continues(pool: &PgPool, company_id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from abonnement where company_id = $1 and valid_to is null)",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?)
}

/// The firm takes over the subscription of a client it has an active
/// engagement with. Returns the day the firm starts paying: today.
///
/// The client keeps its plan when it has coverage. A client without
/// coverage (trial, or lapsed) gets coverage on `plan` from the same day,
/// so a lapsed client is open again at once. The month the takeover lands
/// in stays with whoever was billed for it on the 1st; the firm is billed
/// from the next 1st.
///
/// A client paying by card through Stripe is refused: Stripe owns that
/// renewal, so the client cancels first and the firm takes over when the
/// paid card period has run out.
pub async fn take_over(
    pool: &PgPool,
    firm_id: Uuid,
    company_id: Uuid,
    plan: Option<&str>,
    today: NaiveDate,
    by: &str,
) -> Result<NaiveDate> {
    let mut tx = pool.begin().await?;
    // Serializes takeovers and releases for one company.
    sqlx::query("select id from company where id = $1 for update")
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?
        .context("ukjent selskap")?;
    let engaged: bool = sqlx::query_scalar(
        "select exists(select 1 from engagement
                       where firm_id = $1 and company_id = $2
                         and valid_from <= $3 and (valid_to is null or valid_to > $3))",
    )
    .bind(firm_id)
    .bind(company_id)
    .bind(today)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        engaged,
        "byrået har ikke et aktivt oppdrag for selskapet, og kan derfor ikke betale for det"
    );
    let card: bool = sqlx::query_scalar(
        "select exists(select 1 from abonnement_stripe
                       where company_id = $1 and canceled_at is null)",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        !card,
        "selskapet betaler abonnementet med kort. Selskapet må si opp kortabonnementet først; \
         byrået kan overta når den betalte perioden er ute"
    );
    let open: Option<(Uuid, String)> = sqlx::query_as(
        "select p.firm_id, f.name from subscription_payer p join firm f on f.id = p.firm_id
         where p.company_id = $1 and p.valid_to is null",
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((payer, name)) = open {
        if payer == firm_id {
            bail!("byrået betaler allerede for selskapet");
        }
        bail!("{name} betaler allerede for selskapet");
    }
    // A firm that let go pays to the end of its month. Taking over before
    // then would leave a payer that never starts, and coverage the client
    // would be billed for, so the next firm takes over from that day.
    let running_out: Option<(String, NaiveDate)> = sqlx::query_as(
        "select f.name, p.valid_to from subscription_payer p join firm f on f.id = p.firm_id
         where p.company_id = $1 and p.valid_to > $2",
    )
    .bind(company_id)
    .bind(today)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((name, until)) = running_out {
        bail!("{name} betaler for abonnementet til {until}; byrået kan overta fra den dagen");
    }
    let from = today;
    // A plan change waiting for the 1st (a downgrade) starts a coverage row
    // in the future. Letting go before it starts could only shorten that row
    // to one day, which would bill the client a month it never agreed to.
    let pending: Option<NaiveDate> = sqlx::query_scalar(
        "select min(valid_from) from abonnement where company_id = $1 and valid_from > $2",
    )
    .bind(company_id)
    .bind(today)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(starts) = pending {
        bail!(
            "selskapet har et pakkebytte som trer i kraft {starts}; byrået kan overta fra den dagen"
        );
    }

    let covered: bool = sqlx::query_scalar(
        "select exists(select 1 from abonnement where company_id = $1 and valid_to is null)",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await?;
    if !covered {
        let plan = plan
            .context("selskapet har ikke et abonnement ennå, så byrået må velge pakke for det")?;
        price_on(pool, plan, from).await?;
        // Coverage that ends later (a card period running out) is not
        // overlapped; the firm's coverage continues from its end.
        let coverage_end: Option<NaiveDate> =
            sqlx::query_scalar("select max(valid_to) from abonnement where company_id = $1")
                .bind(company_id)
                .fetch_one(&mut *tx)
                .await?;
        sqlx::query(
            "insert into abonnement (id, company_id, plan, valid_from, valid_to, note, created_by)
             values ($1,$2,$3,$4,null,$5,$6)",
        )
        .bind(Uuid::new_v4())
        .bind(company_id)
        .bind(plan)
        .bind(coverage_end.map_or(from, |d| d.max(from)))
        .bind(format!(
            "byrået betaler for abonnementet (#423), tatt over av {by}"
        ))
        .bind(by)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "insert into subscription_payer (id, company_id, firm_id, valid_from, created_by)
         values ($1,$2,$3,$4,$5)",
    )
    .bind(Uuid::new_v4())
    .bind(company_id)
    .bind(firm_id)
    .bind(from)
    .bind(by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(from)
}

/// Who lets go of a firm-paid subscription, which decides what happens to
/// the client's coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    /// The firm stops paying, or its engagement ended. The client never
    /// agreed to pay, so its coverage ends with the firm's last month and
    /// the ordinary grace period runs from there: 14 days, then changes
    /// are blocked, never reading or export.
    Firm,
    /// The client's own admin takes the subscription back and so agrees
    /// to pay: coverage continues and the client is billed from the next 1st.
    Client,
}

/// Ends the open payer row at the next 1st: the firm pays for the month it
/// was billed for, and nothing after. Returns that day, or None when no
/// firm pays (for the given firm, when one is named).
pub async fn release(
    pool: &PgPool,
    company_id: Uuid,
    firm_id: Option<Uuid>,
    who: Release,
    today: NaiveDate,
    by: &str,
) -> Result<Option<NaiveDate>> {
    let mut tx = pool.begin().await?;
    let ended = release_in(&mut tx, company_id, firm_id, who, today, by).await?;
    tx.commit().await?;
    Ok(ended)
}

/// [`release`] inside the caller's transaction (the engagement's end).
pub async fn release_in(
    conn: &mut PgConnection,
    company_id: Uuid,
    firm_id: Option<Uuid>,
    who: Release,
    today: NaiveDate,
    by: &str,
) -> Result<Option<NaiveDate>> {
    let end = next_first(today);
    let ended: Option<NaiveDate> = sqlx::query_scalar(
        "update subscription_payer set valid_to = greatest($3, valid_from + 1), ended_by = $4
         where company_id = $1 and valid_to is null and ($2::uuid is null or firm_id = $2)
         returning valid_to",
    )
    .bind(company_id)
    .bind(firm_id)
    .bind(end)
    .bind(by)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(ended) = ended else {
        return Ok(None);
    };
    if who == Release::Firm {
        sqlx::query(
            "update abonnement set valid_to = greatest($2, valid_from + 1)
             where company_id = $1 and valid_to is null",
        )
        .bind(company_id)
        .bind(ended)
        .execute(&mut *conn)
        .await?;
    }
    Ok(Some(ended))
}

/// Where the firm's invoice goes.
#[derive(Debug, Clone, Default)]
pub struct BillingContact {
    pub email: Option<String>,
    pub address: Option<String>,
}

pub async fn billing_contact(pool: &PgPool, firm_id: Uuid) -> Result<BillingContact> {
    let (email, address): (Option<String>, Option<String>) =
        sqlx::query_as("select invoice_email, address from firm where id = $1")
            .bind(firm_id)
            .fetch_optional(pool)
            .await?
            .context("ukjent byrå")?;
    Ok(BillingContact { email, address })
}

pub async fn set_billing_contact(
    pool: &PgPool,
    firm_id: Uuid,
    contact: &BillingContact,
) -> Result<()> {
    let clean = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let email = clean(&contact.email);
    if let Some(email) = &email {
        ensure!(
            email.contains('@') && !email.starts_with('@') && !email.ends_with('@'),
            "«{email}» ser ikke ut som en e-postadresse"
        );
    }
    sqlx::query("update firm set invoice_email = $2, address = $3 where id = $1")
        .bind(firm_id)
        .bind(email)
        .bind(clean(&contact.address))
        .execute(pool)
        .await?;
    Ok(())
}

/// One client in the firm's billing overview.
#[derive(Debug)]
pub struct ClientBilling {
    pub company_id: Uuid,
    pub name: String,
    pub orgnumber: String,
    /// The plan of the open coverage row, when there is one.
    pub plan: Option<String>,
    /// Pays by card through Stripe, so the firm cannot take over yet.
    pub card: bool,
    /// Who pays now or next: this firm, another firm, or none (the client
    /// itself, or nobody during a trial).
    pub payer: Option<Payer>,
}

/// The firm's clients (active engagements) and anyone the firm still pays
/// for, with who pays for each.
pub async fn clients(pool: &PgPool, firm_id: Uuid, today: NaiveDate) -> Result<Vec<ClientBilling>> {
    let rows = sqlx::query(
        "select c.id, c.name, c.orgnr,
                (select a.plan from abonnement a
                  where a.company_id = c.id and a.valid_to is null
                  order by a.valid_from desc limit 1) as plan,
                exists(select 1 from abonnement_stripe s
                       where s.company_id = c.id and s.canceled_at is null) as card
         from company c
         where exists(select 1 from engagement e
                      where e.firm_id = $1 and e.company_id = c.id
                        and e.valid_from <= $2 and (e.valid_to is null or e.valid_to > $2))
            or exists(select 1 from subscription_payer p
                      where p.firm_id = $1 and p.company_id = c.id
                        and (p.valid_to is null or p.valid_to > $2))
         order by c.name",
    )
    .bind(firm_id)
    .bind(today)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let company_id: Uuid = r.get("id");
        out.push(ClientBilling {
            company_id,
            name: r.get("name"),
            orgnumber: r.get("orgnr"),
            plan: r.get("plan"),
            card: r.get("card"),
            payer: payer_for(pool, company_id, today).await?,
        });
    }
    Ok(out)
}

#[derive(Debug)]
pub struct FirmInvoiceOutcome {
    pub firm_id: Uuid,
    pub firm_name: String,
    pub invoice_no: Option<i64>,
    /// Clients on the invoice.
    pub clients: usize,
    pub detail: Option<String>,
}

/// One consolidated invoice per firm for the month `today` falls in, with
/// one line per client the firm paid for on the 1st, in the OPS COMPANY's
/// hovedbok like every other subscription invoice. Idempotent: the run row
/// is unique per firm and month, the line rows per client and month, and
/// both are written in the invoice's own transaction. `only` narrows to one
/// firm (back-billing, tests), like `invoice_month`'s `bare`.
pub async fn invoice_firms_month(
    pool: &PgPool,
    drift: Uuid,
    today: NaiveDate,
    only: Option<Uuid>,
) -> Result<Vec<FirmInvoiceOutcome>> {
    let first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap();
    prepare_ops_company(pool, drift).await?;
    let rows = sqlx::query(
        "select p.firm_id, f.name as firm_name, c.id, c.orgnr, c.name, a.plan
         from subscription_payer p
         join firm f on f.id = p.firm_id
         join company c on c.id = p.company_id
         join abonnement a on a.company_id = c.id
         where p.valid_from <= $1 and (p.valid_to is null or p.valid_to > $1)
           and a.valid_from <= $1 and (a.valid_to is null or a.valid_to > $1)
           and c.id <> $2
           and ($3::uuid is null or p.firm_id = $3)
           and not exists (select 1 from abonnement_stripe s
                            where s.company_id = c.id and s.canceled_at is null)
         order by f.name, f.id, c.name",
    )
    .bind(first)
    .bind(drift)
    .bind(only)
    .fetch_all(pool)
    .await?;

    let mut firms: Vec<(Uuid, String, Vec<Client>)> = Vec::new();
    for r in &rows {
        let firm_id: Uuid = r.get("firm_id");
        let client = Client {
            company_id: r.get("id"),
            orgnumber: r.get("orgnr"),
            name: r.get("name"),
            plan: r.get("plan"),
        };
        match firms.last_mut() {
            Some((id, _, clients)) if *id == firm_id => clients.push(client),
            _ => firms.push((firm_id, r.get("firm_name"), vec![client])),
        }
    }

    let mut outcome = Vec::new();
    for (firm_id, firm_name, clients) in firms {
        let result = invoice_firm(pool, drift, firm_id, &firm_name, &clients, today).await;
        outcome.push(match result {
            Ok(Some((invoice_no, n))) => FirmInvoiceOutcome {
                firm_id,
                firm_name,
                invoice_no: Some(invoice_no),
                clients: n,
                detail: None,
            },
            Ok(None) => FirmInvoiceOutcome {
                firm_id,
                firm_name,
                invoice_no: None,
                clients: 0,
                detail: Some("hoppet over".into()),
            },
            Err(e) => FirmInvoiceOutcome {
                firm_id,
                firm_name,
                invoice_no: None,
                clients: 0,
                detail: Some(format!("{e:#}")),
            },
        });
    }
    Ok(outcome)
}

struct Client {
    company_id: Uuid,
    orgnumber: String,
    name: String,
    plan: String,
}

async fn invoice_firm(
    pool: &PgPool,
    drift: Uuid,
    firm_id: Uuid,
    firm_name: &str,
    clients: &[Client],
    today: NaiveDate,
) -> Result<Option<(i64, usize)>> {
    let (year, month) = (today.year(), today.month() as i32);
    let done: bool = sqlx::query_scalar(
        "select exists(select 1 from firm_subscription_run
                       where firm_id = $1 and year = $2 and month = $3)",
    )
    .bind(firm_id)
    .bind(year)
    .bind(month)
    .fetch_one(pool)
    .await?;
    if done {
        return Ok(None);
    }
    let orgnumber: String = sqlx::query_scalar("select orgnr from firm where id = $1")
        .bind(firm_id)
        .fetch_one(pool)
        .await?;
    let contact = billing_contact(pool, firm_id).await?;
    ensure!(
        contact.address.is_some(),
        "byrået mangler fakturaadresse — salgsdokumentet krever den (bokføringsforskriften §5-1-2)"
    );
    let party_no = party_by_orgnumber(pool, drift, &orgnumber, firm_name, contact.address).await?;
    let (vat_code, _) = output_vat(pool, drift, today).await?;
    let period = format!(
        "{} {}",
        regnmed_core::invoice::month_name(today.month()),
        today.year()
    );

    let mut billed = Vec::new();
    for c in clients {
        // The client billed itself for this month (#423: the payer changed
        // between two runs on the 1st).
        let own: bool = sqlx::query_scalar(
            "select exists(select 1 from abonnement_faktura_run
                           where company_id = $1 and ar = $2 and maned = $3)",
        )
        .bind(c.company_id)
        .bind(year)
        .bind(month)
        .fetch_one(pool)
        .await?;
        let price = price_on(pool, &c.plan, today).await?;
        if own || price == 0 {
            continue;
        }
        billed.push((c, price));
    }
    if billed.is_empty() {
        return Ok(None);
    }

    let mut draft = subscription_draft(party_no, today, String::new(), 0, vat_code.clone());
    let template = draft.lines.pop().expect("the draft has one line");
    draft.lines = billed
        .iter()
        .map(|(c, price)| crate::invoice::InvoiceLineDraft {
            description: format!(
                "regnmed {} — {} ({}), {period}",
                c.plan, c.name, c.orgnumber
            ),
            unit_price_ore: *price,
            ..template.clone()
        })
        .collect();

    let mut tx = pool.begin().await?;
    let issued = crate::invoice::create_invoice_in(
        pool,
        &mut tx,
        drift,
        &draft,
        "abonnement for byråets klienter (regnmed abonnement-faktura)",
        None,
    )
    .await?;
    let run_id = Uuid::new_v4();
    let written = async {
        sqlx::query(
            "insert into firm_subscription_run (id, firm_id, year, month, invoice_id)
             values ($1,$2,$3,$4,$5)",
        )
        .bind(run_id)
        .bind(firm_id)
        .bind(year)
        .bind(month)
        .bind(issued.invoice_id)
        .execute(&mut *tx)
        .await?;
        for (c, price) in &billed {
            sqlx::query(
                "insert into firm_subscription_line
                     (id, run_id, company_id, year, month, plan, price_ore)
                 values ($1,$2,$3,$4,$5,$6,$7)",
            )
            .bind(Uuid::new_v4())
            .bind(run_id)
            .bind(c.company_id)
            .bind(year)
            .bind(month)
            .bind(&c.plan)
            .bind(price)
            .execute(&mut *tx)
            .await?;
        }
        Ok::<_, sqlx::Error>(())
    }
    .await;
    if let Err(e) = &written
        && e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505")
    {
        // A parallel run got the month first; ours rolls back with tx.
        return Ok(None);
    }
    written?;
    tx.commit().await?;
    Ok(Some((issued.invoice_no, billed.len())))
}

#[cfg(test)]
mod tests {
    use super::next_first;
    use chrono::NaiveDate;

    #[test]
    fn the_firm_pays_until_the_next_first() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
        assert_eq!(next_first(d(2026, 12, 7)), d(2027, 1, 1));
        assert_eq!(next_first(d(2026, 1, 31)), d(2026, 2, 1));
        assert_eq!(next_first(d(2026, 3, 1)), d(2026, 4, 1));
    }
}
