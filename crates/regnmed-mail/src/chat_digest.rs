//! E-mail when someone writes to you in Meldinger (#253,
//! docs/meldinger.md §14), sent by `regnmed chat-digest`. Here rather than
//! in the CLI binary so it can be tested against a real stream.
//!
//! A digest, not a mail per message, and a doorbell: it says who wrote and
//! links to the conversation, never what they wrote. The text stays behind
//! the login, like the NATS event that rings the portal's bell.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use chrono::{DateTime, Utc};
use regnmed_db::chat::{self as db, DigestMessage, Scope};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{OutboundMail, jetstream, publish};

/// One digest as sent.
#[derive(Debug, Clone)]
pub struct Digest {
    pub person_id: Uuid,
    pub to: String,
    pub subject: String,
    pub text: String,
}

/// One line of a digest: a conversation and how many messages wait in it.
struct Line {
    conversation: Uuid,
    open: String,
    title: String,
    group: bool,
    count: usize,
}

/// Sends every digest due at `now`. One result per person who had
/// something: the digest sent, or why not. A person whose messages no
/// longer reach them (they left the company, the engagement ended) or
/// who was only talked about in a group, not named, gets nothing.
pub async fn send_chat_digests(
    pool: &PgPool,
    js: &jetstream::Context,
    portal_base: &str,
    now: DateTime<Utc>,
) -> Result<Vec<(Uuid, Result<Digest>)>> {
    let portal = portal_base.trim_end_matches('/');
    let mut per_person: Vec<(Uuid, Vec<DigestMessage>)> = Vec::new();
    for m in db::digest_due(pool, now).await? {
        match per_person.last_mut() {
            Some((p, list)) if *p == m.person_id => list.push(m),
            _ => per_person.push((m.person_id, vec![m])),
        }
    }
    let mut scopes: HashMap<Scope, HashSet<Uuid>> = HashMap::new();
    let mut outcomes = Vec::new();
    for (person, messages) in per_person {
        let kept = keep_reachable(pool, person, messages, &mut scopes).await;
        let kept = match kept {
            Ok(kept) if kept.is_empty() => continue,
            Ok(kept) => kept,
            Err(e) => {
                outcomes.push((person, Err(e)));
                continue;
            }
        };
        let sent = send_one(pool, js, portal, &kept, now).await;
        match sent {
            Ok(Some(digest)) => outcomes.push((person, Ok(digest))),
            Ok(None) => {}
            Err(e) => outcomes.push((person, Err(e))),
        }
    }
    Ok(outcomes)
}

/// The messages that reach `person` today, by the same rules as the
/// portal's badge: a direct conversation while the other side is in
/// reach, a group while its scope holds the person and the message names
/// them with `@`.
async fn keep_reachable(
    pool: &PgPool,
    person: Uuid,
    messages: Vec<DigestMessage>,
    scopes: &mut HashMap<Scope, HashSet<Uuid>>,
) -> Result<Vec<DigestMessage>> {
    let contacts = db::contacts(pool, person).await?;
    let mut kept = Vec::new();
    for m in messages {
        let reaches = match m.other {
            Some(other) => db::find(&contacts, other, m.company_id).is_some(),
            None => {
                let Some(scope) = Scope::from_ids(m.company_id, m.firm_id) else {
                    continue;
                };
                if let std::collections::hash_map::Entry::Vacant(e) = scopes.entry(scope) {
                    e.insert(db::in_scope(pool, scope).await?.into_iter().collect());
                }
                let name = m.person_name.trim().to_lowercase();
                scopes[&scope].contains(&person)
                    && !name.is_empty()
                    && db::mentions(&m.body.to_lowercase(), &name)
            }
        };
        if reaches {
            kept.push(m);
        }
    }
    Ok(kept)
}

