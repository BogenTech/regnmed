-- An enkeltpersonforetak's næringsspesifikasjon goes with the owner's own
-- skattemelding, which Skatteetaten and Altinn address by fødselsnummer
-- (#420). The number comes from the owner's ID-porten sign-in and is kept
-- only as ciphertext beside their token, until the token is exchanged
-- for Altinn's after the instance exists. Never in clear, never in the
-- filing's history.
alter table tax_return_filing_grant add column sealed_national_id bytea;
alter table tax_return_filing_grant add constraint tax_return_filing_grant_national_id
    check (sealed_national_id is null or kind = 'idporten');
