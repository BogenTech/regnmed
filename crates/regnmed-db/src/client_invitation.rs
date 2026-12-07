//! A firm invites its own clients (#419 F1, migration 0121).
//!
//! The firm starts it, the client finishes it: an invitation names an
//! orgnr and an e-mail address, and nothing exists until the person
//! behind that address accepts. Acceptance onboards the company with
//! THAT person as admin (the API layer does the registry lookup) and
//! opens the firm's oppdrag in the same step. The firm never creates a
//! company it controls.

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::members::normalize_email;

#[derive(Debug)]
pub struct ClientInvitationRow {
    pub id: Uuid,
    pub orgnumber: String,
    pub company_name: String,
    pub email: String,
    /// What the oppdrag will cover (#419).
    pub role: String,
    pub message: Option<String>,
    pub invited_by: String,
    pub created_at: DateTime<Utc>,
    /// `open`, `accepted`, `declined` or `revoked`.
    pub status: &'static str,
    pub last_sent: Option<DateTime<Utc>>,
}

/// An open invitation as its recipient sees it.
#[derive(Debug)]
pub struct IncomingClientInvitation {
    pub id: Uuid,
    pub firm_name: String,
    pub firm_kind: String,
    pub orgnumber: String,
    pub company_name: String,
    pub role: String,
    pub message: Option<String>,
    /// The company is already in regnmed: accepting then needs the
    /// recipient to be one of its admins.
    pub company_exists: bool,
}

/// What an open invitation addressed to `person_id` points at, for the
/// API layer to act on before [`accept`]. `None` when the id is unknown,
/// no longer open, or addressed to somebody else — the caller answers
/// 404 for all three.
#[derive(Debug)]
pub struct OpenInvitation {
    pub firm_id: Uuid,
    pub orgnumber: String,
}

/// The recipient's normalized address, or nothing: a person without an
/// address can neither receive nor accept an invitation.
async fn person_email(pool: &PgPool, person_id: Uuid) -> Result<Option<String>> {
    let email: Option<String> = sqlx::query_scalar("select email from person where id = $1")
        .bind(person_id)
        .fetch_one(pool)
        .await?;
    Ok(email.map(|e| normalize_email(&e)).filter(|e| !e.is_empty()))
}

pub async fn invite(
    pool: &PgPool,
    firm_id: Uuid,
    orgnumber: &str,
    company_name: &str,
    email: &str,
    role: &str,
    message: Option<&str>,
    invited_by: Uuid,
) -> Result<Uuid> {
    let email = normalize_email(email);
    ensure!(
        email.contains('@') && !email.starts_with('@') && !email.ends_with('@'),
        "«{email}» ser ikke ut som en e-postadresse"
    );
    let message = message.map(str::trim).filter(|m| !m.is_empty());
    ensure!(
        message.is_none_or(|m| m.chars().count() <= 500),
        "meldingen kan være høyst 500 tegn"
    );
    let verified: Option<bool> =
        sqlx::query_scalar("select autorisasjon_verified_at is not null from firm where id = $1")
            .bind(firm_id)
            .fetch_optional(pool)
            .await?;
    ensure!(
        verified == Some(true),
        "byråets autorisasjon er ikke verifisert hos Finanstilsynet"
    );
    let engaged: bool = sqlx::query_scalar(
        "select exists (select 1 from engagement e join company c on c.id = e.company_id
                        where e.firm_id = $1 and c.orgnr = $2 and e.valid_to is null)",
    )
    .bind(firm_id)
    .bind(orgnumber)
    .fetch_one(pool)
    .await?;
    ensure!(
        !engaged,
        "dere har allerede et aktivt oppdrag for {company_name}"
    );

    let id = Uuid::now_v7();
    let inserted = sqlx::query(
        "insert into client_invitation
            (id, firm_id, orgnr, company_name, email, role, message, invited_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(firm_id)
    .bind(orgnumber)
    .bind(company_name)
    .bind(&email)
    .bind(role)
    .bind(message)
    .bind(invited_by)
    .execute(pool)
    .await;
    if let Err(e) = &inserted
        && e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505")
    {
        bail!("{company_name} har allerede en åpen invitasjon fra dere — trekk den tilbake først");
    }
    inserted?;
    Ok(id)
}

/// The firm's invitations, newest first: open ones and what became of
/// the rest, so a declined one does not just vanish.
pub async fn list_for_firm(pool: &PgPool, firm_id: Uuid) -> Result<Vec<ClientInvitationRow>> {
    let rows = sqlx::query(
        "select i.id, i.orgnr, i.company_name, i.email, i.role, i.message, i.created_at,
                i.outcome, i.revoked_at is not null as revoked,
                coalesce(p.name, p.oidc_sub) as invited_by,
                (select max(u.created_at) from utsendelse u
                  where u.client_invitation_id = i.id) as last_sent
         from client_invitation i
         join person p on p.id = i.invited_by
         where i.firm_id = $1
         order by i.created_at desc
         limit 200",
    )
    .bind(firm_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let outcome: Option<String> = r.get("outcome");
            let status = match (outcome.as_deref(), r.get::<bool, _>("revoked")) {
                (Some("accepted"), _) => "accepted",
                (Some(_), _) => "declined",
                (None, true) => "revoked",
                (None, false) => "open",
            };
            ClientInvitationRow {
                id: r.get("id"),
                orgnumber: r.get("orgnr"),
                company_name: r.get("company_name"),
                email: r.get("email"),
                role: r.get("role"),
                message: r.get("message"),
                invited_by: r.get("invited_by"),
                created_at: r.get("created_at"),
                status,
                last_sent: r.get("last_sent"),
            }
        })
        .collect())
}

