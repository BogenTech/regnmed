//! Membership administration (#53, docs/auth.md).
//!
//! Who has access to a company, how they got it, and how it is taken
//! away again. Access granted through an **oppdrag** is not managed from
//! here — it follows the engagement (docs/marketplace.md), and an attempt
//! to change it must say so rather than look as though it worked.

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

/// The roles that can be assigned. `ansatt` is self-service (#54) and not
/// a step below `les` — it may write a few things of its own and read
/// almost nothing.
pub const ROLES: [&str; 5] = ["admin", "bokforing", "lonn", "les", "ansatt"];

fn require_assignable(role: &str) -> Result<()> {
    if role == "revisor" {
        // Not a typo to reject silently: 'revisor' is a real role in
        // the system, it just arrives from somewhere else.
        bail!(
            "«revisor» tildeles ikke her — den følger av et revisjonsoppdrag \
             (docs/marketplace.md)"
        );
    }
    // Custom roles (#60) pass through here; that the name actually
    // exists in the company is checked by the API layer, which knows the
    // company. A name that does not exist grants nothing anyway.
    Ok(())
}

/// E-mail normalised the way we compare it: trimmed, lower case.
///
/// The address is the key an invitation is redeemed on, so "Ola@Firma.no"
/// and "ola@firma.no" must be the same invitation. Normalisation happens
/// here, in one place, and what is stored is the normalised form.
pub fn normalize_email(raw: &str) -> String {
    raw.trim().to_lowercase()
}

#[derive(Debug, Clone)]
pub struct Member {
    pub person_id: Uuid,
    pub name: String,
    pub email: Option<String>,
    pub role: String,
    pub active: bool,
    /// "direkte", or the name of the byrå the oppdrag runs through.
    pub via: String,
    /// Access through an oppdrag cannot be changed here.
    pub kan_endres: bool,
}

/// Everyone with access, by whatever route.
///
/// Direct membership and oppdrag access are shown together, because that
/// is how the question is asked ("who can get in here?"), but they are
/// marked differently: someone who arrived through an oppdrag can only be
/// removed by ending the oppdrag.
pub async fn list_members(pool: &PgPool, company_id: Uuid) -> Result<Vec<Member>> {
    let rows = sqlx::query(
        "select p.id as person_id,
                coalesce(p.name, p.oidc_sub) as navn,
                p.email as epost,
                cm.role as rolle,
                cm.active as aktiv,
                'direkte' as via,
                true as kan_endres
         from company_member cm
         join person p on p.id = cm.person_id
         where cm.company_id = $1

         union all

         select p.id, coalesce(p.name, p.oidc_sub), p.email,
                e.role,
                true,
                f.name,
                false
         from firm_member fm
         join firm f on f.id = fm.firm_id
         join engagement e on e.firm_id = fm.firm_id
         join person p on p.id = fm.person_id
         where e.company_id = $1
           and fm.active
           and e.valid_from <= current_date
           and (e.valid_to is null or e.valid_to > current_date)

         order by 2",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Member {
            person_id: r.get("person_id"),
            name: r.get("navn"),
            email: r.get("epost"),
            role: r.get("rolle"),
            active: r.get("aktiv"),
            via: r.get("via"),
            kan_endres: r.get("kan_endres"),
        })
        .collect())
}

