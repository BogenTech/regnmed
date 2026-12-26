---
title: "Company and general ledger"
description: "Company onboarding, chart of accounts, vouchers, attachments, period lock, dimensions, accruals, year-end close, balance documentation and cash-register settlement."
editUrl: false
tableOfContents: false
sidebar:
  order: 2
---

Company onboarding, chart of accounts, vouchers, attachments, period lock, dimensions, accruals, year-end close, balance documentation and cash-register settlement.

The table is generated from the route table in `crates/regnmed-api/src/lib.rs` (`scripts/gen-api-reference.py`). **Right** is the right the handler requires (see [Access and roles](/en/developers/access-and-roles/)); "public" means no token, "—" means the check lives in a helper function or that sign-in alone is required. Where several rights are listed, the requirement depends on the parameters.

| Method | Path | Right |
| --- | --- | --- |
| POST | `/client-invitations/{invitation_id}/accept` | `OPPDRAG_ADMIN` |
| POST | `/client-invitations/{invitation_id}/decline` | — |
| POST | `/companies` | — |
| GET | `/companies/{company_id}/accounts` | `BILAG_LES` |
| POST | `/companies/{company_id}/accounts` | `BILAG_BOKFOR` |
| PUT | `/companies/{company_id}/accounts/{account_number}` | `BILAG_BOKFOR` |
| PUT | `/companies/{company_id}/accounts/{account_number}/reskontro` | `RESKONTRO_SKRIV` |
| GET | `/companies/{company_id}/altinn/system-user` | `SELSKAP_ADMIN` |
| POST | `/companies/{company_id}/altinn/system-user` | `SELSKAP_ADMIN` |
| POST | `/companies/{company_id}/altinn/system-user/change` | `SELSKAP_ADMIN` |
| POST | `/companies/{company_id}/altinn/system-user/check` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/annual-accounts-filings` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/annual-accounts-filings` | `ARSREGNSKAP_SEND` |
| GET | `/companies/{company_id}/annual-accounts-filings/{filing_id}` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/annual-accounts-filings/{filing_id}/abandon` | `ARSREGNSKAP_SEND` |
| POST | `/companies/{company_id}/annual-accounts-filings/{filing_id}/approve` | `ARSREGNSKAP_SEND` |
| POST | `/companies/{company_id}/annual-accounts-filings/{filing_id}/authorize` | `ARSREGNSKAP_SEND` |
| POST | `/companies/{company_id}/annual-accounts-filings/{filing_id}/close-unresolved` | `ARSREGNSKAP_SEND` |
| GET | `/companies/{company_id}/annual-accounts-filings/{filing_id}/files/{name}` | `RAPPORT_LES` |
| GET | `/companies/{company_id}/arsavslutning` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/arsavslutning` | `BILAG_BOKFOR`, `PERIODE_LAAS` |
| GET | `/companies/{company_id}/arsavslutning/{year}/forslag` | `RAPPORT_LES` |
| GET | `/companies/{company_id}/attachments/{attachment_id}` | `BILAG_LES` |
| GET | `/companies/{company_id}/balansedokumentasjon` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/balansedokumentasjon` | `BILAG_BOKFOR` |
| GET | `/companies/{company_id}/balansedokumentasjon/historikk` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/balansedokumentasjon/vedlegg` | `BILAG_BOKFOR` |
| GET | `/companies/{company_id}/balansedokumentasjon/{id}/vedlegg` | `RAPPORT_LES` |
| GET | `/companies/{company_id}/bulk-invoices` | `FAKTURA_LES` |
| POST | `/companies/{company_id}/bulk-invoices` | `FAKTURA_SKRIV` |
| GET | `/companies/{company_id}/bulk-invoices/{run_id}` | `FAKTURA_LES` |
| POST | `/companies/{company_id}/bulk-invoices/{run_id}/issue` | `FAKTURA_SKRIV` |
| GET | `/companies/{company_id}/closure` | `SELSKAP_LES` |
| POST | `/companies/{company_id}/closure` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/dimensions` | `DIMENSJON_LES` |
| POST | `/companies/{company_id}/dimensions` | `DIMENSJON_SKRIV` |
| GET | `/companies/{company_id}/dimensions/prosjekt/{code}/satser` | `TIMER_SATS_SKRIV` |
| POST | `/companies/{company_id}/dimensions/prosjekt/{code}/satser` | `TIMER_SATS_SKRIV` |
| PUT | `/companies/{company_id}/dimensions/{kind}/{code}` | `DIMENSJON_SKRIV` |
| GET | `/companies/{company_id}/export` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/exports` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/frister` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/frister/fetch` | `MVA_SEND` |
| POST | `/companies/{company_id}/kassaoppgjor` | `BILAG_BOKFOR` |
| POST | `/companies/{company_id}/kassaoppgjor/rapport` | `BILAG_BOKFOR` |
| POST | `/companies/{company_id}/owner-equity` | `BILAG_BOKFOR` |
| GET | `/companies/{company_id}/peppol/receiver` | `SELSKAP_ADMIN` |
| POST | `/companies/{company_id}/peppol/receiver` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/peppol/sender` | `SELSKAP_ADMIN` |
| POST | `/companies/{company_id}/peppol/sender` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/period-lock` | `BILAG_LES` |
| PUT | `/companies/{company_id}/period-lock` | `PERIODE_LAAS` |
| GET | `/companies/{company_id}/periodiseringer` | `BILAG_LES` |
| POST | `/companies/{company_id}/periodiseringer` | `BILAG_BOKFOR` |
| POST | `/companies/{company_id}/periodiseringer/{id}/kjor` | `BILAG_BOKFOR` |
| GET | `/companies/{company_id}/periodiseringer/{id}/kjoringer` | `BILAG_LES` |
| POST | `/companies/{company_id}/periodiseringer/{id}/stopp` | `BILAG_BOKFOR` |
| GET | `/companies/{company_id}/reminders/automatic` | `PURRING_LES` |
| PUT | `/companies/{company_id}/reminders/automatic` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/saft/submissions` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/saft/submit` | `SKATTEMELDING_SEND` |
| GET | `/companies/{company_id}/settings` | `SELSKAP_LES` |
| PUT | `/companies/{company_id}/settings` | `SELSKAP_ADMIN` |
| DELETE | `/companies/{company_id}/settings/logo` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/settings/logo` | `SELSKAP_LES` |
| PUT | `/companies/{company_id}/settings/logo` | `SELSKAP_ADMIN` |
| POST | `/companies/{company_id}/settings/registrering` | `SELSKAP_ADMIN` |
| GET | `/companies/{company_id}/support-access` | `MEDLEM_ADMIN` |
| POST | `/companies/{company_id}/support-access/{access_id}/end` | `MEDLEM_ADMIN` |
| GET | `/companies/{company_id}/tax-return-filings` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/tax-return-filings` | `SKATTEMELDING_SEND` |
| GET | `/companies/{company_id}/tax-return-filings/{filing_id}` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/tax-return-filings/{filing_id}/abandon` | `SKATTEMELDING_SEND` |
| POST | `/companies/{company_id}/tax-return-filings/{filing_id}/approve` | `SKATTEMELDING_SEND` |
| POST | `/companies/{company_id}/tax-return-filings/{filing_id}/authorize` | `SKATTEMELDING_SEND` |
| POST | `/companies/{company_id}/tax-return-filings/{filing_id}/close-unresolved` | `SKATTEMELDING_SEND` |
| GET | `/companies/{company_id}/tax-return-filings/{filing_id}/files/{name}` | `RAPPORT_LES` |
| GET | `/companies/{company_id}/threads/{kind}` | — |
| GET | `/companies/{company_id}/threads/{kind}/{anchor_id}` | — |
| POST | `/companies/{company_id}/threads/{kind}/{anchor_id}` | — |
| POST | `/companies/{company_id}/threads/{kind}/{anchor_id}/read` | — |
| GET | `/companies/{company_id}/vat-filings` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/vat-filings` | `MVA_SEND` |
| GET | `/companies/{company_id}/vat-filings/{filing_id}` | `RAPPORT_LES` |
| POST | `/companies/{company_id}/vat-filings/{filing_id}/abandon` | `MVA_SEND` |
| POST | `/companies/{company_id}/vat-filings/{filing_id}/approve` | `MVA_SEND` |
| POST | `/companies/{company_id}/vat-filings/{filing_id}/authorize` | `MVA_SEND` |
| POST | `/companies/{company_id}/vat-filings/{filing_id}/close-unresolved` | `MVA_SEND` |
| GET | `/companies/{company_id}/vat-filings/{filing_id}/documents/{data_type}` | `RAPPORT_LES` |
| GET | `/companies/{company_id}/vouchers` | `BILAG_LES` |
| POST | `/companies/{company_id}/vouchers` | `BILAG_BOKFOR` |
| GET | `/companies/{company_id}/vouchers/{voucher_id}` | `BILAG_LES` |
| GET | `/companies/{company_id}/vouchers/{voucher_id}/attachments` | `BILAG_LES` |
| POST | `/companies/{company_id}/vouchers/{voucher_id}/attachments` | `VEDLEGG_SKRIV` |
| POST | `/companies/{company_id}/vouchers/{voucher_id}/reverse` | `BILAG_BOKFOR` |
| GET | `/mva-godkjenning` | — |
| GET | `/notifications` | — |
| GET | `/web` | — |

## Further reading (Norwegian)

- [hovedbok](/teknisk/hovedbok/)
- [ledger](/teknisk/ledger/)
- [perioder](/teknisk/perioder/)
- [dimensjoner](/teknisk/dimensjoner/)
- [periodisering](/teknisk/periodisering/)
- [arsavslutning](/teknisk/arsavslutning/)
- [balansedokumentasjon](/teknisk/balansedokumentasjon/)
- [kontantsalg](/teknisk/kontantsalg/)
