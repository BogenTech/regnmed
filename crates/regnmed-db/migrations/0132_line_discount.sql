-- Line discount (#94, bokføringsforskriften §5-1-1 nr. 5): an agreed
-- price reduction shows on the sales document, not only as a lower net.
--
-- discount_bp is a percentage in basis points (1000 = 10 %) taken off
-- quantity × unit price, rounded half away from zero; net_ore stays what
-- is posted and what VAT is computed on. invoice_line is insert-only like
-- the rest of the invoice (0010), so an issued line keeps its discount.
-- A kreditnota copies it with negated quantities, so the sign follows.
alter table invoice_line add column discount_bp bigint not null default 0
    check (discount_bp between 0 and 10000);
alter table salgsdokument_line add column discount_bp bigint not null default 0
    check (discount_bp between 0 and 10000);
alter table invoice_template_line add column discount_bp bigint not null default 0
    check (discount_bp between 0 and 10000);

-- The customer's standing discount: a SUGGESTION the portal puts on a new
-- line, never applied to a line afterwards. Contact metadata, editable,
-- never hashed (like language in 0128).
alter table party add column default_discount_bp bigint not null default 0
    check (default_discount_bp between 0 and 10000);
grant update (default_discount_bp) on party to regnmed_app;
