//! Meldinger: one-to-one conversations (docs/meldinger.md, migration 0091).
//!
//! **Who may talk to whom is computed, never stored** ([`contacts`]):
//!
//! - a company's people reach their colleagues, their company's agents,
//!   and the contact person(s) of each byrå with an active engagement;
//! - a byrå's people reach their colleagues, and every person and agent
//!   in each client company.
//!
//! Reading needs the same reach as writing. When an engagement or a
//! membership ends, the conversation leaves both lists at once -- the
//! rows stay (they are part of the trail), the access does not.
//!
//! Writing to an agent is giving it an order: the message creates an
//! `agent_oppgave` (#103), or continues the agent's open question, and
//! the agent's answer comes back through [`mirror_task_answer`]. The
//! agent still acts only with its own role's authority.

use std::collections::HashMap;

use anyhow::{Result, bail, ensure};
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

/// How a contact is reached. Several when the same person is reachable
/// more than one way (a colleague in two companies).
#[derive(Debug, Clone)]
pub struct Link {
    /// `colleague`, `agent`, `accountant` (the byrå's contact),
    /// `firm_colleague` or `client`.
    pub via: String,
    pub company_id: Option<Uuid>,
    pub company_name: Option<String>,
    pub firm_id: Option<Uuid>,
    pub firm_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Contact {
    pub person_id: Uuid,
    pub name: String,
    pub agent: bool,
    /// An agent is one contact PER COMPANY: its tasks go to one ledger.
    pub company_id: Option<Uuid>,
    pub avatar_color: Option<String>,
    pub avatar_icon: Option<String>,
    pub links: Vec<Link>,
}

/// Whether regnmed runs this agent in this company
/// ([`crate::agentllm::runs_here`]), from the agent's person id.
pub async fn agent_runs_here(pool: &PgPool, company_id: Uuid, agent: Uuid) -> Result<bool> {
    let integration: Option<Uuid> =
        sqlx::query_scalar("select id from integration where person_id = $1")
            .bind(agent)
            .fetch_optional(pool)
            .await?;
    match integration {
        Some(id) => crate::agentllm::runs_here(pool, company_id, id).await,
        None => Ok(false),
    }
}

impl Contact {
    /// The companies an attachment to this person can go to: one both
    /// sides work in. A byrå colleague shares none.
    pub fn companies(&self) -> Vec<Uuid> {
        let mut out: Vec<Uuid> = self.links.iter().filter_map(|l| l.company_id).collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Everybody `me` may talk to right now.
pub async fn contacts(pool: &PgPool, me: Uuid) -> Result<Vec<Contact>> {
    let rows = sqlx::query(
        "with mc as (select company_id from company_member where person_id = $1 and active),
              mf as (select firm_id from firm_member where person_id = $1 and active),
              eng as (select id, firm_id, company_id from engagement
                      where valid_from <= current_date
                        and (valid_to is null or valid_to > current_date)),
              agents as (select g.company_id, i.person_id
                         from integration_grant g
                         join integration i on i.id = g.integration_id
                         where g.valid_from <= current_date
                           and (g.valid_to is null or g.valid_to > current_date)),
              reach as (
                  select cm.person_id, 'colleague' as via, cm.company_id, null::uuid as firm_id
                  from company_member cm join mc using (company_id)
                  where cm.active
                  union all
                  select a.person_id, 'agent', a.company_id, null
                  from agents a join mc using (company_id)
                  union all
                  -- The byrå's chosen contacts, or its admins until it chose.
                  select fm.person_id, 'accountant', e.company_id, e.firm_id
                  from eng e join mc using (company_id)
                  join firm_member fm on fm.firm_id = e.firm_id and fm.active
                  left join engagement_contact ec on ec.engagement_id = e.id
                  -- A chosen contact who has left the byrå counts as none chosen.
                  where case when exists (select 1 from firm_member x
                                          where x.firm_id = e.firm_id and x.active
                                            and x.person_id = any (ec.person_ids))
                             then fm.person_id = any (ec.person_ids)
                             else fm.role = 'admin' end
                  union all
                  select fm.person_id, 'firm_colleague', null, fm.firm_id
                  from firm_member fm join mf using (firm_id)
                  where fm.active
                  union all
                  select cm.person_id, 'client', e.company_id, e.firm_id
                  from eng e join mf using (firm_id)
                  join company_member cm on cm.company_id = e.company_id and cm.active
                  union all
                  select a.person_id, 'agent', e.company_id, e.firm_id
                  from eng e join mf using (firm_id)
                  join agents a on a.company_id = e.company_id
              )
         select r.person_id, r.via, r.company_id, c.name as company_name,
                r.firm_id, f.name as firm_name,
                coalesce(i.navn, p.name, p.oidc_sub) as name, i.id is not null as agent,
                i.avatar_farge, i.avatar_ikon
         from reach r
         join person p on p.id = r.person_id
         left join integration i on i.person_id = r.person_id
         left join company c on c.id = r.company_id
         left join firm f on f.id = r.firm_id
         where r.person_id <> $1
         order by 7, c.name nulls first",
    )
    .bind(me)
    .fetch_all(pool)
    .await?;

    let mut out: Vec<Contact> = Vec::new();
    let mut index: HashMap<(Uuid, Option<Uuid>), usize> = HashMap::new();
    for r in &rows {
        let agent: bool = r.get("agent");
        let person_id: Uuid = r.get("person_id");
        let company_id: Option<Uuid> = r.get("company_id");
        let key = (person_id, if agent { company_id } else { None });
        let link = Link {
            via: r.get("via"),
            company_id,
            company_name: r.get("company_name"),
            firm_id: r.get("firm_id"),
            firm_name: r.get("firm_name"),
        };
        match index.get(&key) {
            Some(&i) => {
                let links = &mut out[i].links;
                if !links
                    .iter()
                    .any(|l| l.via == link.via && l.company_id == link.company_id)
                {
                    links.push(link);
                }
            }
            None => {
                index.insert(key, out.len());
                out.push(Contact {
                    person_id,
                    name: r.get("name"),
                    agent,
                    company_id: key.1,
                    avatar_color: r.get("avatar_farge"),
                    avatar_icon: r.get("avatar_ikon"),
                    links: vec![link],
                });
            }
        }
    }
    Ok(out)
}

/// The contact `person` is to `me`, if `me` may talk to them now.
pub fn find(contacts: &[Contact], person: Uuid, company: Option<Uuid>) -> Option<&Contact> {
    contacts
        .iter()
        .find(|c| c.person_id == person && (!c.agent || c.company_id == company))
}

/// One conversation as `me` sees it.
#[derive(Debug, Clone)]
pub struct Conversation {
    pub id: Uuid,
    pub company_id: Option<Uuid>,
    pub other: Uuid,
    pub created_at: DateTime<Utc>,
    pub last_text: Option<String>,
    pub last_author: Option<Uuid>,
    pub last_at: Option<DateTime<Utc>>,
    pub unread: i64,
}

/// `me`'s conversations, the one with the newest message first. Includes
/// conversations `me` can no longer reach; the caller filters them out
/// against [`contacts`] (one query for both, instead of one per row).
pub async fn conversations(pool: &PgPool, me: Uuid) -> Result<Vec<Conversation>> {
    let rows = sqlx::query(
        "select c.id, c.company_id, c.created_at, other.person_id as other,
                lm.body, lm.author_person_id, lm.created_at as last_at,
                (select count(*) from chat_message m
                 where m.conversation_id = c.id and m.author_person_id <> $1
                   and m.created_at > coalesce(mine.read_until, '-infinity')) as unread
         from chat_participant mine
         join chat_conversation c on c.id = mine.conversation_id
         join chat_participant other on other.conversation_id = c.id and other.person_id <> $1
         left join lateral (
             select body, author_person_id, created_at from chat_message
             where conversation_id = c.id order by created_at desc, id desc limit 1
         ) lm on true
         where mine.person_id = $1 and c.direct_key is not null
         order by coalesce(lm.created_at, c.created_at) desc",
    )
    .bind(me)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Conversation {
            id: r.get("id"),
            company_id: r.get("company_id"),
            other: r.get("other"),
            created_at: r.get("created_at"),
            last_text: r.get("body"),
            last_author: r.get("author_person_id"),
            last_at: r.get("last_at"),
            unread: r.get("unread"),
        })
        .collect())
}

/// The one conversation between `me` and `other` (in `company`, for an
/// agent), created on first use. The caller has checked the reach.
pub async fn open(pool: &PgPool, me: Uuid, other: Uuid, company: Option<Uuid>) -> Result<Uuid> {
    ensure!(me != other, "du kan ikke starte en samtale med deg selv");
    let (a, b) = if me < other { (me, other) } else { (other, me) };
    let key = match company {
        Some(c) => format!("{a}:{b}:{c}"),
        None => format!("{a}:{b}"),
    };
    let mut tx = pool.begin().await?;
    sqlx::query(
        "insert into chat_conversation (id, company_id, direct_key) values ($1, $2, $3)
         on conflict (direct_key) do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(company)
    .bind(&key)
    .execute(&mut *tx)
    .await?;
    let id: Uuid = sqlx::query_scalar("select id from chat_conversation where direct_key = $1")
        .bind(&key)
        .fetch_one(&mut *tx)
        .await?;
    for person in [a, b] {
        sqlx::query(
            "insert into chat_participant (conversation_id, person_id) values ($1, $2)
             on conflict do nothing",
        )
        .bind(id)
        .bind(person)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// The conversation if `me` is in it: `(company_id, the other person)`.
pub async fn membership(pool: &PgPool, me: Uuid, id: Uuid) -> Result<Option<(Option<Uuid>, Uuid)>> {
    let row = sqlx::query(
        "select c.company_id, other.person_id
         from chat_participant mine
         join chat_conversation c on c.id = mine.conversation_id
         join chat_participant other on other.conversation_id = c.id and other.person_id <> $1
         where mine.person_id = $1 and c.id = $2 and c.direct_key is not null",
    )
    .bind(me)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.get(0), r.get(1))))
}

#[derive(Debug, Clone)]
pub struct Message {
    pub id: Uuid,
    pub author_person_id: Uuid,
    pub author_name: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
    /// `[{document_id, company_id, filename, content_type}]`
    pub documents: serde_json::Value,
    pub task_id: Option<Uuid>,
    /// The task's newest status, so the thread shows what the agent is
    /// doing with the order.
    pub task_status: Option<String>,
    /// The Glugg link when this message started a meeting (§12). Never
    /// in `body`, which is what an agent's order carries.
    pub meeting_url: Option<String>,
}

/// One page of a conversation, oldest first.
///
/// Three ways to ask: the newest `limit` (`since` and `before` both None,
/// the first load); the `limit` before a message (`before`, scrolling up
/// into the history -- a long thread is never loaded whole); or the first
/// `limit` after `since` (the live poll). `before` is a (created_at, id)
/// cursor so two messages in the same microsecond are neither skipped nor
/// repeated.
///
/// `since` is honoured with five seconds of overlap: `created_at` is the
/// transaction's start, so a message can commit after a later-stamped one
/// and would otherwise be skipped for good. The client de-duplicates by
/// id, which is cheaper than a sequence every writer must lock.
pub async fn messages(
    pool: &PgPool,
    conversation: Uuid,
    since: Option<DateTime<Utc>>,
    before: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<Vec<Message>> {
    let rows = sqlx::query(
        "select m.id, m.author_person_id, m.author_name, m.body, m.created_at, m.task_id,
                m.meeting_url,
                case when m.task_id is null then null else
                    coalesce((select h.status from agent_oppgave_hendelse h
                              where h.oppgave_id = m.task_id
                              order by h.created_at desc, h.id desc limit 1), 'ny') end
                    as task_status,
                coalesce((select json_agg(json_build_object(
                              'document_id', d.id, 'company_id', d.company_id,
                              'filename', d.filename, 'content_type', d.content_type)
                              order by d.filename)
                          from chat_message_document cd
                          join inbox_document d on d.id = cd.document_id
                          where cd.message_id = m.id), '[]')::text as documents
         from chat_message m
         where m.conversation_id = $1
           and ($2::timestamptz is null or m.created_at > $2 - interval '5 seconds')
           and ($3::timestamptz is null or (m.created_at, m.id) < ($3, $4))
         -- Newest first when paging back; with `since`, the OLDEST after
         -- it, so a burst longer than a page is continued by the next call
         -- instead of leaving a hole in the middle.
         order by case when $2::timestamptz is null then m.created_at end desc,
                  case when $2::timestamptz is null then m.id end desc,
                  m.created_at, m.id
         limit $5",
    )
    .bind(conversation)
    .bind(since)
    .bind(before.map(|b| b.0))
    .bind(before.map(|b| b.1))
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let mut out: Vec<Message> = rows
        .iter()
        .map(|r| {
            Ok(Message {
                id: r.get("id"),
                author_person_id: r.get("author_person_id"),
                author_name: r.get("author_name"),
                body: r.get("body"),
                created_at: r.get("created_at"),
                documents: serde_json::from_str(r.get("documents"))?,
                task_id: r.get("task_id"),
                task_status: r.get("task_status"),
                meeting_url: r.get("meeting_url"),
            })
        })
        .collect::<Result<_>>()?;
    if since.is_none() {
        out.reverse();
    }
    Ok(out)
}

/// An agent's task history in a company, as conversation messages: every
/// task given to it outside the chat (from the Oppdrag card, or over the
/// API) with the notes in its trail. Tasks that came from a conversation
/// are left out -- their order and answers are chat messages already.
///
/// This is how the conversation with an agent in Meldinger shows the
/// WHOLE history with it, wherever the work was given, without copying
/// anything: the task trail stays the one record (0064), and this reads
/// it. Paged and ordered exactly like [`messages`], so the caller can
/// merge the two. A human's note has no person on record before 0092;
/// its author id is then nil and `author_name` says who.
pub async fn agent_history(
    pool: &PgPool,
    company_id: Uuid,
    agent_person: Uuid,
    since: Option<DateTime<Utc>>,
    before: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<Vec<Message>> {
    let rows = sqlx::query(
        "with t as (
             select o.id, o.melding, o.opprettet_av, o.created_at,
                    coalesce(o.created_by_person, '00000000-0000-0000-0000-000000000000'::uuid)
                        as giver,
                    i.person_id as agent, i.navn as agent_name
             from agent_oppgave o
             join integration i on i.id = o.integration_id
             where o.company_id = $1 and i.person_id = $2
               and not exists (select 1 from chat_message m where m.task_id = o.id)
         ), ev as (
             select t.id, t.giver as author, t.opprettet_av as author_name, t.melding as body,
                    t.created_at, t.id as task_id, true as is_order
             from t
             union all
             select h.id,
                    case when h.av = t.agent_name then t.agent else t.giver end,
                    h.av, h.notat, h.created_at, t.id, false
             from agent_oppgave_hendelse h join t on t.id = h.oppgave_id
             where coalesce(h.notat, '') <> ''
         )
         select ev.id, ev.author, ev.author_name, ev.body, ev.created_at, ev.task_id,
                case when ev.is_order then
                    coalesce((select h.status from agent_oppgave_hendelse h
                              where h.oppgave_id = ev.task_id
                              order by h.created_at desc, h.id desc limit 1), 'ny') end
                    as task_status
         from ev
         where ($3::timestamptz is null or ev.created_at > $3 - interval '5 seconds')
           and ($4::timestamptz is null or (ev.created_at, ev.id) < ($4, $5))
         order by case when $3::timestamptz is null then ev.created_at end desc,
                  case when $3::timestamptz is null then ev.id end desc,
                  ev.created_at, ev.id
         limit $6",
    )
    .bind(company_id)
    .bind(agent_person)
    .bind(since)
    .bind(before.map(|b| b.0))
    .bind(before.map(|b| b.1))
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let mut out: Vec<Message> = rows
        .iter()
        .map(|r| Message {
            id: r.get("id"),
            author_person_id: r.get("author"),
            author_name: r.get("author_name"),
            body: r.get("body"),
            created_at: r.get("created_at"),
            documents: serde_json::json!([]),
            task_id: r.get("task_id"),
            task_status: r.get("task_status"),
            meeting_url: None,
        })
        .collect();
    if since.is_none() {
        out.reverse();
    }
    Ok(out)
}

pub struct Author<'a> {
    pub person_id: Uuid,
    pub name: &'a str,
}

/// The agent on the other side of a conversation, when there is one.
pub struct AgentTarget {
    pub person_id: Uuid,
    pub company_id: Uuid,
    /// The group's name when the order was given in a group (#250).
    pub group: Option<String>,
}

/// Who to ring about a new message: everyone in the conversation.
#[derive(Debug, Clone)]
pub struct Announcement {
    pub conversation_id: Uuid,
    pub message_id: Uuid,
    pub person_ids: Vec<Uuid>,
}

/// Writes a message and its attachments in ONE transaction, and -- when
/// the other side is an agent -- the order it gives. A message that names
/// a task that does not exist, or the other way round, would be a trail
/// that lies. Returns the announcement and the task to ring the queue for.
///
/// `attachable` is the companies both sides work in: an attachment is a
/// document in one company's innboks, and must stay among its people.
pub async fn post(
    pool: &PgPool,
    conversation: Uuid,
    author: &Author<'_>,
    body: &str,
    documents: &[Uuid],
    attachable: &[Uuid],
    agent: Option<&AgentTarget>,
) -> Result<(Announcement, Option<Uuid>)> {
    let body = body.trim();
    ensure!(
        !body.is_empty() || !documents.is_empty(),
        "meldingen er tom"
    );
    // An attachment alone still gets a line of text, so the thread never
    // shows an empty bubble and the agent always has an order to read.
    let body = if body.is_empty() { "(vedlegg)" } else { body };
    ensure!(
        body.chars().count() <= 8000,
        "meldingen er for lang (maks 8000 tegn)"
    );

    // The same file attached twice is one document (the inbox links a
    // copy already there), and the agent's order must name it once.
    let mut unique: Vec<Uuid> = Vec::new();
    for doc in documents {
        if !unique.contains(doc) {
            unique.push(*doc);
        }
    }
    let documents = unique.as_slice();

    let mut tx = pool.begin().await?;
    let mut files: Vec<String> = Vec::new();
    for doc in documents {
        let row = sqlx::query("select filename, company_id from inbox_document where id = $1")
            .bind(doc)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(row) = row else {
            bail!("vedlegget finnes ikke");
        };
        let company: Uuid = row.get("company_id");
        ensure!(
            attachable.contains(&company),
            "vedlegget ligger i et selskap dere ikke deler"
        );
        files.push(format!(
            "innboksdokument {doc} («{}»)",
            row.get::<String, _>("filename")
        ));
    }

    let task_id = match agent {
        Some(target) => {
            Some(order_agent(&mut tx, conversation, target, author, body, &files).await?)
        }
        None => None,
    };
    let message_id = Uuid::now_v7();
    sqlx::query(
        "insert into chat_message
             (id, conversation_id, author_person_id, author_name, body, task_id)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(message_id)
    .bind(conversation)
    .bind(author.person_id)
    .bind(author.name)
    .bind(body)
    .bind(task_id)
    .execute(&mut *tx)
    .await?;
    for doc in documents {
        sqlx::query(
            "insert into chat_message_document (message_id, document_id) values ($1, $2)
             on conflict do nothing",
        )
        .bind(message_id)
        .bind(doc)
        .execute(&mut *tx)
        .await?;
    }
    // What you just wrote is read.
    sqlx::query(
        "update chat_participant
            set read_until = greatest(coalesce(read_until, '-infinity'), now())
          where conversation_id = $1 and person_id = $2",
    )
    .bind(conversation)
    .bind(author.person_id)
    .execute(&mut *tx)
    .await?;
    let person_ids = participants_in(&mut tx, conversation).await?;
    tx.commit().await?;
    Ok((
        Announcement {
            conversation_id: conversation,
            message_id,
            person_ids,
        },
        task_id,
    ))
}

/// What a meeting message says. The link is beside it, never in it.
pub const MEETING_TEXT: &str = "Startet et møte.";

/// Writes the message that starts a Glugg meeting (§12): [`MEETING_TEXT`]
/// as its body and `url` beside it, so the link reaches the people in the
/// conversation and never an agent's order. No agent is ordered by it.
pub async fn start_meeting(
    pool: &PgPool,
    conversation: Uuid,
    author: &Author<'_>,
    url: &str,
) -> Result<Announcement> {
    let mut tx = pool.begin().await?;
    let message_id = Uuid::now_v7();
    sqlx::query(
        "insert into chat_message
             (id, conversation_id, author_person_id, author_name, body, meeting_url)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(message_id)
    .bind(conversation)
    .bind(author.person_id)
    .bind(author.name)
    .bind(MEETING_TEXT)
    .bind(url)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "update chat_participant
            set read_until = greatest(coalesce(read_until, '-infinity'), now())
          where conversation_id = $1 and person_id = $2",
    )
    .bind(conversation)
    .bind(author.person_id)
    .execute(&mut *tx)
    .await?;
    let person_ids = participants_in(&mut tx, conversation).await?;
    tx.commit().await?;
    Ok(Announcement {
        conversation_id: conversation,
        message_id,
        person_ids,
    })
}

async fn participants_in(
    tx: &mut Transaction<'_, Postgres>,
    conversation: Uuid,
) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select p.person_id from chat_participant p where p.conversation_id = $1 and {IN_GROUP}"
    )))
    .bind(conversation)
    .fetch_all(&mut **tx)
    .await?)
}

