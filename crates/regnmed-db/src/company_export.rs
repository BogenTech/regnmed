//! Everything a company has in regnmed, as one ZIP (docs/personvern.md §4,
//! #72): SAF-T per year, every document, and every table as CSV.
//!
//! The way out must not depend on somebody remembering it. So the tables
//! are a register: `TABLES` is what is taken out, `LEFT_OUT` is what is
//! not and why, and a test holds the two against the database. A new table
//! fails that test until someone has chosen a side.
//!
//! Streamed, because the API has 64 MB and a company may have gigabytes of
//! documents: a file is finished in memory, sent, and forgotten, and all
//! exports share one allowance. No
//! database connection is held while the receiver is slow.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use futures_util::{StreamExt, TryStreamExt};
use regnmed_core::csvutil::csv_field;
use regnmed_core::zip::{Written, ZipEntry, ZipWriter};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use tokio::sync::{Mutex, Semaphore, mpsc};
use uuid::Uuid;

use crate::blob::blobs;

/// How the rows of a table are tied to a company.
pub(crate) enum Rows {
    /// It has a `company_id`.
    Company,
    /// This column points at a table with a `company_id`.
    Of(&'static str, &'static str),
    /// A condition on `t`, with the company as `$1`.
    Where(&'static str),
}
use Rows::{Company, Of, Where};

impl Rows {
    /// The condition on `t`, with the company as `$1`.
    pub(crate) fn condition(&self) -> String {
        match self {
            Company => "t.company_id = $1".to_string(),
            // `entry` is the one parent that has its company through another.
            Of(column, "entry") => format!(
                "t.{column} in (select e.id from entry e join voucher v on v.id = e.voucher_id
                                where v.company_id = $1)"
            ),
            Of(column, parent) => {
                format!("t.{column} in (select id from {parent} where company_id = $1)")
            }
            Where(condition) => condition.to_string(),
        }
    }
}

