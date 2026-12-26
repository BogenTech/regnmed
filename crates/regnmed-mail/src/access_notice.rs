//! Sends what `regnmed_db::access_notice` holds: the platform gave someone
//! access to a company or firm (docs/auth.md §8). The API sends right after
//! the change; the worker's sweep retries whatever is still unsent.

use anyhow::{Context, Result, ensure};
use regnmed_db::access_notice::{Pending, mark_failed, mark_sent, pending};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{OutboundMail, jetstream, publish};

/// Tries every unsent notice once. A failure is recorded on the notice,
/// where the platform console shows it, and tried again next time.
pub async fn send_pending(pool: &PgPool, js: Option<&jetstream::Context>) -> Result<()> {
    for notice in pending(pool).await? {
        match send(js, &notice).await {
            Ok(()) => mark_sent(pool, notice.id, &notice.recipients).await?,
            Err(e) => {
                eprintln!("access notice {} not sent: {e:#}", notice.id);
                mark_failed(pool, notice.id, &format!("{e:#}")).await?;
            }
        }
    }
    Ok(())
}

async fn send(js: Option<&jetstream::Context>, notice: &Pending) -> Result<()> {
    ensure!(
        !notice.recipients.is_empty(),
        "ingen å varsle: verken en annen administrator eller selskapet har en e-postadresse"
    );
    let js = js.context("e-postutsendelse er ikke satt opp (NATS_URL)")?;
    for to in &notice.recipients {
        publish(
            js,
            &OutboundMail {
                // The same notice to the same address is the same message, so
                // a retry, or the API and the worker at once, sends it once.
                id: Uuid::new_v5(&notice.id, to.as_bytes()),
                to: to.clone(),
                subject: notice.subject.clone(),
                text: notice.body.clone(),
                reply_to: None,
                attachments: Vec::new(),
            },
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use regnmed_db::access_notice::unsent;

    /// The customer's admins are told, not the person who got in. While it
    /// cannot be sent the reason stands where the console shows it, and the
    /// next round sends it. Needs DATABASE_URL and nats-server (skips without).
    #[tokio::test]
    async fn a_notice_is_kept_until_it_is_sent() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let Some(nats) = crate::testnats::start().await else {
            return;
        };
        let pool = regnmed_db::connect(&url).await.unwrap();
        let orgnumber = regnmed_db::test_support::unique_orgnumber();
        let company = regnmed_db::create_company(&pool, &orgnumber, "Varsel AS")
            .await
            .unwrap();
        let mut people = Vec::new();
        for name in ["kari", "nora", "system"] {
            let email = format!("{name}-{orgnumber}@test.invalid");
            let sub = format!("notice|{}", Uuid::new_v4());
            people.push(
                regnmed_db::ensure_person(&pool, &sub, Some(name), Some(&email))
                    .await
                    .unwrap(),
            );
        }
        regnmed_db::ensure_company_member(&pool, company, people[0], "admin")
            .await
            .unwrap();
        regnmed_db::platform_assign_company(&pool, company, people[1], "admin", people[2], true)
            .await
            .unwrap();
        let error = || async {
            unsent(&pool)
                .await
                .unwrap()
                .into_iter()
                .find(|n| n.company_id == Some(company))
                .map(|n| n.last_error.unwrap_or_default())
        };

        send_pending(&pool, None).await.unwrap();
        assert!(error().await.unwrap().contains("NATS_URL"));

        // Other tests leave notices of their own, so it may take some rounds.
        for _ in 0..50 {
            send_pending(&pool, Some(&nats.js)).await.unwrap();
            if error().await.is_none() {
                break;
            }
        }
        let recipients: Vec<String> =
            sqlx::query_scalar("select recipients from access_notice where company_id = $1")
                .bind(company)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(recipients, [format!("kari-{orgnumber}@test.invalid")]);
    }
}
