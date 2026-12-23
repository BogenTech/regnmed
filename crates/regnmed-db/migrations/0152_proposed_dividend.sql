-- The board's proposed dividend is debt at the balance date even though
-- the general meeting adopts it later (NRS 8 § 5.3.1), so the closing
-- books it: 8800/2050 against 2800.
alter table arsavslutning
    add column proposed_dividend_ore bigint not null default 0
        check (proposed_dividend_ore >= 0);

-- The annual accounts and the tax return show ordinary, additional and
-- extraordinary dividends on separate lines. An ordinary dividend is the
-- one a closing accrued; `year_end_id` says which, and each accrual is
-- adopted once. Rows from before this had no accrual behind them.
alter table dividend
    add column kind text not null default 'additional'
        check (kind in ('ordinary', 'additional', 'extraordinary')),
    add column year_end_id uuid references arsavslutning (id),
    add constraint dividend_ordinary_has_accrual
        check ((kind = 'ordinary') = (year_end_id is not null));

create unique index dividend_year_end_uq on dividend (year_end_id)
    where year_end_id is not null;
