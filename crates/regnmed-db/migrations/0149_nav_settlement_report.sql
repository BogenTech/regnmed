-- Nav's settlement report for refunds, «Oppgjørsrapport arbeidsgiver –
-- refusjoner fra Nav» (ref-arbg, former K27): what Nav paid the employer
-- and why (docs/inntektsmelding.md §8.4, #490).
--
-- One row per report, insert-only, with the CSV exactly as Nav sent it
-- (ISO-8859-1) and its SHA-256: the report is the documentation of the
-- payment voucher, kept with it for the retention period. `nav_id` is
-- Nav's own id, increasing; the next fetch asks for ids above the highest
-- one here, so a report can never be booked twice (unique) or skipped.
--
-- A report that is kept but NOT booked says why in `not_booked`:
-- 'before_start' -- paid before the company used the rail (the earlier
-- of its first fetch and its first booked refund claim), so its old
-- system booked it; 'refused' -- the report did not parse or did not add
-- up, and a person books it by hand (`refused_reason` says what was
-- wrong). Either way the watermark passes it, and the portal shows it.
--
-- `nav_settlement_fetch` + `_outcome`: every call to Nav's settlement API,
-- written BEFORE the call, for the register terms §7.1 promises
-- (`regnmed-db::terms::authority_calls`), like `sick_pay_fetch`.

create table nav_settlement_fetch (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    requested_by  text not null check (requested_by <> ''),
    created_at    timestamptz not null default now()
);
create index nav_settlement_fetch_company_idx
    on nav_settlement_fetch (company_id, created_at desc);

create table nav_settlement_fetch_outcome (
    fetch_id    uuid primary key references nav_settlement_fetch (id),
    ok          boolean not null,
    created_at  timestamptz not null default now()
);

create table nav_settlement_report (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    nav_id        bigint not null,
    -- `datoValutert`: the day Nav paid the money in.
    paid_on       date not null,
    bank_account  text,
    -- The sum of the report's lines.
    amount_ore    bigint not null,
    -- The part that settled the refund claim on 1576 (sykepenger, on the
    -- 'claim' basis); the rest went to 5800.
    claim_ore     bigint not null,
    csv           bytea not null,
    csv_sha256    text not null,
    -- Null when nothing was booked: a zero report, or `not_booked`.
    voucher_id    uuid references voucher (id),
    not_booked    text check (not_booked in ('before_start', 'refused')),
    refused_reason text,
    fetch_id      uuid not null references nav_settlement_fetch (id),
    created_at    timestamptz not null default now(),
    unique (company_id, nav_id),
    check ((not_booked is not distinct from 'refused') = (refused_reason is not null)),
    check (not_booked is null or voucher_id is null)
);

do $$
declare t text;
begin
    foreach t in array array['nav_settlement_fetch', 'nav_settlement_fetch_outcome'] loop
        execute format('create trigger %1$s_append_only before update or delete on %1$s
                        for each row execute function forbid_ledger_mutation()', t);
        execute format('create trigger %1$s_no_truncate before truncate on %1$s
                        for each statement execute function forbid_ledger_mutation()', t);
        execute format('grant select, insert on %s to regnmed_app', t);
    end loop;
end $$;

create trigger nav_settlement_report_append_only
    before update or delete on nav_settlement_report
    for each row execute function forbid_ledger_mutation();
create trigger nav_settlement_report_no_truncate
    before truncate on nav_settlement_report
    for each statement execute function forbid_ledger_mutation();

grant select, insert on nav_settlement_report to regnmed_app;
