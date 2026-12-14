-- Leaving regnmed (docs/personvern.md, #72): a company can be closed, and
-- everything it has can be taken out in one file.
--
-- company_closure: append-only, the newest row governs (the period_lock
--   pattern). Closed = nothing new is booked; reading, export and the
--   governance of the company work as before. Reopening is a new row with a
--   reason, so it is always visible who closed and who opened again.
--   NOTHING is deleted here, or anywhere else in the application.
--
-- company_export: who took out the company's whole data set, and when. The
--   file holds personal data (payroll, shareholders), so the log is part of
--   the record. The row is written before the first byte leaves; how it went
--   is filled in once, and a row without finished_at is an export that broke.

create table company_closure (
    id         uuid primary key,
    company_id uuid not null references company (id),
    closed     boolean not null,
    note       text not null check (btrim(note) <> ''),
    person_id  uuid not null references person (id),
    created_by text not null check (created_by <> ''),
    created_at timestamptz not null default now()
);
create index company_closure_company_idx on company_closure (company_id, created_at desc);

create trigger company_closure_append_only
    before update or delete on company_closure
    for each row execute function forbid_ledger_mutation();
create trigger company_closure_no_truncate
    before truncate on company_closure
    for each statement execute function forbid_ledger_mutation();
grant select, insert on company_closure to regnmed_app;

create function company_closed(cid uuid) returns boolean
language sql stable as $$
    select coalesce((
        select closed from company_closure
        where company_id = cid
        order by created_at desc, id desc
        limit 1), false)
$$;

-- The backstop under the access guard: whatever posts — a nightly run, a
-- webhook, a worker — a closed company takes no new voucher. Closing takes
-- the chain head lock every posting takes, so the two cannot cross.
create function forbid_closed_company_posting() returns trigger
language plpgsql as $$
begin
    if company_closed(new.company_id) then
        raise exception 'company % is closed: no voucher can be posted', new.company_id;
    end if;
    return new;
end;
$$;

create trigger voucher_company_closed
    before insert on voucher
    for each row execute function forbid_closed_company_posting();

create table company_export (
    id          uuid primary key,
    company_id  uuid not null references company (id),
    person_id   uuid not null references person (id),
    created_by  text not null check (created_by <> ''),
    created_at  timestamptz not null default now(),
    finished_at timestamptz,
    files       int,
    -- What could not be read: [{"file": …, "reason": …}]. Empty = complete.
    missing     jsonb,
    check ((finished_at is null) = (files is null)),
    check ((finished_at is null) = (missing is null))
);
create index company_export_company_idx on company_export (company_id, created_at desc);

create function company_export_finishes_once() returns trigger
language plpgsql as $$
begin
    if tg_op = 'UPDATE' and old.finished_at is null and new.finished_at is not null
       and (new.id, new.company_id, new.person_id, new.created_by, new.created_at)
           is not distinct from
           (old.id, old.company_id, old.person_id, old.created_by, old.created_at) then
        return new;
    end if;
    raise exception 'company_export is append-only';
end;
$$;
create trigger company_export_append_only
    before update or delete on company_export
    for each row execute function company_export_finishes_once();
create trigger company_export_no_truncate
    before truncate on company_export
    for each statement execute function forbid_ledger_mutation();
grant select, insert, update (finished_at, files, missing) on company_export to regnmed_app;
