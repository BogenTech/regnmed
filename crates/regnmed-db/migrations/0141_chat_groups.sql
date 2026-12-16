-- Group conversations in Meldinger (#250, docs/meldinger.md §11).
--
-- A group is a chat_conversation without a direct_key: three or more
-- people, a name, and ONE company it belongs to. Who may be in it is
-- computed like every other reach: the people who work on that company
-- now (its members, its agents, the people of a byrå with an active
-- engagement). Nothing here grants access; it only records who joined,
-- who left and when the group was archived.

alter table chat_conversation alter column direct_key drop not null;
alter table chat_conversation add column name text
    check (name is null or (btrim(name) <> '' and length(name) <= 100));
alter table chat_conversation add column created_by uuid references person (id);
-- A conversation is either direct (two people, a key) or a group (a
-- name and a company). Never both, never neither.
alter table chat_conversation add constraint chat_conversation_kind check (
    (direct_key is not null and name is null)
    or (direct_key is null and name is not null and company_id is not null)
);

-- Joining, leaving and archiving, insert-only. A person is in a group
-- while their newest added/left row says 'added'; leaving is a row,
-- never a delete, so the trail shows who was there when.
create table chat_group_change (
    id              uuid primary key,
    conversation_id uuid not null references chat_conversation (id),
    kind            text not null check (kind in ('added', 'left', 'archived')),
    -- Whom it concerns: the member added or leaving. NULL for 'archived'.
    person_id       uuid references person (id),
    by_person_id    uuid not null references person (id),
    created_at      timestamptz not null default now(),
    check ((kind = 'archived') = (person_id is null))
);

create index chat_group_change_idx on chat_group_change (conversation_id, person_id, created_at desc);

create trigger chat_group_change_append_only
    before update or delete on chat_group_change
    for each row execute function forbid_ledger_mutation();
create trigger chat_group_change_no_truncate
    before truncate on chat_group_change
    for each statement execute function forbid_ledger_mutation();

grant select, insert on chat_group_change to regnmed_app;
