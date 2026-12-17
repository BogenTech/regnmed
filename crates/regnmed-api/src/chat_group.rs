//! Group conversations in Meldinger (#250, docs/meldinger.md §11).
//!
//! - GET  /chat/groups                     my groups, newest message first
//! - POST /chat/groups                     create `{company_id | firm_id, name, person_ids}`
//! - GET  /chat/groups/{id}?since=&before= its messages and members
//! - POST /chat/groups/{id}/messages       write `{text, documents}`; `@Agent` orders it
//! - POST /chat/groups/{id}/members        add `{person_ids}`
//! - POST /chat/groups/{id}/leave          leave it
//! - POST /chat/groups/{id}/archive        close it (creator or company admin)
//! - POST /chat/groups/{id}/read           move my read mark
//! - POST /chat/groups/{id}/meeting        start a Glugg meeting
//!
//! A group belongs to ONE company -- or to one byrå, as its own room that
//! no client sees (#252). The guard is the same kind of reach as
//! for one-to-one conversations, recomputed on every call: a person sees
//! the group while they are in it AND work on its company now (member,
//! agent, or the byrå's people on an active engagement). Whoever falls
//! out of that set gets 404, exactly like a company they lost access to.
//! Each person added must also be in the adder's own reach, so a group
//! is never a way to reach someone one could not write to directly.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Utc};
use regnmed_db::chat as db;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::auth::{ApiError, AuthPerson};

fn member_json(m: &db::Member) -> Value {
    json!({
        "person_id": m.person_id,
        "name": m.name,
        "agent": m.agent,
        "avatar_color": m.avatar_color,
        "avatar_icon": m.avatar_icon,
    })
}

/// The group, with only the members who are still in its scope (they
/// work on its company, or are in its byrå), if `me` is one of them.
/// Anything else is 404.
async fn guard(state: &AppState, me: Uuid, id: Uuid) -> Result<db::Group, ApiError> {
    let mut group = db::group(&state.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let works: HashSet<Uuid> = db::in_scope(&state.pool, group.scope)
        .await?
        .into_iter()
        .collect();
    group.members.retain(|m| works.contains(&m.person_id));
    if !group.members.iter().any(|m| m.person_id == me) {
        return Err(ApiError::NotFound);
    }
    Ok(group)
}

/// More than this in one group is a mailing list, not a conversation.
const MAX_PEOPLE: usize = 100;

/// Checks that everyone in `people` may join a group in `scope` on
/// `me`'s say-so: they are in the scope and `me` reaches them.
async fn check_joiners(
    state: &AppState,
    me: Uuid,
    scope: db::Scope,
    people: &[Uuid],
) -> Result<(), ApiError> {
    let works: HashSet<Uuid> = db::in_scope(&state.pool, scope)
        .await?
        .into_iter()
        .collect();
    if people.len() > MAX_PEOPLE {
        return Err(ApiError::BadRequest(format!(
            "en gruppe kan ha høyst {MAX_PEOPLE} deltakere"
        )));
    }
    let contacts = db::contacts(&state.pool, me).await?;
    for person in people.iter().filter(|p| **p != me) {
        if !works.contains(person) || db::find(&contacts, *person, scope.company()).is_none() {
            let name = contacts
                .iter()
                .find(|c| c.person_id == *person)
                .map(|c| c.name.as_str())
                .unwrap_or("En av dem du valgte");
            return Err(ApiError::BadRequest(match scope {
                db::Scope::Company(_) => {
                    format!("{name} jobber ikke i selskapet eller er ikke noen du kan skrive til")
                }
                db::Scope::Firm(_) => format!("{name} er ikke med i byrået"),
            }));
        }
    }
    Ok(())
}

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "groups": reachable(&state, person.person_id)
            .await?
            .iter()
            .map(|g| json!({
                "conversation_id": g.id,
                "name": g.name,
                "company_id": g.scope.company(),
                "company": g.scope.company().map(|_| &g.owner_name),
                "firm_id": g.scope.firm(),
                "firm": g.scope.firm().map(|_| &g.owner_name),
                "archived": g.archived,
                "members": g.members_in_reach,
                "last_text": g.last_text,
                "last_author": g.last_author_name,
                "last_from_me": g.last_author == Some(person.person_id),
                "last_at": g.last_at.unwrap_or(g.created_at).to_rfc3339(),
                "unread": g.unread,
            }))
            .collect::<Vec<_>>(),
    })))
}