/// Turns a message to an agent into work for it.
///
/// If the agent's newest order in this conversation is waiting on a
/// question (`sporsmal`), the message ANSWERS it: a `pagar` event with
/// the text, exactly what a reply in the task thread writes, so the agent
/// resumes with its whole history. Otherwise it is a new order, carrying
/// the recent conversation because the agent reads nothing else.
async fn order_agent(
    tx: &mut Transaction<'_, Postgres>,
    conversation: Uuid,
    target: &AgentTarget,
    author: &Author<'_>,
    body: &str,
    files: &[String],
) -> Result<Uuid> {
    let mut text = body.to_string();
    if !files.is_empty() {
        text.push_str("\n\nVedlegg (ligger i bilagsinnboksen):\n- ");
        text.push_str(&files.join("\n- "));
    }

    // «Ny samtale»: nothing before the newest restart reaches the agent,
    // not even a question it is still waiting on.
    let integration_id: Uuid =
        sqlx::query_scalar("select id from integration where person_id = $1")
            .bind(target.person_id)
            .fetch_one(&mut **tx)
            .await?;
    let restarted: Option<DateTime<Utc>> =
        sqlx::query_scalar("select max(created_at) from chat_restart where conversation_id = $1")
            .bind(conversation)
            .fetch_one(&mut **tx)
            .await?;
    let open: Option<(Uuid, Option<String>)> = sqlx::query_as(
        "select m.task_id,
                (select h.status from agent_oppgave_hendelse h where h.oppgave_id = m.task_id
                 order by h.created_at desc, h.id desc limit 1)
         from chat_message m
         join agent_oppgave o on o.id = m.task_id
         where m.conversation_id = $1 and o.integration_id = $3
           and ($2::timestamptz is null or m.created_at > $2)
         order by m.created_at desc, m.id desc
         limit 1",
    )
    .bind(conversation)
    .bind(restarted)
    .bind(integration_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((task_id, Some(status))) = open
        && status == "sporsmal"
    {
        sqlx::query(
            "insert into agent_oppgave_hendelse (id, oppgave_id, status, notat, av)
             values ($1, $2, 'pagar', $3, $4)",
        )
        .bind(Uuid::now_v7())
        .bind(task_id)
        .bind(&text)
        .bind(author.name)
        .execute(&mut **tx)
        .await?;
        return Ok(task_id);
    }

    // The conversation so far, oldest first. Ten lines is enough to know
    // what "denne" refers to, and short enough for a small model.
    let context: Vec<(String, String)> = sqlx::query_as(
        "select author_name, body from (
             select author_name, body, created_at, id from chat_message
             where conversation_id = $1 and ($2::timestamptz is null or created_at > $2)
             order by created_at desc, id desc limit 10
         ) t order by created_at, id",
    )
    .bind(conversation)
    .bind(restarted)
    .fetch_all(&mut **tx)
    .await?;
    let mut order = match &target.group {
        Some(group) => format!(
            "{} skrev til deg i gruppen «{group}» i meldinger:\n\n{text}\n\nSvaret ditt legges i gruppen, der alle medlemmene leser det.",
            author.name
        ),
        None => format!(
            "{} skrev til deg i meldinger:\n\n{text}\n\nSvaret ditt legges i samtalen med {}.",
            author.name, author.name
        ),
    };
    if !context.is_empty() {
        order.push_str("\n\nTidligere i samtalen:\n");
        order.push_str(
            &context
                .iter()
                .map(|(who, said)| format!("{who}: {said}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }

    let task_id = Uuid::now_v7();
    // The same row agent_task::create_task writes; inline because it must
    // be in this transaction, and the caller's reach check already proved
    // the grant is active.
    sqlx::query(
        "insert into agent_oppgave (id, company_id, integration_id, melding, opprettet_av)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(task_id)
    .bind(target.company_id)
    .bind(integration_id)
    .bind(order)
    .bind(author.name)
    .execute(&mut **tx)
    .await?;
    Ok(task_id)
}

/// «Ny samtale»: the agent starts fresh from now. Nothing is deleted;
/// the next order simply carries nothing from before this moment.
pub async fn restart(pool: &PgPool, conversation: Uuid, person: Uuid) -> Result<DateTime<Utc>> {
    Ok(sqlx::query_scalar(
        "insert into chat_restart (id, conversation_id, person_id) values ($1, $2, $3)
         returning created_at",
    )
    .bind(Uuid::now_v7())
    .bind(conversation)
    .bind(person)
    .fetch_one(pool)
    .await?)
}

/// When the agent was told to start fresh, oldest first: the thread draws
/// a line there.
pub async fn restarts(pool: &PgPool, conversation: Uuid) -> Result<Vec<DateTime<Utc>>> {
    Ok(sqlx::query_scalar(
        "select created_at from chat_restart where conversation_id = $1 order by created_at",
    )
    .bind(conversation)
    .fetch_all(pool)
    .await?)
}

/// The room an order to an agent was given in (#254): the conversation
/// of the message that carried the task, while `agent` is still in it --
/// a group it was taken out of is closed to it, as to anyone else.
pub struct TaskRoom {
    pub conversation_id: Uuid,
    /// The group's name; None for a one-to-one conversation.
    pub group: Option<String>,
}

pub async fn task_room(pool: &PgPool, task: Uuid, agent: Uuid) -> Result<Option<TaskRoom>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select c.id, c.name
         from chat_message m
         join chat_conversation c on c.id = m.conversation_id
         join chat_participant p on p.conversation_id = c.id and p.person_id = $2
         where m.task_id = $1 and (c.direct_key is not null or {IN_GROUP})
         order by m.created_at desc, m.id desc
         limit 1"
    )))
    .bind(task)
    .bind(agent)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| TaskRoom {
        conversation_id: r.get("id"),
        group: r.get("name"),
    }))
}

