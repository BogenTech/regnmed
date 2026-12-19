-- The refund claim on Nav for sick pay (docs/inntektsmelding.md §8, #490).
--
-- 1. `company.sick_pay_refund_basis`: when the claim is booked. 'claim'
--    (the default) books a receivable on 1576 against 5800 for each
--    completed month once the inntektsmelding with refusjon is GODKJENT,
--    as Skattedirektoratet's statement on refusjon av sykepenger describes
--    («krav om refusjon skal bokføres som en fordring på NAV på det
--    tidspunktet det rettmessig fremsettes»). 'payment' books nothing until
--    Nav pays. An accounting choice for the company's regnskapsfører,
--    never made silently by regnmed.
-- 2. `sick_pay_refund_claim`: every booking, insert-only. The claim for a
--    month is the SUM of its rows: a later inntektsmelding (Endring) or a
--    longer sick leave books the difference as a new voucher, never an
--    edit, so the ledger shows each step.

alter table company add column sick_pay_refund_basis text not null default 'claim'
    check (sick_pay_refund_basis in ('claim', 'payment'));
grant update (sick_pay_refund_basis) on company to regnmed_app;

create table sick_pay_refund_claim (
    id                uuid primary key,
    company_id        uuid not null references company (id),
    nav_reference_id  uuid not null,
    -- The GODKJENT submission whose refusjon the amount was computed from.
    submission_id     uuid not null references sick_pay_submission (id),
    -- The calendar month the claim is for, as its first day.
    month             date not null check (extract(day from month) = 1),
    -- The change booked this time; the claim is the sum.
    amount_ore        bigint not null check (amount_ore <> 0),
    voucher_id        uuid not null references voucher (id),
    created_at        timestamptz not null default now()
);
create index sick_pay_refund_claim_ref_idx
    on sick_pay_refund_claim (company_id, nav_reference_id, month);

create trigger sick_pay_refund_claim_append_only
    before update or delete on sick_pay_refund_claim
    for each row execute function forbid_ledger_mutation();
create trigger sick_pay_refund_claim_no_truncate
    before truncate on sick_pay_refund_claim
    for each statement execute function forbid_ledger_mutation();

grant select, insert on sick_pay_refund_claim to regnmed_app;