/// My groups whose scope I am still in.
pub async fn reachable(state: &AppState, me: Uuid) -> Result<Vec<db::GroupSummary>, ApiError> {
    let groups = db::groups(&state.pool, me).await?;
    let mut works: HashMap<db::Scope, HashSet<Uuid>> = HashMap::new();
    let mut out = Vec::new();
    for mut g in groups {
        if !works.contains_key(&g.scope) {
            let people = db::in_scope(&state.pool, g.scope).await?;
            works.insert(g.scope, people.into_iter().collect());
        }
        let people = &works[&g.scope];
        if people.contains(&me) {
            g.members_in_reach = g.member_ids.iter().filter(|p| people.contains(p)).count();
            out.push(g);
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
pub struct CreateRequest {
    /// Exactly one of these: a client company's group, or a byrå's own.
    company_id: Option<Uuid>,
    firm_id: Option<Uuid>,
    name: String,
    person_ids: Vec<Uuid>,
}

pub async fn create(
    State(state): State<AppState>,
    person: AuthPerson,
    Json(request): Json<CreateRequest>,
) -> Result<Json<Value>, ApiError> {
    if person.integration.is_some() {
        return Err(ApiError::BadRequest(
            "en agent oppretter ikke grupper".into(),
        ));
    }
    let scope = db::Scope::from_ids(request.company_id, request.firm_id).ok_or_else(|| {
        ApiError::BadRequest("en gruppe hører til ett selskap eller ett byrå".into())
    })?;
    if !db::in_scope(&state.pool, scope)
        .await?
        .contains(&person.person_id)
    {
        return Err(ApiError::NotFound);
    }
    check_joiners(&state, person.person_id, scope, &request.person_ids).await?;
    let id = db::create_group(
        &state.pool,
        scope,
        &request.name,
        person.person_id,
        &request.person_ids,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "conversation_id": id })))
}

#[derive(Deserialize)]
pub struct MessagesQuery {
    since: Option<DateTime<Utc>>,
    before: Option<DateTime<Utc>>,
    before_id: Option<Uuid>,
    limit: Option<i64>,
}

