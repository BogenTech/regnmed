-- A firm's staff can be limited to chosen clients (docs/marketplace.md
-- «Firm membership»). Until now every active member reached every client.
-- NULL = all the firm's clients, also those it gets later. A list = only
-- those, so a new client is not reached until an admin adds it. An admin
-- of the firm always reaches all of them.
alter table firm_member     add column client_ids uuid[];
alter table firm_invitation add column client_ids uuid[];
grant update (client_ids) on firm_member to regnmed_app;

-- Who could reach which clients, and since when, is part of the trail.
-- NULL in these two means «all» on a klienter_endret row, and nothing on
-- the others.
alter table firm_member_change
    add column from_client_ids uuid[],
    add column to_client_ids   uuid[],
    drop constraint firm_member_change_endring_check,
    add constraint firm_member_change_endring_check
        check (endring in ('lagt_til', 'rolle_endret', 'deaktivert', 'reaktivert',
                           'klienter_endret'));

-- THE rule for which engagements a firm member is part of, ended and
-- not-yet-started ones included. For lists and history, never for access.
create view firm_member_engagement as
select fm.person_id, fm.firm_id, fm.role as firm_role,
       e.id as engagement_id, e.company_id, e.role, e.valid_from, e.valid_to
from firm_member fm
join engagement e on e.firm_id = fm.firm_id
where fm.active
  and (fm.role = 'admin' or fm.client_ids is null or e.company_id = any (fm.client_ids));

-- The same, in force today: what gives ACCESS. valid_to is exclusive, so
-- an ended engagement stops working the same day.
create view firm_client_access as
select person_id, firm_id, firm_role, engagement_id, company_id, role
from firm_member_engagement
where valid_from <= current_date and (valid_to is null or valid_to > current_date);

grant select on firm_member_engagement, firm_client_access to regnmed_app;
