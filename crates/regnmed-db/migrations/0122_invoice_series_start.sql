-- A migrated company continues its old invoice number series (#419 F12).
--
-- The counter row is what numbers every invoice and credit note, bumped
-- inside the issuing transaction (0010). Before the FIRST invoice the
-- company may say where the series starts — the old system was at 2044,
-- so the next invoice is 2045 — by writing the row with last_number =
-- first - 1. That is why zero is now allowed: "starts at 1" is
-- last_number 0. Once an invoice exists the series is running and the
-- start can no longer move (enforced in regnmed-db::invoice, under the
-- counter row's lock).
--
-- Who set it and when is kept on the row: a series that starts at 2045
-- must be explainable to a revisor without asking around.

alter table invoice_counter drop constraint invoice_counter_last_number_check;
alter table invoice_counter add constraint invoice_counter_last_number_check
    check (last_number >= 0);

alter table invoice_counter
    add column first_number        bigint check (first_number > 0),
    add column first_number_set_by text,
    add column first_number_set_at timestamptz,
    add constraint invoice_counter_first_number_set
        check ((first_number is null) = (first_number_set_by is null)
           and (first_number is null) = (first_number_set_at is null));
