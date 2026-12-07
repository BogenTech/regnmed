-- A firm brings its own clients (#419 F1, docs/marketplace.md).
--
-- Until now an oppdrag could only start on the COMPANY's side: the
-- company finds the firm in the directory and asks, the firm decides.
-- A regnskapsfører moving thirty clients to regnmed had to ask thirty
-- clients to register and send a request first.
--
-- The firm may now start it, but it may not finish it. A client
-- invitation names an orgnr and the client's e-mail address, and
-- NOTHING exists until the person behind that address logs in (the
-- IdP refuses login before the address is verified) and accepts:
-- then the company is onboarded with THEM as its admin, and the firm
-- gets an oppdrag in the same step. The firm never creates a company
-- it controls and never reaches a ledger nobody on the client's side
-- agreed to; the client's admin can end the oppdrag the same day.

create table client_invitation (
    id           uuid primary key,
    firm_id      uuid not null references firm (id),
    orgnr        text not null check (orgnr ~ '^[0-9]{9}$'),
    -- Enhetsregisteret's name when the invitation was sent: what the
    -- recipient is shown, never what the company is created with (that
    -- is read again from the register on acceptance).
    company_name text not null,
    -- Normalized (trimmed, lower case) by the application.
    email        text not null check (email <> ''),
    message      text,
    invited_by   uuid not null references person (id),
    created_at   timestamptz not null default now(),
    decided_at   timestamptz,
    decided_by   uuid references person (id),
    outcome      text check (outcome in ('accepted', 'declined')),
    company_id   uuid references company (id),
    revoked_at   timestamptz,
    revoked_by   uuid references person (id),
    check ((decided_at is null) = (outcome is null)),
    check (outcome is distinct from 'accepted' or company_id is not null),
    check (decided_at is null or revoked_at is null)
);

-- One open invitation per firm and client; decided and revoked ones
-- stay as history.
create unique index client_invitation_open_uq
    on client_invitation (firm_id, orgnr)
    where decided_at is null and revoked_at is null;

create index client_invitation_email_idx
    on client_invitation (email)
    where decided_at is null and revoked_at is null;

-- The invitation mail rides the same rail and log as every other
-- outbound mail; like a firm invitation it has no company yet.
alter table utsendelse
    add column client_invitation_id uuid references client_invitation (id);

alter table utsendelse drop constraint utsendelse_check;
alter table utsendelse add constraint utsendelse_check
    check (
        (company_id is not null
            and (invoice_id is not null
                or reminder_id is not null
                or invitation_id is not null
                or contractor_submission_id is not null
                or statement_employee_id is not null))
        or (company_id is null
            and (firm_invitation_id is not null or client_invitation_id is not null))
    );

create index utsendelse_client_invitation on utsendelse (client_invitation_id);

-- A sent invitation can only be decided or revoked, never rewritten.
grant select, insert on client_invitation to regnmed_app;
grant update (decided_at, decided_by, outcome, company_id, revoked_at, revoked_by)
    on client_invitation to regnmed_app;
