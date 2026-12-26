-- Support access (docs/auth.md §8): how BogenTech's own staff can reach ONE
-- company's accounts, for at most 24 hours, with a written reason.
--
-- It is not a membership: company_member, engagement and
-- company_access_for_person know nothing about it. State is computed from
-- insert-only rows, never stored, so there is nothing to switch back on.
create table support_access (
    id          uuid primary key,
    company_id  uuid not null references company (id),
    person_id   uuid not null references person (id),
    reason      text not null check (btrim(reason) <> ''),
    created_at  timestamptz not null default now(),
    expires_at  timestamptz not null,
    check (expires_at > created_at and expires_at <= created_at + interval '24 hours')
);
create index support_access_company_idx on support_access (company_id, created_at desc);
create index support_access_person_idx on support_access (person_id, expires_at desc);

-- What happened to it: changes or payroll turned on (with who at the
-- customer asked, and when), or ended early by either side.
create table support_access_event (
    support_access_id  uuid not null references support_access (id),
    kind               text not null check (kind in ('changes', 'payroll', 'ended')),
    person_id          uuid not null references person (id),
    customer_contact   text check (btrim(customer_contact) <> ''),
    customer_asked_at  timestamptz,
    created_at         timestamptz not null default now(),
    primary key (support_access_id, kind),
    check ((kind = 'ended') = (customer_contact is null)),
    check ((kind = 'ended') = (customer_asked_at is null))
);

-- Every request made with it. Written before the request is handled.
create table support_access_log (
    id                 uuid primary key,
    support_access_id  uuid not null references support_access (id),
    method             text not null check (method <> ''),
    path               text not null check (path <> ''),
    created_at         timestamptz not null default now()
);
create index support_access_log_idx on support_access_log (support_access_id, created_at desc);

-- E-mail to the customer when the platform gives anyone access. Written in
-- the same transaction as the access, sent afterwards and retried until it
-- is; last_error is what the console shows while it is not.
create table access_notice (
    id               uuid primary key,
    company_id       uuid references company (id),
    firm_id          uuid references firm (id),
    -- Who got the access: never told in place of the ones already there.
    about_person_id  uuid not null references person (id),
    subject          text not null check (subject <> ''),
    body             text not null check (body <> ''),
    created_at       timestamptz not null default now(),
    recipients       text[],
    sent_at          timestamptz,
    last_attempt_at  timestamptz,
    last_error       text,
    check ((company_id is null) <> (firm_id is null))
);
create index access_notice_pending_idx on access_notice (last_attempt_at nulls first)
    where sent_at is null;
create index access_notice_company_idx on access_notice (company_id);

create trigger support_access_append_only
    before update or delete on support_access
    for each row execute function forbid_ledger_mutation();
create trigger support_access_no_truncate
    before truncate on support_access
    for each statement execute function forbid_ledger_mutation();
create trigger support_access_event_append_only
    before update or delete on support_access_event
    for each row execute function forbid_ledger_mutation();
create trigger support_access_event_no_truncate
    before truncate on support_access_event
    for each statement execute function forbid_ledger_mutation();
create trigger support_access_log_append_only
    before update or delete on support_access_log
    for each row execute function forbid_ledger_mutation();
create trigger support_access_log_no_truncate
    before truncate on support_access_log
    for each statement execute function forbid_ledger_mutation();
create trigger access_notice_no_delete
    before delete on access_notice
    for each row execute function forbid_ledger_mutation();
create trigger access_notice_no_truncate
    before truncate on access_notice
    for each statement execute function forbid_ledger_mutation();

grant select, insert on support_access, support_access_event, support_access_log, access_notice
    to regnmed_app;
grant update (recipients, sent_at, last_attempt_at, last_error) on access_notice to regnmed_app;
