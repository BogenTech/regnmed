//! PostgreSQL persistence for the regnmed ledger.
//!
//! Queries use sqlx's runtime API for now so the workspace builds without a
//! live database. Once the dev database is a fixture of CI, migrate hot
//! paths to `sqlx::query!` + `cargo sqlx prepare` for compile-time checking.

pub mod access_notice;
pub mod accrual;
pub mod agent_task;
pub mod agentllm;
pub mod altinn_agent;
pub mod altinn_system_user;
pub mod amelding_submission;
pub mod anchor;
pub mod anchor_thread;
pub mod annual_accounts_filing;
pub mod annual_notes;
pub mod annual_statement;
pub mod approval;
pub mod asset;
pub mod attachment;
pub mod audit;
pub mod auto_reminders;
pub mod balance_documentation;
pub mod bank;
pub mod bank_feed;
pub mod blob;
pub mod budget;
pub mod bulk_invoice;
pub mod capital_good;
pub mod cash_register;
pub mod chart_of_accounts;
pub mod chat;
pub mod client_invitation;
pub mod company_card;
pub mod company_closure;
pub mod company_deletion;
pub mod company_export;
pub mod contractor_payments;
pub mod control_submission;
pub mod currency;
pub mod customer_advance;
pub mod deadlines;
pub mod dimension;
pub mod dispatch;
pub mod ehf;
pub mod email;
pub mod engagement;
pub mod expenses;
pub mod firm_billing;
pub mod firm_members;
pub mod garnishment;
pub mod inbox;
pub mod integration;
pub mod invoice;
pub mod invoice_template;
pub mod job;
pub mod job_health;
pub mod ledger;
pub mod ledger_totals;
pub mod marketplace;
pub mod members;
pub mod migration;
pub mod nav_refund_contribution;
pub mod nav_settlement;
pub mod ocr;
pub mod opening;
pub mod owner_equity;
pub mod payments;
pub mod payroll;
pub mod pension;
pub mod peppol;
pub mod peppol_receive;
pub mod peppol_worker;
pub mod period;
pub mod plans;
pub mod platform;
pub mod product;
pub mod rates;
pub mod receivable_loss;
pub mod reminders;
pub mod roles;
pub mod saft;
pub mod saft_import;
pub mod sales_document;
pub mod schedule;
pub mod settings;
pub mod share_register;
pub mod shareholder_return_submission;
pub mod sick_pay;
pub mod sick_pay_refund;
pub mod statements;
pub mod subledger;
pub mod subscription;
pub mod subscription_follow_up;
pub mod support_access;
pub mod tax_card;
pub mod tax_return_filing;
pub mod tenancy;
pub mod terms;
#[doc(hidden)]
pub mod test_support;
pub mod timesheet;
pub mod travel;
pub mod vat;
pub mod vat_filing;
pub mod work_queue;
pub mod year_end;

pub use anchor::*;
pub use approval::*;
pub use asset::*;
pub use attachment::*;
pub use audit::*;
pub use bank::*;
pub use blob::{Blobs, StoreFault};
pub use budget::*;
pub use bulk_invoice::*;
pub use capital_good::*;
pub use chart_of_accounts::*;
pub use currency::*;
pub use customer_advance::*;
pub use dimension::*;
pub use dispatch::*;
pub use ehf::*;
pub use email::*;
pub use engagement::*;
pub use expenses::*;
pub use inbox::*;
pub use integration::*;
pub use invoice::*;
pub use invoice_template::*;
pub use job_health::*;
pub use ledger::*;
pub use ledger_totals::*;
pub use marketplace::*;
pub use migration::*;
pub use ocr::*;
pub use opening::*;
pub use owner_equity::*;
pub use payments::*;
pub use period::*;
pub use platform::*;
pub use product::*;
pub use rates::*;
pub use receivable_loss::*;
pub use reminders::*;
pub use saft::*;
pub use saft_import::*;
pub use sales_document::*;
pub use settings::*;
pub use statements::*;
pub use subledger::*;
pub use tenancy::*;
pub use timesheet::*;
pub use vat::*;
pub use work_queue::*;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

/// Migrations embedded from `crates/regnmed-db/migrations`. sqlx records a
/// checksum per applied migration and refuses to run if an already-applied
/// file changed on disk — treat the migrations directory as append-only.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!();

pub async fn connect(database_url: &str) -> Result<PgPool, sqlx::Error> {
    // The portal fires ~20 requests on load and each holds a connection for
    // its queries; at 5 per process they queued (2026-11-08). Connections
    // open lazily, so 20 is a ceiling, not a cost: two API replicas plus jobs
    // stay well under Postgres's max_connections of 100.
    PgPoolOptions::new()
        .max_connections(20)
        .connect(database_url)
        .await
}