/// Logs and publishes one digest in one transaction: the log row claims
/// these messages, so an overlapping or retried run sends nothing, and a
/// failed publish rolls the claim back for the next run.
async fn send_one(
    pool: &PgPool,
    js: &jetstream::Context,
    portal: &str,
    messages: &[DigestMessage],
    now: DateTime<Utc>,
) -> Result<Option<Digest>> {
    let first = &messages[0];
    let mut lines: Vec<Line> = Vec::new();
    for m in messages {
        if let Some(line) = lines
            .iter_mut()
            .find(|l| l.conversation == m.conversation_id)
        {
            line.count += 1;
            continue;
        }
        let group = m.other.is_none();
        lines.push(Line {
            conversation: m.conversation_id,
            open: if group {
                format!("g-{}", m.conversation_id)
            } else {
                m.conversation_id.to_string()
            },
            title: if group {
                m.group_name.clone().unwrap_or_default()
            } else {
                m.author_name.clone()
            },
            group,
            count: 1,
        });
    }
    let covered_until = messages.iter().map(|m| m.created_at).max().unwrap_or(now);
    let (subject, text) = digest_text(&first.person_name, &lines, portal);
    // The same person and the same last message give the same id, and the
    // id is the Nats-Msg-Id: when the commit fails after the publish, the
    // Job's retry within the stream's two-minute window is dropped as a
    // duplicate instead of mailing twice.
    let id = Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        format!(
            "chat-digest:{}:{}",
            first.person_id,
            covered_until.to_rfc3339()
        )
        .as_bytes(),
    );
    let mut tx = pool.begin().await?;
    if !db::record_digest_in(
        &mut tx,
        id,
        first.person_id,
        &first.recipient,
        covered_until,
        lines.len() as i32,
        now,
    )
    .await?
    {
        return Ok(None);
    }
    publish(
        js,
        &OutboundMail {
            id,
            to: first.recipient.clone(),
            subject: subject.clone(),
            text: text.clone(),
            reply_to: None,
            attachments: Vec::new(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Some(Digest {
        person_id: first.person_id,
        to: first.recipient.clone(),
        subject,
        text,
    }))
}

/// Subject and body: who wrote and where, never what.
fn digest_text(name: &str, lines: &[Line], portal: &str) -> (String, String) {
    let greeting = match name.trim() {
        "" => "Hei,".to_string(),
        name => format!("Hei {name},"),
    };
    let mut text = format!("{greeting}\n\nNoen har skrevet til deg i regnmed:\n\n");
    for l in lines {
        let what = match (l.group, l.count) {
            (true, 1) => format!("Du ble nevnt i «{}»", l.title),
            (true, n) => format!("Du ble nevnt {n} ganger i «{}»", l.title),
            (false, 1) => format!("{} skrev til deg", l.title),
            (false, n) => format!("{} skrev {n} meldinger til deg", l.title),
        };
        text.push_str(&format!("- {what}\n  {portal}/#/meldinger/{}\n", l.open));
    }
    text.push_str(
        "\nDu leser meldingene når du er logget inn; vi sender ikke teksten på e-post.\n\n\
         Du får høyst én slik e-post i timen. Vil du ikke ha dem, slår du dem av \
         nederst i Meldinger i regnmed.\n",
    );
    ("Nye meldinger til deg i regnmed".to_string(), text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn the_digest_names_who_and_where_never_what() {
        let lines = [
            Line {
                conversation: Uuid::nil(),
                open: "abc".into(),
                title: "Kari Kollega".into(),
                group: false,
                count: 2,
            },
            Line {
                conversation: Uuid::max(),
                open: "g-def".into(),
                title: "Årsoppgjøret".into(),
                group: true,
                count: 1,
            },
        ];
        let (subject, text) = digest_text("Eva", &lines, "https://regnmed.example");
        assert_eq!(subject, "Nye meldinger til deg i regnmed");
        assert!(text.starts_with("Hei Eva,"), "{text}");
        assert!(text.contains("- Kari Kollega skrev 2 meldinger til deg\n  https://regnmed.example/#/meldinger/abc"), "{text}");
        assert!(
            text.contains(
                "- Du ble nevnt i «Årsoppgjøret»\n  https://regnmed.example/#/meldinger/g-def"
            ),
            "{text}"
        );
    }

    /// Needs DATABASE_URL and nats-server on PATH (skips without).
    #[tokio::test]
    async fn a_digest_rings_once_for_what_is_addressed_to_you() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let Some(nats) = crate::testnats::start().await else {
            return;
        };
        let pool = regnmed_db::connect(&url).await.unwrap();
        let tag = Uuid::new_v4().simple().to_string()[..8].to_string();
        let person = |name: &str, email: Option<String>| {
            let (pool, sub, name) = (
                pool.clone(),
                format!("digest|{}", Uuid::new_v4()),
                format!("{name} {tag}"),
            );
            async move {
                regnmed_db::ensure_person(&pool, &sub, Some(&name), email.as_deref())
                    .await
                    .unwrap()
            }
        };
        let company = regnmed_db::create_company(
            &pool,
            &format!("{:09}", Uuid::new_v4().as_u128() % 1_000_000_000),
            "Varselet AS",
        )
        .await
        .unwrap();
        let eva = person("Eva", Some(format!("eva-{tag}@digest.example"))).await;
        let kari = person("Kari", Some(format!("kari-{tag}@digest.example"))).await;
        let per = person("Per", Some(format!("per-{tag}@digest.example"))).await;
        let nomail = person("Ingen", None).await;
        for p in [eva, kari, per, nomail] {
            regnmed_db::ensure_company_member(&pool, company, p, "admin")
                .await
                .unwrap();
        }
        // Ahead of the clock: a new group marks its members read up to
        // its creation, and these messages must come after that.
        let now = Utc::now() + Duration::hours(1);
        let say = |conversation: Uuid, author: Uuid, name: &str, body: &str, ago: Duration| {
            let (pool, name, body) = (pool.clone(), format!("{name} {tag}"), body.to_string());
            async move {
                sqlx::query(
                    "insert into chat_message (id, conversation_id, author_person_id, author_name, body, created_at)
                     values ($1, $2, $3, $4, $5, $6)",
                )
                .bind(Uuid::now_v7())
                .bind(conversation)
                .bind(author)
                .bind(name)
                .bind(body)
                .bind(now - ago)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        let mine = |all: &[(Uuid, Result<Digest>)], who: Uuid| {
            all.iter().find(|(p, _)| *p == who).map(|(_, r)| match r {
                Ok(d) => Ok(d.clone()),
                Err(e) => Err(format!("{e:#}")),
            })
        };
        let run =
            |at: DateTime<Utc>| send_chat_digests(&pool, &nats.js, "https://regnmed.example/", at);

        // Kari writes to Eva twice, once just now; Per talks in a group
        // and names only Kari; Eva writes to the one without an address.
        let direct = db::open(&pool, kari, eva, None).await.unwrap();
        say(
            direct,
            kari,
            "Kari",
            "Hemmelig innhold",
            Duration::minutes(40),
        )
        .await;
        say(direct, kari, "Kari", "Fersk", Duration::minutes(5)).await;
        let group = db::create_group(
            &pool,
            Scope::Company(company),
            "Årsoppgjøret",
            per,
            &[eva, kari],
        )
        .await
        .unwrap();
        say(
            group,
            per,
            "Per",
            &format!("@Kari {tag} kan du se på dette?"),
            Duration::minutes(30),
        )
        .await;
        // Ola shares no company with Eva: his message is out of her reach.
        let ola = person("Ola", Some(format!("ola-{tag}@digest.example"))).await;
        let stranger = db::open(&pool, ola, eva, None).await.unwrap();
        say(stranger, ola, "Ola", "Hei Eva", Duration::minutes(30)).await;
        let to_nomail = db::open(&pool, eva, nomail, None).await.unwrap();
        say(to_nomail, eva, "Eva", "Hei", Duration::minutes(30)).await;

        let first = run(now).await.unwrap();
        let eva_mail = mine(&first, eva).expect("Eva has mail").unwrap();
        assert!(
            eva_mail
                .text
                .contains(&format!("Kari {tag} skrev til deg\n")),
            "only the message that waited 15 minutes: {}",
            eva_mail.text
        );
        assert!(eva_mail.text.contains(&format!("/#/meldinger/{direct}")));
        assert!(!eva_mail.text.contains("Hemmelig"), "never the text");
        assert!(
            !eva_mail.text.contains("Ola"),
            "only people Eva can still reach: {}",
            eva_mail.text
        );
        assert!(
            !eva_mail.text.contains("Årsoppgjøret"),
            "Eva was not named in the group"
        );
        let kari_mail = mine(&first, kari).expect("Kari was named").unwrap();
        assert!(
            kari_mail.text.contains("Du ble nevnt i «Årsoppgjøret»"),
            "{}",
            kari_mail.text
        );
        assert!(kari_mail.text.contains(&format!("/#/meldinger/g-{group}")));
        assert!(mine(&first, per).is_none(), "nothing to Per");
        assert!(mine(&first, nomail).is_none(), "no address, no mail");

        // At most one an hour, and never the same messages twice.
        assert!(mine(&run(now).await.unwrap(), eva).is_none());
        let (id, covered): (Uuid, DateTime<Utc>) =
            sqlx::query_as("select id, covered_until from chat_email_digest where person_id = $1")
                .bind(eva)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            id,
            Uuid::new_v5(
                &Uuid::NAMESPACE_OID,
                format!("chat-digest:{eva}:{}", covered.to_rfc3339()).as_bytes()
            ),
            "a retried digest carries the same Nats-Msg-Id"
        );
        let later = run(now + Duration::minutes(61)).await.unwrap();
        let eva_later = mine(&later, eva)
            .expect("the fresh message is due now")
            .unwrap();
        assert!(
            eva_later
                .text
                .contains(&format!("Kari {tag} skrev til deg\n")),
            "{}",
            eva_later.text
        );
        assert!(mine(&later, kari).is_none(), "already told");

        // Read is answered: nothing; turned off: nothing.
        say(direct, kari, "Kari", "Enda en", Duration::minutes(-70)).await;
        db::mark_read(&pool, direct, eva, now + Duration::minutes(71))
            .await
            .unwrap();
        say(
            group,
            per,
            "Per",
            &format!("@Kari {tag} og en til"),
            Duration::minutes(-70),
        )
        .await;
        db::set_email_digest(&pool, kari, false).await.unwrap();
        assert!(!db::email_digest_enabled(&pool, kari).await.unwrap());
        let read = run(now + Duration::minutes(130)).await.unwrap();
        assert!(mine(&read, eva).is_none(), "Eva read it");
        assert!(mine(&read, kari).is_none(), "Kari turned it off");

        let logged: i64 =
            sqlx::query_scalar("select count(*) from chat_email_digest where person_id = any($1)")
                .bind(vec![eva, kari, per, nomail])
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(logged, 3, "one row per mail sent");
    }
}