/// (folder in the archive, table, rows). In the order a reader wants them.
pub(crate) const TABLES: &[(&str, &str, Rows)] = &[
    ("selskap", "company", Where("t.id = $1")),
    ("selskap", "company_registrering", Company),
    ("selskap", "company_closure", Company),
    ("selskap", "company_deletion_notice", Company),
    ("selskap", "company_export", Company),
    ("selskap", "company_logo", Company),
    ("selskap", "abonnement", Company),
    ("selskap", "terms_acceptance", Company),
    ("selskap", "terms_notice", Company),
    ("selskap", "schedule", Company),
    ("regnskap", "account", Company),
    ("regnskap", "journal", Company),
    ("regnskap", "voucher", Company),
    ("regnskap", "entry", Of("voucher_id", "voucher")),
    ("regnskap", "attachment", Company),
    ("regnskap", "chain_head", Company),
    ("regnskap", "anchor_leaf", Company),
    ("regnskap", "period_lock", Company),
    ("regnskap", "dimension", Company),
    ("regnskap", "reskontro_match", Of("entry_a", "entry")),
    ("regnskap", "periodisering", Company),
    ("regnskap", "anchor_message", Company),
    (
        "regnskap",
        "periodisering_run",
        Of("periodisering_id", "periodisering"),
    ),
    ("regnskap", "asset", Company),
    ("regnskap", "asset_depreciation", Of("asset_id", "asset")),
    ("regnskap", "capital_good", Company),
    (
        "regnskap",
        "capital_good_use",
        Of("capital_good_id", "capital_good"),
    ),
    (
        "regnskap",
        "capital_good_adjustment",
        Of("capital_good_id", "capital_good"),
    ),
    ("regnskap", "arsavslutning", Company),
    ("regnskap", "annual_accounts_notes", Company),
    ("regnskap", "balanse_dokumentasjon", Company),
    ("regnskap", "budget", Company),
    ("regnskap", "budget_line", Of("budget_id", "budget")),
    ("regnskap", "attestation", Company),
    ("regnskap", "attestation_policy", Company),
    ("regnskap", "saft_import_log", Company),
    ("salg", "party", Company),
    ("salg", "invoice", Company),
    ("salg", "invoice_line", Of("invoice_id", "invoice")),
    ("salg", "invoice_counter", Company),
    ("salg", "invoice_reminder", Of("invoice_id", "invoice")),
    ("salg", "reminder_policy", Company),
    ("salg", "reminder_pause", Of("invoice_id", "invoice")),
    ("salg", "receivable_loss", Company),
    ("salg", "invoice_template", Company),
    (
        "salg",
        "invoice_template_line",
        Of("template_id", "invoice_template"),
    ),
    (
        "salg",
        "invoice_template_run",
        Of("template_id", "invoice_template"),
    ),
    ("salg", "bulk_invoice_run", Company),
    (
        "salg",
        "bulk_invoice_run_line",
        Of("run_id", "bulk_invoice_run"),
    ),
    (
        "salg",
        "bulk_invoice_run_party",
        Of("run_id", "bulk_invoice_run"),
    ),
    (
        "salg",
        "bulk_invoice_run_item",
        Of("run_id", "bulk_invoice_run"),
    ),
    ("salg", "salgsdokument", Company),
    (
        "salg",
        "salgsdokument_line",
        Of("dokument_id", "salgsdokument"),
    ),
    ("salg", "order_line_invoiced", Of("invoice_id", "invoice")),
    ("salg", "product", Company),
    ("salg", "inventory_movement", Company),
    ("salg", "utsendelse", Company),
    ("salg", "dispatch_event", Of("dispatch_id", "utsendelse")),
    ("timer", "time_entry", Company),
    ("timer", "timesheet_lock", Company),
    ("timer", "prosjekt_sats", Company),
    ("kjop", "inbox_document", Company),
    ("kjop", "inbox_mail", Company),
    ("kjop", "inbox_mail_attachment", Of("mail_id", "inbox_mail")),
    ("kjop", "company_mail_inbox", Company),
    ("kjop", "mail_sender_allow", Company),
    ("kjop", "peppol_received", Company),
    ("kjop", "peppol_receiver_change", Company),
    ("kjop", "payable_terms", Company),
    ("kjop", "payment_run", Company),
    ("kjop", "payment_run_item", Of("run_id", "payment_run")),
    ("kjop", "expense", Company),
    ("kjop", "expense_invoice", Of("expense_id", "expense")),
    ("kjop", "company_card", Company),
    ("bank", "bank_connection", Company),
    ("bank", "bank_statement", Company),
    (
        "bank",
        "bank_transaction",
        Of("statement_id", "bank_statement"),
    ),
    (
        "bank",
        "bank_match",
        Where(
            "t.bank_transaction_id in (select b.id from bank_transaction b
               join bank_statement s on s.id = b.statement_id where s.company_id = $1)",
        ),
    ),
    ("bank", "ocr_batch", Company),
    ("bank", "ocr_payment", Of("batch_id", "ocr_batch")),
    ("lonn", "employee", Company),
    ("lonn", "employee_link_change", Company),
    ("lonn", "employee_withholding_change", Company),
    ("lonn", "employee_bank_account_change", Company),
    ("lonn", "payroll_run", Company),
    ("lonn", "payroll_reversal", Company),
    ("lonn", "payroll_line", Of("run_id", "payroll_run")),
    ("lonn", "payroll_expense", Of("run_id", "payroll_run")),
    ("lonn", "payroll_travel", Of("run_id", "payroll_run")),
    ("lonn", "payroll_garnishment", Of("run_id", "payroll_run")),
    ("lonn", "payroll_garnishment_setting", Company),
    ("lonn", "tax_card_order", Company),
    ("lonn", "tax_card", Company),
    ("lonn", "tax_card_request", Company),
    (
        "lonn",
        "tax_card_request_failure",
        Of("request_id", "tax_card_request"),
    ),
    ("lonn", "garnishment", Company),
    (
        "lonn",
        "garnishment_version",
        Of("garnishment_id", "garnishment"),
    ),
    ("lonn", "garnishment_letter", Company),
    ("lonn", "garnishment_fetch", Company),
    (
        "lonn",
        "garnishment_fetch_outcome",
        Of("fetch_id", "garnishment_fetch"),
    ),
    ("lonn", "garnishment_fetched", Company),
    ("lonn", "sick_pay_fetch", Company),
    (
        "lonn",
        "sick_pay_fetch_outcome",
        Of("fetch_id", "sick_pay_fetch"),
    ),
    ("lonn", "sick_pay_request", Company),
    ("lonn", "sick_pay_submission", Company),
    (
        "lonn",
        "sick_pay_submission_event",
        Of("submission_id", "sick_pay_submission"),
    ),
    ("lonn", "sick_pay_lookup", Company),
    (
        "lonn",
        "sick_pay_lookup_outcome",
        Of("lookup_id", "sick_pay_lookup"),
    ),
    ("lonn", "sick_pay_access_log", Company),
    ("lonn", "sick_pay_refund_claim", Company),
    ("lonn", "nav_settlement_fetch", Company),
    (
        "lonn",
        "nav_settlement_fetch_outcome",
        Of("fetch_id", "nav_settlement_fetch"),
    ),
    ("lonn", "nav_settlement_report", Company),
    ("lonn", "nav_refund_contribution", Company),
    ("lonn", "pension_agreement", Company),
    ("lonn", "pension_premium", Company),
    ("lonn", "amelding_submission", Company),
    (
        "lonn",
        "amelding_submission_event",
        Of("submission_id", "amelding_submission"),
    ),
    ("lonn", "contractor_assessment", Company),
    ("lonn", "contractor_report_submission", Company),
    (
        "lonn",
        "contractor_report_submission_event",
        Of("submission_id", "contractor_report_submission"),
    ),
    ("aksjeeierbok", "shareholder", Company),
    ("aksjeeierbok", "share_event", Company),
    ("aksjeeierbok", "dividend", Company),
    ("aksjeeierbok", "shareholder_return_submission", Company),
    (
        "aksjeeierbok",
        "shareholder_return_submission_form",
        Of("submission_id", "shareholder_return_submission"),
    ),
    (
        "aksjeeierbok",
        "shareholder_return_submission_event",
        Of("submission_id", "shareholder_return_submission"),
    ),
    ("innsendinger", "mva_terminordning", Company),
    ("innsendinger", "vat_filing", Company),
    (
        "innsendinger",
        "vat_filing_event",
        Of("filing_id", "vat_filing"),
    ),
    ("innsendinger", "annual_accounts_filing", Company),
    (
        "innsendinger",
        "annual_accounts_filing_event",
        Of("filing_id", "annual_accounts_filing"),
    ),
    ("innsendinger", "tax_return_filing", Company),
    (
        "innsendinger",
        "tax_return_filing_event",
        Of("filing_id", "tax_return_filing"),
    ),
    ("innsendinger", "control_submission", Company),
    (
        "innsendinger",
        "control_submission_event",
        Of("submission_id", "control_submission"),
    ),
    ("innsendinger", "deadline_fetch", Company),
    (
        "innsendinger",
        "deadline_fetch_outcome",
        Of("fetch_id", "deadline_fetch"),
    ),
    ("innsendinger", "altinn_system_user", Company),
    ("innsendinger", "altinn_call_route", Company),
    ("tilgang", "person", Where(PERSONS)),
    ("tilgang", "company_member", Company),
    ("tilgang", "company_member_change", Company),
    ("tilgang", "company_invitation", Company),
    ("tilgang", "company_role", Company),
    (
        "tilgang",
        "company_role_right",
        Of("role_id", "company_role"),
    ),
    ("tilgang", "company_role_change", Company),
    ("tilgang", "engagement", Company),
    (
        "tilgang",
        "engagement_contact",
        Of("engagement_id", "engagement"),
    ),
    ("tilgang", "engagement_request", Company),
    ("tilgang", "platform_access_log", Company),
    ("tilgang", "support_access", Company),
    (
        "tilgang",
        "support_access_event",
        Of("support_access_id", "support_access"),
    ),
    (
        "tilgang",
        "support_access_log",
        Of("support_access_id", "support_access"),
    ),
    // No longer written (docs/auth.md §8); older rows still follow the company.
    ("tilgang", "access_notice", Company),
    (
        "tilgang",
        "integration",
        Where(
            "t.id in (select integration_id from integration_grant where company_id = $1
             union select u.integration_id from integration_usage u
                     join integration a on a.id = u.integration_id
                    where u.company_id = $1 and a.acts_for_person_id is not null)",
        ),
    ),
    ("tilgang", "personal_agent_policy", Company),
    ("tilgang", "integration_grant", Company),
    ("tilgang", "integration_call", Company),
    ("tilgang", "integration_usage", Company),
    ("tilgang", "agent_oppgave", Company),
    (
        "tilgang",
        "agent_oppgave_hendelse",
        Of("oppgave_id", "agent_oppgave"),
    ),
];