/// Where paging back from `message` starts: its own time, if it is in
/// `conversation`.
pub async fn message_position(
    pool: &PgPool,
    conversation: Uuid,
    message: Uuid,
) -> Result<Option<(DateTime<Utc>, Uuid)>> {
    let at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "select created_at from chat_message where id = $1 and conversation_id = $2",
    )
    .bind(message)
    .bind(conversation)
    .fetch_optional(pool)
    .await?;
    Ok(at.map(|at| (at, message)))
}

/// Puts an agent's answer to an order from a conversation back into it.
///
/// None when the task did not come from a conversation, the event is not
/// something anybody said (a bare `pagar`), or `speaker` is not the
/// integration the task was given to. A human closing the order in the
/// task view never gets here (`agent_task::answer`), so it cannot speak
/// as the agent -- decided by identity, not by a name anyone can share.
pub async fn mirror_task_answer(
    pool: &PgPool,
    task_id: Uuid,
    status: &str,
    note: Option<&str>,
    speaker: Uuid,
) -> Result<Option<Announcement>> {
    // A bare `pagar` is "started", not something anybody said; with a
    // note it is progress the room should see (#254), and the task stays
    // open.
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    if status == "pagar" && note.is_none() {
        return Ok(None);
    }
    let origin = sqlx::query(
        "select m.conversation_id, i.person_id as agent_person_id, i.navn
         from chat_message m
         join agent_oppgave o on o.id = m.task_id
         join integration i on i.id = o.integration_id
         where m.task_id = $1 and o.integration_id = $2
           -- An archived group takes no new messages; the answer stays in the task.
           and not exists (select 1 from chat_group_change g
                           where g.conversation_id = m.conversation_id and g.kind = 'archived')
         order by m.created_at desc, m.id desc
         limit 1",
    )
    .bind(task_id)
    .bind(speaker)
    .fetch_optional(pool)
    .await?;
    let Some(origin) = origin else {
        return Ok(None);
    };
    let conversation: Uuid = origin.get("conversation_id");
    // At most 8000 characters a message (0091); a longer report is cut
    // rather than lost, and the full note stays in the task.
    let body: String = match note {
        Some(n) => n.chars().take(8000).collect(),
        None => "Ferdig.".to_string(),
    };

    let mut tx = pool.begin().await?;
    let message_id = Uuid::now_v7();
    sqlx::query(
        "insert into chat_message (id, conversation_id, author_person_id, author_name, body)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(message_id)
    .bind(conversation)
    .bind(origin.get::<Uuid, _>("agent_person_id"))
    .bind(origin.get::<String, _>("navn"))
    .bind(&body)
    .execute(&mut *tx)
    .await?;
    let person_ids = participants_in(&mut tx, conversation).await?;
    tx.commit().await?;
    Ok(Some(Announcement {
        conversation_id: conversation,
        message_id,
        person_ids,
    }))
}

/// Moves the reader's mark forward. Never backwards: two tabs reading at
/// different speeds must not resurrect messages as unread.
pub async fn mark_read(
    pool: &PgPool,
    conversation: Uuid,
    me: Uuid,
    until: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "update chat_participant
            set read_until = greatest(coalesce(read_until, '-infinity'), $3)
          where conversation_id = $1 and person_id = $2",
    )
    .bind(conversation)
    .bind(me)
    .bind(until)
    .execute(pool)
    .await?;
    Ok(())
}

