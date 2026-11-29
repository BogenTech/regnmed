-- The yearly statement to each employee (skatteforvaltningsforskriften
-- § 7-13-2; docs/lonn.md «Sammenstillingen til de ansatte», #367).
--
-- Nothing about the statement is stored: it is read from the stored
-- a-melding bodies on request. What IS stored is that it was sent: a
-- statement e-mailed is logged in `utsendelse`, the one insert-only send
-- log, against the employee and the income year.

alter table utsendelse
    add column statement_employee_id uuid references employee (id),
    add column statement_year integer check (statement_year between 2014 and 2099),
    add column statement_figures_sha256 bytea check (octet_length(statement_figures_sha256) = 32),
    add constraint utsendelse_annual_statement
        check ((statement_employee_id is null) = (statement_year is null)
               and (statement_employee_id is null) = (statement_figures_sha256 is null));

alter table utsendelse drop constraint utsendelse_check;
alter table utsendelse add constraint utsendelse_check
    check (
        (company_id is not null
            and (invoice_id is not null
                or reminder_id is not null
                or invitation_id is not null
                or contractor_submission_id is not null
                or statement_employee_id is not null))
        or (company_id is null and firm_invitation_id is not null)
    );

create index utsendelse_statement_employee on utsendelse (statement_employee_id);
