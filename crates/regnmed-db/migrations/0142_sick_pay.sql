-- Inntektsmelding for sykepenger to Nav (docs/inntektsmelding.md, #184).
--
-- Health data (GDPR art. 9): the forespørsel carries the sick person's
-- fødselsnummer and sick-leave periods. Kept like payroll, insert-only and
-- never deleted (§4: the inntektsmelding documents the refund claim, so it
-- is accounting material, bokføringsloven § 13).
--
-- 1. `sick_pay_fetch` + `_outcome`: one row per call to
--    `POST /v1/forespoersler`, per underenhet, written BEFORE the call
--    (the trekkpålegg pattern, migration 0111).
-- 2. `sick_pay_request`: every forespørsel as Nav sent it -- a new row
--    whenever Nav's content differs from the newest stored version, never
--    an update. Not unique per status: a forespørsel can change periods
--    without changing status, or go back to an earlier status, and the
--    newest row must be what Nav says NOW. The employee is not stored: it
--    is derived from `nin` and `business_unit` when read, so an employee
--    registered later is found.
-- 3. `sick_pay_submission` + `_event`: what regnmed sent, written before
--    the call, and every answer Nav gave about it.
-- 4. `sick_pay_lookup` + `_outcome`: every other call to Nav -- the
--    income figures for a draft and the status of a submission -- written
--    BEFORE the call, so the terms §7.1 register cannot miss one.
-- 5. `sick_pay_access_log`: every read of the above (§6 «Hvorfor ingen
--    ny rettighet ennå»: each read is logged).

alter table company add column phone text
    check (phone is null or phone ~ '^(\+|00)?[0-9]{8,17}$');
grant update (phone) on company to regnmed_app;

create table sick_pay_fetch (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    business_unit text not null check (business_unit ~ '^[0-9]{9}$'),
    requested_by  text not null check (requested_by <> ''),
    created_at    timestamptz not null default now()
);
create index sick_pay_fetch_company_idx on sick_pay_fetch (company_id, created_at desc);

create table sick_pay_fetch_outcome (
    fetch_id    uuid primary key references sick_pay_fetch (id),
    ok          boolean not null,
    -- Success: how many forespørsler the list held.
    listed      integer,
    -- Failure: Nav's answer or the transport error. Never a forespørsel's
    -- content: the client never quotes a body it could not read.
    detail      text,
    created_at  timestamptz not null default now(),
    check (ok = (listed is not null)),
    check (ok or detail <> '')
);

create table sick_pay_request (
    id                uuid primary key,
    company_id        uuid not null references company (id),
    fetch_id          uuid not null references sick_pay_fetch (id),
    nav_reference_id  uuid not null,
    -- Nav's `loepenr`.
    serial            bigint not null,
    business_unit     text not null check (business_unit ~ '^[0-9]{9}$'),
    nin               text not null check (nin ~ '^[0-9]{11}$'),
    status            text not null check (status in ('AKTIV', 'BESVART', 'FORKASTET')),
    raw               jsonb not null,
    created_at        timestamptz not null default now()
);
create index sick_pay_request_ref_idx on sick_pay_request (company_id, nav_reference_id, created_at desc);

create table sick_pay_submission (
    id                uuid primary key,
    company_id        uuid not null references company (id),
    nav_reference_id  uuid not null,
    kind              text not null check (kind in ('Ny', 'Endring')),
    -- The InntektsmeldingRequest exactly as sent.
    request           jsonb not null,
    submitted_by      text not null check (submitted_by <> ''),
    person_id         uuid not null references person (id),
    created_at        timestamptz not null default now()
);
create index sick_pay_submission_ref_idx on sick_pay_submission (company_id, nav_reference_id, created_at desc);

create table sick_pay_submission_event (
    id             uuid primary key,
    submission_id  uuid not null references sick_pay_submission (id),
    -- `MOTTATT`, `GODKJENT`, `FEILET` from Nav; `ikke_sendt` when Nav
    -- answered with a refusal, or the call never left; `ukjent` when the
    -- call left but no readable answer came back, so Nav may have it.
    status         text not null
        check (status in ('MOTTATT', 'GODKJENT', 'FEILET', 'ikke_sendt', 'ukjent')),
    -- Nav's `innsendingId`, from the receipt.
    nav_submission_id text,
    -- Nav's `valideringsfeil` code, or the transport error.
    error_code     text,
    detail         text,
    created_at     timestamptz not null default now(),
    check (status not in ('ikke_sendt', 'ukjent') or detail <> '')
);
create index sick_pay_submission_event_idx on sick_pay_submission_event (submission_id, created_at desc);

create table sick_pay_lookup (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    what          text not null check (what in ('inntekt', 'status')),
    -- The navReferanseId (inntekt) or regnmed's submission id (status).
    reference     uuid not null,
    requested_by  text not null check (requested_by <> ''),
    created_at    timestamptz not null default now()
);
create index sick_pay_lookup_company_idx on sick_pay_lookup (company_id, created_at desc);

create table sick_pay_lookup_outcome (
    lookup_id   uuid primary key references sick_pay_lookup (id),
    ok          boolean not null,
    created_at  timestamptz not null default now()
);

create table sick_pay_access_log (
    id          uuid primary key,
    company_id  uuid not null references company (id),
    person_id   uuid not null references person (id),
    -- What was read: 'liste', 'utkast', or a navReferanseId.
    what        text not null check (what <> ''),
    created_at  timestamptz not null default now()
);
create index sick_pay_access_log_company_idx on sick_pay_access_log (company_id, created_at desc);

create trigger sick_pay_fetch_append_only
    before update or delete on sick_pay_fetch
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_fetch_no_truncate
    before truncate on sick_pay_fetch
    for each statement execute function forbid_ledger_mutation();
create trigger sick_pay_fetch_outcome_append_only
    before update or delete on sick_pay_fetch_outcome
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_fetch_outcome_no_truncate
    before truncate on sick_pay_fetch_outcome
    for each statement execute function forbid_ledger_mutation();
create trigger sick_pay_request_append_only
    before update or delete on sick_pay_request
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_request_no_truncate
    before truncate on sick_pay_request
    for each statement execute function forbid_ledger_mutation();
create trigger sick_pay_submission_append_only
    before update or delete on sick_pay_submission
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_submission_no_truncate
    before truncate on sick_pay_submission
    for each statement execute function forbid_ledger_mutation();
create trigger sick_pay_submission_event_append_only
    before update or delete on sick_pay_submission_event
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_submission_event_no_truncate
    before truncate on sick_pay_submission_event
    for each statement execute function forbid_ledger_mutation();
create trigger sick_pay_lookup_append_only
    before update or delete on sick_pay_lookup
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_lookup_no_truncate
    before truncate on sick_pay_lookup
    for each statement execute function forbid_ledger_mutation();
create trigger sick_pay_lookup_outcome_append_only
    before update or delete on sick_pay_lookup_outcome
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_lookup_outcome_no_truncate
    before truncate on sick_pay_lookup_outcome
    for each statement execute function forbid_ledger_mutation();
create trigger sick_pay_access_log_append_only
    before update or delete on sick_pay_access_log
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_access_log_no_truncate
    before truncate on sick_pay_access_log
    for each statement execute function forbid_ledger_mutation();
grant select, insert on sick_pay_fetch, sick_pay_fetch_outcome, sick_pay_request,
    sick_pay_submission, sick_pay_submission_event, sick_pay_lookup,
    sick_pay_lookup_outcome, sick_pay_access_log
    to regnmed_app;

-- The daily fetch is a scheduled background job (docs/jobs.md).
alter table job drop constraint job_kind_check;
alter table job add constraint job_kind_check check (kind in (
    'saft_import', 'audit_report', 'bank_sync',
    'peppol_lookup', 'invoice_dispatch', 'peppol_sender_setup',
    'vat_filing_submit', 'garnishment_fetch', 'annual_accounts_submit',
    'peppol_receiver_setup', 'deadline_fetch', 'tax_return_submit',
    'reminder_run', 'sick_pay_fetch'));
