//! Tenancy and authorization resolution.
//!
//! The OIDC token proves identity; everything about *what a person may do*
//! is resolved here, from regnmed's own tables: direct company memberships
//! plus firm memberships routed through active engagements (oppdrag).

use anyhow::Result;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// One company a person may act for, and with what access.
#[derive(Debug, Clone)]
pub struct CompanyAccess {
    pub company_id: Uuid,
    pub orgnumber: String,
    pub name: String,
    /// Enhetsregisteret's code, e.g. `AS` or `ENK`; unknown until set.
    pub org_form: Option<String>,
    /// 'admin', 'bokforing' or 'les'.
    pub access: String,
    /// How the access is granted: 'direkte', the granting firm's name,
    /// 'integrasjon' (a grant) or 'agent' (a personal agent).
    pub via: String,
}

/// Just-in-time provisioning: called on every authenticated request, keyed
/// by the IdP's stable subject claim. Name/email are refreshed from the
/// token but never blanked.
pub async fn ensure_person(
    pool: &PgPool,
    oidc_sub: &str,
    name: Option<&str>,
    email: Option<&str>,
) -> Result<Uuid> {
    // Called on EVERY authenticated request. The common case — a known
    // person whose name and e-mail did not change — must be a plain read:
    // the upsert below writes (and waits for the synchronous standby) even
    // when nothing changes.
    if let Some(row) = sqlx::query("select id, name, email from person where oidc_sub = $1")
        .bind(oidc_sub)
        .fetch_optional(pool)
        .await?
    {
        let stored_name: Option<String> = row.get("name");
        let stored_email: Option<String> = row.get("email");
        let changes = |new: Option<&str>, old: &Option<String>| {
            new.is_some_and(|n| old.as_deref() != Some(n))
        };
        if !changes(name, &stored_name) && !changes(email, &stored_email) {
            return Ok(row.get("id"));
        }
    }
    let row = sqlx::query(
        "insert into person (id, oidc_sub, name, email) values ($1, $2, $3, $4)
         on conflict (oidc_sub) do update
             set name  = coalesce(excluded.name, person.name),
                 email = coalesce(excluded.email, person.email)
         returning id",
    )
    .bind(Uuid::now_v7())
    .bind(oidc_sub)
    .bind(name)
    .bind(email)
    .fetch_one(pool)
    .await?;
    Ok(row.get("id"))
}

