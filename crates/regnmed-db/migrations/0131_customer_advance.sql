-- Forskudd fra kunde (#90, docs/reskontro.md). An advance received
-- before delivery is a liability, not income: bokføringsforskriften
-- § 5-2-6 forbids a salgsdokument with VAT before delivery for ordinary
-- supplies, so nothing is invoiced and no VAT arises until the final
-- invoice. The advance itself is an ordinary voucher on 2900 WITH the
-- customer as party, so it needs no table of its own.
--
-- What the invoice must remember is how much of it the advance paid:
-- the stored PDF and EHF state it (PrepaidAmount), and a credit note
-- moves exactly that amount back to 2900. Written once, at issue, like
-- every other invoice column.
--
-- `advance_voucher_id` is the voucher that moved the advance: onto an
-- invoice, or back to 2900 on its credit note. It makes that voucher the
-- invoice's own, so Hovedbok refuses to reverse it (a reversal would
-- leave `prepaid_ore` claiming an offset that no longer exists, and a
-- credit note would release the advance a second time).
alter table invoice
    add column prepaid_ore bigint not null default 0 check (prepaid_ore >= 0),
    add column advance_voucher_id uuid unique references voucher (id),
    add check (prepaid_ore = 0 or advance_voucher_id is not null);
