-- Net salaries go out with the payment list (docs/betaling.md «Nettolønn»).
-- A payment item now settles an open supplier post, a claim OR one
-- employee's line in a payroll run. What is left to pay is computed from
-- these rows, never stored.
alter table payment_run_item
    add column payroll_line_id uuid references payroll_line (id),
    drop constraint payment_run_item_target_check,
    add constraint payment_run_item_target_check
        check (num_nonnulls(entry_id, expense_id, payroll_line_id) = 1);

create index payment_run_item_payroll_line_idx on payment_run_item (payroll_line_id)
    where payroll_line_id is not null;

-- Where an employee's pay is sent can now be changed, and a changed account
-- number is how pay gets stolen. Who changed it, and from what, is kept.
create table employee_bank_account_change (
    id          uuid primary key default gen_random_uuid(),
    company_id  uuid not null references company (id),
    employee_id uuid not null references employee (id),
    old_account text,
    new_account text check (new_account ~ '^[0-9]{11}$'),
    changed_by  text not null check (changed_by <> ''),
    created_at  timestamptz not null default now()
);
create index employee_bank_account_change_idx
    on employee_bank_account_change (employee_id, created_at desc);

create trigger employee_bank_account_change_append_only
    before update or delete on employee_bank_account_change
    for each row execute function forbid_ledger_mutation();
create trigger employee_bank_account_change_no_truncate
    before truncate on employee_bank_account_change
    for each statement execute function forbid_ledger_mutation();
grant select, insert on employee_bank_account_change to regnmed_app;
