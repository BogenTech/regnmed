# API-referanse

Web-et er produktet og API-et er plattformen: **alt portalen gjør, gjør
den over dette API-et**, og et menneske og en integrasjon kaller de
samme endepunktene med de samme reglene (docs/integrations.md).

Denne oversikten er generert fra rutetabellen i
`crates/regnmed-api/src/lib.rs` og oppdateres når den endres. Hvert
endepunkt er dokumentert i sitt eget fagdokument — kolonnen «Covers» i
[README.md](README.md) peker dit.

## Felles regler

- **Autentisering**: `Authorization: Bearer <token>` fra den
  konfigurerte OIDC-issueren. Tokenet beviser identitet; tilgangen
  ligger i regnmeds base (docs/auth.md).
- **Ingen tilgang gir `404`, ikke `403`.** En som ikke har tilgang skal
  ikke lære at selskapet finnes. `403` betyr «du har tilgang, men ikke
  nok» — typisk en revisor (`les`) som prøver å endre noe.
- **Beløp er heltall øre** i alle felter som ender på `_ore`. Positivt
  er debet, negativt er kredit — også i svarene.
- **Datoer er `YYYY-MM-DD`**, tidspunkter er RFC 3339.
- **Feil** har formen `{"error": "..."}` med en melding ment for et
  menneske. Meldingene er på norsk der de er ment for sluttbrukeren.
  `4xx` betyr at kallet må endres; `500` betyr at feilen er vår
  (databasen eller dokumentlageret svikter), og svaret er da alltid
  `internal error` uten detaljer. Skillet settes ett sted,
  `regnmed-api::auth::ApiError::domain`, og testes i
  `tests/grupper/api_errors.rs`.
- **Ratebegrensning** gjelder integrasjoner (`429` over grensen);
  innlogget bruk begrenses ikke.

## Stabilitet

Endepunktene under er i bruk av portalen og regnes som stabile: felter
kan komme til, men eksisterende felter fjernes eller endrer betydning
bare med et varsel i CHANGELOG og en overgangsperiode. Nye endepunkter
kommer til etter hvert.

## Endepunkter

### Identitet og tilgang

| Endepunkt | Metoder |
| --- | --- |
| `/companies/{company_id}/attestering/policy` | GET POST |
| `/companies/{company_id}/integrations` | GET POST |
| `/companies/{company_id}/integrations/log` | GET |
| `/companies/{company_id}/integrations/personal-agents` | PUT |
| `/companies/{company_id}/agents` | POST |
| `/companies/{company_id}/integrations/{integration_id}` | PUT |
| `/companies/{company_id}/integrations/{integration_id}/llm` | GET PUT DELETE |
| `/companies/{company_id}/integrations/{integration_id}/rolle` | PUT |
| `/companies/{company_id}/integrations/{integration_id}/revoke` | POST |
| `/chat/contacts` | GET |
| `/chat/conversations` | GET POST |
| `/chat/conversations/{conversation_id}` | GET |
| `/chat/conversations/{conversation_id}/messages` | POST |
| `/chat/conversations/{conversation_id}/read` | POST |
| `/chat/conversations/{conversation_id}/restart` | POST |
| `/chat/unread` | GET |
| `/chat/read-all` | POST |
| `/chat/stream` | GET (server-sent events) |
| `/firms/{firm_id}/contacts` | GET |
| `/firms/{firm_id}/engagements/{engagement_id}/contacts` | PUT |
| `/companies/{company_id}/agent/oppgaver` | GET POST |
| `/companies/{company_id}/agent/oppgaver/{oppgave_id}` | GET |
| `/companies/{company_id}/agent/oppgaver/{oppgave_id}/svar` | POST |
| `/companies/{company_id}/members` | GET |
| `/companies/{company_id}/access` | GET |
| `/companies/{company_id}/access/history` | GET |
| `/companies/{company_id}/access/{person_id}` | PUT DELETE |
| `/companies/{company_id}/access/{person_id}/restore` | POST |
| `/companies/{company_id}/invitations` | GET POST |
| `/companies/{company_id}/invitations/{invitation_id}` | DELETE |
| `/companies/{company_id}/invitations/{invitation_id}/resend` | POST |
| `/companies/{company_id}/peppol/sender` | GET POST |
| `/companies/{company_id}/roles` | GET POST |
| `/companies/{company_id}/roles/history` | GET |
| `/companies/{company_id}/roles/{role_id}` | PUT |
| `/companies/{company_id}/roles/{role_id}/deactivate` | POST |
| `/companies/{company_id}/roles/{role_id}/restore` | POST |
| `/companies/{company_id}/platform-access` | GET |
| `/companies/{company_id}/support-access` | GET |
| `/companies/{company_id}/support-access/{access_id}/end` | POST |
| `/firms/{firm_id}/platform-access` | GET |
| `/me` | GET |
| `/notifications` | GET |
| `/web` | GET |
| `/terms` | GET (åpen) |
| `/terms/versions` | GET (åpen) |
| `/vilkar` | GET (åpen, ren tekst) |
| `/vilkar/{version}` | GET (åpen, ren tekst; tidligere versjoner) |

