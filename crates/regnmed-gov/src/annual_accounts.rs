//! Brønnøysundregistrenes årsregnskap (RR-0002) as an Altinn 3 app
//! (#12, docs/aarsregnskap.md). The calls are the shared
//! [`crate::altinn_app::AppClient`]; this file names what is this app's
//! own, as read from its metadata and process in TT02 on 2026-11-30:
//!
//! - `Hovedskjema` and `Underskjema` are created with the instance
//!   (`autoCreate`), so they are filled with PUT, never added.
//! - `Utfylling` is left with the action `confirm`, `Signering` with
//!   `sign`. Signing needs a person: the app's own text says «Du må være
//!   logget inn som person for å signere dokumenter».
//! - A system-filled form cannot be sent back from signing: the app shows
//!   `reject` only when `systemNavn` is «Altinn».

/// The app for an ordinary company account (oppstilling etter art).
pub const APP: &str = "brg/aarsregnskap-vanlig-202406";

/// Data types of the app (its applicationmetadata, vendored in
/// docs/aarsregnskap/).
pub const DATA_TYPE_MAIN_FORM: &str = "Hovedskjema";
pub const DATA_TYPE_SUB_FORM: &str = "Underskjema";
pub const DATA_TYPE_ATTACHMENT: &str = "Vedlegg";
/// Written by the app when the form is signed.
pub const DATA_TYPE_SIGNATURE: &str = "signature";
/// The app's PDF of the form, made when filling ends.
pub const DATA_TYPE_PDF: &str = "ref-data-as-pdf";

/// The process (docs/aarsregnskap/process.bpmn).
pub const TASK_FILLING: &str = "Utfylling";
pub const TASK_SIGNING: &str = "Signering";
pub const ACTION_CONFIRM: &str = "confirm";
pub const ACTION_SIGN: &str = "sign";

/// Where the app's instances live, from `AARSREGNSKAP_APP_URL`, e.g.
/// `https://brg.apps.tt02.altinn.no/brg/aarsregnskap-vanlig-202406`.
/// Unset, filing from regnmed is off: production is opted into, never
/// fallen into.
pub fn instances_url_from_env() -> Option<String> {
    std::env::var("AARSREGNSKAP_APP_URL")
        .ok()
        .map(|url| format!("{}/instances", url.trim().trim_end_matches('/')))
}
