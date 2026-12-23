-- The board's proposed dividend is debt at the balance date even though
-- the general meeting adopts it later (NRS 8 § 5.3.1), so the closing
-- books it: 8800/2050 against 2800.
alter table arsavslutning
    add column proposed_dividend_ore bigint not null default 0
        check (proposed_dividend_ore >= 0);

-- The annual accounts and the tax return show ordinary, additional and
-- extraordinary dividends on separate lines. An ordinary dividend is the
-- one a year's accounts accrued; `accrual_year` says which, and each
-- accrual is decided once. A year and not a closing, because imported books
-- accrue without one. Rows from before this had no accrual behind them.
-- Nothing per share is the general meeting rejecting the proposal.
alter table dividend
    add column kind text not null default 'additional'
        check (kind in ('ordinary', 'additional', 'extraordinary')),
    add column accrual_year integer,
    add constraint dividend_ordinary_has_accrual
        check ((kind = 'ordinary') = (accrual_year is not null)),
    drop constraint dividend_per_aksje_ore_check,
    add constraint dividend_per_aksje_ore_check
        check (per_aksje_ore > 0 or (per_aksje_ore = 0 and kind = 'ordinary'));

create unique index dividend_accrual_year_uq on dividend (company_id, accrual_year)
    where accrual_year is not null;