/// Everything is read: the bell's «Marker alle som lest».
pub async fn mark_all_read(pool: &PgPool, me: Uuid) -> Result<()> {
    sqlx::query("update chat_participant set read_until = now() where person_id = $1")
        .bind(me)
        .execute(pool)
        .await?;
    Ok(())
}

/// The byrå's chosen contacts per engagement: `engagement_id -> persons`.
pub async fn firm_contacts(pool: &PgPool, firm: Uuid) -> Result<HashMap<Uuid, Vec<Uuid>>> {
    let rows: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(
        "select ec.engagement_id, ec.person_ids
         from engagement_contact ec join engagement e on e.id = ec.engagement_id
         where e.firm_id = $1",
    )
    .bind(firm)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Chooses who a client writes to. Every person must be an active member
/// of the byrå; an empty list means "the admins" again.
pub async fn set_firm_contacts(
    pool: &PgPool,
    firm: Uuid,
    engagement: Uuid,
    persons: &[Uuid],
    by: &str,
) -> Result<()> {
    let owned: bool = sqlx::query_scalar(
        "select exists (select 1 from engagement where id = $1 and firm_id = $2)",
    )
    .bind(engagement)
    .bind(firm)
    .fetch_one(pool)
    .await?;
    ensure!(owned, "oppdraget tilhører ikke byrået");
    let mut unique = persons.to_vec();
    unique.sort();
    unique.dedup();
    let members: i64 = sqlx::query_scalar(
        "select count(*) from firm_member where firm_id = $1 and active and person_id = any ($2)",
    )
    .bind(firm)
    .bind(&unique)
    .fetch_one(pool)
    .await?;
    ensure!(
        members as usize == unique.len(),
        "en kontaktperson må være aktivt medlem av byrået"
    );
    sqlx::query(
        "insert into engagement_contact (engagement_id, person_ids, set_by) values ($1, $2, $3)
         on conflict (engagement_id) do update
            set person_ids = excluded.person_ids, set_by = excluded.set_by, set_at = now()",
    )
    .bind(engagement)
    .bind(&unique)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(())
}

// ---- Groups (#250, docs/meldinger.md §11) ----

/// SQL: participant `p` is still in the conversation. A direct
/// conversation has no changes, so both sides are always in it; in a
/// group the newest added/left row decides.
const IN_GROUP: &str = "coalesce((select g.kind from chat_group_change g
     where g.conversation_id = p.conversation_id and g.person_id = p.person_id
     order by g.created_at desc, g.id desc limit 1), 'added') = 'added'";

