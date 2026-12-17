-- A Glugg meeting started from a conversation (#251, docs/meldinger.md §12).
--
-- The meeting is a message like any other -- insert-only, in the same
-- thread, ringing the same doorbell -- whose text says only that a
-- meeting started. The link lives in its own column and NEVER in `body`:
-- the body is what an agent's order carries to the customer's own LLM
-- provider, and the link's fragment is the meeting's key.
--
-- Storing the key at all is a stated trade-off (v1): regnmed, and anyone
-- who can read this table, can join the meeting. Glugg's end-to-end
-- property then holds against Glugg's server, not against regnmed.

alter table chat_message add column meeting_url text
    check (meeting_url is null or (length(meeting_url) <= 500 and meeting_url like 'http%#%'));
