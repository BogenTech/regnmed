mod job_watch;
mod work;

use anyhow::{Context, Result};
use chrono::Utc;
use clap::{Parser, Subcommand};
use regnmed_core::Ore;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use uuid::Uuid;

#[derive(Parser)]
#[command(name = "regnmed", about = "regnmed ledger administration", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run pending database migrations
    Migrate,
    /// Re-walk and verify voucher hash chains against the stored hashes
    VerifyLedger {
        /// Company id; verifies every company when omitted
        #[arg(long)]
        company: Option<Uuid>,
        /// Afterwards, pass or fail, drop the restored copy being verified.
        /// Refused for any database other than `regnmed_restore_check`.
        #[arg(long)]
        drop_restore_copy: bool,
    },
    /// Create a demo company, post vouchers, attempt tampering, verify (dev only)
    Demo,
    /// Move every document still stored in the database to the object store
    /// (BLOB_S3_*): write, read back, compare, then empty the row's content
    /// (docs/blob-store.md). Safe to re-run and to interrupt.
    OffloadDocuments,
    /// Run background jobs (docs/jobs.md): listen on the job queue and
    /// sweep for jobs it missed. Run as many replicas as the load needs.
    Work {
        /// Jobs this process runs at once (default: JOB_CONCURRENCY, else 2).
        #[arg(long)]
        concurrency: Option<usize>,
        /// Run what is waiting, then exit.
        #[arg(long)]
        once: bool,
    },
    /// Snapshot every company's chain head under one Merkle root and, when
    /// ANCHOR_TSA_URL is set, witness the root with an RFC 3161 timestamp
    /// (docs/anchoring.md). Run periodically (cron/CronJob).
    Anchor,
    /// Judge every CronJob in this namespace and record one healthy bit for
    /// the external monitor (docs/deploy.md). Runs inside the cluster.
    JobWatch,
    /// Generate every due repeterende faktura across all companies
    /// (docs/faktura.md, #30). Run daily (cron/CronJob).
    GenerateInvoices,
    /// Post every due monthly avskrivning across all companies
    /// (docs/anlegg.md, #40). Run monthly (cron/CronJob).
    Depreciate,
    /// Post every due month of every periodisering across all companies
    /// (docs/periodisering.md, #87). Run monthly (cron/CronJob).
    #[command(name = "periodiser")]
    Accrue,
    /// Start or end a company's abonnement (ops, docs/abonnement.md,
    /// #65). There is no API route for this — the abonnement is driven by
    /// ops, like migrate and anchor.
    #[command(name = "abonnement")]
    Subscription {
        /// Company id (or use --orgnr)
        #[arg(long)]
        company: Option<Uuid>,
        /// Organization number of the company
        #[arg(long = "orgnr")]
        orgnumber: Option<String>,
        /// "tegn" starts coverage from today; "avslutt" sets the end
        /// date (exclusive) on the open coverage
        #[arg(long)]
        aksjon: String,
        /// Plan (default "standard")
        #[arg(long, default_value = "standard")]
        plan: String,
        /// End date for "avslutt" (YYYY-MM-DD, EXCLUSIVE); defaults to today
        #[arg(long = "til")]
        to: Option<chrono::NaiveDate>,
        /// Agreement/decision reference explaining the row (required for tegn)
        #[arg(long = "note")]
        note: Option<String>,
    },
    /// Show the price list, or add a new dated price row
    /// (docs/abonnement.md §4). The price is data: a change is a new row
    /// with its kilde, never a rewrite — existing rows stand as history,
    /// and the faktura uses the price in force on the invoicing day.
    #[command(name = "abonnement-pris")]
    SubscriptionPrice {
        /// Plan (omit everything to just show the price list)
        #[arg(long)]
        plan: Option<String>,
        /// New price in ØRE per month excl. mva (9900 = 99 kr)
        #[arg(long = "pris-ore")]
        pris_ore: Option<i64>,
        /// Date the new price applies from (YYYY-MM-DD); defaults to today
        #[arg(long = "fra")]
        from: Option<chrono::NaiveDate>,
        /// Decision reference (required when a price is set)
        #[arg(long = "kilde")]
        source: Option<String>,
        /// Confirm a new price for a plan companies are on today; it changes
        /// what they pay (the console asks the same)
        #[arg(long = "bekreft-eksisterende")]
        confirm_existing: bool,
    },
    /// Invoice the current month for every company with coverage, into
    /// the OPS COMPANY's hovedbok (docs/abonnement.md, #65). Idempotent;
    /// run monthly (cron/CronJob). The ops company is named by --orgnr or
    /// REGNMED_DRIFT_ORGNR.
    #[command(name = "abonnement-faktura")]
    SubscriptionInvoice {
        /// Organization number of the ops company (or REGNMED_DRIFT_ORGNR)
        #[arg(long = "orgnr")]
        orgnumber: Option<String>,
        /// Invoice only this customer company (orgnr) — back-billing
        #[arg(long = "bare-orgnr")]
        bare_orgnumber: Option<String>,
    },
    /// Automatic abonnement follow-up (#75, docs/abonnement.md §5.3):
    /// mail unsent abonnement invoices, take the next purring step on
    /// overdue ones, end coverage on prolonged non-payment, and restore
    /// it when the payment lands. Idempotent; run daily (CronJob).
    /// Sending needs NATS_URL — without it the bookkeeping steps still
    /// run and the unsent mail is reported as failure.
    #[command(name = "abonnement-oppfolging")]
    SubscriptionFollowUp {
        /// Organization number of the ops company (or REGNMED_DRIFT_ORGNR)
        #[arg(long = "orgnr")]
        orgnumber: Option<String>,
    },
    /// E-mail every company bound by an earlier version of the customer
    /// terms about the current one (docs/kundevilkar.md §14.1,
    /// docs/vilkar-teknisk.md). Each company is told once per version;
    /// run daily (CronJob). Needs NATS_URL and PORTAL_BASE_URL.
    TermsNotice,
    /// Delete the data of companies closed 90 days ago, and warn those due in
    /// 30 days (docs/personvern.md §6, terms §14.6). Also removes what earlier
    /// deletions left in the object store and at the Peppol provider. Run
    /// nightly (CronJob). Needs NATS_URL and PORTAL_BASE_URL.
    DeleteTerminated,
    /// E-mail each person a digest of what was written to them in
    /// Meldinger and is still unread (docs/meldinger.md §14): at most one an
    /// hour, never the text. Run every 10 minutes (CronJob). Needs NATS_URL
    /// and PORTAL_BASE_URL.
    #[command(name = "chat-digest")]
    ChatDigest,
    /// Grant a platform role (docs/auth.md §8). This is the BOOTSTRAP
    /// path: the first systemadmin cannot arrive through an API only
    /// systemadmins may call. Time-limited by design — --til is required.
    PlatformGrant {
        /// E-mail address of the person (they must have logged in once)
        #[arg(long)]
        email: String,
        /// "systemadmin" or "support"
        #[arg(long)]
        role: String,
        /// Expiry date (YYYY-MM-DD, EXCLUSIVE) — platform roles always end
        #[arg(long = "til")]
        to: chrono::NaiveDate,
        /// Why this person holds the role (appointment/case reference)
        #[arg(long = "notat")]
        note: String,
    },
    /// Release a person's ID-porten binding for mva filing (docs/mva.md), so
    /// their next sign-in binds anew. Adds a row: the old binding stays.
    #[command(name = "idporten-rebind")]
    IdportenRebind {
        /// The regnmed person id
        #[arg(long)]
        person: Uuid,
        /// The ID-porten issuer the binding is for
        #[arg(long)]
        issuer: String,
        /// The ID-porten client the binding is for
        #[arg(long = "client-id")]
        client_id: String,
        /// Who is doing this
        #[arg(long)]
        operator: String,
        /// Why: the case or written basis
        #[arg(long)]
        reason: String,
    },
    /// List platform role memberships, active and ended
    PlatformList,
    /// End a platform membership with immediate effect
    PlatformEnd {
        /// Membership id (from platform-list)
        #[arg(long)]
        id: Uuid,
    },
    /// Fetch dagskurser from Norges Banks åpne API into the valutakurs
    /// table (docs/valuta.md, #44). Manual rates can always be added
    /// via the API; every row records its kilde.
    FetchRates {
        /// Comma-separated ISO codes, e.g. EUR,USD,SEK
        #[arg(long)]
        currencies: String,
        /// How many recent noteringer to fetch per currency
        #[arg(long, default_value_t = 10)]
        days: u32,
    },
    /// Export Norwegian SAF-T Financial XML for a company (v1.30, or v1.40 for periods from 2027)
    SaftExport {
        /// Company id (or use --orgnr)
        #[arg(long, conflicts_with = "orgnr")]
        company: Option<Uuid>,
        /// Organization number of the company to export
        #[arg(long = "orgnr")]
        orgnumber: Option<String>,
        /// Fiscal year to export (whole calendar year)
        #[arg(long, conflicts_with_all = ["from", "to"])]
        year: Option<i32>,
        /// Start date (YYYY-MM-DD); requires --to
        #[arg(long, requires = "to")]
        from: Option<chrono::NaiveDate>,
        /// End date (YYYY-MM-DD); requires --from
        #[arg(long, requires = "from")]
        to: Option<chrono::NaiveDate>,
        /// Contact person, "Fornavn Etternavn" — the Norwegian SAF-T header
        /// requires one
        #[arg(long)]
        contact: String,
        /// Output file; "-" writes to stdout. Defaults to Skatteetaten's
        /// naming convention: "SAF-T Financial_<orgnr>_<timestamp>.xml"
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// The mva-spesifikasjon: basis and computed tax per standard code
    #[command(name = "mva-report")]
    VatReport {
        /// Company id (or use --orgnr)
        #[arg(long, conflicts_with = "orgnr")]
        company: Option<Uuid>,
        /// Organization number of the company
        #[arg(long = "orgnr")]
        orgnumber: Option<String>,
        /// Year to report
        #[arg(long)]
        year: i32,
        /// VAT period 1-6 (two months); whole year when omitted
        #[arg(long = "termin")]
        period: Option<u8>,
    },
    /// Generate the mva-melding XML for a VAT period. Validation and filing
    /// need a person's ID-porten sign-in, so they happen in the portal
    /// ("Godkjenn og send", docs/mva.md), never from here.
    #[command(name = "mva-melding")]
    VatReturn {
        /// Company id (or use --orgnr)
        #[arg(long, conflicts_with = "orgnr")]
        company: Option<Uuid>,
        /// Organization number of the company
        #[arg(long = "orgnr")]
        orgnumber: Option<String>,
        /// Year of the VAT period
        #[arg(long)]
        year: i32,
        /// VAT period 1-6 (two months)
        #[arg(long = "termin")]
        period: u8,
        /// Output file; "-" writes to stdout
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
}

async fn resolve_company(
    pool: &sqlx::PgPool,
    company: Option<Uuid>,
    orgnumber: Option<&str>,
) -> Result<Uuid> {
    match (company, orgnumber) {
        (Some(id), _) => Ok(id),
        (None, Some(orgnumber)) => regnmed_db::find_company_by_orgnumber(pool, orgnumber)
            .await?
            .with_context(|| format!("no company with orgnr {orgnumber}")),
        (None, None) => anyhow::bail!("pass --company or --orgnr"),
    }
}

async fn verify_ledger(pool: &sqlx::PgPool, company: Option<Uuid>) -> Result<()> {
    let companies = match company {
        Some(id) => vec![id],
        None => regnmed_db::all_company_ids(pool).await?,
    };
    if companies.is_empty() {
        println!("no companies in the database");
    }
    for id in companies {
        let report = regnmed_db::verify_chain(pool, id).await?;
        let attachments = regnmed_db::verify_attachments(pool, id).await?;
        let anchors = regnmed_db::verify_company_anchors(pool, id).await?;
        for problem in &anchors.problems {
            eprintln!("company {id}: ANCHOR MISMATCH — {problem}");
        }
        println!(
            "company {id}: chain OK ({} vouchers, {} attachments, {} anchors verified)",
            report.vouchers_checked, attachments, anchors.snapshots_checked
        );
        anyhow::ensure!(
            anchors.problems.is_empty(),
            "anchored history no longer matches the live chain"
        );
        // The reports read the monthly totals (migration 0072); they
        // must equal the journal they summarize.
        let totals = regnmed_db::verify_month_totals(pool, id).await?;
        for problem in &totals {
            eprintln!("company {id}: MONTH TOTAL MISMATCH — {problem}");
        }
        anyhow::ensure!(
            totals.is_empty(),
            "the monthly totals the reports read disagree with the entries"
        );
    }
    Ok(())
}

/// One company's trouble never stops the next; the job fails at the end if
/// anything did, which is what alerts us.
async fn delete_terminated(pool: &sqlx::PgPool) -> Result<()> {
    let mut failed = 0usize;
    let peppol = regnmed_gov::recommand::Recommand::from_env()?;
    for due in regnmed_db::company_deletion::terminations(pool, None).await? {
        if !due.deletion_due {
            continue;
        }
        match regnmed_db::company_deletion::delete(pool, due.company_id).await {
            Ok(()) => println!("{}: deleted", due.orgnumber),
            Err(e) => {
                println!("{}: NOT deleted: {e:#}", due.orgnumber);
                failed += 1;
            }
        }
    }
    let (removed, expired, errors) =
        regnmed_db::company_deletion::clean_up(pool, peppol.as_ref()).await?;
    println!("{removed} item(s) removed outside the database, {expired} kept record(s) expired");
    for e in &errors {
        println!("not removed: {e:#}");
    }
    failed += errors.len();

    let js = regnmed_mail::connect_from_env()
        .await?
        .context("NATS_URL is not set: the deletion notice cannot be sent")?;
    let portal = std::env::var("PORTAL_BASE_URL")
        .context("PORTAL_BASE_URL is not set: the notice has no link to the export")?;
    for (due, sent) in
        regnmed_mail::deletion_notice::send_deletion_notices(pool, &js, &portal).await?
    {
        match sent {
            Ok(_) => println!("{}: deletion notice sent", due.orgnumber),
            Err(e) => {
                println!("{}: deletion notice NOT sent: {e:#}", due.orgnumber);
                failed += 1;
            }
        }
    }
    anyhow::ensure!(failed == 0, "{failed} step(s) failed");
    Ok(())
}

/// The only database `verify-ledger --drop-restore-copy` may remove.
const RESTORE_COPY: &str = "regnmed_restore_check";

/// Where to connect to drop the copy, or an error if `url` is anything else.
fn restore_copy_maintenance(url: &str) -> Result<sqlx::postgres::PgConnectOptions> {
    let options: sqlx::postgres::PgConnectOptions = url.parse().context("parsing DATABASE_URL")?;
    anyhow::ensure!(
        options.get_database() == Some(RESTORE_COPY),
        "--drop-restore-copy only works on {RESTORE_COPY}"
    );
    Ok(options.database("postgres"))
}

async fn drop_restore_copy_database(maintenance: &sqlx::postgres::PgConnectOptions) -> Result<()> {
    use sqlx::Connection;
    let mut connection = sqlx::PgConnection::connect_with(maintenance).await?;
    sqlx::query("drop database regnmed_restore_check with (force)")
        .execute(&mut connection)
        .await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();

    let url = std::env::var("DATABASE_URL")
        .context("DATABASE_URL is not set — copy .env.example to .env")?;
    let pool = regnmed_db::connect(&url)
        .await
        .context("connecting to database")?;
    // Read the document store's configuration now: a half-configured
    // environment fails here, not halfway through a job.
    let blobs = regnmed_db::blob::blobs();

    match cli.command {
        Command::Work { concurrency, once } => {
            let concurrency = concurrency
                .or_else(|| std::env::var("JOB_CONCURRENCY").ok()?.parse().ok())
                .unwrap_or(2);
            work::run(pool, concurrency, once).await?;
        }
        Command::OffloadDocuments => {
            println!("{}", blobs.describe());
            for (table, count) in regnmed_db::blob::offload_documents(&pool).await? {
                println!("{table}: {count} moved to the object store");
            }
        }
        Command::Migrate => {
            regnmed_db::MIGRATOR.run(&pool).await?;
            println!("migrations up to date");
        }
        Command::VerifyLedger {
            company,
            drop_restore_copy,
        } => {
            // Refused before any work: this flag must never reach a live database.
            let maintenance = drop_restore_copy
                .then(|| restore_copy_maintenance(&url))
                .transpose()?;
            let verified = verify_ledger(&pool, company).await;
            if let Some(maintenance) = maintenance {
                pool.close().await;
                let dropped = drop_restore_copy_database(&maintenance).await;
                match &dropped {
                    Ok(()) => println!("dropped {RESTORE_COPY}"),
                    Err(e) => eprintln!("could not drop {RESTORE_COPY}: {e:#}"),
                }
                verified?;
                dropped?;
            } else {
                verified?;
            }
        }
        Command::Demo => demo(&pool).await?,
        Command::Anchor => anchor(&pool).await?,
        Command::JobWatch => job_watch::run(&pool).await?,
        Command::PlatformGrant {
            email,
            role,
            to,
            note,
        } => {
            let person_id = regnmed_db::person_by_email(&pool, &email)
                .await?
                .context("no person with that e-mail — they must log in once first")?;
            let id =
                regnmed_db::grant_platform_role(&pool, person_id, &role, to, &note, None).await?;
            println!("granted {role} to {email} until {to} (membership {id})");
        }
        Command::IdportenRebind {
            person,
            issuer,
            client_id,
            operator,
            reason,
        } => {
            regnmed_db::vat_filing::rebind_identity(
                &pool, person, &issuer, &client_id, &operator, &reason,
            )
            .await?;
            println!("released the ID-porten binding of {person}; the next sign-in binds it");
        }
        Command::PlatformList => {
            let members = regnmed_db::list_platform_members(&pool).await?;
            if members.is_empty() {
                println!("no platform memberships");
            }
            for m in members {
                println!(
                    "{} {} {} ({}) {} — {}  [{}]",
                    m.id,
                    if m.active { "AKTIV " } else { "avsluttet" },
                    m.name,
                    m.email.as_deref().unwrap_or("-"),
                    m.role,
                    format_args!("{} → {}", m.valid_from, m.valid_to),
                    m.note,
                );
            }
        }
        Command::PlatformEnd { id } => {
            regnmed_db::end_platform_member(&pool, id).await?;
            println!("membership {id} ended (effective immediately)");
        }
        Command::Subscription {
            company,
            orgnumber,
            aksjon,
            plan,
            to,
            note,
        } => {
            let company_id = resolve_company(&pool, company, orgnumber.as_deref()).await?;
            let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
                .fetch_one(&pool)
                .await?;
            match aksjon.as_str() {
                "tegn" => {
                    let note = note
                        .as_deref()
                        .context("tegning krever --note med avtale-/vedtaksreferansen")?;
                    regnmed_db::subscription::open_coverage(
                        &pool,
                        company_id,
                        &plan,
                        today,
                        None,
                        note,
                        "regnmed abonnement",
                    )
                    .await?;
                    println!("abonnement «{plan}» tegnet fra {today} (til videre)");
                }
                "avslutt" => {
                    let to = to.unwrap_or(today);
                    regnmed_db::subscription::close_coverage(&pool, company_id, to).await?;
                    println!("åpen dekning avsluttet — siste dag med dekning er dagen før {to}");
                }
                annet => anyhow::bail!("ukjent --aksjon «{annet}» (bruk tegn eller avslutt)"),
            }
            let status = regnmed_db::subscription::status_for(&pool, company_id).await?;
            println!("status nå: {}", status.slug());
        }
        Command::SubscriptionPrice {
            plan,
            pris_ore,
            from,
            source,
            confirm_existing,
        } => {
            if let (Some(plan), Some(pris_ore)) = (&plan, pris_ore) {
                let source = source
                    .as_deref()
                    .context("en ny pris krever --kilde med vedtaksreferansen")?;
                let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
                    .fetch_one(&pool)
                    .await?;
                let from = from.unwrap_or(today);
                // The console's rules, so the CLI is no way around them.
                match regnmed_db::plans::add_price(
                    &pool,
                    plan,
                    "month",
                    pris_ore,
                    from,
                    today,
                    source,
                    confirm_existing,
                )
                .await?
                {
                    Ok(()) => {}
                    Err(regnmed_db::plans::PriceRefused::InUse(n)) => anyhow::bail!(
                        "{n} selskap er på «{plan}» i dag, og en ny pris endrer hva de betaler; \
                         legg til --bekreft-eksisterende for å fortsette"
                    ),
                    Err(why) => anyhow::bail!("{}", why.message()),
                }
                println!(
                    "ny pris for «{plan}»: {},{:02} kr/mnd eks. mva fra {from}",
                    pris_ore / 100,
                    pris_ore % 100
                );
            } else if plan.is_some() || pris_ore.is_some() || source.is_some() {
                anyhow::bail!("en ny pris krever både --plan, --pris-ore og --kilde");
            }
            println!("prislisten (nyeste rad per plan gjelder fra sin dato):");
            for p in regnmed_db::subscription::list_prices(&pool).await? {
                println!(
                    "  {:10} {:>8},{:02} kr/{}  fra {}  — {}",
                    p.plan,
                    p.price_ore_per_month / 100,
                    p.price_ore_per_month % 100,
                    if p.interval == "year" { "år " } else { "mnd" },
                    p.valid_from,
                    p.source
                );
            }
        }
        Command::SubscriptionInvoice {
            orgnumber,
            bare_orgnumber,
        } => {
            let orgnumber = orgnumber
                .or_else(|| std::env::var("REGNMED_DRIFT_ORGNR").ok())
                .context("pass --orgnr eller sett REGNMED_DRIFT_ORGNR (driftsselskapet)")?;
            let drift = resolve_company(&pool, None, Some(&orgnumber)).await?;
            let bare = match bare_orgnumber.as_deref() {
                Some(o) => Some(resolve_company(&pool, None, Some(o)).await?),
                None => None,
            };
            let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
                .fetch_one(&pool)
                .await?;
            let outcome =
                regnmed_db::subscription::invoice_month(&pool, drift, today, bare).await?;
            if outcome.is_empty() {
                println!("ingen selskaper med dekning å fakturere");
            }
            // The card rail (#74): charge the card for every newly
            // issued faktura where the customer has an active card. The
            // idempotency key is the faktura's id, so a re-run can never
            // charge twice; the webhook posts when the charge confirms.
            let stripe = std::env::var("STRIPE_SECRET_KEY").ok().map(|key| {
                regnmed_gov::stripe::Stripe::new(
                    &key,
                    std::env::var("STRIPE_API_BASE").ok().as_deref(),
                )
            });
            for u in &outcome {
                match (&u.invoice_no, &u.detail) {
                    (Some(no), _) => {
                        println!("{}: faktura {no}", u.company_name);
                        let (Some(stripe), Some(invoice_id), Some(gross)) =
                            (&stripe, u.invoice_id, u.gross_ore)
                        else {
                            continue;
                        };
                        let card = regnmed_db::subscription::card_for(&pool, u.company_id).await?;
                        let Some(card) = card.filter(|k| k.active) else {
                            continue;
                        };
                        match stripe
                            .charge_invoice(
                                gross,
                                &card.stripe_customer_id,
                                &card.payment_method_id,
                                &invoice_id.to_string(),
                                &u.company_id.to_string(),
                                &format!("regnmed abonnement, faktura {no}"),
                            )
                            .await
                        {
                            Ok((intent, status)) => {
                                println!("  korttrekk {intent}: {status}")
                            }
                            // A failed charge does not stop the rest: the
                            // faktura stays open, and purring/blocking
                            // (#75) takes the follow-up.
                            Err(e) => println!("  korttrekk FEILET: {e:#}"),
                        }
                    }
                    (None, Some(detail)) => println!("{}: {detail}", u.company_name),
                    (None, None) => {}
                }
            }
            // Firms paying for their clients (#423): one invoice per firm.
            // Not charged by card; it is mailed by the follow-up run.
            let firms = match bare {
                Some(_) => Vec::new(),
                None => {
                    regnmed_db::firm_billing::invoice_firms_month(&pool, drift, today, None).await?
                }
            };
            for f in &firms {
                match (&f.invoice_no, &f.detail) {
                    (Some(no), _) => println!(
                        "{} (byrå): faktura {no}, {} klient(er)",
                        f.firm_name, f.clients
                    ),
                    (None, Some(detail)) => println!("{} (byrå): {detail}", f.firm_name),
                    (None, None) => {}
                }
            }
            let failed = |d: &Option<String>, no: Option<i64>| {
                no.is_none() && d.as_deref() != Some("hoppet over")
            };
            if outcome.iter().any(|u| failed(&u.detail, u.invoice_no))
                || firms.iter().any(|f| failed(&f.detail, f.invoice_no))
            {
                anyhow::bail!("en eller flere abonnementsfakturaer feilet");
            }
        }
        Command::TermsNotice => {
            let js = regnmed_mail::connect_from_env()
                .await?
                .context("NATS_URL is not set: the terms notice cannot be sent")?;
            let portal = std::env::var("PORTAL_BASE_URL")
                .context("PORTAL_BASE_URL is not set: the notice has no link to the terms")?;
            let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
                .fetch_one(&pool)
                .await?;
            let outcomes =
                regnmed_mail::terms_notice::send_terms_notices(&pool, &js, &portal, today).await?;
            let mut failed = 0usize;
            for (due, sent) in &outcomes {
                match sent {
                    Ok(_) => println!("{}: terms notice sent", due.company_name),
                    Err(e) => {
                        println!("{}: terms notice NOT sent: {e:#}", due.company_name);
                        failed += 1;
                    }
                }
            }
            println!(
                "terms {}: {} notice(s) sent, {failed} failed",
                &regnmed_db::terms::VERSION[..12],
                outcomes.len() - failed
            );
            if failed > 0 {
                anyhow::bail!("{failed} terms notice(s) could not be sent");
            }
        }
        Command::DeleteTerminated => delete_terminated(&pool).await?,
        Command::ChatDigest => {
            let js = regnmed_mail::connect_from_env()
                .await?
                .context("NATS_URL is not set: the chat digest cannot be sent")?;
            let portal = std::env::var("PORTAL_BASE_URL")
                .context("PORTAL_BASE_URL is not set: the digest has no link to the messages")?;
            let now: chrono::DateTime<chrono::Utc> =
                sqlx::query_scalar("select now()").fetch_one(&pool).await?;
            let outcomes =
                regnmed_mail::chat_digest::send_chat_digests(&pool, &js, &portal, now).await?;
            let mut failed = 0usize;
            for (person, sent) in &outcomes {
                match sent {
                    Ok(_) => println!("{person}: chat digest sent"),
                    Err(e) => {
                        println!("{person}: chat digest NOT sent: {e:#}");
                        failed += 1;
                    }
                }
            }
            println!(
                "chat digest: {} sent, {failed} failed",
                outcomes.len() - failed
            );
            if failed > 0 {
                anyhow::bail!("{failed} chat digest(s) could not be sent");
            }
        }
        Command::SubscriptionFollowUp { orgnumber } => {
            use regnmed_db::subscription_follow_up as opf;
            let orgnumber = orgnumber
                .or_else(|| std::env::var("REGNMED_DRIFT_ORGNR").ok())
                .context("pass --orgnr eller sett REGNMED_DRIFT_ORGNR (driftsselskapet)")?;
            let drift = resolve_company(&pool, None, Some(&orgnumber)).await?;
            let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
                .fetch_one(&pool)
                .await?;
            let mailq = regnmed_mail::connect_from_env().await?;
            if mailq.is_none() {
                println!("NATS_URL er ikke satt — bokføringsstegene kjører, ingenting sendes");
            }
            let mut error = 0usize;

            // The snapshot is taken BEFORE today's purringer: the sperre
            // gate ("a purring has been sent") therefore only sees steps
            // from EARLIER runs — a purring never triggers the sperre on
            // the day it goes out.
            let open = opf::open_invoices(&pool, drift).await?;

            // 1) Next purring step where the cadence says one is due. A
            // purring must reach somebody: no e-mail address, no step —
            // reported loudly instead, until a human fixes the address.
            for f in &open {
                if f.email.is_none() {
                    println!(
                        "{}: faktura {} — selskapet mangler e-postadresse, purres ikke",
                        f.company_name, f.invoice_no
                    );
                    error += 1;
                    continue;
                }
                match opf::purr(&pool, drift, f, today).await {
                    Ok(Some((_, step))) => {
                        println!("{}: faktura {} → {step}", f.company_name, f.invoice_no)
                    }
                    Ok(None) => {}
                    Err(e) => {
                        println!(
                            "{}: faktura {} — purring FEILET: {e:#}",
                            f.company_name, f.invoice_no
                        );
                        error += 1;
                    }
                }
            }

            // 2) Mail: first the invoices that never went out (a fresh
            // månedskjøring, an earlier failed send, or one a card paid at
            // issue -- a paid invoice must reach the buyer too, #223), then
            // reminders without an utsendelse row. The utsendelse id
            // doubles as Nats-Msg-Id, so a retried send cannot
            // double-deliver.
            if let Some(js) = &mailq {
                for (f, queued) in
                    regnmed_mail::follow_up::queue_unsent_invoices(&pool, js, drift).await?
                {
                    let kind = if f.is_credit_note {
                        "credit note"
                    } else {
                        "invoice"
                    };
                    // The earlier job failed; the new one tries again.
                    if let Some(reason) = &f.last_error {
                        println!(
                            "{}: {kind} {} not sent last time: {reason}",
                            f.company_name, f.invoice_no
                        );
                        error += 1;
                    }
                    match queued {
                        Ok(_) => println!(
                            "{}: {kind} {} queued for sending",
                            f.company_name, f.invoice_no
                        ),
                        // An open invoice without an address was already
                        // reported by the reminder step above.
                        Err(_) if f.email.is_none() && f.remaining_ore > 0 => {}
                        Err(e) => {
                            println!(
                                "{}: {kind} {} not sent: {e:#}",
                                f.company_name, f.invoice_no
                            );
                            error += 1;
                        }
                    }
                }
                for d in opf::dispatches_needing_attention(&pool, drift).await? {
                    println!(
                        "{}: faktura {} needs a human, EHF status {}",
                        d.company_name, d.invoice_no, d.status
                    );
                    error += 1;
                }
                for p in opf::unsent_reminders(&pool, drift).await? {
                    let Some(email) = &p.email else {
                        continue;
                    };
                    let sent = async {
                        let payload = regnmed_db::reminder_email_payload(
                            &pool,
                            drift,
                            p.invoice_id,
                            p.reminder_id,
                            Some(email),
                        )
                        .await?;
                        regnmed_mail::follow_up::send_logged(
                            &pool,
                            js,
                            drift,
                            payload,
                            opf::PERFORMED_BY,
                        )
                        .await
                    }
                    .await;
                    match sent {
                        Ok(()) => println!(
                            "{}: {} for faktura {} sendt til {email}",
                            p.company_name, p.step, p.invoice_no
                        ),
                        Err(e) => {
                            println!(
                                "{}: {} for faktura {} — utsendelse FEILET: {e:#}",
                                p.company_name, p.step, p.invoice_no
                            );
                            error += 1;
                        }
                    }
                }
            } else if !opf::unsent_invoices(&pool, drift).await?.is_empty() {
                println!("usendte fakturaer venter på NATS_URL");
                error += 1;
            }

            // 3) End coverage on prolonged non-payment (the pre-purring
            // snapshot gates this on a purring from an earlier run).
            for f in &open {
                match opf::sperr_om_moden(&pool, f, today).await {
                    Ok(true) => println!(
                        "{}: dekningen avsluttet — faktura {} ubetalt siden {}",
                        f.company_name, f.invoice_no, f.due_date
                    ),
                    Ok(false) => {}
                    Err(e) => {
                        println!("{}: sperring FEILET: {e:#}", f.company_name);
                        error += 1;
                    }
                }
            }

            // 4) Restore coverage where the payment has since landed —
            // only for coverage the machine itself ended (the trail is
            // the memory; an oppsigelse is never resurrected).
            for company in opf::auto_sperrede(&pool).await? {
                match opf::restore_if_paid(&pool, drift, company, today).await {
                    Ok(true) => println!("{company}: dekningen gjenopprettet"),
                    Ok(false) => {}
                    Err(e) => {
                        println!("{company}: gjenoppretting FEILET: {e:#}");
                        error += 1;
                    }
                }
            }

            if error > 0 {
                anyhow::bail!("{error} oppfølgingssteg feilet");
            }
        }
        Command::GenerateInvoices => {
            let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
                .fetch_one(&pool)
                .await?;
            let outcomes = regnmed_db::generate_due(&pool, today).await?;
            if outcomes.is_empty() {
                println!("no templates due");
            }
            for outcome in &outcomes {
                match (&outcome.invoice_no, &outcome.detail) {
                    (Some(no), _) => println!(
                        "company {} template {}: faktura {} generert for {}",
                        outcome.company_id, outcome.template_id, no, outcome.generated_for
                    ),
                    (None, detail) => println!(
                        "company {} template {}: FEIL for {} — {}",
                        outcome.company_id,
                        outcome.template_id,
                        outcome.generated_for,
                        detail.as_deref().unwrap_or("ukjent")
                    ),
                }
            }
            if outcomes.iter().any(|o| o.invoice_no.is_none()) {
                anyhow::bail!("one or more templates failed to generate");
            }
        }
        Command::Accrue => {
            let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
                .fetch_one(&pool)
                .await?;
            let outcome = regnmed_db::accrual::accrue_all(&pool, today).await?;
            if outcome.is_empty() {
                println!("ingen periodiseringer forfalt");
            }
            for u in &outcome {
                match (&u.voucher, &u.detail) {
                    (Some((year, no)), _) => println!(
                        "{}: {}-{:02} bokfort som bilag {}-{} ({} ore)",
                        u.description,
                        u.period.format("%Y"),
                        chrono::Datelike::month(&u.period),
                        year,
                        no,
                        u.amount_ore
                    ),
                    (None, Some(detail)) => println!(
                        "{}: {}-{:02} FEILET: {detail}",
                        u.description,
                        u.period.format("%Y"),
                        chrono::Datelike::month(&u.period)
                    ),
                    (None, None) => {}
                }
            }
        }
        Command::Depreciate => {
            let today: chrono::NaiveDate = sqlx::query_scalar("select current_date")
                .fetch_one(&pool)
                .await?;
            let outcomes = regnmed_db::depreciate_all(&pool, today).await?;
            if outcomes.is_empty() {
                println!("no depreciations due");
            }
            for outcome in &outcomes {
                match (&outcome.voucher, &outcome.detail) {
                    (Some((year, no)), _) => println!(
                        "{}: avskrivning {}-{:02} bokført som bilag {}-{} ({} øre)",
                        outcome.name,
                        outcome.period.format("%Y"),
                        chrono::Datelike::month(&outcome.period),
                        year,
                        no,
                        outcome.amount_ore
                    ),
                    (None, detail) => println!(
                        "{}: FEIL for {} — {}",
                        outcome.name,
                        outcome.period,
                        detail.as_deref().unwrap_or("ukjent")
                    ),
                }
            }
            if outcomes.iter().any(|o| o.voucher.is_none()) {
                anyhow::bail!("one or more depreciations failed");
            }
        }
        Command::FetchRates { currencies, days } => {
            let valutaer: Vec<String> = currencies
                .split(',')
                .map(|c| c.trim().to_uppercase())
                .filter(|c| !c.is_empty())
                .collect();
            let client = regnmed_gov::norgesbank::NorgesBankClient::from_env();
            let quotes = client.fetch_rates(&valutaer, days).await?;
            for n in &quotes {
                regnmed_db::insert_exchange_rate(
                    &pool,
                    &n.currency,
                    n.date,
                    n.rate_micro,
                    "Norges Bank EXR",
                )
                .await?;
                println!(
                    "{} {}: {}",
                    n.currency,
                    n.date,
                    regnmed_core::currency::rate_str(n.rate_micro)
                );
            }
            println!("{} noteringer lagret", quotes.len());
        }
        Command::SaftExport {
            company,
            orgnumber,
            year,
            from,
            to,
            contact,
            out,
        } => saft_export(&pool, company, orgnumber, year, from, to, &contact, out).await?,
        Command::VatReport {
            company,
            orgnumber,
            year,
            period,
        } => vat_report(&pool, company, orgnumber, year, period).await?,
        Command::VatReturn {
            company,
            orgnumber,
            year,
            period,
            out,
        } => vat_return(&pool, company, orgnumber, year, period, out).await?,
    }
    Ok(())
}

/// Ops entry point for anchoring: one snapshot per run, witnessed
/// externally when a TSA is configured. The root printed here (and served
/// on the public /anchors endpoint) is what a revisor records — with it,
/// no rewrite of anchored history can go unnoticed.
async fn anchor(pool: &sqlx::PgPool) -> Result<()> {
    let Some(snapshot) = regnmed_db::create_anchor_snapshot(pool).await? else {
        println!("no vouchers posted yet — nothing to anchor");
        return Ok(());
    };
    println!(
        "anchor snapshot {} at {}: root {} over {} companies",
        snapshot.id,
        snapshot.created_at.to_rfc3339(),
        hex::encode(snapshot.root_hash),
        snapshot.leaf_count
    );
    let tsas = regnmed_gov::tsa::TsaClient::from_env();
    if tsas.is_empty() {
        println!("ANCHOR_TSA_URL not set — root recorded locally and on /anchors only");
        return Ok(());
    }
    // First TSA that grants wins; the job fails only when none does, so
    // the alert means "tonight's root has no external witness".
    let mut errors = Vec::new();
    for tsa in &tsas {
        match tsa.timestamp(&snapshot.root_hash).await {
            Ok(token) => {
                regnmed_db::add_anchor_witness(pool, snapshot.id, "rfc3161", tsa.url(), &token)
                    .await?;
                println!(
                    "witnessed by RFC 3161 TSA {} ({} byte token stored)",
                    tsa.url(),
                    token.len()
                );
                return Ok(());
            }
            Err(e) => {
                eprintln!("{e:#}");
                errors.push(format!("{e:#}"));
            }
        }
    }
    anyhow::bail!("no TSA witnessed the root: {}", errors.join("; "))
}

async fn vat_return(
    pool: &sqlx::PgPool,
    company: Option<Uuid>,
    orgnumber: Option<String>,
    year: i32,
    period: u8,
    out: Option<std::path::PathBuf>,
) -> Result<()> {
    let company_id = resolve_company(pool, company, orgnumber.as_deref()).await?;
    let scheme = regnmed_db::period_scheme_on(
        pool,
        company_id,
        chrono::NaiveDate::from_ymd_opt(year, 1, 1).context("valid year")?,
    )
    .await?;
    let period = scheme.new_period(year, period).with_context(|| {
        format!(
            "--termin must be 1-{} under ordningen {}",
            scheme.period_count(),
            scheme.as_str()
        )
    })?;

    let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    let spes =
        regnmed_db::vat_specification(pool, company_id, scheme.start(period), scheme.end(period))
            .await?;
    anyhow::ensure!(
        !spes.is_empty(),
        "no VAT postings in {} — nothing to report",
        scheme.label(period)
    );

    let reference = format!("regnmed-{}-{}-{}", orgnumber, period.year, period.number);
    let message = regnmed_core::vat_return::build(
        &orgnumber,
        period,
        scheme,
        &reference,
        env!("CARGO_PKG_VERSION"),
        &spes,
    );
    let xml = regnmed_core::vat_return::render(&message);

    match out.as_deref() {
        Some(path) if path == std::path::Path::new("-") => {
            use std::io::Write;
            std::io::stdout().write_all(xml.as_bytes())?;
        }
        maybe_path => {
            let path = maybe_path.map(std::path::PathBuf::from).unwrap_or_else(|| {
                format!(
                    "mva-melding_{}_{}-termin{}.xml",
                    orgnumber, period.year, period.number
                )
                .into()
            });
            std::fs::write(&path, &xml)?;
            println!(
                "wrote {} ({} linjer, fastsatt merverdiavgift {} kr)",
                path.display(),
                message.lines.len(),
                message.assessed_kr
            );
        }
    }

    Ok(())
}

async fn vat_report(
    pool: &sqlx::PgPool,
    company: Option<Uuid>,
    orgnumber: Option<String>,
    year: i32,
    period: Option<u8>,
) -> Result<()> {
    use regnmed_core::vat::{Direction, direction};

    let company_id = resolve_company(pool, company, orgnumber.as_deref()).await?;
    let scheme = regnmed_db::period_scheme_on(
        pool,
        company_id,
        chrono::NaiveDate::from_ymd_opt(year, 1, 1).context("invalid year")?,
    )
    .await?;
    let (start, end, label) = match period {
        Some(n) => {
            let t = scheme.new_period(year, n).with_context(|| {
                format!(
                    "--termin must be 1-{} under ordningen {}",
                    scheme.period_count(),
                    scheme.as_str()
                )
            })?;
            (scheme.start(t), scheme.end(t), scheme.label(t))
        }
        None => (
            chrono::NaiveDate::from_ymd_opt(year, 1, 1).context("invalid year")?,
            chrono::NaiveDate::from_ymd_opt(year, 12, 31).context("invalid year")?,
            format!("hele {year}"),
        ),
    };

    let lines = regnmed_db::vat_specification(pool, company_id, start, end).await?;
    if lines.is_empty() {
        println!("ingen mva-posteringer i perioden {start} – {end}");
        return Ok(());
    }

    println!("Mva-spesifikasjon, {label} ({start} – {end})");
    println!("beløp i kroner, ledger-fortegn: debet positivt\n");
    println!(
        "{:<5} {:>15} {:>15} {:>8}  beskrivelse",
        "kode", "grunnlag", "beregnet avgift", "sats"
    );
    for line in &lines {
        println!(
            "{:<5} {:>15} {:>15} {:>7}%  {}",
            line.code,
            Ore(line.basis_ore).to_string(),
            Ore(line.tax_ore).to_string(),
            fmt_bp(line.rate_bp),
            line.description
        );
    }

    // Sales bases post as credits (negative), so payable output VAT is the
    // negated sum; deductible input VAT posts as debits (positive).
    let output: i64 = lines
        .iter()
        .filter(|l| direction(&l.code) == Direction::Output)
        .map(|l| -l.tax_ore)
        .sum();
    let input: i64 = lines
        .iter()
        .filter(|l| direction(&l.code) == Direction::Input)
        .map(|l| l.tax_ore)
        .sum();
    let net = output - input;

    println!();
    println!("Utgående avgift:  {:>15}", Ore(output).to_string());
    println!("Inngående avgift: {:>15}", Ore(input).to_string());
    if net >= 0 {
        println!("Å betale:         {:>15}", Ore(net).to_string());
    } else {
        println!("Til gode:         {:>15}", Ore(-net).to_string());
    }

    if lines.iter().any(|l| {
        matches!(
            direction(&l.code),
            Direction::ReverseChargeDeductible | Direction::ReverseChargeNonDeductible
        )
    }) {
        println!(
            "\nmerk: koder med omvendt avgiftsplikt/innførsel er listet, men\n\
             tosidig behandling skjer i mva-meldingen."
        );
    }
    Ok(())
}

/// Basis points as a display percentage: 2500 → "25", 1111 → "11,11".
fn fmt_bp(bp: i64) -> String {
    match (bp / 100, bp % 100) {
        (whole, 0) => format!("{whole}"),
        (whole, frac) => format!("{whole},{frac:02}"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn saft_export(
    pool: &sqlx::PgPool,
    company: Option<Uuid>,
    orgnumber: Option<String>,
    year: Option<i32>,
    from: Option<chrono::NaiveDate>,
    to: Option<chrono::NaiveDate>,
    contact: &str,
    out: Option<std::path::PathBuf>,
) -> Result<()> {
    use chrono::NaiveDate;

    let company_id = resolve_company(pool, company, orgnumber.as_deref()).await?;

    let (start, end) = match (year, from, to) {
        (Some(y), _, _) => (
            NaiveDate::from_ymd_opt(y, 1, 1).context("invalid year")?,
            NaiveDate::from_ymd_opt(y, 12, 31).context("invalid year")?,
        ),
        (None, Some(from), Some(to)) => (from, to),
        _ => anyhow::bail!("pass --year, or --from and --to"),
    };
    anyhow::ensure!(start <= end, "--from must not be after --to");

    let (first_name, last_name) = contact
        .trim()
        .rsplit_once(' ')
        .context("--contact must be \"Fornavn Etternavn\"")?;

    let input =
        regnmed_db::load_saft_input(pool, company_id, start, end, first_name, last_name).await?;

    // The code list is per inntektsår (docs/regelverk.md): report which
    // vintage governs this export, and flag accounts the list has no
    // exact standard account for (legal — nearest is used — but worth a
    // review).
    use chrono::Datelike;
    let income_year = start.year();
    let (vintage, fallback) =
        regnmed_core::saft::saft_code_list(income_year).map_err(|e| anyhow::anyhow!("{e}"))?;
    eprintln!("næringsspesifikasjon kodeliste-årgang: {vintage}");
    if fallback {
        eprintln!(
            "warning: no code list for {income_year} is vendored yet; grouping with {vintage} \
             (said in the file's HeaderComment, #418)"
        );
    }
    eprintln!(
        "SAF-T schema version: {}",
        regnmed_core::saft::schema_version(start)
    );
    for account in &input.accounts {
        match regnmed_core::saft::saft_grouping_for(&account.number, income_year)
            .map_err(|e| anyhow::anyhow!("{e}"))?
        {
            Some(g) if !g.exact => eprintln!(
                "note: account {} ({}) is not a standard account; grouped as {} ({})",
                account.number, account.name, g.code, g.category
            ),
            None => anyhow::bail!(
                "account {} cannot be mapped to a grouping code",
                account.number
            ),
            _ => {}
        }
    }

    let xml = regnmed_core::saft::render(&input).map_err(|e| anyhow::anyhow!("{e}"))?;
    let transactions: usize = input.journals.iter().map(|j| j.transactions.len()).sum();

    match out.as_deref() {
        Some(path) if path == std::path::Path::new("-") => {
            use std::io::Write;
            std::io::stdout().write_all(xml.as_bytes())?;
        }
        maybe_path => {
            let path = maybe_path.map(std::path::PathBuf::from).unwrap_or_else(|| {
                format!(
                    "SAF-T Financial_{}_{}.xml",
                    input.orgnumber,
                    Utc::now().format("%Y%m%d%H%M%S")
                )
                .into()
            });
            std::fs::write(&path, &xml)?;
            println!(
                "wrote {} ({} accounts, {} transactions, {} bytes)",
                path.display(),
                input.accounts.len(),
                transactions,
                xml.len()
            );
        }
    }
    Ok(())
}

/// End-to-end smoke test of the ledger core: posts real vouchers, proves
/// the append-only triggers reject tampering, and verifies the hash chain.
async fn demo(pool: &sqlx::PgPool) -> Result<()> {
    regnmed_db::MIGRATOR.run(pool).await?;

    let orgnumber = "999888777";
    let company = match regnmed_db::find_company_by_orgnumber(pool, orgnumber).await? {
        Some(id) => id,
        None => regnmed_db::create_company(pool, orgnumber, "Demo AS").await?,
    };
    // The demo posts with VAT codes, which need a VAT registration on the
    // voucher's date (post_voucher_in, docs/mva.md).
    if !regnmed_db::registrering_on(pool, company, chrono::Local::now().date_naive())
        .await?
        .vat_registered
    {
        regnmed_db::record_registrering(
            pool,
            company,
            chrono::NaiveDate::from_ymd_opt(2000, 1, 1).expect("valid date"),
            regnmed_db::Registrering {
                vat_registered: true,
                business_registered: true,
            },
            "manuell",
            Some("demo"),
            "demo",
        )
        .await?;
    }
    regnmed_db::ensure_journal(pool, company, "GL", "Hovedbok").await?;
    regnmed_db::ensure_account(pool, company, "1920", "Bankinnskudd").await?;
    regnmed_db::ensure_account(pool, company, "3000", "Salgsinntekt, avgiftspliktig").await?;
    regnmed_db::ensure_account(pool, company, "2700", "Utgående merverdiavgift").await?;
    regnmed_db::ensure_account(pool, company, "7770", "Bank- og kortgebyr").await?;

    let today = Utc::now().date_naive();

    let sale = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: today,
        description: "Salg av konsulenttjenester".into(),
        reverses: None,
        entries: vec![
            EntryDraft {
                account_number: "1920".into(),
                amount: Ore(12_500_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "3000".into(),
                amount: Ore(-10_000_00),
                vat_code: Some("3".into()),
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "2700".into(),
                amount: Ore(-2_500_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
        ],
    };
    let posted = regnmed_db::post_voucher(pool, company, &sale, "demo").await?;
    println!(
        "posted voucher {}-{} (seq {}, hash {})",
        posted.fiscal_year,
        posted.voucher_number,
        posted.chain_seq,
        hex::encode(posted.hash)
    );

    let fee = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: today,
        description: "Bankgebyr".into(),
        reverses: None,
        entries: vec![
            EntryDraft {
                account_number: "7770".into(),
                amount: Ore(150_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "1920".into(),
                amount: Ore(-150_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
        ],
    };
    let posted2 = regnmed_db::post_voucher(pool, company, &fee, "demo").await?;
    println!(
        "posted voucher {}-{} (seq {}, hash {})",
        posted2.fiscal_year,
        posted2.voucher_number,
        posted2.chain_seq,
        hex::encode(posted2.hash)
    );

    // A purchase with deductible input VAT, so mva-report has both sides.
    regnmed_db::ensure_account(pool, company, "4300", "Innkjøp av varer for videresalg").await?;
    regnmed_db::ensure_account(pool, company, "2710", "Inngående merverdiavgift").await?;
    let purchase = VoucherDraft {
        journal_code: "GL".into(),
        voucher_date: today,
        description: "Varekjøp".into(),
        reverses: None,
        entries: vec![
            EntryDraft {
                account_number: "4300".into(),
                amount: Ore(8_000_00),
                vat_code: Some("1".into()),
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "2710".into(),
                amount: Ore(2_000_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "1920".into(),
                amount: Ore(-10_000_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
        ],
    };
    let posted3 = regnmed_db::post_voucher(pool, company, &purchase, "demo").await?;
    println!(
        "posted voucher {}-{} (seq {}, hash {})",
        posted3.fiscal_year,
        posted3.voucher_number,
        posted3.chain_seq,
        hex::encode(posted3.hash)
    );

    // An unbalanced voucher must be rejected before it reaches the database.
    let unbalanced = VoucherDraft {
        entries: vec![
            EntryDraft {
                account_number: "1920".into(),
                amount: Ore(100_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
            EntryDraft {
                account_number: "3000".into(),
                amount: Ore(-99_00),
                vat_code: None,
                description: None,
                party_no: None,
                department: None,
                project: None,
                currency: None,
            },
        ],
        ..sale.clone()
    };
    let err = regnmed_db::post_voucher(pool, company, &unbalanced, "demo")
        .await
        .expect_err("unbalanced voucher must be rejected");
    println!("unbalanced voucher rejected: {err}");

    // Direct tampering must be rejected by the append-only trigger.
    let err = sqlx::query("update entry set amount_ore = amount_ore + 100 where voucher_id = $1")
        .bind(posted.id)
        .execute(pool)
        .await
        .expect_err("ledger mutation must be rejected");
    println!("tamper attempt rejected by database: {err}");

    let report = regnmed_db::verify_chain(pool, company).await?;
    println!(
        "chain verified from genesis: {} vouchers OK",
        report.vouchers_checked
    );

    // Marketplace tenancy: an accountant reaches the client company through
    // her firm's engagement, never directly.
    let kari = regnmed_db::ensure_person(
        pool,
        "demo|kari",
        Some("Kari Regnskapsfører"),
        Some("kari@tallogorden.no"),
    )
    .await?;
    let firm =
        regnmed_db::ensure_firm(pool, "998877665", "Tall & Orden Regnskap AS", "regnskap").await?;
    regnmed_db::ensure_firm_member(pool, firm, kari, "ansatt").await?;
    regnmed_db::ensure_engagement(pool, firm, company, "regnskap").await?;

    for access in regnmed_db::company_access_for_person(pool, kari).await? {
        println!(
            "kari may act for {} ({}) with access '{}' via {}",
            access.name, access.orgnumber, access.access, access.via
        );
    }

    println!("demo company id: {company}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Cli, restore_copy_maintenance};
    use clap::CommandFactory;

    #[test]
    fn only_the_restore_copy_can_be_dropped() {
        let copy =
            restore_copy_maintenance("postgres://u:p@postgres:5432/regnmed_restore_check").unwrap();
        assert_eq!(copy.get_database(), Some("postgres"));
        for url in [
            "postgres://u:p@postgres:5432/regnmed",
            "postgres://u:p@postgres:5432/regnmed_restore_check2",
            "postgres://u:p@postgres:5432/postgres",
        ] {
            assert!(restore_copy_maintenance(url).is_err(), "{url}");
        }
    }

    /// THE OPS INTERFACE IS A CONTRACT, and nothing was checking it.
    ///
    /// A clap variant IS a command name and a field IS a flag, so the
    /// English-identifier conversion moved both without touching a
    /// string literal: `AbonnementFaktura` -> `SubscriptionInvoice`
    /// renamed `regnmed abonnement-faktura`, and `orgnr` -> `orgnumber`
    /// renamed `--orgnr`. Three CronJobs in deploy/shared called
    /// commands the binary no longer had, and every example in
    /// docs/abonnement.md, docs/deploy.md and docs/saft/README.md was
    /// wrong. It was found by running `--help` in the test cluster, not
    /// by any check in CI.
    ///
    /// The per-batch grep for `#[command(name` / `#[arg(long =` could
    /// not catch it: it only sees changes to pins that already exist,
    /// never a rename that silently creates a NEW unpinned name. So the
    /// surface is pinned HERE, as data. A rename that moves it fails
    /// this test and the message names the command.
    ///
    /// Adding a command or flag means adding it below ON PURPOSE —
    /// which is the point, because that edit is where someone asks
    /// whether deploy/ and docs/ need to change too.
    const SURFACE: &[(&str, &[&str])] = &[
        ("migrate", &[]),
        ("verify-ledger", &["company", "drop-restore-copy"]),
        ("demo", &[]),
        ("offload-documents", &[]),
        ("work", &["concurrency", "once"]),
        ("anchor", &[]),
        ("job-watch", &[]),
        ("generate-invoices", &[]),
        ("depreciate", &[]),
        ("periodiser", &[]),
        (
            "abonnement",
            &["aksjon", "company", "orgnr", "plan", "til", "note"],
        ),
        (
            "abonnement-pris",
            &["bekreft-eksisterende", "fra", "kilde", "plan", "pris-ore"],
        ),
        ("abonnement-faktura", &["bare-orgnr", "orgnr"]),
        ("abonnement-oppfolging", &["orgnr"]),
        ("terms-notice", &[]),
        ("delete-terminated", &[]),
        ("chat-digest", &[]),
        ("platform-grant", &["email", "notat", "role", "til"]),
        (
            "idporten-rebind",
            &["client-id", "issuer", "operator", "person", "reason"],
        ),
        ("platform-list", &[]),
        ("platform-end", &["id"]),
        ("fetch-rates", &["currencies", "days"]),
        (
            "saft-export",
            &["company", "contact", "from", "orgnr", "out", "to", "year"],
        ),
        ("mva-report", &["company", "orgnr", "termin", "year"]),
        (
            "mva-melding",
            &["company", "orgnr", "out", "termin", "year"],
        ),
    ];

    #[test]
    fn the_ops_interface_has_not_moved() {
        let cmd = Cli::command();
        let mut actual: Vec<(String, Vec<String>)> = cmd
            .get_subcommands()
            .filter(|s| s.get_name() != "help")
            .map(|s| {
                let mut flags: Vec<String> = s
                    .get_arguments()
                    .filter_map(|a| a.get_long())
                    .filter(|l| *l != "help")
                    .map(str::to_string)
                    .collect();
                flags.sort();
                (s.get_name().to_string(), flags)
            })
            .collect();
        actual.sort();

        let mut want: Vec<(String, Vec<String>)> = SURFACE
            .iter()
            .map(|(n, fs)| {
                let mut fs: Vec<String> = fs.iter().map(|f| f.to_string()).collect();
                fs.sort();
                (n.to_string(), fs)
            })
            .collect();
        want.sort();

        assert_eq!(
            actual, want,
            "the CLI surface moved. deploy/shared/*.yaml and docs/ type these \
             names verbatim: pin the Rust rename with #[command(name = \"...\")] \
             or #[arg(long = \"...\")], or change deploy/ and docs/ in the same commit."
        );
    }
}
