-- SAF-T delivered to Skatteetaten in a control (#183, docs/saft/README.md
-- «Levering ved kontroll»).
--
-- `control_submission` is stored BEFORE the call (the 0076 rule): which
-- year, which control (the Dialogporten dialog), and the SHA-256 and size
-- of the exact bytes sent. The file itself is not kept: the ledger it was
-- rendered from is append-only, and the hash proves which rendering went.
-- `control_submission_event` then records the receipt or the failure.
--
-- Insert-only, like the ledger.

create table control_submission (
    id               uuid primary key,
    company_id       uuid not null references company (id),
    fiscal_year      integer not null check (fiscal_year between 2000 and 2100),
    dialog_id        uuid not null,
    filename         text not null check (filename <> ''),
    sha256           text not null check (sha256 ~ '^[0-9a-f]{64}$'),
    size_bytes       bigint not null check (size_bytes > 0),
    created_by       text not null check (created_by <> ''),
    created_at       timestamptz not null default now()
);
create index control_submission_company_idx
    on control_submission (company_id, created_at desc);

create table control_submission_event (
    id               uuid primary key,
    submission_id    uuid not null references control_submission (id),
    -- receipt: the Leveransebekreftelse. failed: no receipt; `detail.error`
    -- is what the person was told, the answer itself kept as evidence.
    kind             text not null check (kind in ('receipt', 'failed')),
    innsending_id    text,
    forsendelse_id   text,
    detail           jsonb,
    created_by       text not null check (created_by <> ''),
    created_at       timestamptz not null default now(),
    check (kind <> 'receipt' or (innsending_id is not null and forsendelse_id is not null)),
    check (kind = 'receipt' or detail is not null)
);
create unique index control_submission_one_outcome
    on control_submission_event (submission_id);

create trigger control_submission_append_only
    before update or delete on control_submission
    for each row execute function forbid_ledger_mutation();
create trigger control_submission_no_truncate
    before truncate on control_submission
    for each statement execute function forbid_ledger_mutation();
create trigger control_submission_event_append_only
    before update or delete on control_submission_event
    for each row execute function forbid_ledger_mutation();
create trigger control_submission_event_no_truncate
    before truncate on control_submission_event
    for each statement execute function forbid_ledger_mutation();

grant select, insert on control_submission to regnmed_app;
grant select, insert on control_submission_event to regnmed_app;
