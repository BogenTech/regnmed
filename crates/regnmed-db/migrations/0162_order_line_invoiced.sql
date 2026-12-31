-- Part deliveries (docs/faktura.md «Tilbud → ordre → faktura»): an order can
-- be invoiced as it is delivered. What each invoice took of each order line
-- is a row here; what is left is always computed, never stored. The order
-- is 'fakturert' when nothing is left, and salgsdokument.invoice_id is then
-- the invoice that finished it.
create table order_line_invoiced (
    order_line_id  uuid not null references salgsdokument_line (id),
    invoice_id     uuid not null references invoice (id),
    quantity_milli bigint not null check (quantity_milli <> 0),
    primary key (order_line_id, invoice_id)
);
grant select, insert on order_line_invoiced to regnmed_app;
create trigger order_line_invoiced_append_only
    before update or delete on order_line_invoiced
    for each row execute function forbid_ledger_mutation();
create trigger order_line_invoiced_no_truncate
    before truncate on order_line_invoiced
    for each statement execute function forbid_ledger_mutation();

-- Every order invoiced until now went whole into one invoice.
insert into order_line_invoiced (order_line_id, invoice_id, quantity_milli)
select l.id, s.invoice_id, l.quantity_milli
from salgsdokument s
join salgsdokument_line l on l.dokument_id = s.id
where s.kind = 'ordre' and s.invoice_id is not null;
