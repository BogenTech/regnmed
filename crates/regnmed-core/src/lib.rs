//! Domain model for the regnmed ledger.
//!
//! This crate has no database or I/O dependencies: it defines money,
//! vouchers, the double-entry invariants, and the canonical hashing that
//! makes the ledger chain tamper-evident. Everything here must stay
//! deterministic — the same voucher content must hash identically forever,
//! on any machine, or chain verification breaks.

pub mod accrual;
pub mod amelding;
pub mod anchor;
pub mod annual_accounts;
pub mod annual_notes;
pub mod annual_statement;
pub mod assets;
pub mod audit;
pub mod bank;
pub mod bankcsv;
pub mod bankfeed;
pub mod budget;
pub mod camt053;
pub mod capital_goods;
pub mod cash_register;
pub mod chart_of_accounts;
pub mod contractor_payments;
pub mod csvutil;
pub mod currency;
pub mod ehf;
pub mod ehf_import;
pub mod email;
pub mod error;
pub mod expenses;
pub mod fakturapdf;
pub mod fiscal_year;
pub mod garnishment;
pub mod hash;
pub mod image;
pub mod inventory;
pub mod invoice;
pub mod kid;
pub mod language;
pub mod migration_csv;
pub mod money;
pub mod nav_settlement;
pub mod nin;
pub mod occupation;
pub mod ocr;
pub mod orgnumber;
pub mod owner_equity;
pub mod pain001;
pub mod payout_report;
pub mod payroll;
pub mod payslip;
pub mod pdf;
pub mod pdftext;
pub mod pension;
pub mod peppol;
pub mod qr;
pub mod rates;
pub mod receivable_loss;
pub mod reminders;
pub mod saft;
pub mod saft_import;
pub mod secret;
pub mod share_register;
pub mod shareholder_return;
pub mod sick_pay;
pub mod statements;
pub mod subscription;
pub mod tax_return;
pub mod travel;
pub mod vat;
pub mod vat_return;
pub mod voucher;
pub mod voucher_hints;
pub mod voucher_kinds;
pub mod withholding_table;
pub(crate) mod xml;
mod xml_read;
pub mod zip;

pub use error::LedgerError;
pub use money::Ore;
