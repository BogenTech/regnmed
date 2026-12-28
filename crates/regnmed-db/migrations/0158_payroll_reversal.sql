-- Correcting a payroll run (docs/lonn.md «Rette en lønnskjøring»). A run
-- is insert-only, so a wrong one is undone by a voucher that mirrors its
-- own, recorded here, and the month is run again. Until now the unique
-- month refused that second run.
create table payroll_reversal (
    id          uuid primary key,
    company_id  uuid not null references company (id),
    -- A run is undone once.
    run_id      uuid not null unique references payroll_run (id),
    voucher_id  uuid not null unique references voucher (id),
    note        text not null check (note <> ''),
    created_by  text not null check (created_by <> ''),
    created_at  timestamptz not null default now()
);
create index payroll_reversal_company_idx on payroll_reversal (company_id);

create trigger payroll_reversal_append_only
    before update or delete on payroll_reversal
    for each row execute function forbid_ledger_mutation();
create trigger payroll_reversal_no_truncate
    before truncate on payroll_reversal
    for each statement execute function forbid_ledger_mutation();
grant select, insert on payroll_reversal to regnmed_app;

-- One run per month still, except the one that takes over for a reversed
-- one: it names that run, and only one can. The chain is a line, so a
-- month never has two runs that count.
alter table payroll_run
    add column replaces_run_id uuid unique references payroll_run (id),
    drop constraint payroll_run_company_id_ar_maned_key;
create unique index payroll_run_company_id_ar_maned_key
    on payroll_run (company_id, ar, maned) where replaces_run_id is null;

create function payroll_replacement_guard() returns trigger
language plpgsql as $$
begin
    if not exists (select 1 from payroll_run r
                     join payroll_reversal v on v.run_id = r.id
                    where r.id = new.replaces_run_id and r.company_id = new.company_id
                      and r.ar = new.ar and r.maned = new.maned) then
        raise exception 'a payroll run only replaces a reversed run for the same month';
    end if;
    return new;
end;
$$;
create trigger payroll_replacement_guard_trg
    before insert on payroll_run
    for each row when (new.replaces_run_id is not null)
    execute function payroll_replacement_guard();

-- The runs that count. Every sum over payroll reads this, never the table.
create view active_payroll_run as
select r.* from payroll_run r
 where not exists (select 1 from payroll_reversal v where v.run_id = r.id);
grant select on active_payroll_run to regnmed_app;

-- A claim a reversed run paid is due again and goes out with a later run.
-- The status transition below is what keeps it from being paid twice.
alter table payroll_expense
    drop constraint payroll_expense_expense_id_key,
    add unique (expense_id, run_id);
alter table payroll_travel
    drop constraint payroll_travel_expense_id_report_key,
    add unique (expense_id, report, run_id);

do $$
declare
    def text := pg_get_functiondef('expense_guard'::regproc);
    last_line constant text := '    raise exception ''expense % kan ikke gå fra % til %'', old.id, old.status, new.status;';
begin
    if position(last_line in def) = 0 then
        raise exception 'expense_guard has changed, and this migration does not fit it';
    end if;
    execute replace(def, last_line, $body$    -- The payroll run that paid it was reversed.
    if old.status = 'utbetalt' and new.status = 'godkjent'
       and new.utbetalt_voucher_id is null and new.utbetalt_at is null
       and new.decided_by = old.decided_by and new.decided_at = old.decided_at
       and new.voucher_id is not distinct from old.voucher_id
       and new.motkonto is not distinct from old.motkonto
       and exists (select 1 from payroll_reversal v join payroll_run r on r.id = v.run_id
                    where r.voucher_id = old.utbetalt_voucher_id) then
        return new;
    end if;
$body$ || last_line);
end;
$$;