/// The people whose ids stand in the company's own rows. Their name and
/// nothing else: the rest belongs to them, not to the company.
const PERSONS: &str = "t.id in (
    select person_id from company_member where company_id = $1
    union select person_id from company_member_change where company_id = $1
    union select person_id from time_entry where company_id = $1
    union select person_id from expense where company_id = $1
    union select person_id from employee where company_id = $1
    union select person_id from company_closure where company_id = $1
    union select person_id from company_export where company_id = $1
    union select decided_by_person from attestation where company_id = $1
    union select holder_person_id from company_card where company_id = $1
    union select author_person_id from anchor_message where company_id = $1
    union select person_id from support_access where company_id = $1
    union select e.person_id from support_access_event e
            join support_access a on a.id = e.support_access_id where a.company_id = $1)";

/// Tables that are not in the archive, and why. The reasons are repeated
/// in Norwegian in docs/personvern.md §4.
const LEFT_OUT: &[(&str, &[&str])] = &[
    (
        "computed from what is exported, or plumbing",
        &[
            "_sqlx_migrations",
            "account_month_total",
            "bank_feed_seen",
            "voucher_counter",
            "anchor_read",
            "salgsdokument_counter",
            "agent_task_claim",
            "job",
            "job_health",
            "altinn_event_subscription",
            "dispatch_provider_document",
            "peppol_sender",
            "peppol_unroutable",
        ],
    ),
    (
        "public or shared reference data",
        &[
            "anchor_snapshot",
            "anchor_witness",
            "sats",
            "valutakurs",
            "vat_code",
            "vat_rate",
            "travel_rate_abroad",
            "subscription_plan",
            "abonnement_pris",
        ],
    ),
    (
        "secrets, or sealed sessions that are useless outside regnmed",
        &[
            "agent_llm",
            "vat_filing_grant",
            "annual_accounts_filing_grant",
            "tax_return_filing_grant",
            "idporten_identity",
        ],
    ),
    (
        "regnmed's own billing of the customer; the invoices are sent to them",
        &[
            "abonnement_faktura_run",
            "abonnement_oppfolging",
            "abonnement_stripe",
            "abonnement_stripe_price",
            "betalingskort",
            "kortbetaling",
            "company_addon",
            "subscription_payer",
            "subscription_upgrade_run",
        ],
    ),
    (
        "belongs to the firm, not to the company",
        &[
            "firm",
            "firm_invitation",
            "firm_member",
            "firm_member_change",
            "firm_subscription_line",
            "firm_subscription_run",
            "client_invitation",
            "altinn_agent_client",
            "altinn_agent_system_user",
        ],
    ),
    (
        "conversations and groups between people; an admin cannot read them either",
        &[
            "chat_conversation",
            "chat_group_change",
            "chat_message",
            "chat_message_document",
            "chat_participant",
            "chat_restart",
        ],
    ),
    (
        "a person's own e-mail settings and digests, not the company's",
        &["chat_email_digest", "chat_email_setting"],
    ),
    (
        "the operator's own staff and settings, and what outlives a deleted company",
        &[
            "platform_member",
            "platform_setting",
            "company_deletion",
            "deleted_company_record",
            "removal_queue",
        ],
    ),
    (
        "the files themselves are in the archive under dokumenter/",
        &[
            "vat_filing_document",
            "annual_accounts_filing_file",
            "tax_return_filing_file",
        ],
    ),
];