async fn log(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    person_id: Uuid,
    change: &str,
    from: Option<&str>,
    to: Option<&str>,
    performed_by: Option<Uuid>,
    source: &str,
) -> Result<()> {
    sqlx::query(
        "insert into company_member_change
             (id, company_id, person_id, endring, fra_rolle, til_rolle, utfort_av, kilde)
         values ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(Uuid::new_v4())
    .bind(company_id)
    .bind(person_id)
    .bind(change)
    .bind(from)
    .bind(to)
    .bind(performed_by)
    .bind(source)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Requires that the company still has at least one active admin.
///
/// Runs INSIDE the transaction, after the change, and locks the company's
/// member rows first. Without the lock two concurrent demotions could
/// both see "there is another admin" and leave the company with none —
/// and a company without an admin is not recoverable without DB access.
pub(crate) async fn require_remaining_admin(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<()> {
    let n: i64 = sqlx::query_scalar(
        "select count(*) from company_member
         where company_id = $1 and active and role = 'admin'",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    ensure!(
        n > 0,
        "selskapet ville stått uten administrator — gi noen andre admin-rollen først"
    );
    Ok(())
}

/// Locks the company's member rows for the rest of the transaction.
pub(crate) async fn lock_members(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<()> {
    sqlx::query("select 1 from company_member where company_id = $1 for update")
        .bind(company_id)
        .fetch_all(&mut **tx)
        .await?;
    Ok(())
}

/// Changes the role of a direct member.
pub async fn set_role(
    pool: &PgPool,
    company_id: Uuid,
    person_id: Uuid,
    new_role: &str,
    performed_by: Uuid,
) -> Result<()> {
    require_assignable(new_role)?;
    let mut tx = pool.begin().await?;
    lock_members(&mut tx, company_id).await?;

    let from: Option<String> = sqlx::query_scalar(
        "select role from company_member where company_id = $1 and person_id = $2 and active",
    )
    .bind(company_id)
    .bind(person_id)
    .fetch_optional(&mut *tx)
    .await?;
    let from = from.context(
        "personen er ikke et direkte medlem her — tilgang gjennom et oppdrag \
         endres ved å endre oppdraget",
    )?;
    if from == new_role {
        tx.commit().await?;
        return Ok(());
    }

    sqlx::query("update company_member set role = $3 where company_id = $1 and person_id = $2")
        .bind(company_id)
        .bind(person_id)
        .bind(new_role)
        .execute(&mut *tx)
        .await?;
    require_remaining_admin(&mut tx, company_id).await?;
    log(
        &mut tx,
        company_id,
        person_id,
        "rolle_endret",
        Some(&from),
        Some(new_role),
        Some(performed_by),
        "admin",
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Turns access off or back on. The membership is never deleted — it is
/// the history of who had access.
pub async fn set_active(
    pool: &PgPool,
    company_id: Uuid,
    person_id: Uuid,
    active: bool,
    performed_by: Uuid,
    // 'admin' for the company's own administration, 'plattform' when a
    // platform role does it (docs/auth.md §8) — the company's change log
    // must name the source truthfully.
    source: &str,
) -> Result<()> {
    if active && source == "plattform" {
        crate::platform::refuse_staff(pool, person_id, performed_by).await?;
    }
    let mut tx = pool.begin().await?;
    lock_members(&mut tx, company_id).await?;

    let rad = sqlx::query(
        "select role, active from company_member where company_id = $1 and person_id = $2",
    )
    .bind(company_id)
    .bind(person_id)
    .fetch_optional(&mut *tx)
    .await?
    .context(
        "personen er ikke et direkte medlem her — tilgang gjennom et oppdrag \
         fjernes ved å avslutte oppdraget",
    )?;
    let role: String = rad.get("role");
    if rad.get::<bool, _>("active") == active {
        tx.commit().await?;
        return Ok(());
    }

    sqlx::query("update company_member set active = $3 where company_id = $1 and person_id = $2")
        .bind(company_id)
        .bind(person_id)
        .bind(active)
        .execute(&mut *tx)
        .await?;
    require_remaining_admin(&mut tx, company_id).await?;
    log(
        &mut tx,
        company_id,
        person_id,
        if active { "reaktivert" } else { "deaktivert" },
        Some(&role),
        Some(&role),
        Some(performed_by),
        source,
    )
    .await?;
    if active && source == "plattform" {
        let target = crate::access_notice::Target::Company(company_id);
        crate::platform::notify_assignment(&mut tx, target, person_id, &role).await?;
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Invitation {
    pub id: Uuid,
    pub email: String,
    pub role: String,
    pub invited_by: String,
    pub created_at: DateTime<Utc>,
    /// When the invitation mail last went out (#66), or None if it never
    /// did — which is what an admin needs to know before resending.
    pub sist_sendt: Option<DateTime<Utc>>,
    /// The lønnsmottaker this invitation will link on redemption (0050).
    pub employee_id: Option<Uuid>,
}

/// Invites an e-mail address into the company.
///
/// Answers identically whether or not the address already has a user with
/// us — see migration 0037 for why. If it does, the invitation is
/// redeemed the next time that person loads the portal.
///
/// `employee_id` makes the invitation carry a lønnsmottaker (migration
/// 0050): redemption then links `employee.person_id` in the same
/// transaction as the membership. That is the foolproof direction — the
/// employee links themselves by logging in with their own address; the
/// admin never picks a person from a list.
pub async fn inviter(
    pool: &PgPool,
    company_id: Uuid,
    email: &str,
    role: &str,
    invited_by: Uuid,
    employee_id: Option<Uuid>,
) -> Result<Uuid> {
    require_assignable(role)?;
    let email = normalize_email(email);
    ensure!(
        email.contains('@') && !email.starts_with('@') && !email.ends_with('@'),
        "«{email}» ser ikke ut som en e-postadresse"
    );
    if let Some(eid) = employee_id {
        // The employee must be the company's own, unlinked, and not
        // already promised to another open invitation — two invitations
        // racing to link the same employee would make the outcome depend
        // on login order.
        let fri: Option<bool> = sqlx::query_scalar(
            "select person_id is null from employee where id = $1 and company_id = $2",
        )
        .bind(eid)
        .bind(company_id)
        .fetch_optional(pool)
        .await?;
        match fri {
            None => bail!("ukjent ansatt"),
            Some(false) => bail!("den ansatte er alt koblet til en portalbruker"),
            Some(true) => {}
        }
        let open: bool = sqlx::query_scalar(
            "select exists (select 1 from company_invitation
                            where employee_id = $1
                              and accepted_at is null and revoked_at is null)",
        )
        .bind(eid)
        .fetch_one(pool)
        .await?;
        ensure!(
            !open,
            "den ansatte har alt en åpen invitasjon — trekk den tilbake først"
        );
    }

    let id = Uuid::new_v4();
    let res = sqlx::query(
        "insert into company_invitation (id, company_id, epost, role, invited_by, employee_id)
         values ($1,$2,$3,$4,$5,$6)",
    )
    .bind(id)
    .bind(company_id)
    .bind(&email)
    .bind(role)
    .bind(invited_by)
    .bind(employee_id)
    .execute(pool)
    .await;
    if let Err(e) = res {
        if e.to_string().contains("company_invitation_open_uq") {
            bail!("{email} er allerede invitert til dette selskapet");
        }
        return Err(e.into());
    }
    Ok(id)
}

pub async fn list_invitations(pool: &PgPool, company_id: Uuid) -> Result<Vec<Invitation>> {
    let rows = sqlx::query(
        "select i.id, i.epost, i.role, i.created_at, i.employee_id,
                coalesce(p.name, p.oidc_sub) as invitert_av,
                (select max(u.created_at) from utsendelse u
                  where u.invitation_id = i.id) as sist_sendt
         from company_invitation i
         join person p on p.id = i.invited_by
         where i.company_id = $1 and i.accepted_at is null and i.revoked_at is null
         order by i.created_at desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Invitation {
            id: r.get("id"),
            email: r.get("epost"),
            role: r.get("role"),
            invited_by: r.get("invitert_av"),
            created_at: r.get("created_at"),
            sist_sendt: r.get("sist_sendt"),
            employee_id: r.get("employee_id"),
        })
        .collect())
}

pub async fn revoke_invitation(
    pool: &PgPool,
    company_id: Uuid,
    invitation_id: Uuid,
    by: Uuid,
) -> Result<()> {
    let n = sqlx::query(
        "update company_invitation set revoked_at = now(), revoked_by = $3
         where id = $2 and company_id = $1
           and accepted_at is null and revoked_at is null",
    )
    .bind(company_id)
    .bind(invitation_id)
    .bind(by)
    .execute(pool)
    .await?
    .rows_affected();
    ensure!(n == 1, "invitasjonen finnes ikke, eller er alt brukt");
    Ok(())
}

/// Redeems invitations addressed to this person's e-mail address.
///
/// Called from `/me`, i.e. when the portal starts a session. That is the
/// same pattern as oppdrag: the access becomes visible without a fresh
/// login, but it materialises when we actually know who is asking.
///
/// If the person already has a membership, the role is never silently
/// upgraded — the invitation is marked used, and the stronger of the two
/// roles is not automatically kept. We let the existing membership stand:
/// an admin who thinks otherwise can change the role explicitly, and that
/// is safer than an invitation being able to raise access unnoticed.
///
/// Returns the number of invitations redeemed.
pub async fn redeem_invitations(pool: &PgPool, person_id: Uuid) -> Result<usize> {
    let email: Option<String> = sqlx::query_scalar("select email from person where id = $1")
        .bind(person_id)
        .fetch_one(pool)
        .await?;
    let Some(email) = email.map(|e| normalize_email(&e)).filter(|e| !e.is_empty()) else {
        return Ok(0);
    };

    let mut tx = pool.begin().await?;
    let rader = sqlx::query(
        "select id, company_id, role, employee_id from company_invitation
         where epost = $1 and accepted_at is null and revoked_at is null
         for update",
    )
    .bind(&email)
    .fetch_all(&mut *tx)
    .await?;

    let mut count = 0;
    for rad in &rader {
        let company_id: Uuid = rad.get("company_id");
        let role: String = rad.get("role");
        let invitation_id: Uuid = rad.get("id");
        let employee_id: Option<Uuid> = rad.get("employee_id");

        let fantes: Option<String> = sqlx::query_scalar(
            "select role from company_member where company_id = $1 and person_id = $2",
        )
        .bind(company_id)
        .bind(person_id)
        .fetch_optional(&mut *tx)
        .await?;

        if fantes.is_none() {
            sqlx::query(
                "insert into company_member (company_id, person_id, role) values ($1,$2,$3)",
            )
            .bind(company_id)
            .bind(person_id)
            .bind(&role)
            .execute(&mut *tx)
            .await?;
            log(
                &mut tx,
                company_id,
                person_id,
                "lagt_til",
                None,
                Some(&role),
                None,
                "invitasjon",
            )
            .await?;
        }

        // The invitation carries a lønnsmottaker (0050): the redeeming
        // person IS the employee — link in the same transaction. The
        // guarded update makes the link best-effort, never blocking the
        // login: it applies only if the employee is still unlinked and
        // this person is not already another employee here. A skipped
        // link leaves the employee visibly unlinked on the ansatt card,
        // which is the honest outcome — silently failing /me would hide
        // an invitation mistake behind a broken login.
        if let Some(eid) = employee_id {
            let koblet = sqlx::query(
                "update employee set person_id = $3
                 where id = $1 and company_id = $2 and person_id is null
                   and not exists (select 1 from employee
                                   where company_id = $2 and person_id = $3)",
            )
            .bind(eid)
            .bind(company_id)
            .bind(person_id)
            .execute(&mut *tx)
            .await?;
            if koblet.rows_affected() == 1 {
                crate::payroll::log_link(
                    &mut tx,
                    company_id,
                    eid,
                    person_id,
                    "koblet",
                    "invitasjon",
                    None,
                )
                .await?;
            }
        }

        sqlx::query(
            "update company_invitation set accepted_at = now(), accepted_by = $2 where id = $1",
        )
        .bind(invitation_id)
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
        count += 1;
    }
    tx.commit().await?;
    Ok(count)
}

#[derive(Debug, Clone)]
pub struct Tilgangsendring {
    pub name: String,
    pub change: String,
    pub from_role: Option<String>,
    pub to_role: Option<String>,
    pub performed_by: Option<String>,
    pub source: String,
    /// Reference to the consent when `kilde = 'nodprosedyre'` (#57);
    /// otherwise normally empty.
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// The trail of who granted whom access — the question a revisor asks.
pub async fn tilgangshistorikk(pool: &PgPool, company_id: Uuid) -> Result<Vec<Tilgangsendring>> {
    let rows = sqlx::query(
        "select coalesce(p.name, p.oidc_sub) as navn,
                c.endring, c.fra_rolle, c.til_rolle, c.kilde, c.notat, c.created_at,
                coalesce(u.name, u.oidc_sub) as utfort_av
         from company_member_change c
         join person p on p.id = c.person_id
         left join person u on u.id = c.utfort_av
         where c.company_id = $1
         order by c.created_at desc
         limit 200",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Tilgangsendring {
            name: r.get("navn"),
            change: r.get("endring"),
            from_role: r.get("fra_rolle"),
            to_role: r.get("til_rolle"),
            performed_by: r.get("utfort_av"),
            source: r.get("kilde"),
            note: r.get("notat"),
            created_at: r.get("created_at"),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_email_is_normalised_before_comparison() {
        assert_eq!(normalize_email("  Ola@Firma.NO "), "ola@firma.no");
        assert_eq!(normalize_email("ola@firma.no"), "ola@firma.no");
    }
}
