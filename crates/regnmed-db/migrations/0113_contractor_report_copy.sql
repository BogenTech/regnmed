-- The recipient's copy of the report of payments to self-employed people
-- (skatteforvaltningsloven § 7-14 (3); docs/selvstendig.md, #364).
--
-- 1. A downloaded file is stored like a submission, marked by a
--    `downloaded` event, so the copy of a report filed by hand is read
--    from the bytes that were handed out, never recomputed from a ledger
--    that may have moved since.
-- 2. A copy sent by e-mail is logged in `utsendelse`, the one insert-only
--    send log, against the stored delivery and the record's position in
--    it (the document never changes, so the position never moves).

alter table contractor_report_submission_event
    drop constraint contractor_report_submission_event_kind_check;
alter table contractor_report_submission_event
    add constraint contractor_report_submission_event_kind_check
    check (kind in ('receipt', 'failed', 'outcome', 'downloaded'));

alter table utsendelse
    add column contractor_submission_id uuid references contractor_report_submission (id),
    add column contractor_record integer check (contractor_record >= 0),
    add constraint utsendelse_contractor_copy
        check ((contractor_submission_id is null) = (contractor_record is null));

alter table utsendelse drop constraint utsendelse_check;
alter table utsendelse add constraint utsendelse_check
    check (
        (company_id is not null
            and (invoice_id is not null
                or reminder_id is not null
                or invitation_id is not null
                or contractor_submission_id is not null))
        or (company_id is null and firm_invitation_id is not null)
    );

create index utsendelse_contractor_submission on utsendelse (contractor_submission_id);
