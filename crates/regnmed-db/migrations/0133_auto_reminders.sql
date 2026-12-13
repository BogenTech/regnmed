-- Automatic payment follow-up, opt-in per company (docs/purring.md, #68).
--
-- Sending is otherwise always a human's click. This is the one exception,
-- so it is off until an admin turns it on, and what it may do is written
-- down here, not assumed:
--
-- reminder_policy: append-only, the newest row governs (the
--   attestation_policy pattern), so it is always possible to see who let
--   the machine do what, and when. Days count from the due date; NULL means
--   the step is not used. An inkassovarsel is never sent by the machine:
--   its days only decide when it is put up for a human.
--
-- reminder_pause: one invoice taken out of the automation, with a reason
--   (a disputed claim must not be given a fee). Append-only, newest governs.
--
-- What ran is the job rows, what was sent is invoice_reminder + utsendelse.
-- What waits for a human is computed, never stored.

create table reminder_policy (
    id                     uuid primary key,
    company_id             uuid not null references company (id),
    active                 boolean not null,
    reminder_days          int check (reminder_days between 1 and 365),
    -- Inkassoforskriften § 1-2: no fee earlier than 14 days after the due date.
    demand_days            int check (demand_days between 14 and 365),
    collection_notice_days int check (collection_notice_days between 14 and 365),
    -- An invoice with more than this outstanding waits for a human.
    max_amount_ore         bigint not null check (max_amount_ore > 0),
    created_by             text not null check (created_by <> ''),
    created_at             timestamptz not null default now(),
    check (reminder_days is not null or demand_days is not null)
);
create index reminder_policy_company_idx on reminder_policy (company_id, created_at desc);

create table reminder_pause (
    id         uuid primary key,
    invoice_id uuid not null references invoice (id),
    paused     boolean not null,
    note       text,
    created_by text not null check (created_by <> ''),
    created_at timestamptz not null default now(),
    check (not paused or coalesce(note, '') <> '')
);
create index reminder_pause_invoice_idx on reminder_pause (invoice_id, created_at desc);

create trigger reminder_policy_append_only
    before update or delete on reminder_policy
    for each row execute function forbid_ledger_mutation();
create trigger reminder_policy_no_truncate
    before truncate on reminder_policy
    for each statement execute function forbid_ledger_mutation();
create trigger reminder_pause_append_only
    before update or delete on reminder_pause
    for each row execute function forbid_ledger_mutation();
create trigger reminder_pause_no_truncate
    before truncate on reminder_pause
    for each statement execute function forbid_ledger_mutation();
grant select, insert on reminder_policy, reminder_pause to regnmed_app;

-- The policy an automatic reminder was sent under; NULL = a human's.
alter table invoice_reminder add column policy_id uuid references reminder_policy (id);

alter table job drop constraint job_kind_check;
alter table job add constraint job_kind_check check (kind in (
    'saft_import', 'audit_report', 'bank_sync',
    'peppol_lookup', 'invoice_dispatch', 'peppol_sender_setup',
    'vat_filing_submit', 'garnishment_fetch', 'annual_accounts_submit',
    'peppol_receiver_setup', 'deadline_fetch', 'tax_return_submit',
    'reminder_run'));
