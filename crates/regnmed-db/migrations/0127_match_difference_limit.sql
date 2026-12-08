-- Closing a subledger item with a small difference (#91).
--
-- A customer pays 1 234,00 against an invoice of 1 234,02, or the bank
-- takes its fee out of the payment: the difference used to stay open for
-- ever, and the dunning engine counted it as overdue debt. A match can
-- now post the difference to a cost or income account in the same
-- transaction, but only up to this limit per company. A write-off with no
-- ceiling would be a side door into the ledger, and a large shortfall is
-- a loss on a claim (#83), not a rounding.
--
-- 0 turns it off. The default, 100 kr, covers øreavrunding and the
-- ordinary bank fees on a domestic or foreign payment. The ceiling,
-- 1 000 kr, is what keeps it from becoming that side door: an admin can
-- lower or raise it, never past what a fee can explain.
alter table company
    add column match_difference_limit_ore bigint not null default 10000
        check (match_difference_limit_ore between 0 and 100000);

comment on column company.match_difference_limit_ore is
    'Største avvik som kan lukkes ved avstemming i reskontro, i øre. 0 = av.';

-- Both match rows written by a close-with-difference carry this, so
-- undoing one is refused like a currency settlement: the difference
-- voucher posted in the same transaction would otherwise stand against
-- nothing. It is corrected with a reversal.
alter table reskontro_match
    add column difference boolean not null default false;

-- company is updated column by column (0004, 0019, 0020, 0057, 0087).
grant update (match_difference_limit_ore) on company to regnmed_app;