/// Everyone who works on `company` today: its active members, its agents
/// with an active grant, and the active people of every byrå with an
/// active engagement. A group in the company is among these and only
/// these; whoever falls out of the set stops seeing the group.
pub async fn works_on(pool: &PgPool, company: Uuid) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "select person_id from company_member where company_id = $1 and active
         union
         select i.person_id from integration_grant g join integration i on i.id = g.integration_id
         where g.company_id = $1 and g.valid_from <= current_date
           and (g.valid_to is null or g.valid_to > current_date)
         union
         select fm.person_id from engagement e
         join firm_member fm on fm.firm_id = e.firm_id and fm.active
         where e.company_id = $1 and e.valid_from <= current_date
           and (e.valid_to is null or e.valid_to > current_date)",
    )
    .bind(company)
    .fetch_all(pool)
    .await?)
}

/// Whom a group belongs to: one company, or one byrå's own room (#252).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Company(Uuid),
    Firm(Uuid),
}

impl Scope {
    pub fn from_ids(company: Option<Uuid>, firm: Option<Uuid>) -> Option<Self> {
        match (company, firm) {
            (Some(c), None) => Some(Self::Company(c)),
            (None, Some(f)) => Some(Self::Firm(f)),
            _ => None,
        }
    }

    pub fn company(self) -> Option<Uuid> {
        match self {
            Self::Company(c) => Some(c),
            Self::Firm(_) => None,
        }
    }

