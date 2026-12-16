//! People and assets: hours, utlegg, fixed assets and shareholders.
//!
//! One binary for several test files: each tests/*.rs links separately,
//! and 33 of them held a single test. nextest runs every test in its own
//! process regardless, so the grouping costs no parallelism.

mod common;

#[path = "grupper/altinn_client_system_user.rs"]
mod altinn_client_system_user;
#[path = "grupper/altinn_system_user.rs"]
mod altinn_system_user;
#[path = "grupper/amelding.rs"]
mod amelding;
#[path = "grupper/annual_statement.rs"]
mod annual_statement;
#[path = "grupper/ansattkobling.rs"]
mod ansattkobling;
#[path = "grupper/assets.rs"]
mod assets;
#[path = "grupper/expenses.rs"]
mod expenses;
#[path = "grupper/garnishment_fetch.rs"]
mod garnishment_fetch;
#[path = "grupper/inntektsmelding.rs"]
mod inntektsmelding;
#[path = "grupper/payroll_prefill.rs"]
mod payroll_prefill;
#[path = "grupper/share_register.rs"]
mod share_register;
#[path = "grupper/sick_pay_rail.rs"]
mod sick_pay_rail;
#[path = "grupper/tax_card.rs"]
mod tax_card;
#[path = "grupper/terms.rs"]
mod terms;
#[path = "grupper/timesheet.rs"]
mod timesheet;
