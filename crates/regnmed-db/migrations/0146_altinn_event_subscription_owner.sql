-- An Altinn Events subscription belongs to the system user that created it:
-- Altinn answers 403 when another system user reads it (TT02, 2026-12-18,
-- docs/gov.md «Klient-systembruker»), and only its owner can delete it. So
-- each route a company files through keeps its own subscription, and the
-- lookup takes the newest row FOR THAT ROUTE. Without this, a company whose
-- filings alternate between two firms' system users made a new subscription
-- at every switch, all of them still live at Altinn.
--
-- firm_orgnr: the accounting firm whose client system user created it; null
-- = the company's own system user. Every row before this migration is null,
-- which is right for production (no firm route had subscribed there).
alter table altinn_event_subscription
    add column firm_orgnr text check (firm_orgnr ~ '^[0-9]{9}$');
