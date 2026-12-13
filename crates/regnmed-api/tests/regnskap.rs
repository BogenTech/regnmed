//! The accounts out: reports, audit, budget, chart of accounts and migration.
//!
//! One binary for several test files: each tests/*.rs links separately,
//! and 33 of them held a single test. nextest runs every test in its own
//! process regardless, so the grouping costs no parallelism.

mod common;

#[path = "grupper/audit.rs"]
mod audit;
#[path = "grupper/budsjett.rs"]
mod budget;
#[path = "grupper/kontoplan.rs"]
mod chart_of_accounts;
#[path = "grupper/frister.rs"]
mod frister;
#[path = "grupper/hovedbok.rs"]
mod hovedbok;
#[path = "grupper/nokkeltall.rs"]
mod key_figures;
#[path = "grupper/migrering.rs"]
mod migrering;
#[path = "grupper/owner_equity.rs"]
mod owner_equity;
#[path = "grupper/reports.rs"]
mod reports;
#[path = "grupper/saft_migration.rs"]
mod saft_migration;
#[path = "grupper/statements.rs"]
mod statements;
