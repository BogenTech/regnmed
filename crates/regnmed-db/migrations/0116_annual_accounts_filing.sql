-- The årsregnskap filed by a person through ID-porten (docs/aarsregnskap.md).
--
-- The same rule as the mva-melding (0102): what is sent is stored before it
-- is sent, nothing here ever changes, and status is computed from the
-- insert-only events. The ID-porten identity binding is 0102's, shared.
create table annual_accounts_filing (
    id                  uuid primary key,
    company_id          uuid not null references company (id),
    year                int  not null,
    -- Gjennomsnittlig antall årsverk, the note the underskjema carries:
    -- kept so the worker can rebuild the form from the ledger and compare.
    employees_fte       text not null check (employees_fte <> ''),
    requested_by_person uuid not null references person (id),
    requested_by        text not null check (requested_by <> ''),
    created_at          timestamptz not null default now()
);
create index annual_accounts_filing_year
    on annual_accounts_filing (company_id, year, created_at desc);

-- Every file of a filing with its SHA-256: what was sent, stored with the
-- filing before anything is sent, and what Altinn handed back once it was
-- signed. The database computes the hash check, so a row cannot carry a
-- hash of other bytes. Altinn's signature document is NOT kept: it names
-- the signer by national ID. Its hash goes on the `signert` event.
create table annual_accounts_filing_file (
    filing_id    uuid not null references annual_accounts_filing (id),
    name         text not null check (name in (
        'hovedskjema', 'underskjema', 'noter', 'revisjonsberetning',
        'skjema_pdf', 'kvittering')),
    sent         boolean not null,
    content_type text not null check (content_type <> ''),
    content      bytea not null check (octet_length(content) > 0),
    sha256       bytea not null check (sha256 = sha256(content)),
    created_at   timestamptz not null default now(),
    primary key (filing_id, name),
    check (sent = (name in ('hovedskjema', 'underskjema', 'noter', 'revisjonsberetning')))
);

create table annual_accounts_filing_event (
    id         uuid primary key,
    filing_id  uuid not null references annual_accounts_filing (id),
    kind       text not null check (kind in (
        'opprettet', 'godkjent', 'oppretter_instans', 'instans_opprettet',
        'signerer', 'signering_avvist', 'signering_godtatt', 'signert', 'avvik',
        'uavklart', 'feilet', 'ma_godkjennes', 'avbrutt', 'lukket_etter_kontroll')),
    detail     jsonb not null default '{}',
    created_at timestamptz not null default now(),
    -- A person's close always says what they found in Altinn.
    check (kind <> 'lukket_etter_kontroll' or detail->>'funn' in ('levert', 'ikke_levert'))
);
create index annual_accounts_filing_event_filing on annual_accounts_filing_event (filing_id, id);
-- A form is signed once, however often that is read back.
create unique index annual_accounts_filing_event_one_outcome
    on annual_accounts_filing_event (filing_id) where kind = 'signert';

do $$
declare t text;
begin
    foreach t in array array['annual_accounts_filing', 'annual_accounts_filing_file',
                            'annual_accounts_filing_event'] loop
        execute format('create trigger %I before update or delete on %I
                        for each row execute function forbid_ledger_mutation()',
                       t || '_append_only', t);
        execute format('create trigger %I before truncate on %I
                        for each statement execute function forbid_ledger_mutation()',
                       t || '_no_truncate', t);
    end loop;
end $$;

-- The one short-lived row, as vat_filing_grant: the pending login, then the
-- person's sealed token. Deleted when used or expired; only ciphertext.
create table annual_accounts_filing_grant (
    filing_id    uuid primary key references annual_accounts_filing (id),
    person_id    uuid not null references person (id),
    kind         text not null check (kind in ('innlogging', 'idporten')),
    state_sha256 bytea check (octet_length(state_sha256) = 32),
    sealed       bytea not null,
    expires_at   timestamptz not null,
    check ((kind = 'innlogging') = (state_sha256 is not null))
);
create index annual_accounts_filing_grant_expiry on annual_accounts_filing_grant (expires_at);

alter table job drop constraint job_kind_check;
alter table job add constraint job_kind_check check (kind in (
    'saft_import', 'audit_report', 'bank_sync',
    'peppol_lookup', 'invoice_dispatch', 'peppol_sender_setup',
    'vat_filing_submit', 'garnishment_fetch', 'annual_accounts_submit'));

grant select, insert on annual_accounts_filing, annual_accounts_filing_file,
    annual_accounts_filing_event to regnmed_app;
grant select, insert, update, delete on annual_accounts_filing_grant to regnmed_app;
