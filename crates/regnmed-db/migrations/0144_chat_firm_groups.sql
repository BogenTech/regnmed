-- A byrå's own groups in Meldinger (#252, docs/meldinger.md §13).
--
-- A group belongs to ONE company (0141) -- or, now, to one byrå: its
-- internal room, which no client may ever see. Who may be in a byrå's
-- group is computed like every other reach: its active members, now.
-- The byrå's queue across client conversations needs nothing stored;
-- it is a read over the conversations its people are already in.

alter table chat_conversation add column firm_id uuid references firm (id);

alter table chat_conversation drop constraint chat_conversation_kind;
-- A conversation is direct (two people, a key, maybe the agent's
-- company) or a group of exactly one company or one byrå.
alter table chat_conversation add constraint chat_conversation_kind check (
    (direct_key is not null and name is null and firm_id is null)
    or (direct_key is null and name is not null
        and (company_id is null) <> (firm_id is null))
);
