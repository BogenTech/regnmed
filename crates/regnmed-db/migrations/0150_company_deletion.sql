-- Deleting a terminated company (docs/personvern.md §6, #510).
--
-- The customer terms §14.6 bind us to delete a former customer's data 90
-- days after termination, after a notice at least 30 days before. This is
-- the one way out of the append-only rule, and the database holds the
-- conditions itself: a protected row can be deleted only in a transaction
-- that has logged a company deletion, and that log row is refused unless
-- the company is closed, the 90 days are over and the notice is 30 days old.
-- TRUNCATE and UPDATE stay forbidden.

create table company_deletion_notice (
    -- The mail's Nats-Msg-Id, like terms_notice (0109).
    id          uuid primary key,
    company_id  uuid not null references company (id),
    -- A company that is reopened and closed again gets a new notice.
    closure_id  uuid not null unique references company_closure (id),
    recipient   text not null check (recipient <> ''),
    sent_at     timestamptz not null default now()
);
create index company_deletion_notice_company_idx on company_deletion_notice (company_id);
create trigger company_deletion_notice_append_only
    before update or delete on company_deletion_notice
    for each row execute function forbid_ledger_mutation();
create trigger company_deletion_notice_no_truncate
    before truncate on company_deletion_notice
    for each statement execute function forbid_ledger_mutation();
grant select, insert on company_deletion_notice to regnmed_app;

-- When a closed company's clock runs. No row = not closed.
-- terminated_on is null while the paid period still runs. Day 91 and 31, so
-- the 90 and the 30 days have passed in full.
create view company_termination as
select c.id as company_id, l.id as closure_id, l.created_at as closed_at,
       t.terminated_on,
       t.terminated_on + 60 as notify_on,
       -- greatest() passes over nulls, so the clock is asked for first.
       case when t.terminated_on is not null
            then greatest(t.terminated_on + 91,
                          coalesce(n.sent_at::date, current_date) + 31)
       end as deletes_on,
       n.sent_at as notice_sent_at, n.recipient as notice_recipient
from company c
join lateral (select id, closed, created_at from company_closure
               where company_id = c.id order by created_at desc, id desc limit 1) l on l.closed
cross join lateral (
    select case when not exists (select 1 from abonnement
                                  where company_id = c.id and valid_to is null)
                then greatest((l.created_at at time zone 'Europe/Oslo')::date,
                              (select max(valid_to) from abonnement where company_id = c.id))
           end as terminated_on) t
left join company_deletion_notice n on n.closure_id = l.id;
grant select on company_termination to regnmed_app;

-- That a company was deleted, and on what ground. No names. Not granted to
-- the application role: only the owner deletes.
create table company_deletion (
    id             uuid primary key,
    company_id     uuid not null unique,
    orgnr          text not null,
    closed_at      timestamptz not null,
    terminated_on  date not null,
    notified_at    timestamptz not null,
    -- The newest complete export; null = the customer never took one.
    exported_at    timestamptz,
    -- Both are set by the trigger. Together they name this transaction; the
    -- number alone could come back in a database restored elsewhere.
    xid            xid8 not null,
    created_at     timestamptz not null
);

create function company_deletion_when_due() returns trigger
language plpgsql as $$
begin
    if tg_op <> 'INSERT' then
        raise exception 'company_deletion is append-only';
    end if;
    select c.orgnr, t.closed_at, t.terminated_on, t.notice_sent_at,
           (select max(finished_at) from company_export where company_id = c.id)
      into new.orgnr, new.closed_at, new.terminated_on, new.notified_at, new.exported_at
      from company c join company_termination t on t.company_id = c.id
     where c.id = new.company_id
       and t.notice_sent_at is not null and t.deletes_on <= current_date;
    if not found then
        raise exception 'company % is not due for deletion', new.company_id;
    end if;
    new.xid := pg_current_xact_id();
    new.created_at := now();
    return new;
end;
$$;
create trigger company_deletion_when_due
    before insert or update or delete on company_deletion
    for each row execute function company_deletion_when_due();
create trigger company_deletion_no_truncate
    before truncate on company_deletion
    for each statement execute function forbid_ledger_mutation();

-- Runs as the owner: the guards also ask when the application role deletes
-- what it may (a time entry, a budget draft), and it cannot read the table.
create function deleting_company(source text) returns boolean
language sql stable security definer set search_path = public, pg_temp as $$
    -- Published root hashes are verified against these for everybody else.
    select source not in ('anchor_leaf', 'anchor_snapshot', 'anchor_witness')
       and exists (select 1 from company_deletion
                    where created_at = now() and xid = pg_current_xact_id())
$$;

-- Every function that refuses a DELETE gets the same first line. A new guard
-- function must carry it too; a test in regnmed-api holds them to it.
do $$
declare f record;
begin
    for f in
        select distinct p.oid, p.proname, pg_get_functiondef(p.oid) as def
        from pg_trigger t
        join pg_proc p on p.oid = t.tgfoid
        join pg_class c on c.oid = t.tgrelid
        where not t.tgisinternal and t.tgtype & 8 > 0
          and c.relnamespace = 'public'::regnamespace
          and p.proname <> 'company_deletion_when_due'
    loop
        execute regexp_replace(f.def, '\ybegin\y',
            E'begin\n    if tg_op = ''DELETE'' and deleting_company(tg_table_name) then return old; end if;');
    end loop;
end $$;

-- The leaf outlives the company: an internal id and a hash.
alter table anchor_leaf drop constraint anchor_leaf_company_id_fkey;

-- What must outlive the company, copied as it stood: filings and calls to
-- the authorities (terms §7.1), our own billing, and the agreement. No
-- route reads it, and the application role has no access.
create table deleted_company_record (
    id           bigint generated always as identity primary key,
    deletion_id  uuid not null references company_deletion (id),
    source       text not null,
    record       jsonb not null,
    keep_until   date not null
);
create index deleted_company_record_keep_idx on deleted_company_record (keep_until);
create function deleted_company_record_guard() returns trigger
language plpgsql as $$
begin
    if tg_op = 'DELETE' and old.keep_until < current_date then
        return old;
    end if;
    raise exception 'deleted_company_record is kept unchanged until keep_until';
end;
$$;
create trigger deleted_company_record_guard
    before update or delete on deleted_company_record
    for each row execute function deleted_company_record_guard();
create trigger deleted_company_record_no_truncate
    before truncate on deleted_company_record
    for each statement execute function forbid_ledger_mutation();

-- What is left to remove outside the database.
create table removal_queue (
    kind          text not null check (kind in ('document', 'peppol_company')),
    -- SHA-256 in hex, or the provider's id.
    ref           text not null,
    primary key (kind, ref)
);

-- Foreign keys a deletion checks once per voucher, invoice or entry.
create index voucher_reverses_idx on voucher (reverses_voucher_id)
    where reverses_voucher_id is not null;
create index invoice_voucher_idx on invoice (voucher_id);
create index invoice_receivable_entry_idx on invoice (receivable_entry_id);
create index invoice_credits_idx on invoice (credits_invoice_id)
    where credits_invoice_id is not null;
create index time_entry_invoice_idx on time_entry (invoice_id) where invoice_id is not null;
create index inbox_document_voucher_idx on inbox_document (voucher_id)
    where voucher_id is not null;