    pub fn firm(self) -> Option<Uuid> {
        match self {
            Self::Firm(f) => Some(f),
            Self::Company(_) => None,
        }
    }
}

/// Everyone who may be in a group of `scope` today: [`works_on`] for a
/// company, the byrå's active members for a byrå. Never a client: a
/// byrå's room is the one place its people talk without the client.
pub async fn in_scope(pool: &PgPool, scope: Scope) -> Result<Vec<Uuid>> {
    match scope {
        Scope::Company(c) => works_on(pool, c).await,
        Scope::Firm(f) => Ok(sqlx::query_scalar(
            "select person_id from firm_member where firm_id = $1 and active",
        )
        .bind(f)
        .fetch_all(pool)
        .await?),
    }
}

#[derive(Debug, Clone)]
pub struct Member {
    pub person_id: Uuid,
    pub name: String,
    pub agent: bool,
    pub avatar_color: Option<String>,
    pub avatar_icon: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub id: Uuid,
    pub scope: Scope,
    /// The company's or the byrå's name.
    pub owner_name: String,
    pub name: String,
    pub archived: bool,
    pub created_by: Option<Uuid>,
    /// Everyone still in the group, whether or not they are still in its
    /// scope; the caller filters against [`in_scope`].
    pub members: Vec<Member>,
}

/// The group, if `id` is one.
pub async fn group(pool: &PgPool, id: Uuid) -> Result<Option<Group>> {
    let Some(row) = sqlx::query(
        "select c.company_id, c.firm_id, coalesce(co.name, f.name) as owner_name, c.name,
                c.created_by,
                exists (select 1 from chat_group_change g
                        where g.conversation_id = c.id and g.kind = 'archived') as archived
         from chat_conversation c
         left join company co on co.id = c.company_id
         left join firm f on f.id = c.firm_id
         where c.id = $1 and c.direct_key is null",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let members = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select p.person_id, coalesce(i.navn, pe.name, pe.oidc_sub) as name,
                i.id is not null as agent, i.avatar_farge, i.avatar_ikon
         from chat_participant p
         join person pe on pe.id = p.person_id
         left join integration i on i.person_id = p.person_id
         where p.conversation_id = $1 and {IN_GROUP}
         order by 2"
    )))
    .bind(id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| Member {
        person_id: r.get("person_id"),
        name: r.get("name"),
        agent: r.get("agent"),
        avatar_color: r.get("avatar_farge"),
        avatar_icon: r.get("avatar_ikon"),
    })
    .collect();
    let scope = Scope::from_ids(row.get("company_id"), row.get("firm_id"))
        .ok_or_else(|| anyhow::anyhow!("group {id} has neither company nor firm"))?;
    Ok(Some(Group {
        id,
        scope,
        owner_name: row.get("owner_name"),
        name: row.get("name"),
        archived: row.get("archived"),
        created_by: row.get("created_by"),
        members,
    }))
}

async fn add_in(
    tx: &mut Transaction<'_, Postgres>,
    conversation: Uuid,
    by: Uuid,
    people: &[Uuid],
) -> Result<Vec<Uuid>> {
    let mut added = Vec::new();
    for person in people {
        // Joining now: what was said before is there to read, not unread.
        let fresh = sqlx::query(
            "insert into chat_participant (conversation_id, person_id, read_until)
             values ($1, $2, now()) on conflict do nothing",
        )
        .bind(conversation)
        .bind(person)
        .execute(&mut **tx)
        .await?
        .rows_affected()
            == 1;
        let inside: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "select {IN_GROUP} from chat_participant p
             where p.conversation_id = $1 and p.person_id = $2"
        )))
        .bind(conversation)
        .bind(person)
        .fetch_one(&mut **tx)
        .await?;
        if !fresh && !inside {
            // Back after leaving: what was said meanwhile is read too.
            sqlx::query(
                "update chat_participant set read_until = greatest(coalesce(read_until, '-infinity'), now())
                 where conversation_id = $1 and person_id = $2",
            )
            .bind(conversation)
            .bind(person)
            .execute(&mut **tx)
            .await?;
        }
        if fresh || !inside {
            sqlx::query(
                "insert into chat_group_change (id, conversation_id, kind, person_id, by_person_id)
                 values ($1, $2, 'added', $3, $4)",
            )
            .bind(Uuid::now_v7())
            .bind(conversation)
            .bind(person)
            .bind(by)
            .execute(&mut **tx)
            .await?;
            added.push(*person);
        }
    }
    Ok(added)
}

