-- Why an employment ended: the a-melding requires årsak til sluttdato with
-- every sluttdato and forbids it without one (F297, docs/lonn.md). Nullable:
-- an end date entered before this migration has no reason, and the a-melding
-- names it as missing rather than guessing. The code list is checked against
-- regnmed-core::amelding in the application, like the other lists (0073).
alter table employee
    add column end_reason text,
    add constraint employee_end_reason_check
        check (end_reason <> '' and (end_reason is null or ansatt_til is not null));

grant update (end_reason) on employee to regnmed_app;
