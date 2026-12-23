-- The notes to the annual accounts while they are being written
-- (docs/aarsregnskap.md). A draft, so it may be changed; what was filed is
-- the PDF in annual_accounts_filing_file, which may not.
create table annual_accounts_notes (
    company_id uuid not null references company (id),
    year       integer not null,
    -- [["title", "text"], …], as the person wrote them.
    notes      jsonb not null check (jsonb_typeof(notes) = 'array'),
    -- What the ledger suggested when they were saved: a different suggestion
    -- today means the figures have moved since.
    basis      jsonb not null check (jsonb_typeof(basis) = 'array'),
    saved_by   text not null check (saved_by <> ''),
    saved_at   timestamptz not null default now(),
    primary key (company_id, year)
);
grant select, insert, update on annual_accounts_notes to regnmed_app;