/// Columns of exported tables that stay behind: a live bank session, and
/// what we know of a person beyond the name.
const LEFT_OUT_COLUMNS: &[(&str, &str)] = &[
    ("bank_connection", "session_id"),
    ("person", "oidc_sub"),
    ("person", "email"),
];

/// Every table the archive accounts for, exported or not.
pub fn accounted_tables() -> Vec<&'static str> {
    TABLES
        .iter()
        .map(|(_, table, _)| *table)
        .chain(LEFT_OUT.iter().flat_map(|(_, t)| t.iter().copied()))
        .collect()
}

/// The documents: folder, then a query giving path, hash and size, then how
/// to fetch one. Bytes are in the row or in the object store.
///
/// A document that was booked is the same bytes as the voucher attachment
/// (docs/blob-store.md), so it is taken out once, with its voucher.
struct Documents {
    folder: &'static str,
    /// `id`, `path`, `sha` (may be null) and `size`, with `$1` = company.
    /// 8 MB is assumed when only the object store knows the size.
    list: &'static str,
    /// Column and row of `id`'s bytes, null when they are in the object store.
    content: (&'static str, &'static str),
}

const DOCUMENTS: &[Documents] = &[
    Documents {
        folder: "bilag",
        list: "select a.id::text as id, j.code || '-' || v.fiscal_year || '-' ||
                      lpad(v.voucher_number::text, 5, '0') || '/' || a.filename as path,
                      a.sha256 as sha, a.byte_size::bigint as size
               from attachment a join voucher v on v.id = a.voucher_id
               join journal j on j.id = v.journal_id
               where a.company_id = $1
               order by j.code, v.fiscal_year, v.voucher_number, a.created_at",
        content: ("content", "attachment where id = $1::uuid"),
    },
    Documents {
        folder: "innboks, ikke bokført",
        list: "select d.id::text as id,
                      to_char(d.created_at, 'YYYY-MM-DD') || ' ' || d.filename as path,
                      d.sha256 as sha, d.byte_size::bigint as size
               from inbox_document d where d.company_id = $1
                 and not exists (select 1 from attachment a
                                  where a.company_id = $1 and a.sha256 = d.sha256)
               order by d.created_at",
        content: ("content", "inbox_document where id = $1::uuid"),
    },
    Documents {
        folder: "e-post",
        list: "select m.id::text as id,
                      to_char(m.received_at, 'YYYY-MM-DD HH24MISS') || '.eml' as path,
                      m.raw_sha256 as sha, coalesce(octet_length(m.raw), 8388608)::bigint as size
               from inbox_mail m where m.company_id = $1 order by m.received_at",
        content: ("raw", "inbox_mail where id = $1::uuid"),
    },
    Documents {
        folder: "utlegg, ikke bokført",
        list: "select e.id::text as id,
                      to_char(e.dato, 'YYYY-MM-DD') || ' ' || e.receipt_filename as path,
                      e.receipt_sha256 as sha,
                      coalesce(octet_length(e.receipt_content), 8388608)::bigint as size
               from expense e where e.company_id = $1 and e.receipt_sha256 is not null
                 and not exists (select 1 from attachment a
                                  where a.company_id = $1 and a.sha256 = e.receipt_sha256)
               order by e.dato",
        content: ("receipt_content", "expense where id = $1::uuid"),
    },
    Documents {
        folder: "betalingsfiler",
        list: "select id::text as id, to_char(created_at, 'YYYY-MM-DD') || ' ' || id || '.xml'
                          as path,
                      file_sha256 as sha, coalesce(octet_length(file), 8388608)::bigint as size
               from payment_run where company_id = $1 and file_sha256 is not null
               order by created_at",
        content: ("file", "payment_run where id = $1::uuid"),
    },
    Documents {
        folder: "balansedokumentasjon",
        list: "select id::text as id, periode || '/' || konto || ' ' || vedlegg_navn as path,
                      vedlegg_sha256 as sha,
                      coalesce(octet_length(vedlegg), 8388608)::bigint as size
               from balanse_dokumentasjon where company_id = $1 and vedlegg_sha256 is not null
               order by periode, konto",
        content: ("vedlegg", "balanse_dokumentasjon where id = $1::uuid"),
    },
    Documents {
        folder: "trekkpålegg",
        list: "select id::text as id,
                      to_char(created_at, 'YYYY-MM-DD') || ' ' || filename as path,
                      sha256 as sha, byte_size::bigint as size
               from garnishment_letter where company_id = $1 order by created_at",
        content: ("content", "garnishment_letter where id = $1::uuid"),
    },
    Documents {
        folder: "mva-meldinger",
        list: "select d.ctid::text as id, f.year || ' termin ' || f.period || '/' ||
                      left(f.id::text, 8) || '/' || d.data_type ||
                      case when d.content_type like '%pdf%' then '.pdf' else '.xml' end as path,
                      null::bytea as sha, octet_length(d.content)::bigint as size
               from vat_filing_document d join vat_filing f on f.id = d.filing_id
               where f.company_id = $1 order by f.created_at, d.data_type",
        content: ("content", "vat_filing_document where ctid = $1::tid"),
    },
    Documents {
        folder: "årsregnskap",
        list: "select d.ctid::text as id, f.year || '/' || left(f.id::text, 8) || '/' ||
                      case when d.sent then 'sendt ' else 'mottatt ' end || d.name as path,
                      d.sha256 as sha, octet_length(d.content)::bigint as size
               from annual_accounts_filing_file d
               join annual_accounts_filing f on f.id = d.filing_id
               where f.company_id = $1 order by f.created_at, d.name",
        content: (
            "content",
            "annual_accounts_filing_file where ctid = $1::tid",
        ),
    },
    Documents {
        folder: "skattemelding",
        list: "select d.ctid::text as id, f.year || '/' || left(f.id::text, 8) || '/' ||
                      case when d.sent then 'sendt ' else 'mottatt ' end || d.name as path,
                      d.sha256 as sha, octet_length(d.content)::bigint as size
               from tax_return_filing_file d join tax_return_filing f on f.id = d.filing_id
               where f.company_id = $1 order by f.created_at, d.name",
        content: ("content", "tax_return_filing_file where ctid = $1::tid"),
    },
];

