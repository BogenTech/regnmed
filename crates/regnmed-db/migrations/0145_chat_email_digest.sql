-- E-mail when someone writes to you in Meldinger (#253, docs/meldinger.md
-- §14). A digest, not a mail per message, and a doorbell: the mail names
-- who wrote and links to the conversation, never the text.

-- Whether a person wants the mail. Insert-only, newest row wins; no row
-- means yes. Stored here, never in the IdP.
create table chat_email_setting (
    id         uuid primary key,
    person_id  uuid not null references person (id),
    enabled    boolean not null,
    set_at     timestamptz not null default now()
);
create index chat_email_setting_person on chat_email_setting (person_id, set_at desc);

-- What was sent: one row per digest, its id the mail's Nats-Msg-Id. The
-- row is written in the same transaction that publishes the mail, and
-- (person, covered_until) is unique, so a run that is retried or overlaps
-- cannot mail the same messages twice. The next digest covers only
-- messages after `covered_until`, and comes no sooner than an hour later.
create table chat_email_digest (
    id             uuid primary key,
    person_id      uuid not null references person (id),
    recipient      text not null,
    covered_until  timestamptz not null,
    conversations  integer not null check (conversations > 0),
    sent_at        timestamptz not null,
    unique (person_id, covered_until)
);
create index chat_email_digest_person on chat_email_digest (person_id, sent_at desc);

grant select, insert on chat_email_setting, chat_email_digest to regnmed_app;
