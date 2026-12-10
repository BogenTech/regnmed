//! Trekkpålegg against Skatteetatens REAL test environment, through
//! `regnmed_gov::garnishment` (docs/trekkpalegg.md).
//!
//! Never runs in CI: skips unless TREKKPALEGG_LIVE=1, and needs the
//! Maskinporten test client (docs/secrets.md):
//!
//!     set -a; . ~/.config/regnmed/maskinporten-test.env; set +a
//!     TREKKPALEGG_LIVE=1 cargo nextest run -p regnmed-gov --test garnishment_live --no-capture
//!
//! Lists the test orders Skatteetaten created for the synthetic Tenor
//! company 311032240 (SSV-6690, 2026-12-10) and checks that every one is
//! read. Listing changes nothing at Skatteetaten. The answer captured on
//! 2026-12-10 is docs/trekkpalegg/liste-fra-testmiljoet.json, which the
//! module's unit tests read.

use regnmed_gov::garnishment::{GarnishmentClient, SCOPES, parse_list};
use regnmed_gov::maskinporten::{MaskinportenConfig, TokenProvider};

const COMPANY: &str = "311032240";

#[tokio::test]
async fn orders_from_the_test_environment() {
    if std::env::var("TREKKPALEGG_LIVE").as_deref() != Ok("1") {
        eprintln!("skipping: TREKKPALEGG_LIVE=1 not set");
        return;
    }
    let mut config = MaskinportenConfig::from_env().expect("MASKINPORTEN_* from the test env file");
    config.scopes = SCOPES.into();
    let provider = TokenProvider::new(config);
    let answer = GarnishmentClient::from_env()
        .list(&provider.own(), COMPANY)
        .await
        .expect("list");
    let orders = parse_list(&answer).expect("every order read");
    assert!(!orders.is_empty(), "Skatteetaten's test orders are gone");
    for o in &orders {
        assert_eq!(o.employer, COMPANY);
        assert!(o.periods.iter().all(|p| p.size.is_ok()), "{}", o.id);
        println!("{} v{} aktiv={} {:?}", o.id, o.version, o.active, o.periods);
    }
}
