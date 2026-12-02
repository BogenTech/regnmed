-- Frister fetched from Skatteetaten (docs/frister.md).
--
-- The garnishment_fetch pattern (0111), both tables insert-only:
--
-- 1. `deadline_fetch`: one row per fetch, written BEFORE the calls, so the
--    terms' §7.1 register shows every request, also one that fails.
-- 2. `deadline_fetch_outcome`: what came back. On success both answers,
--    verbatim -- `kommende` and `forfalte` -- read when shown, so a better
--    reading applies to old answers too. A failure keeps Skatteetaten's
--    words in `detail`, and any answer that could not be read as evidence.
--
-- A deadline carries no personal data: the answers name the company only.

create table deadline_fetch (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    requested_by  text not null check (requested_by <> ''),
    created_at    timestamptz not null default now()
);
create index deadline_fetch_company_idx on deadline_fetch (company_id, created_at desc);

create table deadline_fetch_outcome (
    fetch_id    uuid primary key references deadline_fetch (id),
    ok          boolean not null,
    upcoming    jsonb,
    overdue     jsonb,
    detail      text,
    created_at  timestamptz not null default now(),
    check (not ok or (upcoming is not null and overdue is not null)),
    check (ok or detail <> '')
);

create trigger deadline_fetch_append_only
    before update or delete on deadline_fetch
    for each row execute function forbid_ledger_mutation();
create trigger deadline_fetch_no_truncate
    before truncate on deadline_fetch
    for each statement execute function forbid_ledger_mutation();
create trigger deadline_fetch_outcome_append_only
    before update or delete on deadline_fetch_outcome
    for each row execute function forbid_ledger_mutation();
create trigger deadline_fetch_outcome_no_truncate
    before truncate on deadline_fetch_outcome
    for each statement execute function forbid_ledger_mutation();
grant select, insert on deadline_fetch, deadline_fetch_outcome to regnmed_app;

-- The daily fetch is a scheduled background job (docs/jobs.md).
alter table job drop constraint job_kind_check;
alter table job add constraint job_kind_check check (kind in (
    'saft_import', 'audit_report', 'bank_sync',
    'peppol_lookup', 'invoice_dispatch', 'peppol_sender_setup',
    'vat_filing_submit', 'garnishment_fetch', 'annual_accounts_submit',
    'peppol_receiver_setup', 'deadline_fetch'));