pub async fn revoke(pool: &PgPool, firm_id: Uuid, invitation_id: Uuid, by: Uuid) -> Result<()> {
    let n = sqlx::query(
        "update client_invitation set revoked_at = now(), revoked_by = $3
         where id = $2 and firm_id = $1 and decided_at is null and revoked_at is null",
    )
    .bind(firm_id)
    .bind(invitation_id)
    .bind(by)
    .execute(pool)
    .await?
    .rows_affected();
    ensure!(n == 1, "invitasjonen finnes ikke, eller er alt besvart");
    Ok(())
}

/// Open invitations addressed to this person's address.
pub async fn incoming(pool: &PgPool, person_id: Uuid) -> Result<Vec<IncomingClientInvitation>> {
    let Some(email) = person_email(pool, person_id).await? else {
        return Ok(Vec::new());
    };
    let rows = sqlx::query(
        "select i.id, f.name as firm_name, f.kind as firm_kind, i.orgnr, i.company_name,
                i.role, i.message, exists (select 1 from company c where c.orgnr = i.orgnr) as company_exists
         from client_invitation i
         join firm f on f.id = i.firm_id
         where i.email = $1 and i.decided_at is null and i.revoked_at is null
         order by i.created_at",
    )
    .bind(&email)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| IncomingClientInvitation {
            id: r.get("id"),
            firm_name: r.get("firm_name"),
            firm_kind: r.get("firm_kind"),
            orgnumber: r.get("orgnr"),
            company_name: r.get("company_name"),
            role: r.get("role"),
            message: r.get("message"),
            company_exists: r.get("company_exists"),
        })
        .collect())
}

pub async fn open_for(
    pool: &PgPool,
    invitation_id: Uuid,
    person_id: Uuid,
) -> Result<Option<OpenInvitation>> {
    let Some(email) = person_email(pool, person_id).await? else {
        return Ok(None);
    };
    let row = sqlx::query(
        "select firm_id, orgnr from client_invitation
         where id = $1 and email = $2 and decided_at is null and revoked_at is null",
    )
    .bind(invitation_id)
    .bind(&email)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| OpenInvitation {
        firm_id: r.get("firm_id"),
        orgnumber: r.get("orgnr"),
    }))
}

