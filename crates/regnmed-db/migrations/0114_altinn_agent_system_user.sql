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

grant select, insert, update on altinn_agent_system_user to regnmed_app;
grant select, insert, delete on altinn_agent_client to regnmed_app;
