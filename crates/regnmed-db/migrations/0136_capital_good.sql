-- Justering av inngående mva for kapitalvarer (mval. kap. 9, #86,
-- docs/anlegg.md). FMVA § 9-1-2 requires an oppstilling per capital good:
-- what it is, when, cost and VAT, the deduction at acquisition, and the
-- adjustments year by year. These tables hold what the ledger cannot;
-- every amount is derived from them, and the adjustments themselves are
-- ordinary vouchers. All three are insert-only: a wrong registration is
-- evidence too, and an adjustment is undone by reversing its voucher.

-- One capital good per asset in the register (§ 9-1 (2) a or b).
create table capital_good (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    asset_id      uuid not null unique references asset (id),
    kind          text not null check (kind in ('driftsmiddel', 'fast_eiendom')),
    -- Acquisition, or for fast eiendom completion (ferdigattest or
    -- midlertidig brukstillatelse, § 9-4 (2)). Its year is year 1.
    start_date    date not null check (start_date >= date '2008-01-01'),
    total_vat_ore bigint not null check (total_vat_ore > 0),
    -- Deduction share at the start of the period, basis points.
    initial_bp    integer not null check (initial_bp between 0 and 10000),
    created_by    text not null check (created_by <> ''),
    created_at    timestamptz not null default now()
);

create index capital_good_company on capital_good (company_id);

-- The deduction share in use for one financial year (FMVA § 9-1-3).
-- The newest row for a year applies, until that year is adjusted.
create table capital_good_use (
    id              uuid primary key,
    capital_good_id uuid not null references capital_good (id),
    year            integer not null,
    deduction_bp    integer not null check (deduction_bp between 0 and 10000),
    note            text not null default '',
    created_by      text not null check (created_by <> ''),
    created_at      timestamptz not null default now()
);

create index capital_good_use_year on capital_good_use (capital_good_id, year, created_at);

-- A posted adjustment: one year (annual) or the rest of the period at
-- once on a sale, transfer or cessation (§ 9-5 (2)). A samlet justering
-- that comes to zero has no voucher but still closes the period.
create table capital_good_adjustment (
    id                uuid primary key,
    capital_good_id   uuid not null references capital_good (id),
    kind              text not null check (kind in ('annual', 'lump_sum')),
    -- The adjusted year, or for a lump sum the year of the event.
    year              integer not null,
    years             integer not null check (years > 0),
    deduction_bp      integer not null check (deduction_bp between 0 and 10000),
    event             text check (event in ('sale', 'transfer', 'cessation')),
    event_date        date,
    consideration_ore bigint check (consideration_ore >= 0),
    amount_ore        bigint not null,
    voucher_id        uuid unique references voucher (id),
    created_by        text not null check (created_by <> ''),
    created_at        timestamptz not null default now(),
    check ((kind = 'lump_sum') = (event is not null and event_date is not null)),
    check (kind = 'lump_sum' or years = 1),
    check ((amount_ore = 0) = (voucher_id is null))
);

create index capital_good_adjustment_good on capital_good_adjustment (capital_good_id, year);

grant select, insert on capital_good, capital_good_use, capital_good_adjustment to regnmed_app;

create trigger capital_good_append_only
    before update or delete on capital_good
    for each row execute function forbid_ledger_mutation();
create trigger capital_good_no_truncate
    before truncate on capital_good
    for each statement execute function forbid_ledger_mutation();
create trigger capital_good_use_append_only
    before update or delete on capital_good_use
    for each row execute function forbid_ledger_mutation();
create trigger capital_good_use_no_truncate
    before truncate on capital_good_use
    for each statement execute function forbid_ledger_mutation();
create trigger capital_good_adjustment_append_only
    before update or delete on capital_good_adjustment
    for each row execute function forbid_ledger_mutation();
create trigger capital_good_adjustment_no_truncate
    before truncate on capital_good_adjustment
    for each statement execute function forbid_ledger_mutation();
