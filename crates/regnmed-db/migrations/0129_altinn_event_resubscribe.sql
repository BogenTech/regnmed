-- An Altinn Events subscription can disappear on Altinn's side: 311032240's
-- a-melding subscription answered 404 in TT02 from late November 2026 while
-- this table still said it existed, so no feedback arrived as an event and
-- regnmed never subscribed again. regnmed now checks the recorded
-- subscription on each delivery and subscribes anew when Altinn has lost
-- it, which needs a second row for the same company, filter and endpoint.
-- The table stays insert-only; the newest row is the one in use.
alter table altinn_event_subscription
    drop constraint altinn_event_subscription_company_id_resource_filter_type_f_key;

create index altinn_event_subscription_current
    on altinn_event_subscription (company_id, resource_filter, type_filter, end_point, created_at desc);
