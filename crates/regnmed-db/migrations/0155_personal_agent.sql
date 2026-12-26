-- Personal agents (docs/agent.md «Koble til agenten din»): a program such as
-- Claude or ChatGPT that a person has signed in to regnmed through /mcp.
--
-- The agent is a principal of its own, like every integration, so the audit
-- trail names it and the machine ceiling applies. It holds no grant. It
-- reaches exactly what the person it acts for reaches, resolved on every
-- call, so ending the person's access ends the agent's at the same moment.
--
-- One row per (person, client): the same program used by two people is two
-- agents.
alter table integration add column acts_for_person_id uuid references person (id);
alter table integration add column oauth_client_id text check (oauth_client_id <> '');
alter table integration add constraint integration_personal_agent_check
    check ((acts_for_person_id is null) = (oauth_client_id is null));
create unique index integration_personal_agent
    on integration (acts_for_person_id, oauth_client_id);

-- An agent never changes hands.
create function integration_personal_agent_guard() returns trigger
language plpgsql as $$
begin
    if new.acts_for_person_id is distinct from old.acts_for_person_id
       or new.oauth_client_id is distinct from old.oauth_client_id then
        raise exception 'hvem en agent handler for, kan ikke endres';
    end if;
    return new;
end;
$$;
create trigger integration_personal_agent_guard
    before update on integration
    for each row execute function integration_personal_agent_guard();

-- And it never holds a grant: its access is the person's, with one switch.
create function integration_grant_personal_agent_guard() returns trigger
language plpgsql as $$
begin
    if exists (select 1 from integration i
               where i.id = new.integration_id and i.acts_for_person_id is not null) then
        raise exception 'en personlig agent får ikke egen tilgang — den har tilgangen til personen den handler for';
    end if;
    return new;
end;
$$;
create trigger integration_grant_personal_agent_guard
    before insert on integration_grant
    for each row execute function integration_grant_personal_agent_guard();

-- The company's own switch. Append-only like attestation_policy: the newest
-- row governs, no row means allowed, and the history says who turned it off.
create table personal_agent_policy (
    id         uuid primary key,
    company_id uuid not null references company (id),
    allowed    boolean not null,
    created_by text not null check (created_by <> ''),
    created_at timestamptz not null default now()
);
create index personal_agent_policy_company_idx
    on personal_agent_policy (company_id, created_at desc, id desc);
create trigger personal_agent_policy_append_only
    before update or delete on personal_agent_policy
    for each row execute function forbid_ledger_mutation();
create trigger personal_agent_policy_no_truncate
    before truncate on personal_agent_policy
    for each statement execute function forbid_ledger_mutation();
grant select, insert on personal_agent_policy to regnmed_app;