/// Documents fetched ahead of the one being sent: the object store answers
/// in tens of milliseconds, so one at a time would take minutes.
const AHEAD: usize = 8;
/// Document bytes in memory, for every export in the process together. The
/// API has 64 MB for everything it does; a document larger than this waits
/// until it is alone.
const ROOM_KB: u32 = 16 * 1024;
static ROOM: Semaphore = Semaphore::const_new(ROOM_KB as usize);
/// What one export reads ahead of it, so a slow receiver does not hold the
/// room the others need.
/// shortcut: a document larger than the share takes what it needs, so a slow
/// receiver of 9 MB documents made another export take 185 s instead of 11
/// (test cluster, 2026-12-14). Accepted; to fix it, send documents in pieces,
/// with ZIP data descriptors.
const SHARE_KB: u32 = ROOM_KB / 4;
/// The ledger is read one export at a time: a year of SAF-T is built whole,
/// and three at once took most of the 64 MB. Never held while sending.
static LEDGER: Mutex<()> = Mutex::const_new(());
/// A receiver that takes nothing for this long has gone, and gives back the
/// room others are waiting for.
const STALLED: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct ExportRow {
    pub id: Uuid,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub files: Option<i32>,
    pub missing: Option<Value>,
}

/// The newest exports, for the admin to see who took the data out.
pub async fn log(pool: &PgPool, company_id: Uuid) -> Result<Vec<ExportRow>> {
    Ok(sqlx::query(
        "select id, created_by, created_at, finished_at, files, missing from company_export
         where company_id = $1 order by created_at desc, id desc limit 20",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| ExportRow {
        id: r.get("id"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
        finished_at: r.get("finished_at"),
        files: r.get("files"),
        missing: r.get("missing"),
    })
    .collect())
}

/// Logs that the export begins. Nothing is sent without this row.
pub async fn begin(pool: &PgPool, company_id: Uuid, person_id: Uuid, by: &str) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into company_export (id, company_id, person_id, created_by) values ($1,$2,$3,$4)",
    )
    .bind(id)
    .bind(company_id)
    .bind(person_id)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(id)
}

/// Builds the archive and sends it piece by piece. An error ends the
/// download before the directory that makes it a ZIP; a receiver that went
/// away ends the work. A single file that cannot be read stops nothing: it
/// is named in MANGLER.csv and in the log, so one lost object never keeps a
/// customer from leaving with the rest.
pub async fn run(
    pool: PgPool,
    company_id: Uuid,
    export_id: Uuid,
    by: String,
    out: mpsc::Sender<Result<Vec<u8>>>,
) {
    if let Err(e) = build(&pool, company_id, export_id, &by, &out).await {
        if out.is_closed() {
            return;
        }
        eprintln!("export {export_id} for company {company_id} failed: {e:#}");
        let _ = out.send(Err(e)).await;
    }
}