pub async fn messages(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(id): Path<Uuid>,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<Value>, ApiError> {
    let group = guard(&state, person.person_id, id).await?;
    let limit = query.limit.unwrap_or(30).clamp(1, 200);
    let before = query.before.zip(query.before_id);
    let mut messages = db::messages(&state.pool, id, query.since, before, limit + 1).await?;
    let more = messages.len() as i64 > limit;
    if query.since.is_some() {
        messages.truncate(limit as usize);
    } else {
        let skip = messages.len().saturating_sub(limit as usize);
        messages.drain(..skip);
    }
    Ok(Json(json!({
        "me": person.person_id,
        "group": {
            "conversation_id": group.id,
            "name": group.name,
            "company_id": group.scope.company(),
            "company": group.scope.company().map(|_| &group.owner_name),
            "firm_id": group.scope.firm(),
            "firm": group.scope.firm().map(|_| &group.owner_name),
            "archived": group.archived,
            "created_by": group.created_by,
            "members": group.members.iter().map(member_json).collect::<Vec<_>>(),
        },
        // A byrå's room has no innboks: attachments belong to a company.
        "attach_to": group.scope.company().into_iter().collect::<Vec<_>>(),
        "older": query.since.is_none() && more,
        "messages": messages.iter().map(|m| crate::chat::message_json(m, &person)).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct NewMessage {
    #[serde(default)]
    text: String,
    #[serde(default)]
    documents: Vec<Uuid>,
}

/// Whether `text` holds `@name` as a whole name: «@Bok» does not name
/// «Bokføreren», nor the other way round.
pub(crate) fn mentions(text: &str, name: &str) -> bool {
    let tag = format!("@{name}");
    text.match_indices(&tag).any(|(at, _)| {
        !text[at + tag.len()..]
            .chars()
            .next()
            .is_some_and(char::is_alphanumeric)
    })
}

/// The agent a message names with `@Name`, if any. Two named agents in
/// one message would be two orders with one task link; that is refused.
fn addressed_agent<'a>(
    group: &'a db::Group,
    text: &str,
) -> Result<Option<&'a db::Member>, ApiError> {
    let lower = text.to_lowercase();
    let named: Vec<&db::Member> = group
        .members
        .iter()
        .filter(|m| m.agent && mentions(&lower, &m.name.to_lowercase()))
        .collect();
    match named.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        _ => Err(ApiError::BadRequest(
            "nevn én agent per melding, så hver oppgave har én avsender".into(),
        )),
    }
}

pub async fn post(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(id): Path<Uuid>,
    Json(request): Json<NewMessage>,
) -> Result<Json<Value>, ApiError> {
    let group = guard(&state, person.person_id, id).await?;
    if person.integration.is_some() {
        return Err(ApiError::BadRequest(
            "en agent svarer gjennom oppgavene sine, ikke direkte i meldinger".into(),
        ));
    }
    if group.archived {
        return Err(ApiError::BadRequest("gruppen er arkivert".into()));
    }
    let company = group.scope.company();
    let agent = match (addressed_agent(&group, &request.text)?, company) {
        (Some(agent), Some(company_id)) => {
            // Ordering an agent is what a direct message to it would be:
            // the author must reach it themselves.
            let contacts = db::contacts(&state.pool, person.person_id).await?;
            if db::find(&contacts, agent.person_id, Some(company_id)).is_none() {
                return Err(ApiError::BadRequest(format!(
                    "du kan ikke gi {} oppgaver",
                    agent.name
                )));
            }
            Some(db::AgentTarget {
                person_id: agent.person_id,
                company_id,
                group: Some(group.name.clone()),
            })
        }
        _ => None,
    };
    let (posted, task) = db::post(
        &state.pool,
        id,
        &db::Author {
            person_id: person.person_id,
            name: person.display(),
        },
        &request.text,
        &request.documents,
        &company.into_iter().collect::<Vec<_>>(),
        agent.as_ref(),
    )
    .await
    .map_err(ApiError::domain)?;
    let message_id = posted.message_id;
    crate::chat::announce(&state, posted).await;
    if let (Some(task_id), Some(company_id)) = (task, company) {
        crate::agent_task::nudge(&state, company_id, task_id, message_id).await;
    }
    Ok(Json(json!({ "message_id": message_id, "task_id": task })))
}

/// «Start møte» in a group (docs/meldinger.md §12): the link goes to the
/// people in it. Agents in the group see that a meeting started, never
/// the link.
pub async fn start_meeting(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let group = guard(&state, person.person_id, id).await?;
    if person.integration.is_some() {
        return Err(ApiError::BadRequest(
            "en agent blir ikke med i møter".into(),
        ));
    }
    if group.archived {
        return Err(ApiError::BadRequest("gruppen er arkivert".into()));
    }
    let url = crate::chat::meeting_link(&state)?;
    let posted = db::start_meeting(
        &state.pool,
        id,
        &db::Author {
            person_id: person.person_id,
            name: person.display(),
        },
        &url,
    )
    .await
    .map_err(ApiError::domain)?;
    let message_id = posted.message_id;
    crate::chat::announce(&state, posted).await;
    Ok(Json(
        json!({ "message_id": message_id, "meeting_url": url }),
    ))
}

#[derive(Deserialize)]
pub struct MembersRequest {
    person_ids: Vec<Uuid>,
}

pub async fn add_members(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(id): Path<Uuid>,
    Json(request): Json<MembersRequest>,
) -> Result<Json<Value>, ApiError> {
    let group = guard(&state, person.person_id, id).await?;
    if person.integration.is_some() || group.archived {
        return Err(ApiError::BadRequest(
            "nye medlemmer kan ikke legges til her".into(),
        ));
    }
    check_joiners(&state, person.person_id, group.scope, &request.person_ids).await?;
    let added = db::add_to_group(&state.pool, id, person.person_id, &request.person_ids)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({ "added": added })))
}

pub async fn leave(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    guard(&state, person.person_id, id).await?;
    db::leave_group(&state.pool, id, person.person_id).await?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn archive(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let group = guard(&state, person.person_id, id).await?;
    if group.archived {
        return Ok(Json(json!({ "ok": true })));
    }
    let admin = match group.scope {
        db::Scope::Company(c) => crate::access::lookup(&state, person.person_id, c)
            .await?
            .is_some_and(|a| a.has(crate::access::Right::CompanyAdmin)),
        db::Scope::Firm(f) => {
            regnmed_db::firm_members::is_firm_admin(&state.pool, person.person_id, f).await?
        }
    };
    if group.created_by != Some(person.person_id) && !admin {
        return Err(ApiError::BadRequest(
            "bare den som opprettet gruppen eller en admin kan arkivere den".into(),
        ));
    }
    db::archive_group(&state.pool, id, person.person_id).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ReadRequest {
    until: DateTime<Utc>,
}

pub async fn read(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(id): Path<Uuid>,
    Json(request): Json<ReadRequest>,
) -> Result<Json<Value>, ApiError> {
    guard(&state, person.person_id, id).await?;
    let until = request.until.min(Utc::now());
    db::mark_read(&state.pool, id, person.person_id, until).await?;
    Ok(Json(json!({ "ok": true })))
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
