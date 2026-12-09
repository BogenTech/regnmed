-- Document language (#92): the language a customer's sales documents,
-- reminders and mails are written in. 'nb' (bokmål) is the default;
-- 'en' is for customers who cannot read Norwegian.
--
-- party.language is the customer's standing choice: contact metadata,
-- editable, never hashed (like address and email in 0019).
-- invoice.language is fixed at issue together with the stored PDF, so a
-- later change on the party never changes a document already sent.
alter table party add column language text not null default 'nb'
    check (language in ('nb', 'en'));
grant update (language) on party to regnmed_app;
alter table invoice add column language text not null default 'nb'
    check (language in ('nb', 'en'));
