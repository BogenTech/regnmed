-- Arbeidsgiveravgift falls away on lønn and feriepenger that Nav refunds
-- (folketrygdloven § 23-2 fifth ledd; docs/lonn.md, #524).
--
-- `contribution_basis_ore`: the part of a booked settlement report that
-- refunds lønn or feriepenger, and so comes off the avgiftsgrunnlag in the
-- month Nav paid. 0 for a report that was not booked. Every report booked
-- before this column existed would need it computed; there are none, since
-- the settlement API was never turned on anywhere it had an answer.
alter table nav_settlement_report
    add column contribution_basis_ore bigint not null default 0;

-- One row per change to a month's deduction, insert-only: what the
-- deduction in the avgiftsgrunnlag is from now on, the zone and rate used,
-- and the CHANGE in owed avgift the voucher books (negative: less to pay).
-- The newest row per month is what its a-melding reports; the sum of
-- `amount_ore` is what the ledger holds for it.
create table nav_refund_contribution (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    month         date not null check (extract(day from month) = 1),
    -- The payroll run whose a-melding carries the deduction; null while
    -- the month has no run, and the month's own melding carries it.
    run_id        uuid references payroll_run (id),
    deduction_ore bigint not null,
    zone          text not null,
    rate_bp       bigint not null,
    amount_ore    bigint not null,
    voucher_id    uuid references voucher (id),
    created_by    text not null check (created_by <> ''),
    -- Written under the company's chain-head lock, so the clock orders the
    -- rows of a month; now() would give the transaction's start.
    created_at    timestamptz not null default clock_timestamp(),
    check ((amount_ore = 0) = (voucher_id is null))
);
create index nav_refund_contribution_month_idx
    on nav_refund_contribution (company_id, month, created_at desc);

create trigger nav_refund_contribution_append_only
    before update or delete on nav_refund_contribution
    for each row execute function forbid_ledger_mutation();
create trigger nav_refund_contribution_no_truncate
    before truncate on nav_refund_contribution
    for each statement execute function forbid_ledger_mutation();
grant select, insert on nav_refund_contribution to regnmed_app;
