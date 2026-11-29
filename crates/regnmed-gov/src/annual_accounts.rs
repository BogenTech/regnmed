//! Brønnøysundregistrenes årsregnskap (RR-0002) as an Altinn 3 app
//! (#12, docs/aarsregnskap.md). **The submission is not built**: the
//! vendor access is not ordered, Brreg's XSD package is handed out on
//! request only, and signing must be done by a person authenticated with
//! ID-porten — a systembruker can fill and lock the instance, not sign it.
//!
//! What is here is the target, so the client has one place to start:
//! `regnmed_core::annual_accounts` renders the two data elements below,
//! and the flow is the Altinn app API the mva-melding already uses
//! (instance → data → `process/next` → signing task).

/// The app for an ordinary company account (oppstilling etter art).
pub const APP: &str = "brg/aarsregnskap-vanlig-202406";

/// Data types of the app (its applicationmetadata, vendored in
/// docs/aarsregnskap/).
pub const DATA_TYPE_MAIN_FORM: &str = "Hovedskjema";
pub const DATA_TYPE_SUB_FORM: &str = "Underskjema";
pub const DATA_TYPE_ATTACHMENT: &str = "Vedlegg";

/// Where the app lives, from `AARSREGNSKAP_APP_URL`. Defaults to TT02 —
/// production is opted into, never fallen into, as for the other
/// authority clients.
pub fn app_url() -> String {
    std::env::var("AARSREGNSKAP_APP_URL")
        .unwrap_or_else(|_| format!("https://brg.apps.tt02.altinn.no/{APP}"))
        .trim_end_matches('/')
        .to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_default_is_the_test_environment() {
        if std::env::var("AARSREGNSKAP_APP_URL").is_err() {
            assert_eq!(
                super::app_url(),
                "https://brg.apps.tt02.altinn.no/brg/aarsregnskap-vanlig-202406"
            );
        }
    }
}
