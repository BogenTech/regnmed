-- Receiving EHF over Peppol into the bilagsinnboks (docs/efaktura.md §3.8).
--
-- Registering a company as a receiver obliges its suppliers to send EHF
-- there from that day, so it is an explicit, logged, reversible decision.
-- The decision is ours; whether the access point has PUBLISHED it is the
-- provider's answer, kept apart on the sender row.

-- What the provider last confirmed. Only a worker writes it.
alter table peppol_sender add column is_receiver boolean not null default false;
grant update (is_receiver) on peppol_sender to regnmed_app;

-- Every decision, newest wins. Insert-only: who turned receiving on or
-- off, and when, is part of the company's history.
create table peppol_receiver_change (
    id          uuid primary key,
    company_id  uuid not null references company (id),
    receive     boolean not null,
    changed_by  text not null check (changed_by <> ''),
    person_id   uuid references person (id),
    created_at  timestamptz not null default now()
);
create index peppol_receiver_change_company_idx
    on peppol_receiver_change (company_id, created_at desc);

create trigger peppol_receiver_change_append_only
    before update or delete on peppol_receiver_change
    for each row execute function forbid_ledger_mutation();
create trigger peppol_receiver_change_no_truncate
    before truncate on peppol_receiver_change
    for each statement execute function forbid_ledger_mutation();

-- One row per document the access point delivered, keyed on ITS id, so a
-- webhook replay or the inbox poll finding it again is a no-op. The
-- original XML is the inbox document's content (bokføringsforskriften
-- § 13: kept in its original format). The same bytes under a second
-- provider id point at the same inbox document.
create table peppol_received (
    provider_document_id text primary key check (provider_document_id <> ''),
    company_id           uuid not null references company (id),
    inbox_document_id    uuid not null references inbox_document (id),
    sender_id            text,
    -- Set when the document is not a readable EHF invoice or credit note
    -- for this company. It lands anyway, visibly: never silently dropped.
    warning              text,
    received_at          timestamptz not null default now()
);
create index peppol_received_inbox_idx on peppol_received (inbox_document_id);

create trigger peppol_received_append_only
    before update or delete on peppol_received
    for each row execute function forbid_ledger_mutation();
create trigger peppol_received_no_truncate
    before truncate on peppol_received
    for each statement execute function forbid_ledger_mutation();

grant select, insert on peppol_receiver_change, peppol_received to regnmed_app;

alter table job drop constraint job_kind_check;
alter table job add constraint job_kind_check check (kind in (
    'saft_import', 'audit_report', 'bank_sync',
    'peppol_lookup', 'invoice_dispatch', 'peppol_sender_setup',
    'vat_filing_submit', 'garnishment_fetch', 'annual_accounts_submit',
    'peppol_receiver_setup'));
