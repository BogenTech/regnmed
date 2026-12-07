-- An oppdrag says what it covers (#419, docs/marketplace.md).
--
-- Until now the kind decided everything: 'regnskap' gave the firm
-- 'bokforing', 'revisjon' gave 'revisor'. A client who only wants
-- payroll done had no way to say so. The engagement now carries a ROLE
-- NAME, the same vocabulary a member and an integration grant use (a
-- built-in role or one of the company's own), and the access resolver
-- reads it instead of deriving it from the kind.
--
-- The kind still decides the bounds:
--   * 'revisjon' is always 'revisor' — an audit's access is fixed by
--     what an audit is, and 'revisor' comes from nowhere else;
--   * a 'regnskap' oppdrag never carries 'admin' or 'ansatt': a firm
--     outside the company does not govern who gets in, and self-service
--     for one employee is not an oppdrag. A company's own role is fine:
--     the access lookup strips every right that cannot be delegated.
--
-- The role is set when the engagement opens and never changed in
-- place (the app role still may only update valid_to). Changing what an
-- oppdrag covers ends it and opens a new one, so the history shows who
-- had which access when.

alter table engagement add column role text;
update engagement set role = case kind when 'regnskap' then 'bokforing' else 'revisor' end;
alter table engagement
    alter column role set not null,
    add constraint engagement_role_kind check ((kind = 'revisjon') = (role = 'revisor')),
    add constraint engagement_role_not_governing check (role not in ('admin', 'ansatt', 'ukjent'));

-- What the company asked for; accepting opens the engagement with it.
alter table engagement_request add column role text;
update engagement_request set role = case kind when 'regnskap' then 'bokforing' else 'revisor' end;
alter table engagement_request
    alter column role set not null,
    add constraint engagement_request_role_kind check ((kind = 'revisjon') = (role = 'revisor')),
    add constraint engagement_request_role_not_governing
        check (role not in ('admin', 'ansatt', 'ukjent'));

-- What the firm proposes when it invites a client. The firm cannot see
-- the client's own roles, so only built-in ones; the client sees the
-- scope before accepting.
alter table client_invitation add column role text;
update client_invitation i
    set role = case f.kind when 'regnskap' then 'bokforing' else 'revisor' end
    from firm f where f.id = i.firm_id;
alter table client_invitation
    alter column role set not null,
    add constraint client_invitation_role_check
        check (role in ('bokforing', 'lonn', 'les', 'revisor'));

-- 'lonn' is a new BUILT-IN role, so a company may no longer name its
-- own role that (none in prod did, checked 2026-12-07).
alter table company_role drop constraint company_role_navn_ikke_innebygd;
alter table company_role add constraint company_role_navn_ikke_innebygd
    check (navn <> all (array['admin', 'bokforing', 'les', 'ansatt', 'revisor', 'lonn', 'ukjent']));
