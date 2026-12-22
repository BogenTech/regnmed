//! The e-mail that says a closed company's data will be deleted
//! (docs/kundevilkar.md §14.6, docs/personvern.md §6), sent by
//! `regnmed delete-terminated` at least 30 days before.

use anyhow::{Context, Result};
use chrono::NaiveDate;
use regnmed_db::company_deletion::{Termination, record_notice, terminations};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{OutboundMail, jetstream, publish};

/// Tells every closed company whose turn has come, once per closing. One
/// result per company: sent, or why not. Without an address nothing is sent,
/// so nothing is deleted either; it is tried again on the next run.
pub async fn send_deletion_notices(
    pool: &PgPool,
    js: &jetstream::Context,
    portal_base: &str,
) -> Result<Vec<(Termination, Result<String>)>> {
    let mut outcomes = Vec::new();
    for due in terminations(pool, None).await? {
        if !due.notice_due {
            continue;
        }
        let sent = async {
            let to = due
                .recipient
                .clone()
                .context("no e-mail address: neither the company nor an admin has one")?;
            let deletes_on = due.deletes_on.context("no deletion date")?;
            let url = format!(
                "{}/#/c/{}/admin/avslutning",
                portal_base.trim_end_matches('/'),
                due.company_id
            );
            let (subject, text) =
                notice_text(&due.name, deletes_on, due.exported_at.is_some(), &url);
            let id = Uuid::now_v7();
            publish(
                js,
                &OutboundMail {
                    id,
                    to: to.clone(),
                    subject,
                    text,
                    reply_to: None,
                    attachments: Vec::new(),
                },
            )
            .await?;
            record_notice(pool, id, due.company_id, due.closure_id, &to).await?;
            Ok(to)
        }
        .await;
        outcomes.push((due, sent));
    }
    Ok(outcomes)
}

fn notice_text(
    company: &str,
    deletes_on: NaiveDate,
    exported: bool,
    url: &str,
) -> (String, String) {
    let date = deletes_on.format("%d.%m.%Y");
    let export = if exported {
        "Dataene er tatt ut tidligere. Kontroller at dere har filen, eller ta dem ut på nytt."
    } else {
        "Dataene er ikke tatt ut ennå. Det må gjøres før denne datoen."
    };
    (
        format!("{company}: dataene i regnmed slettes {date}"),
        format!(
            "Hei,\n\n\
             {company} er avsluttet i regnmed. {date} sletter vi alt selskapet har der: \
             regnskapet, bilagene, lønn og alt annet. Det kan ikke angres.\n\n\
             {export}\n\n\
             Ta ut alt i én fil: {url}\n\n\
             Selskapet har selv ansvaret for å oppbevare regnskapet, normalt i fem år etter \
             regnskapsårets slutt. Skal dataene bli i regnmed, må en administrator åpne \
             selskapet igjen på samme side og tegne abonnement før {date}.\n\n\
             Dette varselet sendes etter kundevilkårene punkt 14.6.\n\n\
             Hilsen\nregnmed (BogenTech AS)\n"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_names_the_date_and_whether_the_data_is_taken_out() {
        let date = NaiveDate::from_ymd_opt(2027, 3, 1).unwrap();
        let (subject, text) = notice_text("Eksempel AS", date, false, "https://x/#/c/1");
        assert_eq!(subject, "Eksempel AS: dataene i regnmed slettes 01.03.2027");
        assert!(text.contains("ikke tatt ut ennå"), "{text}");
        assert!(text.contains("https://x/#/c/1"));
        let (_, text) = notice_text("Eksempel AS", date, true, "https://x");
        assert!(text.contains("tatt ut tidligere"), "{text}");
    }

    /// Day 60 at the earliest, once per closing, and never silently skipped.
    #[tokio::test]
    async fn a_closed_company_is_told_once_from_day_sixty() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let Some(nats) = crate::testnats::start().await else {
            return;
        };
        let pool = regnmed_db::connect(&url).await.unwrap();
        let person = regnmed_db::ensure_person(
            &pool,
            &format!("deletion|{}", Uuid::new_v4()),
            Some("Admin"),
            None,
        )
        .await
        .unwrap();
        let closed = async |days: i32, email: Option<&str>| {
            let orgnumber = regnmed_db::test_support::unique_orgnumber();
            let id = regnmed_db::create_company(&pool, &orgnumber, "Slutter AS")
                .await
                .unwrap();
            sqlx::query("update company set email = $2 where id = $1")
                .bind(id)
                .bind(email)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "insert into company_closure (id, company_id, closed, note, person_id, created_by, created_at)
                 values ($1, $2, true, 'Slutter', $3, 'test', now() - make_interval(days => $4))",
            )
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(person)
            .bind(days)
            .execute(&pool)
            .await
            .unwrap();
            id
        };
        let due = closed(61, Some("post@slutter.example")).await;
        let early = closed(58, Some("post@tidlig.example")).await;
        let nobody = closed(61, None).await;
        let run = async || {
            send_deletion_notices(&pool, &nats.js, "https://regnmed.example/")
                .await
                .unwrap()
                .into_iter()
                .filter(|(t, _)| [due, early, nobody].contains(&t.company_id))
                .map(|(t, r)| (t.company_id, r.map_err(|e| format!("{e:#}"))))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let first = run().await;
        assert_eq!(first[&due], Ok("post@slutter.example".to_string()));
        assert!(first[&nobody].as_ref().unwrap_err().contains("no e-mail"));
        assert!(!first.contains_key(&early));
        let second = run().await;
        assert!(!second.contains_key(&due), "told twice");
        assert!(second[&nobody].is_err(), "given up");
        let told = &terminations(&pool, Some(due)).await.unwrap()[0];
        assert!(told.notice_sent_at.is_some() && !told.deletion_due);
    }
}
