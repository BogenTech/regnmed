-- An accounting firm's client system user in Altinn (docs/gov.md,
-- «Klient-systembruker»): the firm approves regnmed once, with one access
-- package, and delegates its clients to it in Altinn. Like
-- altinn_system_user, these rows only mirror Altinn; regnmed's own
-- engagements still decide who may act for a client.
create table altinn_agent_system_user (
    firm_id            uuid primary key references firm (id),
    altinn_request_id  text unique check (altinn_request_id <> ''),
    access_package     text not null check (access_package in (
        'regnskapsforer-med-signeringsrettighet',
        'regnskapsforer-uten-signeringsrettighet',
        'regnskapsforer-lonn')),
    status             text not null check (status <> ''),
    confirm_url        text,
    requested_by       text not null check (requested_by <> ''),
    -- When Altinn was last asked which clients are delegated; null = never.
    clients_checked_at timestamptz,
    created_at         timestamptz not null default now(),
    updated_at         timestamptz not null default now()
);

-- The clients Altinn listed at clients_checked_at. Replaced as a whole on
-- every check, so a client the firm removed in Altinn disappears here too:
-- this is a cache of Altinn's answer, not history.
create table altinn_agent_client (
    firm_id   uuid not null references altinn_agent_system_user (firm_id),
    orgnumber text not null check (orgnumber ~ '^[0-9]{9}$'),
    primary key (firm_id, orgnumber)
);

-- Which system user each call to Altinn went through, and for whom: the
-- filing records themselves cannot say whether it was the company's own or
-- an accounting firm's. One row per resolution, written before the call.
create table altinn_call_route (
    id          uuid primary key default gen_random_uuid(),
    company_id  uuid not null references company (id),
    -- What the call was for, and that record's id: 'amelding',
    -- 'shareholder_return', 'contractor_report', 'tax_card', 'garnishment_fetch'.
    subject     text not null check (subject <> ''),
    subject_id  uuid not null,
    -- The firm whose client system user was used; null = the company's own.
    firm_orgnr  text check (firm_orgnr ~ '^[0-9]{9}$'),
    acting      text not null check (acting in ('person', 'follow_up', 'unattended')),
    person_id   uuid references person (id),
    created_at  timestamptz not null default now(),
    check ((acting = 'person') = (person_id is not null))
);
create index altinn_call_route_subject_idx on altinn_call_route (subject, subject_id);
create trigger altinn_call_route_append_only
    before update or delete on altinn_call_route
    for each row execute function forbid_ledger_mutation();
create trigger altinn_call_route_no_truncate
    before truncate on altinn_call_route
    for each statement execute function forbid_ledger_mutation();

grant select, insert, update on altinn_agent_system_user to regnmed_app;
grant select, insert on altinn_call_route to regnmed_app;
grant select, insert, delete on altinn_agent_client to regnmed_app;