struct Archive<'a> {
    zip: ZipWriter,
    out: &'a mpsc::Sender<Result<Vec<u8>>>,
    names: HashSet<String>,
    written: Vec<Written>,
}

impl Archive<'_> {
    async fn add(&mut self, entry: ZipEntry) -> Result<()> {
        let (parts, written) = self.zip.add(entry);
        self.written.push(written);
        for part in parts {
            send(self.out, &part).await?;
        }
        Ok(())
    }

    /// Two files may have the same name; on a disk that ignores case, also
    /// when only the case differs.
    fn unique(&mut self, path: String) -> String {
        let mut name = path.clone();
        let mut n = 1;
        while !self.names.insert(name.to_lowercase()) {
            n += 1;
            name = match path.rsplit_once('.') {
                Some((stem, ext)) if !ext.contains('/') => format!("{stem} ({n}).{ext}"),
                _ => format!("{path} ({n})"),
            };
        }
        name
    }
}

/// In small copies, so a document is freed when the last of it is handed
/// over and not when a slow receiver has read it.
async fn send(out: &mpsc::Sender<Result<Vec<u8>>>, bytes: &[u8]) -> Result<()> {
    for chunk in bytes.chunks(256 * 1024) {
        tokio::time::timeout(STALLED, out.send(Ok(chunk.to_vec())))
            .await
            .context("the receiver stopped reading")?
            .context("the receiver went away")?;
    }
    Ok(())
}