pub async fn ensure_firm(pool: &PgPool, orgnumber: &str, name: &str, kind: &str) -> Result<Uuid> {
    sqlx::query(
        "insert into firm (id, orgnr, name, kind) values ($1, $2, $3, $4)
         on conflict (orgnr) do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(orgnumber)
    .bind(name)
    .bind(kind)
    .execute(pool)
    .await?;
    let row = sqlx::query("select id from firm where orgnr = $1")
        .bind(orgnumber)
        .fetch_one(pool)
        .await?;
    Ok(row.get("id"))
}

pub async fn ensure_firm_member(
    pool: &PgPool,
    firm_id: Uuid,
    person_id: Uuid,
    role: &str,
) -> Result<()> {
    sqlx::query(
        "insert into firm_member (firm_id, person_id, role) values ($1, $2, $3)
         on conflict (firm_id, person_id) do nothing",
    )
    .bind(firm_id)
    .bind(person_id)
    .bind(role)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn ensure_company_member(
    pool: &PgPool,
    company_id: Uuid,
    person_id: Uuid,
    role: &str,
) -> Result<()> {
    sqlx::query(
        "insert into company_member (company_id, person_id, role) values ($1, $2, $3)
         on conflict (company_id, person_id) do nothing",
    )
    .bind(company_id)
    .bind(person_id)
    .bind(role)
    .execute(pool)
    .await?;
    Ok(())
}

/// Opens an engagement unless one is already open for the same
/// firm/company/kind (enforced by the partial unique index).
pub async fn ensure_engagement(
    pool: &PgPool,
    firm_id: Uuid,
    company_id: Uuid,
    kind: &str,
) -> Result<()> {
    sqlx::query(
        "insert into engagement (id, firm_id, company_id, kind, role)
         values ($1, $2, $3, $4, case $4 when 'regnskap' then 'bokforing' else 'revisor' end)
         on conflict (firm_id, company_id, kind) where valid_to is null do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(firm_id)
    .bind(company_id)
    .bind(kind)
    .execute(pool)
    .await?;
    Ok(())
}

/// The person's access to one specific company ('admin', 'bokforing' or
/// 'les'), or `None` — resolved through the same paths as
/// [`company_access_for_person`]. The API's per-company guard.
pub async fn company_access(
    pool: &PgPool,
    person_id: Uuid,
    company_id: Uuid,
) -> Result<Option<String>> {
    let access = company_access_for_person(pool, person_id)
        .await?
        .into_iter()
        .filter(|a| a.company_id == company_id)
        // 'admin' > 'bokforing' > 'revisor' > 'les' > 'ansatt'.
        //
        // NOTE: this is a heuristic that only works while the roles form
        // a ladder, and `ansatt` does not — it can write things `les`
        // cannot. Use [`company_roles`] when the answer decides access;
        // this exists for display and for callers that genuinely want a
        // single name.
        .max_by_key(|a| access_rank(&a.access));
    Ok(access.map(|a| a.access))
}

/// Display rank of a role name: 'admin' > 'bokforing' > 'revisor' >
/// 'les' > anything else. A heuristic for showing ONE name — see the
/// note in [`company_access`]; access itself is decided by the union.
pub fn access_rank(access: &str) -> u8 {
    match access {
        "admin" => 4,
        "bokforing" => 3,
        "revisor" | "lonn" => 2,
        "les" => 1,
        _ => 0,
    }
}

/// [`company_access_for_person`] collapsed to one row per company, in the
/// same order, keeping the strongest route by [`access_rank`]. Someone who
/// is both a direct member and in the firm with the oppdrag would
/// otherwise see the company twice (`/me`).
pub fn one_per_company(rows: Vec<CompanyAccess>) -> Vec<CompanyAccess> {
    let mut out: Vec<CompanyAccess> = Vec::with_capacity(rows.len());
    for row in rows {
        match out.iter_mut().find(|a| a.company_id == row.company_id) {
            Some(a) if access_rank(&row.access) > access_rank(&a.access) => *a = row,
            Some(_) => {}
            None => out.push(row),
        }
    }
    out
}

/// **Every** role a person has in one company, one per route in.
///
/// The access guard unions the rettigheter from these rather than picking
/// the "strongest" role: since `ansatt` arrived (#54) the roles are no
/// longer a ladder, and someone who is an employee of the company AND
/// comes in through an oppdrag would lose the right to log their own
/// hours if we picked just one.
/// picked just one.
pub async fn company_roles(
    pool: &PgPool,
    person_id: Uuid,
    company_id: Uuid,
) -> Result<Vec<String>> {
    let mut roller: Vec<String> = company_access_for_person(pool, person_id)
        .await?
        .into_iter()
        .filter(|a| a.company_id == company_id)
        .map(|a| a.access)
        .collect();
    roller.sort();
    roller.dedup();
    Ok(roller)
}

/// Every company the person may act for: direct memberships, plus firm
/// memberships routed through engagements that are active today. An
/// engagement grants the role it carries (#419, migration 0124): for
/// 'regnskap' what the company agreed to — 'bokforing' unless it chose
/// less, e.g. 'lonn'; 'revisjon' always 'revisor' — read-only like 'les',
/// but with the payroll access the audit needs (#55). A person can appear once per access path — the caller (or UI)
/// decides how to merge.
///
/// **No route here crosses a company boundary.** All three are confined
/// to one company in the data model itself, and there is no wildcard.
/// The platform roles (docs/auth.md §8, `plattform.rs`) deliberately do
/// NOT flow through this resolver: they grant no company access, ever.
/// That is a decision, not an accident (#57), and it is pinned in tests:
/// an admin in one company is a complete stranger in another, and a
/// platform systemadmin is a complete stranger to every ledger.
///
/// A PERSONAL AGENT (migration 0155) reaches what the person it acts for
/// reaches, by whatever route, minus the companies that have turned personal
/// agents off. Its rows say `via = 'agent'`, which is what the machine
/// ceiling reads. Resolved here and never copied, so the agent loses a
/// company in the same moment its owner does.
pub async fn company_access_for_person(
    pool: &PgPool,
    person_id: Uuid,
) -> Result<Vec<CompanyAccess>> {
    let rows = sqlx::query(
        "with caller as (
             select coalesce(i.acts_for_person_id, $1) as person_id,
                    i.acts_for_person_id is not null as agent
             from (values (1)) one
             left join integration i on i.person_id = $1
         ), routes as (
         select c.id as company_id, c.orgnr, c.name, c.orgform, cm.role as access, 'direkte' as via
         from company_member cm
         join company c on c.id = cm.company_id
         where cm.person_id = (select person_id from caller) and cm.active

         union all

         select c.id as company_id, c.orgnr, c.name, c.orgform,
                e.role as access,
                f.name as via
         from firm_member fm
         join firm f on f.id = fm.firm_id
         join engagement e on e.firm_id = fm.firm_id
         join company c on c.id = e.company_id
         where fm.person_id = (select person_id from caller) and fm.active
           and e.valid_from <= current_date
           -- valid_to is the date the oppdrag ended (exclusive): ending an
           -- engagement revokes access immediately, on the same day.
           and (e.valid_to is null or e.valid_to > current_date)

         union all

         -- Maskin-tilgang (docs/integrations.md, #45): en integrasjon er
         -- en prinsipal som alle andre, og tilgangen er et grant med
         -- samme eksklusive valid_to — tilbakekalling virker straks.
         select c.id as company_id, c.orgnr, c.name, c.orgform, g.access, 'integrasjon' as via
         from integration i
         join integration_grant g on g.integration_id = i.id
         join company c on c.id = g.company_id
         where i.person_id = (select person_id from caller)
           and g.valid_from <= current_date
           and (g.valid_to is null or g.valid_to > current_date)
         )
         select r.company_id, r.orgnr, r.name, r.orgform, r.access,
                case when caller.agent then 'agent' else r.via end as via
         from routes r cross join caller
         where not caller.agent
            or coalesce((select p.allowed from personal_agent_policy p
                         where p.company_id = r.company_id
                         order by p.created_at desc, p.id desc limit 1), true)
         order by name, via",
    )
    .bind(person_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .iter()
        .map(|r| CompanyAccess {
            company_id: r.get("company_id"),
            orgnumber: r.get("orgnr"),
            name: r.get("name"),
            org_form: r.get("orgform"),
            access: r.get("access"),
            via: r.get("via"),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(company: u128, access: &str, via: &str) -> CompanyAccess {
        CompanyAccess {
            company_id: Uuid::from_u128(company),
            orgnumber: String::new(),
            name: String::new(),
            org_form: None,
            access: access.into(),
            via: via.into(),
        }
    }

    #[test]
    fn one_per_company_keeps_the_strongest_route_in_order() {
        let out = one_per_company(vec![
            row(1, "bokforing", "Demo Regnskap AS"),
            row(1, "admin", "direkte"),
            row(2, "les", "direkte"),
            row(1, "revisor", "Revisor AS"),
        ]);
        let got: Vec<_> = out
            .iter()
            .map(|a| (a.company_id.as_u128(), a.access.as_str(), a.via.as_str()))
            .collect();
        assert_eq!(got, vec![(1, "admin", "direkte"), (2, "les", "direkte")]);
    }
}