/// A new group in `scope`, with the creator and `members` in it. The
/// caller has checked that each member is in the scope and in the
/// creator's reach.
pub async fn create_group(
    pool: &PgPool,
    scope: Scope,
    name: &str,
    creator: Uuid,
    members: &[Uuid],
) -> Result<Uuid> {
    let name = name.trim();
    ensure!(!name.is_empty(), "gi gruppen et navn");
    ensure!(
        name.chars().count() <= 100,
        "navnet er for langt (maks 100 tegn)"
    );
    let mut people = vec![creator];
    for m in members {
        if !people.contains(m) {
            people.push(*m);
        }
    }
    ensure!(
        people.len() >= 3,
        "en gruppe har minst tre deltakere; skriv direkte til én person i stedet"
    );
    let id = Uuid::now_v7();
    let mut tx = pool.begin().await?;
    sqlx::query(
        "insert into chat_conversation (id, company_id, firm_id, name, created_by)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(scope.company())
    .bind(scope.firm())
    .bind(name)
    .bind(creator)
    .execute(&mut *tx)
    .await?;
    add_in(&mut tx, id, creator, &people).await?;
    tx.commit().await?;
    Ok(id)
}

/// Adds people to a group; returns those who were not in it already.
pub async fn add_to_group(pool: &PgPool, id: Uuid, by: Uuid, people: &[Uuid]) -> Result<Vec<Uuid>> {
    let mut tx = pool.begin().await?;
    let added = add_in(&mut tx, id, by, people).await?;
    tx.commit().await?;
    Ok(added)
}

/// `person` leaves the group. A row, never a delete.
pub async fn leave_group(pool: &PgPool, id: Uuid, person: Uuid) -> Result<()> {
    sqlx::query(
        "insert into chat_group_change (id, conversation_id, kind, person_id, by_person_id)
         values ($1, $2, 'left', $3, $3)",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(person)
    .execute(pool)
    .await?;
    Ok(())
}

/// Closes the group for new messages and members. It stays readable.
pub async fn archive_group(pool: &PgPool, id: Uuid, by: Uuid) -> Result<()> {
    sqlx::query(
        "insert into chat_group_change (id, conversation_id, kind, by_person_id)
         values ($1, $2, 'archived', $3)",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct GroupSummary {
    pub id: Uuid,
    pub scope: Scope,
    pub owner_name: String,
    pub name: String,
    pub archived: bool,
    /// Everyone still in the group; the caller counts those in reach.
    pub member_ids: Vec<Uuid>,
    /// Filled in by the caller from `member_ids`.
    pub members_in_reach: usize,
    pub created_at: DateTime<Utc>,
    pub last_text: Option<String>,
    pub last_author: Option<Uuid>,
    pub last_author_name: Option<String>,
    pub last_at: Option<DateTime<Utc>>,
    pub unread: i64,
}

/// The groups `me` is in, newest message first. Includes groups whose
/// scope `me` has left; the caller filters them against [`in_scope`].
pub async fn groups(pool: &PgPool, me: Uuid) -> Result<Vec<GroupSummary>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select c.id, c.company_id, c.firm_id, coalesce(co.name, f.name) as owner_name,
                c.name, c.created_at,
                exists (select 1 from chat_group_change g
                        where g.conversation_id = c.id and g.kind = 'archived') as archived,
                array(select p.person_id from chat_participant p
                      where p.conversation_id = c.id and {IN_GROUP}) as member_ids,
                lm.body, lm.author_person_id, lm.author_name, lm.created_at as last_at,
                (select count(*) from chat_message m
                 where m.conversation_id = c.id and m.author_person_id <> $1
                   and m.created_at > coalesce(p.read_until, '-infinity')) as unread
         from chat_participant p
         join chat_conversation c on c.id = p.conversation_id and c.direct_key is null
         left join company co on co.id = c.company_id
         left join firm f on f.id = c.firm_id
         left join lateral (
             select body, author_person_id, author_name, created_at from chat_message
             where conversation_id = c.id order by created_at desc, id desc limit 1
         ) lm on true
         where p.person_id = $1 and {IN_GROUP}
         order by coalesce(lm.created_at, c.created_at) desc"
    )))
    .bind(me)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            let id: Uuid = r.get("id");
            Ok(GroupSummary {
                id,
                scope: Scope::from_ids(r.get("company_id"), r.get("firm_id"))
                    .ok_or_else(|| anyhow::anyhow!("group {id} has neither company nor firm"))?,
                owner_name: r.get("owner_name"),
                name: r.get("name"),
                archived: r.get("archived"),
                member_ids: r.get("member_ids"),
                members_in_reach: 0,
                created_at: r.get("created_at"),
                last_text: r.get("body"),
                last_author: r.get("author_person_id"),
                last_author_name: r.get("author_name"),
                last_at: r.get("last_at"),
                unread: r.get("unread"),
            })
        })
        .collect()
}

/// A conversation where a client is waiting on the byrå (#252).
#[derive(Debug, Clone)]
pub struct Waiting {
    pub conversation_id: Uuid,
    /// The client company, for a group; None for a direct conversation,
    /// whose client the caller finds through the other person's reach.
    pub company_id: Option<Uuid>,
    pub company_name: Option<String>,
    /// The group's name, or None for a direct conversation.
    pub group_name: Option<String>,
    /// The other person, for a direct conversation.
    pub other: Option<Uuid>,
    /// The first client message after the byrå last spoke.
    pub since: DateTime<Utc>,
    pub count: i64,
    pub last_text: String,
    pub last_author_name: String,
    /// What those waiting messages say, newest first (at most 50), so the
    /// caller can tell whether one names `me`.
    pub bodies: Vec<String>,
    pub unread: i64,
}

/// `me`'s conversations where a client is waiting on byrå `firm`: the
/// newest words in them came from outside the byrå, since anyone in the
/// byrå last spoke. Direct conversations with a person outside the byrå
/// (the caller keeps those whose other side is this byrå's client) and
/// groups in a company the byrå has an active engagement with. Only the
/// client's own words wait: the other person in a direct conversation, the
/// company's members in a group -- not an agent, and not another byrå
/// (a revisor) on the same company. A byrå colleague's answer in a group
/// is an answer. Nothing here grants reach: these are conversations `me` is
/// already in.
pub async fn firm_queue(pool: &PgPool, me: Uuid, firm: Uuid) -> Result<Vec<Waiting>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "with fp as (select person_id from firm_member where firm_id = $2 and active),
              clients as (select company_id from engagement
                          where firm_id = $2 and valid_from <= current_date
                            and (valid_to is null or valid_to > current_date)),
              convs as (
                  select c.id, null::uuid as company_id, null::text as name,
                         other.person_id as other, mine.read_until
                  from chat_participant mine
                  join chat_conversation c on c.id = mine.conversation_id
                       and c.direct_key is not null and c.company_id is null
                  join chat_participant other on other.conversation_id = c.id
                       and other.person_id <> $1
                  where mine.person_id = $1
                    and other.person_id not in (select person_id from fp)
                  union all
                  select c.id, c.company_id, c.name, null, p.read_until
                  from chat_participant p
                  join chat_conversation c on c.id = p.conversation_id and c.direct_key is null
                  where p.person_id = $1 and {IN_GROUP}
                    and c.company_id in (select company_id from clients)
              )
         select v.id, v.company_id, co.name as company_name, v.name, v.other, w.since, w.n, w.texts[1] as last_text,
                w.authors[1] as last_author, w.texts[1:50] as bodies,
                (select count(*) from chat_message m
                 where m.conversation_id = v.id and m.author_person_id <> $1
                   and m.created_at > coalesce(v.read_until, '-infinity')) as unread
         from convs v
         left join company co on co.id = v.company_id
         left join lateral (
             select max(m.created_at) as at from chat_message m
             where m.conversation_id = v.id and m.author_person_id in (select person_id from fp)
         ) lf on true
         join lateral (
             select min(m.created_at) as since, count(*) as n,
                    array_agg(m.body order by m.created_at desc, m.id desc) as texts,
                    array_agg(m.author_name order by m.created_at desc, m.id desc) as authors
             from chat_message m
             where m.conversation_id = v.id
               and m.created_at > coalesce(lf.at, '-infinity')
               and m.author_person_id not in (select person_id from fp)
               -- The CLIENT speaking: the other person in a direct
               -- conversation, the company's own people in a group. Not
               -- an agent, not another byrå on the same company.
               and (m.author_person_id = v.other
                    or exists (select 1 from company_member cm
                               where cm.company_id = v.company_id
                                 and cm.person_id = m.author_person_id and cm.active))
         ) w on w.n > 0
         order by w.since"
    )))
    .bind(me)
    .bind(firm)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Waiting {
            conversation_id: r.get("id"),
            company_id: r.get("company_id"),
            company_name: r.get("company_name"),
            group_name: r.get("name"),
            other: r.get("other"),
            since: r.get("since"),
            count: r.get("n"),
            last_text: r.get("last_text"),
            last_author_name: r.get("last_author"),
            bodies: r.get("bodies"),
            unread: r.get("unread"),
        })
        .collect())
}