### Plattform (docs/auth.md §8)

Krever aktiv plattformrolle (`systemadmin`/`support`); hvert kall
logges og loggen er synlig for selskapet/byrået det gjaldt. Ingen av
endepunktene leser noe selskaps hovedbok. `support-access` åpner
støttetilgang (docs/auth.md §8).

| Endepunkt | Metoder |
| --- | --- |
| `/platform/members` | GET POST |
| `/platform/members/{member_id}` | DELETE |
| `/platform/overview` | GET |
| `/platform/subscriptions` | GET |
| `/platform/settings` | GET PUT |
| `/platform/companies/{company_id}/addons` | POST |
| `/platform/companies/{company_id}/addons/{addon}/end` | POST |
| `/platform/schedules` | GET |
| `/platform/plans` | GET |
| `/platform/plans/{slug}` | PUT |
| `/platform/plans/{slug}/prices` | POST |
| `/platform/companies` | GET |
| `/platform/companies/{company_id}` | GET |
| `/platform/companies/{company_id}/settings` | PUT |
| `/platform/companies/{company_id}/members/{person_id}` | DELETE |
| `/platform/companies/{company_id}/members/{person_id}/restore` | POST |
| `/platform/companies/{company_id}/support-access` | GET POST |
| `/platform/companies/{company_id}/support-access/{access_id}/extend` | POST |
| `/platform/companies/{company_id}/support-access/{access_id}/end` | POST |
| `/platform/companies/{company_id}/subscription` | POST |
| `/platform/companies/{company_id}/subscription/end` | POST |
| `/platform/firms` | GET |
| `/platform/users` | GET |
| `/platform/customers` | GET |
| `/platform/users/{person_id}/companies/{company_id}` | POST |
| `/platform/users/{person_id}/firms/{firm_id}` | POST |

### Selskap og onboarding