async fn build(
    pool: &PgPool,
    company_id: Uuid,
    export_id: Uuid,
    by: &str,
    out: &mpsc::Sender<Result<Vec<u8>>>,
) -> Result<()> {
    let now = Utc::now();
    let (name, orgnumber): (String, String) =
        sqlx::query_as("select name, orgnr from company where id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await?;
    let mut archive = Archive {
        zip: ZipWriter::new(now.naive_utc()),
        out,
        names: HashSet::new(),
        written: Vec::new(),
    };
    let mut missing: Vec<(String, String)> = Vec::new();

    let years: Vec<i32> = sqlx::query_scalar(
        "select distinct fiscal_year from voucher where company_id = $1 order by 1",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    // Imported history can be older than the oldest code list we have. That
    // is no fault in the archive, so it is explained and not reported missing.
    let (years, without_saft): (Vec<i32>, Vec<i32>) = years
        .into_iter()
        .partition(|y| regnmed_core::saft::saft_code_list(*y).is_ok());

    let mut readme = ZipEntry::text("LES-MEG.txt");
    readme.write(readme_text(&name, &orgnumber, by, now, &without_saft).as_bytes());
    archive.add(readme).await?;

    let entries = {
        let _alone = LEDGER.lock().await;
        tables(pool, company_id).await?
    };
    for entry in entries {
        archive.add(entry).await?;
    }

    for year in years {
        let path = format!("saf-t/SAF-T Financial_{orgnumber}_{year}.xml");
        let built = {
            let _alone = LEDGER.lock().await;
            saft(pool, company_id, year, by).await.map(|xml| {
                let mut entry = ZipEntry::text(path.as_str());
                entry.write(xml.as_bytes());
                entry.close()
            })
        };
        match built {
            Ok(entry) => archive.add(entry).await?,
            Err(e) => missing.push((path, format!("{e:#}"))),
        }
    }

    let share = &Semaphore::new(SHARE_KB as usize);
    for source in DOCUMENTS {
        let rows = sqlx::query(source.list)
            .bind(company_id)
            .fetch_all(pool)
            .await
            .with_context(|| format!("listing {}", source.folder))?;
        // Room is taken in order, before the fetch, so the next document to
        // be sent never waits for one behind it.
        let mut documents = futures_util::stream::iter(rows)
            .then(|r| async move {
                let kb = (r.get::<i64, _>("size") / 1024 + 1).clamp(1, ROOM_KB.into()) as u32;
                let own = share.acquire_many(kb.min(SHARE_KB)).await;
                (r, (own, ROOM.acquire_many(kb).await))
            })
            .map(|(r, room)| {
                let pool = pool.clone();
                async move {
                    let bytes = load(&pool, source, r.get("id"), r.get("sha")).await;
                    (r.get::<String, _>("path"), bytes, room)
                }
            })
            .buffered(AHEAD)
            .boxed();
        while let Some((path, bytes, _room)) = documents.next().await {
            let path = archive.unique(format!("dokumenter/{}/{}", source.folder, safe_path(&path)));
            match bytes {
                Ok(bytes) => archive.add(ZipEntry::document(path, bytes)).await?,
                Err(e) => missing.push((path, format!("{e:#}"))),
            }
        }
    }

    if !missing.is_empty() {
        let rows = missing
            .iter()
            .map(|(file, reason)| vec![file.clone(), reason.clone()]);
        archive
            .add(csv("MANGLER.csv", &["fil", "grunn"], rows))
            .await?;
    }
    let rows: Vec<Vec<String>> = archive
        .written
        .iter()
        .map(|w| vec![w.name.clone(), w.size.to_string(), hex::encode(w.sha256)])
        .collect();
    archive
        .add(csv("INNHOLD.csv", &["fil", "bytes", "sha256"], rows))
        .await?;

    // Logged before the last bytes: whoever holds a whole archive can be
    // sure the log says so.
    sqlx::query(
        "update company_export set finished_at = now(), files = $2, missing = $3 where id = $1",
    )
    .bind(export_id)
    .bind(archive.written.len() as i32)
    .bind(json!(
        missing
            .iter()
            .map(|(file, reason)| json!({ "file": file, "reason": reason }))
            .collect::<Vec<_>>()
    ))
    .execute(pool)
    .await?;
    send(out, &archive.zip.finish()).await
}

/// Every table, read in one snapshot so they agree with each other. Held
/// compressed until all are read: the connection is then given back before
/// the first byte goes to a receiver that may be slow.
async fn tables(pool: &PgPool, company_id: Uuid) -> Result<Vec<ZipEntry>> {
    let mut tx = pool.begin().await?;
    sqlx::query("set transaction isolation level repeatable read, read only")
        .execute(&mut *tx)
        .await?;
    let mut columns: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for r in sqlx::query(
        "select table_name::text as t, column_name::text as c, data_type::text as d
         from information_schema.columns where table_schema = 'public'
         order by table_name, ordinal_position",
    )
    .fetch_all(&mut *tx)
    .await?
    {
        columns
            .entry(r.get("t"))
            .or_default()
            .push((r.get("c"), r.get("d")));
    }

    let mut entries = Vec::with_capacity(TABLES.len());
    for (folder, table, rows) in TABLES {
        let columns: Vec<&(String, String)> = columns
            .get(*table)
            .with_context(|| format!("the table {table} does not exist"))?
            .iter()
            // Bytes are hashes, which are exported, or content, which is
            // a document or a secret and never belongs in a table.
            .filter(|(c, d)| d != "bytea" || c.ends_with("sha256") || c.ends_with("hash"))
            .filter(|(c, _)| !LEFT_OUT_COLUMNS.contains(&(*table, c.as_str())))
            .collect();
        let condition = rows.condition();
        let fields: Vec<String> = columns
            .iter()
            .map(|(c, d)| match d.as_str() {
                "bytea" => format!("encode(t.\"{c}\", 'hex')"),
                _ => format!("t.\"{c}\"::text"),
            })
            .collect();
        let sql = format!(
            "select array[{}]::text[] from \"{table}\" t where {condition} order by t.\"{}\"",
            fields.join(", "),
            columns[0].0,
        );
        let mut entry = csv(
            &format!("tabeller/{folder}/{table}.csv"),
            &columns.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>(),
            [],
        );
        let mut found = sqlx::query_scalar::<_, Vec<Option<String>>>(sqlx::AssertSqlSafe(sql))
            .bind(company_id)
            .fetch(&mut *tx);
        while let Some(row) = found
            .try_next()
            .await
            .with_context(|| format!("reading {table}"))?
        {
            entry.write(csv_line(row.iter().map(|v| v.as_deref().unwrap_or(""))).as_bytes());
        }
        entries.push(entry.close());
    }
    Ok(entries)
}

async fn saft(pool: &PgPool, company_id: Uuid, year: i32, by: &str) -> Result<String> {
    let (start, end) = regnmed_core::fiscal_year::period(year).context("ugyldig år")?;
    let (first, last) = by.trim().rsplit_once(' ').unwrap_or(("-", by.trim()));
    let input = crate::load_saft_input(pool, company_id, start, end, first, last).await?;
    regnmed_core::saft::render(&input).map_err(anyhow::Error::msg)
}

async fn load(
    pool: &PgPool,
    source: &Documents,
    id: &str,
    sha: Option<Vec<u8>>,
) -> Result<Vec<u8>> {
    let (column, row) = source.content;
    let size: Option<i32> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select octet_length({column}) from {row}"
    )))
    .bind(id)
    .fetch_one(pool)
    .await?;
    let in_row = match size {
        None => None,
        Some(size) => {
            // In pieces: a pooled connection keeps a buffer as large as the
            // largest row it has read.
            const PIECE: i32 = 256 << 10;
            let sql = format!("select substring({column} from $2 for {PIECE}) from {row}");
            let mut bytes = Vec::with_capacity(size as usize);
            while bytes.len() < size as usize {
                let piece: Vec<u8> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.as_str()))
                    .bind(id)
                    .bind(bytes.len() as i32 + 1)
                    .fetch_one(pool)
                    .await?;
                anyhow::ensure!(!piece.is_empty(), "innholdet er kortere enn raden sier");
                bytes.extend(piece);
            }
            Some(bytes)
        }
    };
    match (sha, in_row) {
        (Some(sha), in_row) => blobs().load(in_row, &sha).await,
        (None, Some(bytes)) => Ok(bytes),
        (None, None) => anyhow::bail!("innholdet finnes ikke"),
    }
}

