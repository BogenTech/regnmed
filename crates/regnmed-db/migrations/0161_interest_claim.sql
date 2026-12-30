-- Interest claimed after a late payment (docs/purring.md): a row of its
-- own kind, outside the dunning ladder. Everything else about the table
-- holds: insert-only, the stored document, the voucher when money is
-- claimed.
alter table invoice_reminder
    drop constraint invoice_reminder_steg_check,
    add constraint invoice_reminder_steg_check
        check (steg in ('paminnelse', 'purring', 'inkassovarsel', 'rentekrav'));
