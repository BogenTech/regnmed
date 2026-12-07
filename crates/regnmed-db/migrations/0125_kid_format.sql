-- The KID layout belongs to the bank agreement, not to regnmed (#104
-- follow-up).
--
-- The OCR/KID agreement fixes the KID's length (4-25 characters, check
-- character included) and its check scheme (MOD10 or MOD11). regnmed
-- always generated 9 characters with MOD10, so a company whose
-- agreement says otherwise printed KIDs its bank does not recognise.
--
-- kid_length NULL keeps regnmed's own default (invoice number padded to
-- 8 digits + check), which is what every existing invoice carries. Both
-- columns apply only while kid_avtale is set; without an agreement the
-- default is used, since no bank constrains it.
alter table company
    add column kid_length smallint check (kid_length between 4 and 25),
    add column kid_check text not null default 'mod10'
        check (kid_check in ('mod10', 'mod11'));

comment on column company.kid_length is
    'KID-lengde fra bankavtalen, kontrollsiffer medregnet. NULL = standard (9).';
comment on column company.kid_check is
    'Kontrollsiffermetode fra bankavtalen: mod10 eller mod11 (rest 1 gir «-»).';