/// A path a user can unpack anywhere: names come from outside (an e-mail's
/// attachment can be called anything), so no name climbs out of its folder,
/// and none holds a character Windows refuses.
fn safe_path(path: &str) -> String {
    path.split('/')
        .map(|part| {
            let clean: String = part
                .chars()
                .map(|c| match c {
                    '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                    c if c.is_control() => '_',
                    c => c,
                })
                .collect();
            let clean = clean.trim_matches([' ', '.']);
            let keep = clean.chars().count().saturating_sub(120);
            // The end of a long name is kept: that is where the type is.
            let clean: String = clean.chars().skip(keep).collect();
            if clean.is_empty() { "_".into() } else { clean }
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn csv_line<'a>(fields: impl Iterator<Item = &'a str>) -> String {
    let mut line = fields.map(csv_field).collect::<Vec<_>>().join(";");
    line.push_str("\r\n");
    line
}

/// Semicolons, UTF-8 with BOM: what a Norwegian spreadsheet opens.
fn csv(name: &str, header: &[&str], rows: impl IntoIterator<Item = Vec<String>>) -> ZipEntry {
    let mut entry = ZipEntry::text(name);
    entry.write("\u{feff}".as_bytes());
    entry.write(csv_line(header.iter().copied()).as_bytes());
    for row in rows {
        entry.write(csv_line(row.iter().map(String::as_str)).as_bytes());
    }
    entry
}

fn readme_text(
    name: &str,
    orgnumber: &str,
    by: &str,
    now: DateTime<Utc>,
    without_saft: &[i32],
) -> String {
    let without_saft = if without_saft.is_empty() {
        String::new()
    } else {
        let years: Vec<String> = without_saft.iter().map(i32::to_string).collect();
        format!(
            "              Det finnes ingen SAF-T-fil for {}, fordi regnmed ikke har\r\n\
             \x20             Skatteetatens kodeliste for så gamle år. Posteringene ligger i\r\n\
             \x20             tabeller/regnskap/ og bilagene i dokumenter/ som for andre år.\r\n",
            years.join(", ")
        )
    };
    format!(
        "Alle opplysningene til {name} (org.nr. {orgnumber}) i regnmed\r\n\
         Hentet ut av {by}, {} UTC\r\n\
         \r\n\
         saf-t/        Regnskapet i standardformatet SAF-T Regnskap, én fil per år.\r\n\
         \x20             Filene kan leses inn i et annet regnskapssystem.\r\n\
         {without_saft}\
         dokumenter/   Bilag, fakturaer, kvitteringer, brev og innsendte oppgaver.\r\n\
         \x20             Bilagene ligger i mapper: journal-år-bilagsnummer.\r\n\
         tabeller/     Alt annet som CSV, ordnet etter tema. Her ligger også lønn,\r\n\
         \x20             aksjeeierbok, timer og hvem som har hatt tilgang.\r\n\
         INNHOLD.csv   Alle filene med størrelse og SHA-256.\r\n\
         MANGLER.csv   Finnes bare hvis noe ikke kunne leses. Ta da kontakt med oss.\r\n\
         \r\n\
         Om tabellene\r\n\
         - Beløp i kolonner som slutter på _ore er hele øre. 12345 er 123,45 kr.\r\n\
         - Debet er positivt og kredit negativt.\r\n\
         - En id i én tabell viser til samme id i en annen: entry.voucher_id er voucher.id.\r\n\
         - Tekst som et regneark ville lest som en formel, har fått en apostrof foran.\r\n\
         \r\n\
         Oppbevaring\r\n\
         Filen inneholder personopplysninger, blant annet fødselsnummer og lønn.\r\n\
         Oppbevar den trygt. Regnskapsmateriale skal etter bokføringsloven § 13\r\n\
         normalt oppbevares i fem år etter regnskapsårets slutt.\r\n",
        now.format("%d.%m.%Y %H:%M"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_from_outside_cannot_leave_its_folder() {
        assert_eq!(
            safe_path("A-2026-00001/faktura.pdf"),
            "A-2026-00001/faktura.pdf"
        );
        assert_eq!(safe_path("../../etc/passwd"), "_/_/etc/passwd");
        assert_eq!(safe_path("C:\\x\\y.pdf"), "C__x_y.pdf");
        assert_eq!(safe_path("a\n*.pdf "), "a__.pdf");
        assert_eq!(safe_path(""), "_");
        let long = format!("{}.pdf", "å".repeat(300));
        assert!(safe_path(&long).ends_with("å.pdf"));
        assert_eq!(safe_path(&long).chars().count(), 120);
    }

    #[test]
    fn no_table_is_listed_twice() {
        let mut seen = HashSet::new();
        for table in accounted_tables() {
            assert!(seen.insert(table), "{table} is listed twice");
        }
    }
}
