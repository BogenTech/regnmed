//! The a-melding against Skatteetatens REAL test environment — rendered by
//! `regnmed_core::amelding`, submitted by `regnmed_gov::amelding`, and
//! judged by Skatteetaten (docs/gov.md, #180).
//!
//! Never runs in CI: skips unless AMELDING_LIVE=1, and needs the
//! Maskinporten test client (docs/secrets.md):
//!
//!     set -a; . ~/.config/regnmed/maskinporten-test.env; set +a
//!     AMELDING_LIVE=1 cargo nextest run -p regnmed-gov --test amelding_live --no-capture
//!
//! Each run SUBMITS a melding for the synthetic Tenor company 311032240
//! (systembruker approved 2026-11-11), so a run is a real delivery in test.
//! It is the same company and employment test.regnmed.no reports, so each
//! run adds another October income for that person in Skatteetaten's test
//! register — harmless there, but a reason not to run it casually.

use chrono::{NaiveDate, Utc};
use regnmed_core::amelding::{Employment, Income, IncomeKind, Melding, Recipient};
use regnmed_core::payroll::Zone;
use regnmed_gov::amelding::{AmeldingClient, SCOPES};
use regnmed_gov::maskinporten::{MaskinportenConfig, TokenProvider};
use uuid::Uuid;

const COMPANY: &str = "311032240";

fn melding() -> Melding {
    let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
    Melding {
        message_id: Uuid::new_v4().to_string(),
        replaces_message_id: None,
        delivered_at: Utc::now(),
        source_system: "regnmed".into(),
        orgnumber: COMPANY.into(),
        business_orgnumber: Some("314752538".into()),
        month: d(2026, 10, 1),
        payment_date: Some(d(2026, 10, 25)),
        zone: Zone::I,
        employer_contribution_rate_bp: 1410,
        // 40 000 × 14,1 %
        employer_contribution_ore: 564_000,
        refund_deduction_ore: 0,
        pension_premium_ore: 0,
        pension_providers: Vec::new(),
        recipients: vec![Recipient {
            name: "daglig leder (syntetisk)".into(),
            nin: "12855599579".into(),
            employment: Employment {
                // The regnmed employee id test.regnmed.no reports for
                // this person (regnmed sends employee.id). Skatteetaten
                // wants every arbeidsforhold it has seen reported each
                // month until it ends, so a test-only id here became a
                // deviation in every later month the cluster sent
                // (MAGNET_EDAG-108, 2026-11).
                id: "5947e923-7884-4441-9e3b-cfb0846677a1".into(),
                start_date: d(2026, 1, 1),
                end_date: None,
                end_reason: None,
                full_time_hours_per_week_hundredths: Some(3750),
                occupation_code: Some("2512101".into()),
                working_hours_scheme: Some("ikkeSkift".into()),
                position_percent_bp: Some(10000),
                last_salary_change: Some(d(2026, 1, 1)),
                employment_form: Some("fast".into()),
            },
            income: vec![Income {
                kind: IncomeKind::FixedSalary,
                amount_ore: 4_000_000,
            }],
            withholding_ore: 1_400_000,
            garnishments: Vec::new(),
        }],
    }
}