/// Whether `text` holds `@name` as a whole name: «@Bok» does not name
/// «Bokføreren», nor the other way round.
pub fn mentions(text: &str, name: &str) -> bool {
    let tag = format!("@{name}");
    text.match_indices(&tag).any(|(at, _)| {
        !text[at + tag.len()..]
            .chars()
            .next()
            .is_some_and(char::is_alphanumeric)
    })
}

/// One unread message that may go in a person's e-mail digest (#253,
/// docs/meldinger.md §14). The caller keeps only what still reaches the
/// person: a direct conversation whose other side is still in reach, or a
/// group whose scope the person is still in where the message names them.
#[derive(Debug, Clone)]
pub struct DigestMessage {
    pub person_id: Uuid,
    pub person_name: String,
    pub recipient: String,
    pub conversation_id: Uuid,
    /// The other person, for a direct conversation; None for a group.
    pub other: Option<Uuid>,
    /// The conversation's company (an agent's direct conversation, or a
    /// company group) and byrå (a byrå's room).
    pub company_id: Option<Uuid>,
    pub firm_id: Option<Uuid>,
    pub group_name: Option<String>,
    pub author_name: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

/// Unread messages to people who are due a digest at `now`: messages to
/// them, by someone else, that have waited at least 15 minutes, are no
/// older than a week (a doorbell, not an archive), and came after the
/// last digest the person got. A person gets no digest within an hour of
/// the last, none without an e-mail address, none after turning it off,
/// and an agent none at all. Oldest first, per person.
pub async fn digest_due(pool: &PgPool, now: DateTime<Utc>) -> Result<Vec<DigestMessage>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "with people as (
             select pe.id, coalesce(pe.name, '') as name, pe.email,
                    (select max(d.covered_until) from chat_email_digest d
                     where d.person_id = pe.id) as covered
             from person pe
             where pe.kind = 'menneske' and coalesce(pe.email, '') <> ''
               and coalesce((select s.enabled from chat_email_setting s
                             where s.person_id = pe.id
                             order by s.set_at desc, s.id desc limit 1), true)
               and not exists (select 1 from chat_email_digest d
                               where d.person_id = pe.id
                                 and d.sent_at > $1 - interval '1 hour')
         )
         select pe.id as person_id, pe.name as person_name, pe.email as recipient,
                c.id as conversation_id, other.person_id as other, c.company_id, c.firm_id,
                c.name as group_name, m.author_name, m.body, m.created_at
         from people pe
         join chat_participant p on p.person_id = pe.id
         join chat_conversation c on c.id = p.conversation_id
         left join chat_participant other on c.direct_key is not null
              and other.conversation_id = c.id and other.person_id <> pe.id
         join chat_message m on m.conversation_id = c.id
         where m.author_person_id <> pe.id
           and m.created_at > coalesce(p.read_until, '-infinity')
           and m.created_at > coalesce(pe.covered, '-infinity')
           and m.created_at <= $1 - interval '15 minutes'
           and m.created_at > $1 - interval '7 days'
           and (c.direct_key is not null or {IN_GROUP})
         order by pe.id, m.created_at, m.id"
    )))
    .bind(now)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| DigestMessage {
            person_id: r.get("person_id"),
            person_name: r.get("person_name"),
            recipient: r.get("recipient"),
            conversation_id: r.get("conversation_id"),
            other: r.get("other"),
            company_id: r.get("company_id"),
            firm_id: r.get("firm_id"),
            group_name: r.get("group_name"),
            author_name: r.get("author_name"),
            body: r.get("body"),
            created_at: r.get("created_at"),
        })
        .collect())
}

/// Logs a digest inside the transaction that publishes it. False when
/// these messages were already mailed (an overlapping or retried run):
/// the caller then sends nothing.
pub async fn record_digest_in(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    person: Uuid,
    recipient: &str,
    covered_until: DateTime<Utc>,
    conversations: i32,
    now: DateTime<Utc>,
) -> Result<bool> {
    let done = sqlx::query(
        "insert into chat_email_digest
             (id, person_id, recipient, covered_until, conversations, sent_at)
         values ($1, $2, $3, $4, $5, $6)
         on conflict (person_id, covered_until) do nothing",
    )
    .bind(id)
    .bind(person)
    .bind(recipient)
    .bind(covered_until)
    .bind(conversations)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Whether `person` gets the e-mail digest: the newest choice, yes when
/// there is none.
pub async fn email_digest_enabled(pool: &PgPool, person: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select coalesce((select enabled from chat_email_setting where person_id = $1
                          order by set_at desc, id desc limit 1), true)",
    )
    .bind(person)
    .fetch_one(pool)
    .await?)
}

pub async fn set_email_digest(pool: &PgPool, person: Uuid, enabled: bool) -> Result<()> {
    sqlx::query("insert into chat_email_setting (id, person_id, enabled) values ($1, $2, $3)")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(enabled)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::mentions;

    #[test]
    fn a_mention_is_a_whole_name() {
        assert!(mentions("@bok kan du", "bok"));
        assert!(mentions("hei @bok, kan du", "bok"));
        assert!(mentions("til @bokføreren", "bokføreren"));
        assert!(!mentions("til @bokføreren", "bok"));
        assert!(!mentions("bok uten krøllalfa", "bok"));
    }
}
