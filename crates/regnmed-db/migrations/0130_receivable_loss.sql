-- Tap på krav (#83, mval. § 4-7, FMVA § 4-7-1): a write-off of what is
-- still open on an invoice, and later payments on a claim already written
-- off. The voucher carries the money; this row carries what the voucher
-- cannot: WHICH legal ground made the loss final, and the note that
-- documents it at a bokettersyn. It also marks the voucher's input-VAT
-- lines as `tapPåKrav` in the mva-melding (Skatteetaten's rule R038), so
-- the specification is derived from the ledger plus this register, never
-- typed in by hand. Insert-only: an angring is a reversing voucher.
create table receivable_loss (
    id          uuid primary key,
    company_id  uuid not null references company (id),
    invoice_id  uuid not null references invoice (id),
    voucher_id  uuid not null unique references voucher (id),
    kind        text not null check (kind in ('write_off', 'recovery')),
    -- FMVA § 4-7-1 (1) a-d; a recovery has none.
    ground      text check (ground in ('collection_failed', 'unpaid_after_reminders',
                                       'insolvency', 'otherwise_clear')),
    note        text not null,
    amount_ore  bigint not null check (amount_ore > 0),
    created_by  text not null check (created_by <> ''),
    created_at  timestamptz not null default now(),
    check ((kind = 'write_off') = (ground is not null)),
    check (kind = 'recovery' or note <> '')
);

create index receivable_loss_invoice on receivable_loss (invoice_id);

grant select, insert on receivable_loss to regnmed_app;

create trigger receivable_loss_append_only
    before update or delete on receivable_loss
    for each row execute function forbid_ledger_mutation();
create trigger receivable_loss_no_truncate
    before truncate on receivable_loss
    for each statement execute function forbid_ledger_mutation();
