//! Nav's sykepenger API against Nav's REAL test environment, through
//! `regnmed_gov::sick_pay` (docs/inntektsmelding.md, #184).
//!
//! Never runs in CI: skips unless SYKEPENGER_LIVE=1, and needs the
//! Maskinporten test client (docs/secrets.md):
//!
//!     set -a; . ~/.config/regnmed/maskinporten-test.env; set +a
//!     SYKEPENGER_LIVE=1 cargo nextest run -p regnmed-gov --test sick_pay_live --no-capture
//!
//! Reads the forespørsel Dolly's sick test person produced for the
//! synthetic Tenor company 311032240 (2026-12-16) and Nav's own income
//! figures; reading changes nothing at Nav. With SYKEPENGER_SUBMIT=1 it
//! also ANSWERS: `Ny` while the forespørsel is AKTIV, `Endring` once it is
//! BESVART, then waits for Nav's verdict -- so two runs are §7's
//! "answered, then corrected". Every later run sends the SAME Endring
//! again, which Nav may refuse as a duplicate; change the refund stop
//! date below before running it a third time.

use chrono::NaiveDate;
use regnmed_gov::maskinporten::{MaskinportenConfig, TokenProvider};
use regnmed_gov::sick_pay::{
    EmployerPeriod, ForespoerselStatus, Income, Outcome, Period, Refund, Request, SCOPES, Sender,
    SickPayClient, SubmissionKind,
};

const COMPANY: &str = "311032240";
const BUSINESS_UNIT: &str = "314752538";
/// STOR DREGG, Dolly group 12092: a SYNTHETIC person (month + 40 = Dolly).
const SICK: &str = "06848599377";

#[tokio::test]
async fn forespoersel_from_the_test_environment() {
    if std::env::var("SYKEPENGER_LIVE").as_deref() != Ok("1") {
        eprintln!("skipping: SYKEPENGER_LIVE=1 not set");
        return;
    }
    let mut config = MaskinportenConfig::from_env().expect("MASKINPORTEN_* from the test env file");
    config.scopes = SCOPES.into();
    let provider = TokenProvider::new(config);
    let tokens = provider.own();
    let client = SickPayClient::from_env();

    let all = client
        .forespoersler(&tokens, COMPANY, BUSINESS_UNIT)
        .await
        .expect("forespørsler");
    let f = all
        .iter()
        .map(|f| &f.request)
        .filter(|f| f.nin == SICK)
        .max_by_key(|f| f.serial)
        .expect("Dolly's forespørsel for the sick test person is gone");
    assert_eq!(f.business_unit, BUSINESS_UNIT);
    println!(
        "loepenr {} {:?} inntektsdato {} agp={} inntekt={} sykmeldt {:?} egenmeldt {:?}",
        f.serial,
        f.status,
        f.income_date,
        f.employer_period_required,
        f.income_required,
        f.sick_leave_periods,
        f.self_certified_periods
    );

    let nav = client
        .nav_income(&tokens, COMPANY, f.nav_reference_id, f.income_date)
        .await
        .expect("Nav's income figures");
    println!("Nav: {:?} average {:?}", nav.per_month, nav.average_ore);

    if std::env::var("SYKEPENGER_SUBMIT").as_deref() != Ok("1") {
        return;
    }
    let kind = match f.status {
        ForespoerselStatus::Active => SubmissionKind::New,
        ForespoerselStatus::Answered => SubmissionKind::Correction,
        ForespoerselStatus::Discarded => panic!("the forespørsel was withdrawn"),
    };
    let monthly = nav.average_ore.expect("Nav has an average");
    // The arbeidsgiverperiode below counts from the sykmelding alone.
    assert!(
        f.self_certified_periods.is_empty(),
        "egenmelding days move the arbeidsgiverperiode; build it from them first"
    );
    let first = f
        .sick_leave_periods
        .first()
        .expect("a forespørsel has a sykmelding")
        .from;
    let d = |s: &str| s.parse::<NaiveDate>().unwrap();
    let request = Request {
        nav_reference_id: f.nav_reference_id,
        // 16 calendar days from the first day of absence, no egenmelding.
        employer_period: f.employer_period_required.then(|| EmployerPeriod {
            periods: vec![Period {
                from: first,
                to: first + chrono::Days::new(15),
            }],
            reduced_pay: None,
        }),
        income: f.income_required.then(|| Income {
            amount_ore: monthly,
            income_date: f.income_date,
            reasons: vec![],
        }),
        // The Endring stops the refund at the end of the sick leave, so
        // the correction carries a real change.
        refund: Some(Refund {
            monthly_ore: monthly,
            changes: match kind {
                SubmissionKind::New => vec![],
                SubmissionKind::Correction => vec![regnmed_gov::sick_pay::RefundChange {
                    amount_ore: 0,
                    from: d("2026-12-07"),
                }],
            },
        }),
        benefits_in_kind: vec![],
        nin: f.nin.clone(),
        kind,
        contact: Some("regnmed live test".into()),
        employer_phone: "22222222".into(),
        sender: Sender {
            system_name: "regnmed".into(),
            system_version: env!("CARGO_PKG_VERSION").into(),
        },
    };
    let receipt = client
        .submit(&tokens, COMPANY, &request)
        .await
        .expect("submit");
    println!("{kind:?} sent: {}", receipt.submission_id);

    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        let s = client
            .status(&tokens, COMPANY, &receipt.submission_id)
            .await
            .expect("status");
        println!("status {:?} {:?}", s.status, s.error);
        match s.status {
            Outcome::Received => continue,
            Outcome::Approved => return,
            Outcome::Failed => panic!("Nav refused it: {:?}", s.error),
        }
    }
    panic!("no verdict from Nav within two minutes");
}
