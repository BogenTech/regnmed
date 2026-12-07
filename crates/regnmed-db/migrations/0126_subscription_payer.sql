-- A firm pays for its clients' subscriptions (#423, docs/abonnement.md §7).
--
-- Coverage stays where it is: `abonnement` decides whether a company is
-- covered and on which plan, and the status (trial/active/grace/blocked)
-- is still computed from it, never stored. This migration only records
-- WHO IS BILLED for a covered company, and when.
--
-- Rules the tables enforce rather than describe:
--   * Dated and insert-only plus end, like every coverage row: who paid
--     for which company in which period can be answered after the fact.
--   * One payer at a time: at most one open row per company.
--   * No month billed twice: the monthly run bills a company to the payer
--     on the FIRST of the month, and a firm-billed month is unique per
--     company exactly like a self-billed one.
--
-- Paying gives the firm no rights in the client's company. Access still
-- comes only from the engagement; nothing here is read by the access guard.

-- Where the firm's consolidated invoice goes. Editable master data, like
-- a company's address and e-mail: the invoice copies what it needs at issue.
alter table firm
    add column invoice_email text,
    add column address text;
grant update (invoice_email, address) on firm to regnmed_app;

create table subscription_payer (
    id uuid primary key,
    company_id uuid not null references company (id),
    firm_id uuid not null references firm (id),
    valid_from date not null,
    -- Exclusive, like abonnement and engagement.
    valid_to date,
    -- Who took over, and who let go: the firm, the client, or the
    -- machine when the engagement ended.
    created_by text not null check (created_by <> ''),
    ended_by text,
    created_at timestamptz not null default now(),
    check (valid_to is null or valid_to > valid_from),
    check ((valid_to is null) = (ended_by is null))
);

create unique index subscription_payer_one_open
    on subscription_payer (company_id) where valid_to is null;
create index subscription_payer_firm_idx on subscription_payer (firm_id, valid_from);

grant select, insert on subscription_payer to regnmed_app;
grant update (valid_to, ended_by) on subscription_payer to regnmed_app;

-- An end is written once. Changing it afterwards would rewrite who paid.
create function subscription_payer_end_once() returns trigger
language plpgsql as $$
begin
    if old.valid_to is not null then
        raise exception 'subscription_payer % is already ended', old.id;
    end if;
    return new;
end $$;

create trigger subscription_payer_end_once
    before update on subscription_payer
    for each row execute function subscription_payer_end_once();
create trigger subscription_payer_no_delete
    before delete on subscription_payer
    for each row execute function forbid_ledger_mutation();
create trigger subscription_payer_no_truncate
    before truncate on subscription_payer
    for each statement execute function forbid_ledger_mutation();

-- The firm's monthly invoice: one per firm and month, written in the same
-- transaction as the invoice, like abonnement_faktura_run.
create table firm_subscription_run (
    id uuid primary key,
    firm_id uuid not null references firm (id),
    year int not null,
    month int not null check (month between 1 and 12),
    invoice_id uuid not null,
    created_at timestamptz not null default now(),
    unique (firm_id, year, month)
);

-- One row per client on that invoice. Unique per company and month, so a
-- client can be on at most one firm invoice a month.
create table firm_subscription_line (
    id uuid primary key,
    run_id uuid not null references firm_subscription_run (id),
    company_id uuid not null references company (id),
    year int not null,
    month int not null check (month between 1 and 12),
    plan text not null,
    price_ore bigint not null,
    unique (company_id, year, month)
);

grant select, insert on firm_subscription_run, firm_subscription_line to regnmed_app;

create trigger firm_subscription_run_append_only
    before update or delete on firm_subscription_run
    for each row execute function forbid_ledger_mutation();
create trigger firm_subscription_run_no_truncate
    before truncate on firm_subscription_run
    for each statement execute function forbid_ledger_mutation();
create trigger firm_subscription_line_append_only
    before update or delete on firm_subscription_line
    for each row execute function forbid_ledger_mutation();
create trigger firm_subscription_line_no_truncate
    before truncate on firm_subscription_line
    for each statement execute function forbid_ledger_mutation();
