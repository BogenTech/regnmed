//! Clients for the Norwegian government rail.
//!
//! - [`maskinporten`]: machine-to-machine OAuth2 tokens via signed JWT
//!   grants — the shared foundation every Skatteetaten/Altinn API rides
//!   on (delegation lets a regnskapsfører act for client orgs).
//! - [`mvamelding`]: Skatteetaten's mva-melding validation API. The
//!   Altinn3 submission (instance) flow follows once real test
//!   credentials exist; see docs/gov.md.
//! - [`amelding`]: Skatteetatens a-melding API — submission with a
//!   systembruker token and the feedback via Dialogporten.
//! - [`annual_accounts`]: Brønnøysundregistrenes årsregnskap app — the
//!   target only; the submission is not built (docs/aarsregnskap.md).
//! - [`altinn_events`]: Altinn Events subscriptions, so Skatteetatens
//!   feedback arrives as an event instead of being asked for.
//! - [`tax_card`]: skattekort til arbeidsgiver -- ordering the cards and
//!   reading what each one means for the employee's withholding.
//! - [`sick_pay`]: Nav's sykepenger API -- the employer's
//!   inntektsmelding (not wired; docs/inntektsmelding.md).
//! - [`garnishment`]: trekkpålegg -- the employer's whole list of
//!   utleggstrekk orders, read without a float.
//! - [`recommand`] and [`peppol_directory`]: the Peppol access point and
//!   the public SML/SMP lookup (docs/efaktura.md).
//! - [`tsa`]: RFC 3161 timestamping — the external witness for anchor
//!   roots (docs/anchoring.md).
//!
//! Nothing here touches the ledger: regnmed-core builds the documents,
//! this crate moves them.

/// One pooled HTTP client for the lookups the portal calls while someone
/// types (addresses, Enhetsregisteret, routing): a fresh client per
/// request means a fresh TLS handshake per keystroke. Timeouts are set
/// per request.
pub(crate) fn http() -> reqwest::Client {
    static CLIENT: std::sync::LazyLock<reqwest::Client> =
        std::sync::LazyLock::new(reqwest::Client::new);
    CLIENT.clone()
}

pub mod addresses;
pub mod altinn_app;
pub mod altinn_events;
pub mod altinn_system_user;
pub mod amelding;
pub mod annual_accounts;
pub mod bankfeed;
pub mod brreg;
pub mod contractor_payments;
pub mod control_submission;
pub mod deadlines;
pub mod enablebanking;
pub mod finanstilsynet;
pub mod garnishment;
pub mod idporten;
pub mod maskinporten;
pub mod nav_settlement;
pub mod norgesbank;
pub mod peppol_directory;
pub mod recommand;
pub mod regnid;
pub mod routing;
pub mod shareholder_return;
pub mod sick_pay;
pub mod stripe;
pub mod tax_card;
pub mod tax_return;
pub mod textreader;
pub mod tsa;
pub mod vat_return;
