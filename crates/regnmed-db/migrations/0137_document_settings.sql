-- Logo og dokumentinnstillinger på salgsdokumenter (#93, docs/faktura.md).
--
-- The settings are SUGGESTIONS: the portal fills them into the forms, and
-- the document stores what the user left there. A changed setting
-- therefore never changes a document already written, and the invoice
-- PDF is stored at issue, so a new logo never touches an issued one.

alter table company
    -- Due date suggested on a new invoice: invoice date + this many days.
    add column invoice_due_days integer not null default 14
        check (invoice_due_days between 0 and 365),
    -- Text suggested under the totals on a new invoice and a new quote.
    -- An order has none of its own: it carries the text of the quote
    -- the customer accepted.
    add column invoice_text text check (length(invoice_text) <= 2000),
    add column quote_text text check (length(quote_text) <= 2000),
    -- A paragraph added to every invoice e-mail, above the sign-off.
    add column email_text text check (length(email_text) <= 2000);

-- company is updated column by column (0004, 0019, 0020, 0057, 0087, 0127).
grant update (invoice_due_days, invoice_text, quote_text, email_text)
    on company to regnmed_app;

-- The text the document was issued with. Invoices are insert-only
-- (0010), so this is fixed with the rest of the invoice.
alter table invoice add column document_text text check (length(document_text) <= 2000);
alter table salgsdokument add column document_text text check (length(document_text) <= 2000);

-- One logo per company: the upload as it came (shown in the settings)
-- and the form the PDF writer embeds as it is (regnmed-core::image).
-- Not accounting data — every document that showed it stores its own
-- copy — so it is replaced and deleted like any other setting.
create table company_logo (
    company_id   uuid primary key references company (id),
    content      bytea not null,
    content_type text not null check (content_type in ('image/png', 'image/jpeg')),
    sha256       text not null,
    width        integer not null check (width > 0),
    height       integer not null check (height > 0),
    components   smallint not null check (components in (1, 3)),
    filter       text not null check (filter in ('DCTDecode', 'FlateDecode')),
    pdf_data     bytea not null,
    updated_by   text not null check (updated_by <> ''),
    updated_at   timestamptz not null default now()
);

grant select, insert, update, delete on company_logo to regnmed_app;
