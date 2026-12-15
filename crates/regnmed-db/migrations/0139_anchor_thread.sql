-- Threads anchored on a document (#96, docs/meldinger.md §10).
--
-- «Hva er dette bilaget?» asked next to the bilag, not in an e-mail no
-- revisor ever sees. A thread belongs to a company and to ONE anchor --
-- an inbox document, a voucher, an invoice or an expense -- and whoever
-- may read the anchor may read and write its thread. Same doctrine as
-- the chat (0091): a message is never edited or deleted, a correction is
-- a new message, and the thread is part of the company's documentation.
--
-- The anchor is polymorphic, so there is no foreign key to it: the API
-- checks that it exists in the company before anything is written.

create table anchor_message (
    id               uuid primary key,
    company_id       uuid not null references company (id),
    anchor_kind      text not null check (anchor_kind in ('inbox', 'voucher', 'invoice', 'expense')),
    anchor_id        uuid not null,
    author_person_id uuid not null references person (id),
    -- The name as it was when it was said, like `created_by` everywhere.
    author_name      text not null check (author_name <> ''),
    body             text not null check (body <> '' and length(body) <= 8000),
    created_at       timestamptz not null default clock_timestamp()
);

create index anchor_message_anchor_idx on anchor_message (company_id, anchor_kind, anchor_id, created_at);
create index anchor_message_author_idx on anchor_message (author_person_id);
-- The bell finds the threads on a person's own expenses from here, so it
-- reads that person's claims instead of every expense thread there is.
create index expense_person_idx on expense (person_id);
create index expense_registered_by_idx on expense (registered_by_person) where registered_by_person is not null;

create trigger anchor_message_append_only
    before update or delete on anchor_message
    for each row execute function forbid_ledger_mutation();
create trigger anchor_message_no_truncate
    before truncate on anchor_message
    for each statement execute function forbid_ledger_mutation();

grant select, insert on anchor_message to regnmed_app;

-- How far each person has read each thread. The one thing that moves.
create table anchor_read (
    person_id   uuid not null references person (id),
    company_id  uuid not null references company (id),
    anchor_kind text not null,
    anchor_id   uuid not null,
    read_until  timestamptz not null,
    primary key (person_id, company_id, anchor_kind, anchor_id)
);

grant select, insert on anchor_read to regnmed_app;
grant update (read_until) on anchor_read to regnmed_app;
