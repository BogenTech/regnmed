-- Occupational pension (OTP), docs/lonn.md «Tjenestepensjon», #46.
--
-- Who the company has a pension agreement with, reported in every a-melding
-- from the month it starts to the month it ends (OTP-loven § 7).
-- Configuration, not accounting material: what was reported is kept in the
-- submitted melding, so an agreement entered by mistake can be removed.
create table pension_agreement (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    -- The provider's organisasjonsnummer, or its foreign id.
    provider_id   text not null check (length(provider_id) between 1 and 255),
    provider_name text not null check (provider_name <> ''),
    valid_from    date not null,
    -- The last day it applies.
    valid_to      date check (valid_to >= valid_from),
    created_by    text not null check (created_by <> ''),
    created_at    timestamptz not null default now()
);
create index pension_agreement_company_idx on pension_agreement (company_id, valid_from);
grant select, insert, delete on pension_agreement to regnmed_app;
grant update (valid_to) on pension_agreement to regnmed_app;

-- The employer's share of what was paid to the provider, on the day it was
-- paid: arbeidsgiveravgift is owed on it that month (folketrygdloven § 23-2
-- fourth ledd). Insert-only; a mistake is cancelled by a row of its own.
create table pension_premium (
    id         uuid primary key,
    company_id uuid not null references company (id),
    paid_on    date not null,
    amount_ore bigint not null,
    cancels_id uuid unique references pension_premium (id),
    note       text,
    created_by text not null check (created_by <> ''),
    created_at timestamptz not null default now(),
    check (case when cancels_id is null then amount_ore > 0 else amount_ore < 0 end)
);
create index pension_premium_company_idx on pension_premium (company_id, paid_on);
create trigger pension_premium_append_only
    before update or delete on pension_premium
    for each row execute function forbid_ledger_mutation();
create trigger pension_premium_no_truncate
    before truncate on pension_premium
    for each statement execute function forbid_ledger_mutation();
grant select, insert on pension_premium to regnmed_app;

-- A month's avgift is one basis × rate rounded once (F185), so the premium
-- joins the refund from Nav in the same target: this table now holds every
-- change to a month's avgift outside its payroll run.
alter table nav_refund_contribution
    add column pension_basis_ore bigint not null default 0;