#[tokio::test]
async fn skatteetaten_receives_our_melding_without_deviations() {
    if std::env::var("AMELDING_LIVE").as_deref() != Ok("1") {
        eprintln!("skipping: AMELDING_LIVE=1 not set");
        return;
    }
    let mut config = MaskinportenConfig::from_env().expect("MASKINPORTEN_* from the test env file");
    config.scopes = SCOPES.into();
    let provider = TokenProvider::new(config);
    let tokens = provider.own();
    let client = AmeldingClient::from_env();

    let m = melding();
    let json = regnmed_core::amelding::render_json(&m).unwrap();
    let receipt = client
        .submit(
            &tokens,
            COMPANY,
            &regnmed_core::amelding::period(&m),
            json,
            Uuid::new_v4(),
        )
        .await
        .unwrap();
    assert_eq!(receipt.meldings_id, m.message_id);
    eprintln!("receipt: {receipt:?}");

    // The feedback took 21 s on the first try; allow three minutes.
    for _ in 0..36 {
        if let Some(feedback) = client.feedback(&tokens, COMPANY, &receipt).await.unwrap() {
            eprintln!("{}", serde_json::to_string_pretty(&feedback).unwrap());
            let received = &feedback["mottak"][0]["mottattLeveranse"]
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["meldingsId"] == m.message_id.as_str())
                .expect("our melding in the feedback")
                .clone();
            assert_eq!(received["mottakstatus"], "mottatt");
            assert_eq!(
                received["avvik"],
                serde_json::json!([]),
                "Skatteetaten found deviations"
            );
            assert_eq!(
                received["mottattAvgiftOgTrekkTotalt"]["sumArbeidsgiveravgift"],
                5640
            );
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
    panic!("no feedback within three minutes");
}

/// Lønn Nav refunded comes off the avgiftsgrunnlag (#524): with pay in the
/// month, and alone, where the avgift is negative -- also when nobody is
/// employed any more. Each replaces the one before, and the last leaves only
/// the arbeidsforhold behind.
#[tokio::test]
async fn skatteetaten_receives_a_refund_deduction_without_deviations() {
    if std::env::var("AMELDING_LIVE").as_deref() != Ok("1") {
        eprintln!("skipping: AMELDING_LIVE=1 not set");
        return;
    }
    let mut config = MaskinportenConfig::from_env().expect("MASKINPORTEN_* from the test env file");
    config.scopes = SCOPES.into();
    let provider = TokenProvider::new(config);
    let tokens = provider.own();
    let client = AmeldingClient::from_env();

    let mut replaces = None;
    // (pay, employed, deduction, avgift): (40 000 − 20 500,55) × 14,1 % =
    // 2 749,42.
    for (pay, employed, deduction, contribution) in [
        (true, true, 2_050_055, 2_749),
        (false, true, 500_000, -705),
        (false, false, 500_000, -705),
        (false, true, 0, 0),
    ] {
        let mut m = melding();
        m.replaces_message_id = replaces.take();
        m.refund_deduction_ore = deduction;
        m.employer_contribution_ore = contribution * 100;
        if !pay {
            m.payment_date = None;
            m.recipients[0].income.clear();
            m.recipients[0].withholding_ore = 0;
        }
        if !employed {
            m.recipients.clear();
        }
        let json = regnmed_core::amelding::render_json(&m).unwrap();
        let period = regnmed_core::amelding::period(&m);
        let receipt = client
            .submit(&tokens, COMPANY, &period, json, Uuid::new_v4())
            .await
            .unwrap();
        let mut answer = None;
        for _ in 0..36 {
            answer = client.feedback(&tokens, COMPANY, &receipt).await.unwrap();
            if answer.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
        let answer = answer.expect("feedback within three minutes");
        let received = answer["mottak"][0]["mottattLeveranse"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["meldingsId"] == m.message_id.as_str())
            .expect("our melding in the feedback");
        eprintln!("{}", serde_json::to_string_pretty(received).unwrap());
        assert_eq!(received["mottakstatus"], "mottatt");
        assert_eq!(received["avvik"], serde_json::json!([]));
        assert_eq!(
            received["mottattAvgiftOgTrekkTotalt"]["sumArbeidsgiveravgift"],
            contribution
        );
        eprintln!(
            "month: {}",
            serde_json::to_string_pretty(&answer["mottak"][0]["mottattPeriode"]).unwrap()
        );
        replaces = Some(m.message_id);
    }
}

/// The pension provider and the premium (#46): both named and paid, the
/// provider alone, the premium after everyone has left, and that premium
/// cancelled, which leaves a replacement with nothing in it. The provider is
/// Skatteetaten's own number: any valid organisasjonsnummer is accepted.
#[tokio::test]
async fn skatteetaten_receives_a_pension_premium_without_deviations() {
    if std::env::var("AMELDING_LIVE").as_deref() != Ok("1") {
        eprintln!("skipping: AMELDING_LIVE=1 not set");
        return;
    }
    let mut config = MaskinportenConfig::from_env().expect("MASKINPORTEN_* from the test env file");
    config.scopes = SCOPES.into();
    let provider = TokenProvider::new(config);
    let tokens = provider.own();
    let client = AmeldingClient::from_env();

    let mut replaces = None;
    // (pay, employed, provider named, premium, avgift): (40 000 + 1 005,50) ×
    // 14,1 % = 5 781,78; 1 005,50 × 14,1 % = 141,78.
    for (pay, employed, named, premium, contribution) in [
        (true, true, true, 100_550, 5_781),
        (true, true, true, 0, 5_640),
        (false, false, true, 100_550, 141),
        (false, false, true, 0, 0),
        (false, false, true, 100_550, 141),
        (false, false, false, 0, 0),
        (false, true, true, 0, 0),
    ] {
        let mut m = melding();
        m.replaces_message_id = replaces.take();
        m.pension_premium_ore = premium;
        if named {
            m.pension_providers = vec!["974761076".into()];
        }
        m.employer_contribution_ore = contribution * 100;
        if !pay {
            m.payment_date = None;
            m.recipients[0].income.clear();
            m.recipients[0].withholding_ore = 0;
        }
        if !employed {
            m.recipients.clear();
        }
        let json = regnmed_core::amelding::render_json(&m).unwrap();
        let period = regnmed_core::amelding::period(&m);
        let receipt = client
            .submit(&tokens, COMPANY, &period, json, Uuid::new_v4())
            .await
            .unwrap();
        let mut answer = None;
        for _ in 0..36 {
            answer = client.feedback(&tokens, COMPANY, &receipt).await.unwrap();
            if answer.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
        let answer = answer.expect("feedback within three minutes");
        let received = answer["mottak"][0]["mottattLeveranse"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["meldingsId"] == m.message_id.as_str())
            .expect("our melding in the feedback");
        eprintln!("{}", serde_json::to_string_pretty(received).unwrap());
        assert_eq!(received["mottakstatus"], "mottatt");
        assert_eq!(received["avvik"], serde_json::json!([]));
        assert_eq!(
            received["mottattAvgiftOgTrekkTotalt"]["sumArbeidsgiveravgift"],
            contribution
        );
        eprintln!(
            "month: {}",
            serde_json::to_string_pretty(&answer["mottak"][0]["mottattPeriode"]).unwrap()
        );
        replaces = Some(m.message_id);
    }
}

/// A rejected replacement never counted, so the next one names the melding
/// that stands. Naming the rejected one is accepted too (2026-12-23), but
/// then both the first and the new one count and the month is reported
/// twice; not repeated here, since it leaves the month that way. The
/// yrkeskode is what gets a melding rejected (F115).
#[tokio::test]
async fn a_rejected_replacement_leaves_the_melding_before_it_standing() {
    if std::env::var("AMELDING_LIVE").as_deref() != Ok("1") {
        eprintln!("skipping: AMELDING_LIVE=1 not set");
        return;
    }
    let mut config = MaskinportenConfig::from_env().expect("MASKINPORTEN_* from the test env file");
    config.scopes = SCOPES.into();
    let provider = TokenProvider::new(config);
    let tokens = provider.own();
    let client = AmeldingClient::from_env();
    // Sends the arbeidsforhold alone and returns the melding's id and the
    // month's answer.
    let send = async |replaces: Option<&String>, occupation: &str| {
        let mut m = melding();
        m.replaces_message_id = replaces.cloned();
        m.employer_contribution_ore = 0;
        m.payment_date = None;
        m.recipients[0].income.clear();
        m.recipients[0].withholding_ore = 0;
        m.recipients[0].employment.occupation_code = Some(occupation.into());
        let json = regnmed_core::amelding::render_json(&m).unwrap();
        let period = regnmed_core::amelding::period(&m);
        let receipt = client
            .submit(&tokens, COMPANY, &period, json, Uuid::new_v4())
            .await
            .unwrap();
        for _ in 0..36 {
            if let Some(answer) = client.feedback(&tokens, COMPANY, &receipt).await.unwrap() {
                return (m.message_id, answer);
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
        panic!("no feedback within three minutes");
    };
    let status = |answer: &serde_json::Value, id: &str| {
        answer["mottak"][0]["mottattLeveranse"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["meldingsId"] == id)
            .map(|l| l["mottakstatus"].as_str().unwrap().to_string())
    };
    let (first, answer) = send(None, "2512101").await;
    assert_eq!(status(&answer, &first).as_deref(), Some("mottatt"));
    let (rejected, answer) = send(Some(&first), "9999999").await;
    assert_eq!(status(&answer, &rejected).as_deref(), Some("avvist"));
    assert_eq!(status(&answer, &first).as_deref(), Some("mottatt"));
    let (next, answer) = send(Some(&first), "2512101").await;
    assert_eq!(status(&answer, &next).as_deref(), Some("mottatt"));
    assert_eq!(status(&answer, &first).as_deref(), Some("erstattet"));
}

/// The Altinn Events subscription, through our own client against TT02:
/// token exchange, subscribe, read back, unsubscribe. The endpoint is our
/// test domain; Altinn will not validate it unless the webhook is deployed
/// there, which is why `validated` is printed and not asserted.
#[tokio::test]
async fn an_events_subscription_can_be_made_and_removed() {
    if std::env::var("AMELDING_LIVE").as_deref() != Ok("1") {
        eprintln!("skipping: AMELDING_LIVE=1 not set");
        return;
    }
    let mut config = MaskinportenConfig::from_env().expect("MASKINPORTEN_* from the test env file");
    config.scopes = SCOPES.into();
    let provider = TokenProvider::new(config);
    let tokens = provider.own();
    let events = regnmed_gov::altinn_events::EventsClient::from_env();
    let endpoint = "https://api.test.regnmed.no/webhooks/altinn";

    let created = events
        .subscribe(
            &tokens,
            COMPANY,
            endpoint,
            regnmed_gov::altinn_events::AMELDING_RESOURCE,
        )
        .await
        .unwrap();
    assert_eq!(created.end_point, endpoint);
    let read = events
        .subscription(&tokens, COMPANY, created.id)
        .await
        .unwrap()
        .expect("the subscription just made");
    assert_eq!(read.id, created.id);
    eprintln!("subscription {} validated={}", read.id, read.validated);
    events
        .unsubscribe(&tokens, COMPANY, created.id)
        .await
        .unwrap();
    // A subscription Altinn no longer has reads as None (404): what
    // `ensure_event_subscription` takes as the sign to subscribe again.
    assert!(
        events
            .subscription(&tokens, COMPANY, created.id)
            .await
            .unwrap()
            .is_none()
    );
}