| Endepunkt | Metoder |
| --- | --- |
| `/companies` | POST |
| `/companies/{company_id}/accounts` | GET POST |
| `/companies/{company_id}/accounts/{account_number}` | PUT |
| `/companies/{company_id}/accounts/{account_number}/reskontro` | PUT |
| `/pricing` | GET |
| `/companies/{company_id}/anchors` | GET |
| `/companies/{company_id}/anchors/verify` | GET |
| `/companies/{company_id}/altinn/system-user` | GET POST |
| `/companies/{company_id}/altinn/system-user/change` | POST |
| `/companies/{company_id}/altinn/system-user/check` | POST |
| `/companies/{company_id}/annual-accounts-filings` | GET POST |
| `/companies/{company_id}/annual-accounts-filings/{filing_id}` | GET |
| `/companies/{company_id}/annual-accounts-filings/{filing_id}/abandon` | POST |
| `/companies/{company_id}/annual-accounts-filings/{filing_id}/approve` | POST |
| `/companies/{company_id}/annual-accounts-filings/{filing_id}/authorize` | POST |
| `/companies/{company_id}/annual-accounts-filings/{filing_id}/close-unresolved` | POST |
| `/companies/{company_id}/annual-accounts-filings/{filing_id}/files/{name}` | GET |
| `/firms/{firm_id}/altinn/client-system-user` | GET POST |
| `/firms/{firm_id}/altinn/client-system-user/check` | POST |
| `/companies/{company_id}/assets` | GET POST |
| `/companies/{company_id}/assets/depreciate` | POST |
| `/companies/{company_id}/assets/saldo` | GET |
| `/companies/{company_id}/assets/{asset_id}/dispose` | POST |
| `/companies/{company_id}/assets/{asset_id}/runs` | GET |
| `/companies/{company_id}/attachments/{attachment_id}` | GET |
| `/companies/{company_id}/dividends` | GET POST |
| `/companies/{company_id}/bank/accounts` | GET |
| `/companies/{company_id}/schedules` | GET |
| `/companies/{company_id}/schedules/{kind}` | PUT |
| `/companies/{company_id}/bank/feed` | GET |
| `/companies/{company_id}/bank/feed/banks` | GET |
| `/companies/{company_id}/bank/feed/connect` | POST |
| `/companies/{company_id}/bank/feed/complete` | POST |
| `/companies/{company_id}/bank/feed/{connection_id}/sync` | POST |
| `/companies/{company_id}/bank/feed/{connection_id}/end` | POST |
| `/bank/callback` | GET |
| `/companies/{company_id}/bank/entries` | GET |
| `/companies/{company_id}/bank/matches` | POST |
| `/companies/{company_id}/bank/matches/{bank_transaction_id}` | DELETE |
| `/companies/{company_id}/bank/reconciliation` | GET |
| `/companies/{company_id}/bank/statements` | POST |
| `/companies/{company_id}/bank/transactions/{bank_transaction_id}/payout-report` | POST |
| `/companies/{company_id}/bank/transactions/{bank_transaction_id}/post` | POST |
| `/companies/{company_id}/bank/transactions/{bank_transaction_id}/settle-invoice` | POST |
| `/companies/{company_id}/budgets` | GET POST |
| `/companies/{company_id}/budgets/{budget_id}` | GET |
| `/companies/{company_id}/budgets/{budget_id}/fastsett` | POST |
| `/companies/{company_id}/budgets/{budget_id}/lines` | PUT |
| `/companies/{company_id}/currency/rates` | GET POST |
| `/companies/{company_id}/currency/rates/fetch` | POST |
| `/companies/{company_id}/currency/regulate` | POST |
| `/companies/{company_id}/dimensions` | GET POST |
| `/companies/{company_id}/dimensions/{kind}/{code}` | PUT |
| `/companies/{company_id}/dimensions/prosjekt/{code}/satser` | GET POST |
| `/companies/{company_id}/cards` | GET, POST |
| `/companies/{company_id}/cards/{card_id}` | PUT |
| `/companies/{company_id}/engagement-requests` | GET, POST |
| `/companies/{company_id}/engagement-requests/{request_id}/withdraw` | POST |
| `/companies/{company_id}/engagements` | GET |
| `/companies/{company_id}/engagements/{engagement_id}/end` | POST |
| `/companies/{company_id}/engagements/{engagement_id}/role` | PUT |
| `/companies/{company_id}/expenses` | GET, POST |
| `/companies/{company_id}/expenses/addresses` | GET |
| `/companies/{company_id}/expenses/billable` | GET |
| `/companies/{company_id}/expenses/card-lines` | GET |
| `/companies/{company_id}/expenses/claimants` | GET |
| `/companies/{company_id}/expenses/kjoring` | GET, POST |
| `/companies/{company_id}/expenses/receipts` | POST |
| `/companies/{company_id}/expenses/reise` | GET |
| `/companies/{company_id}/expenses/reise/days` | GET |
| `/companies/{company_id}/expenses/reise/preview` | POST |
| `/companies/{company_id}/expenses/route` | GET |
| `/companies/{company_id}/expenses/utlegg` | POST |
| `/companies/{company_id}/expenses/{expense_id}` | GET, PUT |
| `/companies/{company_id}/expenses/{expense_id}/approve` | POST |
| `/companies/{company_id}/expenses/{expense_id}/discard` | POST |
| `/companies/{company_id}/expenses/{expense_id}/pay` | POST |
| `/companies/{company_id}/expenses/{expense_id}/receipt` | GET, PUT |
| `/companies/{company_id}/expenses/{expense_id}/reject` | POST |
| `/companies/{company_id}/expenses/{expense_id}/submit` | POST |
| `/companies/{company_id}/expenses/{expense_id}/suggestion` | GET |
| `/companies/{company_id}/employees` | GET POST |
| `/companies/{company_id}/business-units` | GET |
| `/companies/{company_id}/occupations` | GET |
| `/companies/{company_id}/employees/{employee_id}/employment` | PUT |
| `/companies/{company_id}/employees/{employee_id}/withholding` | GET PUT |
| `/companies/{company_id}/employees/{employee_id}/end` | PUT |
| `/companies/{company_id}/employees/{employee_id}/holiday-rate` | PUT |
| `/companies/{company_id}/employees/{employee_id}/link` | POST DELETE |
| `/companies/{company_id}/employees/{employee_id}/link/history` | GET |
| `/companies/{company_id}/payroll` | GET POST |
| `/companies/{company_id}/payroll/pension` | GET |
| `/companies/{company_id}/payroll/pension/agreements` | POST |
| `/companies/{company_id}/payroll/pension/agreements/{agreement_id}` | PUT DELETE |
| `/companies/{company_id}/payroll/pension/premiums` | POST |
| `/companies/{company_id}/payroll/pension/premiums/{premium_id}/cancel` | POST |
| `/companies/{company_id}/payroll/garnishments` | GET POST |
| `/companies/{company_id}/payroll/garnishments/fetch` | POST |
| `/companies/{company_id}/payroll/garnishments/letters` | POST |
| `/companies/{company_id}/payroll/garnishments/letters/{letter_id}` | GET |
| `/companies/{company_id}/payroll/garnishments/{order_id}` | PUT |
| `/companies/{company_id}/payroll/garnishments/{order_id}/stop` | POST |
| `/companies/{company_id}/payroll/garnishments/{order_id}/versions/{version}/attest` | POST |
| `/companies/{company_id}/payroll/garnishment-settings` | PUT |
| `/companies/{company_id}/payroll/sick-pay` | GET |
| `/companies/{company_id}/payroll/sick-pay/fetch` | POST |
| `/companies/{company_id}/payroll/sick-pay/{nav_reference_id}/draft` | GET |
| `/companies/{company_id}/payroll/sick-pay/{nav_reference_id}/submit` | POST |
| `/companies/{company_id}/payroll/sick-pay/submissions/{submission_id}/status` | POST |
| `/companies/{company_id}/payroll/{run_id}/amelding` | GET |
| `/companies/{company_id}/payroll/{run_id}/amelding/submissions` | GET POST |
| `/companies/{company_id}/payroll/{run_id}/amelding/submissions/{submission_id}/feedback` | POST |
| `/companies/{company_id}/payroll/months/{period}/amelding` | GET |
| `/companies/{company_id}/payroll/months/{period}/amelding/submissions` | GET POST |
| `/companies/{company_id}/payroll/months/{period}/amelding/submissions/{submission_id}/feedback` | POST |
| `/companies/{company_id}/payroll/statements` | GET |
| `/companies/{company_id}/payroll/statements/{year}/{employee_id}` | GET |
| `/companies/{company_id}/payroll/statements/{year}/{employee_id}/send` | POST |
| `/companies/{company_id}/payroll/{run_id}/slip/{employee_id}` | GET |
| `/companies/{company_id}/payroll/hours/{employee_id}` | GET |
| `/companies/{company_id}/employees/{employee_id}/income-report` | GET |
| `/companies/{company_id}/import/contacts` | POST |
| `/companies/{company_id}/import/open-items` | POST |
| `/companies/{company_id}/import/products` | POST |
| `/companies/{company_id}/import/saft` | POST |
| `/companies/{company_id}/import/saft/analyze` | POST |
| `/companies/{company_id}/import/saft/log` | GET |
| `/companies/{company_id}/jobs/saft-import` | POST |
| `/companies/{company_id}/jobs/audit-report` | POST |
| `/companies/{company_id}/jobs/{job_id}` | GET |
| `/companies/{company_id}/inbox` | GET POST |
| `/companies/{company_id}/inbox/mail` | GET |
| `/companies/{company_id}/inbox/mail/{mail_id}/reject` | POST |
| `/companies/{company_id}/inbox/mail/{mail_id}/release` | POST |
| `/companies/{company_id}/inbox/settings` | GET |
| `/companies/{company_id}/inbox/settings/address` | POST |
| `/companies/{company_id}/inbox/settings/senders` | POST |
| `/companies/{company_id}/inbox/settings/senders/{sender_id}` | DELETE |
| `/companies/{company_id}/inbox/{document_id}/attester` | POST |
| `/companies/{company_id}/inbox/{document_id}/attestering` | GET |
| `/companies/{company_id}/inbox/{document_id}/avvis` | POST |
| `/companies/{company_id}/inbox/{document_id}/bokfor` | POST |
| `/companies/{company_id}/inbox/{document_id}/content` | GET |
| `/companies/{company_id}/inbox/{document_id}/ehf` | GET |
| `/companies/{company_id}/inbox/{document_id}/expense` | POST |
| `/companies/{company_id}/inbox/{document_id}/forslag` | GET |
| `/companies/{company_id}/inventory` | GET |
| `/companies/{company_id}/inventory/count` | POST |
| `/companies/{company_id}/inventory/movements` | GET POST |
| `/companies/{company_id}/invoice-templates` | GET POST |
| `/companies/{company_id}/invoice-templates/{template_id}` | PUT |
| `/companies/{company_id}/invoice-templates/{template_id}/generate` | POST |
| `/companies/{company_id}/invoice-templates/{template_id}/runs` | GET |
| `/companies/{company_id}/invoices` | GET POST |
| `/companies/{company_id}/invoices/overdue` | GET |
| `/companies/{company_id}/invoices/series` | GET PUT |
| `/companies/{company_id}/invoices/{invoice_id}` | GET |
| `/companies/{company_id}/invoices/{invoice_id}/credit-note` | POST |
| `/companies/{company_id}/invoices/{invoice_id}/delivery-check` | POST |
| `/companies/{company_id}/invoices/{invoice_id}/ehf` | GET |
| `/companies/{company_id}/invoices/{invoice_id}/payments` | POST |
| `/companies/{company_id}/invoices/{invoice_id}/pdf` | GET |
| `/companies/{company_id}/invoices/{invoice_id}/refunds` | POST |
| `/companies/{company_id}/invoices/{invoice_id}/reminders` | GET POST |
| `/companies/{company_id}/invoices/{invoice_id}/reminders/{reminder_id}` | GET |
| `/companies/{company_id}/invoices/{invoice_id}/reminders/{reminder_id}/send` | POST |
| `/companies/{company_id}/invoices/{invoice_id}/send` | POST |
| `/companies/{company_id}/invoices/{invoice_id}/utsendelser` | GET |
| `/companies/{company_id}/mva/terminordning` | GET POST |
| `/companies/{company_id}/ocr/files` | POST |
| `/companies/{company_id}/ocr/payments` | GET |
| `/companies/{company_id}/opening-balance` | POST |
| `/companies/{company_id}/orders` | GET POST |
| `/companies/{company_id}/orders/{order_id}/invoice` | POST |
| `/companies/{company_id}/orders/{order_id}/pdf` | GET |
| `/companies/{company_id}/parties` | GET POST |
| `/companies/{company_id}/parties/{party_id}` | GET |
| `/companies/{company_id}/parties/{party_id}/contact` | PUT |
| `/companies/{company_id}/parties/{party_id}/items` | GET |
| `/companies/{company_id}/parties/{party_id}/matches` | GET |
| `/companies/{company_id}/parties/{party_id}/self-employed` | GET POST |
| `/companies/{company_id}/payments/payable` | GET |
| `/companies/{company_id}/payments/runs` | GET POST |
| `/companies/{company_id}/payments/runs/{run_id}/approve` | POST |
| `/companies/{company_id}/payments/runs/{run_id}/cancel` | POST |
| `/companies/{company_id}/payments/runs/{run_id}/file` | GET |
| `/companies/{company_id}/payments/runs/{run_id}/settle` | POST |
| `/companies/{company_id}/period-lock` | GET |
| `/companies/{company_id}/products` | GET POST |
| `/companies/{company_id}/products/{nummer}` | PUT |
| `/companies/{company_id}/quotes` | GET POST |
| `/companies/{company_id}/quotes/{quote_id}` | GET PUT |
| `/companies/{company_id}/quotes/{quote_id}/order` | POST |
| `/companies/{company_id}/quotes/{quote_id}/pdf` | GET |
| `/companies/{company_id}/quotes/{quote_id}/status` | POST |
| `/companies/{company_id}/reports/aksjonaeroppgave` | GET |
| `/companies/{company_id}/frister` | GET |
| `/companies/{company_id}/frister/fetch` | POST |
| `/companies/{company_id}/subscription/payer/end` | POST |
| `/companies/{company_id}/terms` | GET |
| `/companies/{company_id}/terms/accept` | POST |
| `/companies/{company_id}/authority-calls` | GET |
| `/companies/{company_id}/closure` | GET, POST |
| `/companies/{company_id}/export` | GET |
| `/companies/{company_id}/exports` | GET |
| `/companies/{company_id}/tax-cards` | GET POST |
| `/companies/{company_id}/tax-cards/{order_id}/answer` | POST |
| `/companies/{company_id}/reports/aksjonaeroppgave/submissions` | GET POST |
| `/companies/{company_id}/reports/aksjonaeroppgave/submissions/{submission_id}/outcome` | POST |
| `/companies/{company_id}/reports/aksjonaeroppgave/submissions/{submission_id}/documents/{index}` | GET |
| `/companies/{company_id}/reports/selvstendig` | GET |
| `/companies/{company_id}/reports/selvstendig/submissions` | GET POST |
| `/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/outcome` | POST |
| `/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/documents/{index}` | GET |
| `/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/deviations` | GET |
| `/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/copies` | GET |
| `/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/copies/{record}` | GET |
| `/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/copies/{record}/send` | POST |
| `/companies/{company_id}/reports/arsregnskap` | GET |
| `/companies/{company_id}/reports/skattemelding` | GET |
| `/companies/{company_id}/tax-return-filings` | GET POST |
| `/companies/{company_id}/tax-return-filings/{filing_id}` | GET |
| `/companies/{company_id}/tax-return-filings/{filing_id}/abandon` | POST |
| `/companies/{company_id}/tax-return-filings/{filing_id}/approve` | POST |
| `/companies/{company_id}/tax-return-filings/{filing_id}/authorize` | POST |
| `/companies/{company_id}/tax-return-filings/{filing_id}/close-unresolved` | POST |
| `/companies/{company_id}/tax-return-filings/{filing_id}/files/{name}` | GET |
| `/companies/{company_id}/reports/avvik` | GET |
| `/companies/{company_id}/reports/balanse` | GET |
| `/companies/{company_id}/reports/egenkapital` | GET |
| `/companies/{company_id}/reports/bokforingsspesifikasjon` | GET |
| `/companies/{company_id}/reports/kontospesifikasjon` | GET |
| `/companies/{company_id}/reports/kundespesifikasjon` | GET |
| `/companies/{company_id}/reports/leverandorspesifikasjon` | GET |
| `/companies/{company_id}/reports/mva` | GET |
| `/companies/{company_id}/reports/mva/postings` | GET |
| `/companies/{company_id}/reports/mva-melding` | GET |
| `/companies/{company_id}/reports/nokkeltall` | GET |
| `/companies/{company_id}/reports/prosjekt` | GET |
| `/companies/{company_id}/reports/resultat` | GET |
| `/companies/{company_id}/reports/revisjon` | GET |
| `/companies/{company_id}/reports/saft` | GET |
| `/companies/{company_id}/reports/saldobalanse` | GET |
| `/companies/{company_id}/reskontro/entries/{entry_id}/terms` | POST |
| `/companies/{company_id}/reskontro/matches` | POST |
| `/companies/{company_id}/reskontro/matches/{match_id}` | DELETE |
| `/companies/{company_id}/reskontro/overview` | GET |
| `/companies/{company_id}/settings` | GET |
| `/companies/{company_id}/settings/registrering` | POST |
| `/companies/{company_id}/share-events` | GET POST |
| `/companies/{company_id}/shareholders` | GET POST |
| `/companies/{company_id}/shareholders/transaction-types` | GET |
| `/companies/{company_id}/shareholders/{shareholder_id}/contact` | PUT |
| `/companies/{company_id}/timesheet` | GET POST |
| `/companies/{company_id}/timesheet/invoice` | POST |
| `/companies/{company_id}/timesheet/lock` | GET |
| `/companies/{company_id}/timesheet/summary` | GET |
| `/companies/{company_id}/timesheet/unbilled` | GET |
| `/companies/{company_id}/timesheet/{entry_id}` | PUT |
| `/companies/{company_id}/vat-filings` | GET POST |
| `/companies/{company_id}/vat-filings/{filing_id}` | GET |
| `/companies/{company_id}/vat-filings/{filing_id}/abandon` | POST |
| `/companies/{company_id}/vat-filings/{filing_id}/approve` | POST |
| `/companies/{company_id}/vat-filings/{filing_id}/authorize` | POST |
| `/companies/{company_id}/vat-filings/{filing_id}/close-unresolved` | POST |
| `/companies/{company_id}/vat-filings/{filing_id}/documents/{data_type}` | GET |
| `/companies/{company_id}/owner-equity` | POST |
| `/companies/{company_id}/vouchers` | GET POST |
| `/companies/{company_id}/vouchers/{voucher_id}` | GET |
| `/companies/{company_id}/vouchers/{voucher_id}/attachments` | GET POST |
| `/companies/{company_id}/vouchers/{voucher_id}/reverse` | POST |
| `/client-invitations/{invitation_id}/accept` | POST |
| `/client-invitations/{invitation_id}/decline` | POST |
| `/directory/firms` | GET |
| `/firms` | POST |
| `/firms/mine` | GET |
| `/firms/{firm_id}/access` | GET |
| `/firms/{firm_id}/access/history` | GET |
| `/firms/{firm_id}/access/{person_id}` | PUT DELETE |
| `/firms/{firm_id}/access/{person_id}/clients` | PUT |
| `/firms/{firm_id}/access/{person_id}/restore` | POST |
| `/firms/{firm_id}/billing` | GET PUT |
| `/firms/{firm_id}/billing/clients/{company_id}` | POST |
| `/firms/{firm_id}/billing/clients/{company_id}/end` | POST |
| `/firms/{firm_id}/client-invitations` | GET POST |
| `/firms/{firm_id}/client-invitations/{invitation_id}/resend` | POST |
| `/firms/{firm_id}/client-invitations/{invitation_id}/revoke` | POST |
| `/firms/{firm_id}/clients` | GET |
| `/firms/{firm_id}/clients/work` | GET |
| `/firms/{firm_id}/invitations` | GET POST |
| `/firms/{firm_id}/invitations/{invitasjon_id}` | DELETE |
| `/firms/{firm_id}/invitations/{invitasjon_id}/resend` | POST |
| `/firms/{firm_id}/requests` | GET |
| `/firms/{firm_id}/requests/{request_id}/decision` | POST |
| `/registry/enheter/{orgnr}` | GET |

### Tillit og verifikasjon

| Endepunkt | Metoder |
| --- | --- |
| `/health` | GET |
| `/job-health` | GET |

### Portalen selv

`/`, `/callback`, `/assets/*`, `/ny`, `/portal-config`, `/auth/token`,
`/auth/refresh`, `/auth/logout`, `/auth/device` og `/auth/device/poll`
betjener nettportalen (docs/portal.md), sammen med PWA-filene
`/manifest.webmanifest`, `/sw.js` og `/icon-192.png` / `/icon-512.png`.
De er ikke en del av integrasjons-API-et.