/// Marks the invitation accepted and opens the firm's oppdrag on
/// `company_id`, in one transaction. The caller has already made sure
/// the person is the company's admin — by onboarding it with them as
/// admin, or by checking an existing company's access.
pub async fn accept(
    pool: &PgPool,
    invitation_id: Uuid,
    person_id: Uuid,
    company_id: Uuid,
) -> Result<()> {
    let email = person_email(pool, person_id)
        .await?
        .context("invitasjonen finnes ikke, eller er alt besvart")?;
    let mut tx = pool.begin().await?;
    let row = sqlx::query(
        "update client_invitation i
         set decided_at = now(), decided_by = $3, outcome = 'accepted', company_id = $4
         from firm f, company c
         where i.id = $1 and i.email = $2 and i.decided_at is null and i.revoked_at is null
           and f.id = i.firm_id and c.id = $4 and c.orgnr = i.orgnr
         returning i.firm_id, f.kind, i.role",
    )
    .bind(invitation_id)
    .bind(&email)
    .bind(person_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("invitasjonen finnes ikke, eller er alt besvart")?;
    sqlx::query(
        "insert into engagement (id, firm_id, company_id, kind, role) values ($1, $2, $3, $4, $5)
         on conflict (firm_id, company_id, kind) where valid_to is null do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(row.get::<Uuid, _>("firm_id"))
    .bind(company_id)
    .bind(row.get::<String, _>("kind"))
    .bind(row.get::<String, _>("role"))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn decline(pool: &PgPool, invitation_id: Uuid, person_id: Uuid) -> Result<()> {
    let email = person_email(pool, person_id)
        .await?
        .context("invitasjonen finnes ikke, eller er alt besvart")?;
    let n = sqlx::query(
        "update client_invitation
         set decided_at = now(), decided_by = $3, outcome = 'declined'
         where id = $1 and email = $2 and decided_at is null and revoked_at is null",
    )
    .bind(invitation_id)
    .bind(&email)
    .bind(person_id)
    .execute(pool)
    .await?
    .rows_affected();
    ensure!(n == 1, "invitasjonen finnes ikke, eller er alt besvart");
    Ok(())
}

/// What the firm offers, as the recipient reads it: the invitation's
/// scope (#419), so a «bare lønn» client is not told the firm will keep
/// the books.
fn service_phrase(role: &str) -> &'static str {
    match role {
        "revisor" => "revidere regnskapet",
        "lonn" => "kjøre lønnen",
        "les" => "følge regnskapet med lesetilgang",
        _ => "føre regnskapet",
    }
}

pub async fn email_payload(
    pool: &PgPool,
    firm_id: Uuid,
    invitation_id: Uuid,
    portal_base: Option<&str>,
) -> Result<crate::EmailPayload> {
    let row = sqlx::query(
        "select i.email, i.company_name, i.orgnr, i.message, f.name as firm_name, i.role,
                coalesce(p.name, p.oidc_sub) as invited_by
         from client_invitation i
         join firm f on f.id = i.firm_id
         join person p on p.id = i.invited_by
         where i.id = $1 and i.firm_id = $2 and i.decided_at is null and i.revoked_at is null",
    )
    .bind(invitation_id)
    .bind(firm_id)
    .fetch_optional(pool)
    .await?
    .context("ingen åpen invitasjon med den id-en")?;

    let firm_name: String = row.get("firm_name");
    let company_name: String = row.get("company_name");
    let orgnumber: String = row.get("orgnr");
    let invited_by: String = row.get("invited_by");
    let message: Option<String> = row.get("message");
    let service = service_phrase(row.get::<String, _>("role").as_str());

    let mut text = format!(
        "Hei,\n\n{invited_by} i {firm_name} ønsker å {service} for \
         {company_name} (org.nr. {orgnumber}) i regnmed.\n\n"
    );
    if let Some(message) = message {
        text.push_str(&format!("Melding fra byrået:\n{message}\n\n"));
    }
    match portal_base {
        Some(base) => text.push_str(&format!(
            "Logg inn her for å godta eller avslå:\n{}\n\n",
            base.trim_end_matches('/')
        )),
        None => text.push_str("Logg inn i regnmed for å godta eller avslå.\n\n"),
    }
    text.push_str(
        "Ingenting skjer før du godtar. Godtar du, blir du administrator for \
         selskapet i regnmed, og byrået får et oppdrag du selv kan avslutte \
         når som helst. Bruk denne e-postadressen når du logger inn — \
         invitasjonen henger på adressen, ikke på denne meldingen.\n",
    );

    Ok(crate::EmailPayload {
        to: row.get("email"),
        subject: format!("{firm_name} vil {service} for {company_name} i regnmed"),
        text,
        reply_to: None,
        attachment: None,
        invoice_id: None,
        reminder_id: None,
        invitation_id: None,
    })
}

pub async fn log_dispatch(
    pool: &PgPool,
    id: Uuid,
    invitation_id: Uuid,
    to_email: &str,
    subject: &str,
    sent_by: &str,
) -> Result<()> {
    sqlx::query(
        "insert into utsendelse (id, client_invitation_id, to_email, subject, sent_by)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(invitation_id)
    .bind(to_email)
    .bind(subject)
    .bind(sent_by)
    .execute(pool)
    .await?;
    Ok(())
}
