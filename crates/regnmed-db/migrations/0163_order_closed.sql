-- An order whose rest will never be delivered can be closed
-- (docs/faktura.md «Tilbud → ordre → faktura»). One way, like the other
-- statuses; the invoices it became stay linked in order_line_invoiced.
alter table salgsdokument drop constraint salgsdokument_check;
alter table salgsdokument add constraint salgsdokument_check check (
    (kind = 'tilbud' and status in ('utkast', 'sendt', 'akseptert', 'avslatt'))
    or (kind = 'ordre' and status in ('bekreftet', 'fakturert', 'lukket'))
);
