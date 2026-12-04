-- The skattemelding with næringsspesifikasjon filed by a person through
-- ID-porten (docs/skattemelding.md).
--
-- The same rule as the mva-melding (0102) and the årsregnskap (0116): what
-- is sent is stored before it is sent, nothing here ever changes, and status
-- is computed from the insert-only events. The ID-porten identity binding is
-- 0102's, shared.
create table tax_return_filing (
    id                  uuid primary key,
    company_id          uuid not null references company (id),
    year                int  not null,
    requested_by_person uuid not null references person (id),
    requested_by        text not null check (requested_by <> ''),
    created_at          timestamptz not null default now()
);
create index tax_return_filing_year
    on tax_return_filing (company_id, year, created_at desc);

-- Every file of a filing with its SHA-256, checked by the database.
-- `grunnlag` is the næringsspesifikasjon the person approved, stored with
-- the filing; its partsreferanse is 0, since the real one comes with the
-- skattemelding only a person's token can fetch. `konvolutt` is what goes
-- to Altinn, stored before the instance is created; `validering` is
-- Skatteetaten's control of it. The rest is what Altinn hands back.
create table tax_return_filing_file (
    filing_id    uuid not null references tax_return_filing (id),
    name         text not null check (name in (
        'grunnlag', 'konvolutt', 'validering', 'kvittering', 'tilbakemelding')),
    sent         boolean not null,
    content_type text not null check (content_type <> ''),
    content      bytea not null check (octet_length(content) > 0),
    sha256       bytea not null check (sha256 = sha256(content)),
    created_at   timestamptz not null default now(),
    primary key (filing_id, name),
    check (sent = (name = 'konvolutt'))
);

create table tax_return_filing_event (
    id         uuid primary key,
    filing_id  uuid not null references tax_return_filing (id),
    kind       text not null check (kind in (
        'opprettet', 'godkjent', 'kontrollert', 'oppretter_instans', 'instans_opprettet',
        'bekrefter', 'bekreftelse_avvist', 'bekreftelse_godtatt', 'sendt', 'kvittert',
        'avvist', 'avvik', 'uavklart', 'feilet', 'ma_godkjennes', 'avbrutt', 'lukket_etter_kontroll')),
    detail     jsonb not null default '{}',
    created_at timestamptz not null default now(),
    -- A person's close always says what they found in Altinn.
    check (kind <> 'lukket_etter_kontroll' or detail->>'funn' in ('levert', 'ikke_levert'))
);
create index tax_return_filing_event_filing on tax_return_filing_event (filing_id, id);
-- A skattemelding is sent once, and answered once, however often that is read.
create unique index tax_return_filing_event_one_send
    on tax_return_filing_event (filing_id) where kind = 'sendt';
create unique index tax_return_filing_event_one_answer
    on tax_return_filing_event (filing_id) where kind in ('kvittert', 'avvist');

do $$
declare t text;
begin
    foreach t in array array['tax_return_filing', 'tax_return_filing_file',
                            'tax_return_filing_event'] loop
        execute format('create trigger %I before update or delete on %I
                        for each row execute function forbid_ledger_mutation()',
                       t || '_append_only', t);
        execute format('create trigger %I before truncate on %I
                        for each statement execute function forbid_ledger_mutation()',
                       t || '_no_truncate', t);
    end loop;
end $$;

-- The one short-lived row, as vat_filing_grant: the pending login, the
-- person's sealed token, then the Altinn token held for Skatteetaten's
-- answer. Deleted when used or expired; only ciphertext.
create table tax_return_filing_grant (
    filing_id    uuid primary key references tax_return_filing (id),
    person_id    uuid not null references person (id),
    kind         text not null check (kind in ('innlogging', 'idporten', 'altinn')),
    state_sha256 bytea check (octet_length(state_sha256) = 32),
    sealed       bytea not null,
    expires_at   timestamptz not null,
    check ((kind = 'innlogging') = (state_sha256 is not null))
);
create index tax_return_filing_grant_expiry on tax_return_filing_grant (expires_at);

alter table job drop constraint job_kind_check;
alter table job add constraint job_kind_check check (kind in (
    'saft_import', 'audit_report', 'bank_sync',
    'peppol_lookup', 'invoice_dispatch', 'peppol_sender_setup',
    'vat_filing_submit', 'garnishment_fetch', 'annual_accounts_submit',
    'peppol_receiver_setup', 'deadline_fetch', 'tax_return_submit'));

grant select, insert on tax_return_filing, tax_return_filing_file,
    tax_return_filing_event to regnmed_app;
grant select, insert, update, delete on tax_return_filing_grant to regnmed_app;
