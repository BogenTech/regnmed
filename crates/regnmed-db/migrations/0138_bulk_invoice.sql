-- Bulk invoicing (#95, docs/faktura.md «Massefakturering»): the same
-- invoice to many customers in one run.
--
-- A run is a stored PLAN, written once: its dates, its text, its lines
-- and the customers it bills. Issuing walks the plan and gives each
-- customer an ordinary invoice through create_invoice_in, one
-- transaction per customer, logging every attempt. A run that failed
-- halfway is issued again, and the partial unique index below makes it
-- impossible for anyone to be invoiced twice by the same run.

create table bulk_invoice_run (
    id            uuid primary key,
    company_id    uuid not null references company (id),
    invoice_date  date not null,
    due_date      date not null check (due_date >= invoice_date),
    delivery_date date not null,
    document_text text check (length(document_text) <= 2000),
    created_by    text not null,
    created_at    timestamptz not null default now()
);

create index bulk_invoice_run_company on bulk_invoice_run (company_id, created_at);

-- The lines every invoice in the run gets, copied from products at
-- creation like any document line.
create table bulk_invoice_run_line (
    run_id         uuid not null references bulk_invoice_run (id),
    line_no        integer not null check (line_no > 0),
    description    text not null check (description <> ''),
    account_number text not null,
    quantity_milli bigint not null check (quantity_milli <> 0),
    unit_price_ore bigint not null,
    discount_bp    bigint not null default 0 check (discount_bp between 0 and 10000),
    vat_code       text references vat_code (code),
    department     text,
    project        text,
    product_id     uuid references product (id),
    primary key (run_id, line_no)
);

-- Who the run bills.
create table bulk_invoice_run_party (
    run_id   uuid not null references bulk_invoice_run (id),
    party_id uuid not null references party (id),
    primary key (run_id, party_id)
);

-- Every attempt: an invoice, or the reason there was none.
create table bulk_invoice_run_item (
    id         uuid primary key,
    run_id     uuid not null,
    party_id   uuid not null,
    invoice_id uuid references invoice (id),
    detail     text,
    created_at timestamptz not null default now(),
    foreign key (run_id, party_id) references bulk_invoice_run_party (run_id, party_id),
    check ((invoice_id is null) <> (detail is null))
);

create unique index bulk_invoice_run_item_once
    on bulk_invoice_run_item (run_id, party_id) where invoice_id is not null;

grant select, insert on bulk_invoice_run, bulk_invoice_run_line, bulk_invoice_run_party,
    bulk_invoice_run_item to regnmed_app;

create trigger bulk_invoice_run_append_only
    before update or delete on bulk_invoice_run
    for each row execute function forbid_ledger_mutation();
create trigger bulk_invoice_run_no_truncate
    before truncate on bulk_invoice_run
    for each statement execute function forbid_ledger_mutation();
create trigger bulk_invoice_run_line_append_only
    before update or delete on bulk_invoice_run_line
    for each row execute function forbid_ledger_mutation();
create trigger bulk_invoice_run_line_no_truncate
    before truncate on bulk_invoice_run_line
    for each statement execute function forbid_ledger_mutation();
create trigger bulk_invoice_run_party_append_only
    before update or delete on bulk_invoice_run_party
    for each row execute function forbid_ledger_mutation();
create trigger bulk_invoice_run_party_no_truncate
    before truncate on bulk_invoice_run_party
    for each statement execute function forbid_ledger_mutation();
create trigger bulk_invoice_run_item_append_only
    before update or delete on bulk_invoice_run_item
    for each row execute function forbid_ledger_mutation();
create trigger bulk_invoice_run_item_no_truncate
    before truncate on bulk_invoice_run_item
    for each statement execute function forbid_ledger_mutation();
