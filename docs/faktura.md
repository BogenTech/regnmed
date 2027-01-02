# Utgående faktura

Salgsdokument per bokføringsforskriften §5-1: gap-free invoice numbers,
KID, and automatic posting to ledger + reskontro. Invoices are
**immutable once issued** (insert-only for the app role) — a mistake is
corrected with a kreditnota, never an edit, mirroring the ledger's
reversing-voucher rule.

## Guarantees

- **Fortløpende nummerering**: the invoice number comes from a counter
  bumped in the *same transaction* as the ledger posting
  (`post_voucher_in`), so a failed issue rolls back both — no gaps in
  invoice numbers or voucher numbers, ever. Tested: a rejected invoice
  attempt does not burn a number.
- **Videreført nummerserie (#419 F12, migrasjon 0122)**: et selskap som
  kommer fra et annet system fortsetter serien derfra — siste faktura
  der var 2044, så første i regnmed blir 2045. Startnummeret settes på
  telleren (`last_number = start − 1`) og kan rettes fritt FØR den
  første fakturaen; når én faktura finnes, er serien i gang og nektes
  flyttet, også bakover — ellers ville den ene sammenhengende serien
  §5-1-1 krever fått et hopp eller et duplikat. Tellerraden opprettes og
  låses før sjekken, så en faktura som utstedes i samme øyeblikk alltid
  blir sett (`set_invoice_series_start`). Hvem som satte startnummeret
  og når står på telleren (`first_number_set_by`/`_at`), så en serie
  som starter på 2045 kan forklares for revisor. KID-en følger nummeret
  som før; høyeste tillatte start er 999 999 999 (KID på ti sifre).
- **KID**: derived from the invoice number (by default 8 digits + MOD10 check; the bank agreement can set length and MOD11, see «KID krever bankavtale»,
  `regnmed-core::invoice::invoice_kid`), unique per company. OCR
  innbetalinger resolve their invoice by KID at import and the payment
  list shows which invoice each payment settles (auto-*posting* of
  payments is a later, opt-in step — the bank statement is the posting
  source until then, avoiding double-posting).
- **Posting**: debit receivable (with the customer — hash v2 covers the
  party), credit each revenue line with its VAT code, credit summed VAT.
  Line VAT uses the dated rate valid on the invoice date. Amounts:
  integer øre, `quantity_milli × unit_price_ore / 1000` rounded half
  away from zero.
- **Kreditnota**: same lines negated (signs flow through the whole
  computation), `credits_invoice_id` links the pair, and the two
  receivable entries are auto-matched in reskontro for whatever remained
  open. An invoice is credited at most once, and never while it is written
  off: both are checked inside the issuing transaction, where the invoice
  counter makes credit notes take turns, so two requests at once cannot
  both get through. The match is made in that same transaction under the
  customer's lock, so a payment recorded meanwhile waits and finds nothing
  open: a kreditnota is issued AND matched, or not at all.

## Salgsdokumentet som PDF (#32)

- **Deterministic, hand-rolled renderer** (`regnmed-core::pdf` +
  `fakturapdf`): the three standard PDF fonts (no embedding),
  WinAnsi/CP1252 for æøå og typografi, ~3 KB per invoice, no rendering
  engine (frugality). Same input → byte-identical output forever.
- **Stored at issue time, in the issuing transaction**, as an
  attachment on the invoice's voucher — the document the customer
  receives is part of oppbevaringen from the moment the invoice exists,
  hash-checked on every download like all dokumentasjon. Serving is a
  DB read; nothing renders on the request path.
- Contents per bokføringsforskriften §5-1-1: nummer/dato, selger med
  orgnr (påtegningene under), kjøper, **leveringstidspunkt (og -sted)**,
  linjer, mva spesifisert i NOK per sats, forfall, KID og kontonummer.
  **Begge parters adresse er påkrevd** (§5-1-2) — utstedelsen nekter
  uten dem, siden fakturaen er uforanderlig i det den finnes og et
  manglende felt bare kan rettes ved å kreditere og gjøre om.

### Registreringsstatus (§5-1-2, #81)

"MVA" etter orgnr og påtegningen "Foretaksregisteret" hører til
REGISTRERINGEN, ikke til dokumentet. De ble utledet — `vat_ore != 0`
respektive `orgform in (AS, ASA)` — og begge utledningene er gale i
vanlige tilfeller: en registrert selger som fakturerer eksport eller
fritatt omsetning fikk ingen "MVA", og ANS/DA, NUF og næringsdrivende
ENK er registreringspliktige i Foretaksregisteret uten å være AS.

Statusen er nå lagret i `company_registrering` (migration 0056),
**datert og innsettings-bar** etter mønsteret fra sats og vat_rate:
oppslag = nyeste rad med `valid_from <= dokumentets dato`. Dateringen
er ikke teoretisk — tilbud og ordrebekreftelser rendres *on demand*, så
uten den ville et gammelt tilbud fått dagens status neste gang noen
lastet det ned.

- **Onboarding** henter begge flaggene og forretningsadressen fra
  Enhetsregisteret (`kilde='brreg'`).
- **Korrigering**: `POST …/settings/registrering` (admin) skriver en ny
  datert rad; den forrige blir stående som det som gjaldt da. Én rad
  per dato: samme status på nytt er en no-op, men en ANNEN status for en
  dato som alt har en rad nektes med datoen i meldingen. Før svarte den
  OK og forkastet endringen i stillhet (`on conflict do nothing`), så en
  rettelse samme dag ble aldri lagret.
- **Eksisterende selskaper** ble backfillet med den gamle utledningen
  løftet fra per-dokument til per-selskap, merket `kilde='migrert'` —
  en ANTAKELSE, og portalen ber om at den bekreftes.
- Ingen rad = ingen påtegning: vi hevder ikke en registrering vi ikke
  har belegg for.

Det samme oppslaget styrer `cac:PartyTaxScheme` i EHF-en.

Fra #99 styrer det også om en mva-kode kan brukes i det hele tatt —
ikke bare hva dokumentet SIER, men hva det får gjøre. Regelen står i
docs/mva.md.

### KID krever bankavtale (#104)

KID er ikke en egenskap ved fakturanummeret, men ved en **OCR-/KID-avtale
med banken**. regnmed regnet før ut en KID for hver faktura og trykte
den alltid — og en KID på et salgsdokument er en INSTRUKS til betaleren
om hvordan betalingen skal merkes. Uten avtale kan den instruksen ikke
følges: betalerens bank tilbyr ikke KID mot kontoen, eller avviser
betalingen.

Det traff det første ekte selskapet som fakturerte i regnmed — et
nystartet AS har sjelden OCR-avtale fra dag én.

Statusen er lagret på selskapet (`company.kid_avtale`, migrasjon 0061),
redigerbar stamdata ved siden av `bank_account`, og **av som standard**:
vi hevder ikke en bankavtale vi ikke har belegg for, samme regel som
registreringsstatusen over. Uten avtale:

- faktura- og kreditnota-PDF-en skriver ingen KID-linje
  (`FakturaPdfInput.kid` er `Option<String>`),
- purringen gjentar ingen KID,
- EHF-en bærer ingen `cbc:PaymentID`.
- e-posten som sender fakturaen gir ingen KID, men ber betaleren merke
  betalingen med fakturanummeret, som PDF-en. Den ga KID-en uansett
  avtale fram til #92 — det ble funnet da e-postteksten ble skrevet om
  for dokumentspråket. Her gjelder selskapets avtale slik den er NÅR
  e-posten sendes; den lagrede PDF-en er fortsatt dokumentet.

`invoice.kid` BEREGNES OG LAGRES uansett: OCR-importen slår opp faktura
*på* KID (#7), så verdien må finnes selv når dokumentet ikke viser den.
Det samme gjelder den lagrede purreraden — det er gjengivelsen som
utelater KID-en, ikke regnskapet som glemmer den.

Dokumentet er låst ved utstedelse, så en faktura utstedt før avtalen
kom får aldri KID påtrykt i ettertid. Avtalen krysses av i
Firmaopplysninger, og bør settes FØR første faktura.

**Bankavtalen bestemmer også formatet.** En OCR-/KID-avtale fastsetter
KID-ens lengde (4–25 tegn, kontrollsifferet medregnet) og
kontrollsiffermetoden (MOD10 eller MOD11). Betalerens bank kjenner ikke
igjen en KID som ikke følger avtalen. regnmed laget før alltid 9 tegn
med MOD10. Nå står formatet på selskapet (`company.kid_length`,
`company.kid_check`, migrasjon 0125) og settes i Firmaopplysninger
sammen med avtalen:

- uten lengde brukes standarden: fakturanummeret fylt ut til 8 siffer,
  pluss kontrollsiffer (9 tegn, som alle fakturaer fra før har),
- med lengde fylles nummeret ut til lengde − 1 siffer; et
  fakturanummer som ikke får plass, NEKTES ved utstedelse med beskjed om
  å avtale en lengre KID, i stedet for å trykke en KID banken avviser.
  Lengden nektes allerede når den settes hvis NESTE fakturanummer ikke
  får plass (`check_kid_format`), og det samme gjelder et startnummer
  for serien (`set_invoice_series_start`). En kreditnota nektes aldri av
  dette: ingen betaler mot dens KID, så den får standardformatet i
  stedet for å sperre en rettelse,
- MOD11 med rest 1 gir kontrollsifferet `-`. Det er OCR giro-regelen
  (Mastercard Payment Services' KID-side), og alternativet, å hoppe
  over nummeret, er umulig når fakturanummerserien er uten hull.
  Mottakersiden (`kid::is_valid`) godtar derfor `-` for MOD11, og
  KID-oppslaget fra banklinjen beholder en avsluttende `-`.

Formatet gjelder bare mens avtalen er krysset av, og bare fakturaer
utstedt etterpå: en utstedt KID flytter seg aldri. Kjernen ligger i
`regnmed-core::invoice::invoice_kid` og `regnmed-core::kid::with_check`.

**Avtalen gjelder én konto.** Endres kontonummeret, krysses
`kid_avtale` av med mindre samme forespørsel sier at avtalen gjelder
(`update_company_settings`; samme konto skrevet med punktum er ingen
endring). Portalen krysser av boksen idet kontonummeret endres, så
brukeren må bekrefte at den nye kontoen også har avtale. Testen står i
`tests/grupper/faktura_pdf.rs`
(`kid_is_printed_only_when_the_bank_agreement_exists`).

### Leveringstidspunkt (§5-1-1 nr. 4, #81)

The forskrift requires *when* the ytelse was delivered on every
salgsdokument, and it is **not** the same fact as the invoice date —
anything billed in arrears separates them. `InvoiceDraft.delivery_date`
is therefore not an `Option`: every caller has to decide. The choices
in the tree today:

| Path | Leveringsdato |
| --- | --- |
| `POST …/invoices` | `leveringsdato` in the request; omitted = the invoice date (the default is declared at the boundary, and the portal always sends it) |
| Timer → faktura | the **last day worked** among the billed hours — that is when the ytelse was complete, often weeks before billing |
| Kombinert faktura (varer + timer) | the caller's date, unless hours were worked later; then the later one wins, so the document cannot claim delivery before the work happened |
| Ordre → faktura | `leveringsdato` on the request; omitted = the invoice date |
| Repeterende faktura | the period's own start date (`neste_dato`) |
| Kreditnota | the **original** invoice's delivery date — it credits that delivery; dating it today would assert a delivery that never happened |
| Tilbud / ordrebekreftelse | none: nothing is delivered yet, and these are not salgsdokumenter |

The database column is **nullable, deliberately**: invoices issued
before #81 have no recorded delivery date, and backfilling them with
the invoice date would invent a legal fact on an immutable document.
That history stays visibly incomplete; the requirement is enforced at
issue time instead. In EHF the field is `cac:Delivery/cbc:ActualDeliveryDate`
(BT-72) — omitted entirely rather than guessed when absent.
### Deres referanse (EN 16931 BT-10, #221)

The buyer's own reference — an order number, a department, a contact
person — is what public and larger private buyers route an incoming
invoice on. It is stored **on the invoice at issue**
(`invoice.buyer_reference`, migration 0084, insert-only like the rest of
the row), printed on the PDF as «Deres ref.» and carried in the EHF as
`cbc:BuyerReference`.

| Path | Reference |
| --- | --- |
| `POST …/invoices` | `buyer_reference` in the request |
| Repeterende faktura | the template's own (`buyer_reference` on create/update; "Gjenta denne" copies the invoice's) — one per contract |
| Tilbud → ordre → faktura | the tilbud's own, copied to the ordre and on to the invoice |
| Any of the above without one | the customer's **standing** reference (`party.buyer_reference`, set with `PUT …/parties/{pid}/contact`) |
| Kreditnota | **exactly** the original's — none if the original had none; it never picks up a standing reference the invoice did not carry |

At most **70 characters**, refused rather than cut (a cut reference
routes nowhere), checked in the code and by the database. The
reference is printed on one line of the stored PDF. Setting the
standing reference is the same single statement as the rest of the
contact update, so a refused reference (on a supplier, or too long)
leaves the address, e-mail and account number untouched as well.

PEPPOL-EN16931-R003 requires a buyer reference or an order reference
in every EHF. An invoice with neither falls back to **our customer
number** in BT-10: the document stays valid, but a buyer that routes on
its own reference (the public sector does) cannot use it. Invoices
issued before #221 carry no reference and keep that content.

- **Kontaktinfo** (migration 0019, editable master data, never hashed):
  company address/kontonummer/selskapsform via
  `GET/PUT /companies/{id}/settings` (PUT is admin-only). The company
  kontonummer is MOD11-checked before it is stored, like a party's: it
  is printed on every invoice and reminder as where to pay, and a typo
  there used to be accepted. It is kept as typed (`1234.56.78903`); party
  address/e-mail via `PUT …/parties/{pid}/contact`. Portal:
  Firmaopplysninger under Administrasjon, Kontaktinfo on the party page.
- Purringer/inkassovarsler render their stored text deterministically
  to PDF on demand (`?format=pdf`, docs/purring.md).

### Dokumentspråk (#92)

Mottakeren skal kunne lese hva hun betaler for. En kunde i utlandet kan
derfor få salgsdokumentene på **engelsk**; bokmål er standarden.

| Hvor | Språk |
| --- | --- |
| Kunden | `party.language` (`nb`/`en`, migrasjon 0128) — redigerbar kontaktinfo, aldri hashet, satt med `PUT …/parties/{pid}/contact` (`language`). Bare en kunde har et dokumentspråk |
| Fakturaen | `language` i `POST …/invoices` overstyrer; uten den gjelder kundens. Lagres i `invoice.language` **ved utstedelse**, sammen med den lagrede PDF-en — app-rollen har ingen UPDATE på fakturaen, så en senere endring hos kunden flytter aldri et utstedt dokument |
| Kreditnota | **alltid originalens** språk, uansett hva kunden er satt til nå |
| Purring og inkassovarsel | fakturaens språk; teksten lagres ved registrering som før (docs/purring.md) |
| E-post med faktura/purring | fakturaens språk |
| Tilbud og ordrebekreftelse | rendres ved forespørsel, så de følger kundens språk slik det er nå |

To ting oversettes **ikke**, med vilje:

- Påtegningene «MVA» etter organisasjonsnummeret og
  «Foretaksregisteret» (bokføringsforskriften §5-1-2) står slik
  forskriften skriver dem, også på et engelsk dokument.
- Inkassovarselets tekst siterer inkassoloven §9 og gis på norsk. Et
  engelsk inkassovarsel innleder den med én engelsk setning som sier at
  den bindende teksten følger på norsk. Lovhenvisningene i purringen
  (forsinkelsesrenteloven §2, inkassoforskriften §1-2) står også
  uoversatt.

Tall følger språket: `1 234,50` / `25 %` på bokmål, `1,234.50` / `25%`
på engelsk. Datoene er ISO (`2026-12-08`) på begge. Bokføringen er den
samme uansett språk — bare dokumentet endres. EHF-en er strukturert
data og har ikke språk.

Ingen i18n-rammeverk: `regnmed-core::language::Language` og én
ordtabell per layout (`fakturapdf::Labels`, purringteksten i
`reminders::render_document`, e-postteksten i `regnmed-db::dispatch`).
Portalens eget UI-språk er en annen sak (brukerpreferanse) og hører
ikke hit.

### Rabatt på linjen (#94, §5-1-1 nr. 5)

Salgsdokumentet skal vise vederlaget, og en avtalt rabatt er en del av
det. En linje kan derfor bære en **prosentrabatt** (`rabatt_bp` på
linjen i `POST …/invoices`, tilbud/ordre og repeterende maler) i
**basispunkter**: 1000 = 10 %, 1250 = 12,5 %, 0–10000. Ingen flyttall.

| Hvor | Hva |
| --- | --- |
| Beløpet | listepris × antall, minus rabatten avrundet halvt bort fra null (`regnmed-core::invoice::discount_ore`, samme avrunding som mva-en). Mva regnes av nettoen. Linjenettoen lagres, så summen av linjene er fakturaens netto på øret |
| Bokføringen | uendret: nettoen posteres på inntektskontoen, slik den ville vært med en lavere pris. Rabatten er ikke en egen postering |
| PDF-en | kolonnen «Rabatt» (prosenten) mellom pris og mva, **bare når en linje har rabatt** — en faktura uten rabatt ser ut som før. Prisen er listeprisen, beløpet er nettoen |
| EHF-en | `cac:AllowanceCharge` på linjen (`ChargeIndicator` false, årsakskode 95 «Rabatt», prosent, beløp og grunnlag); `PriceAmount` står som listepris (PEPPOL-EN16931-R120) |
| Kreditnota | kopierer rabatten fra originalen, så den krediterer nettoen som ble fakturert |
| Tilbud → ordre → faktura, maler | rabatten følger linjen hele veien |

**Kundens standardrabatt** (`party.default_discount_bp`, migrasjon 0132;
`standard_rabatt_bp` i `PUT …/parties/{pid}/contact`) er et **forslag**:
portalen fyller den inn på nye linjer når kunden velges, og brukeren kan
endre den per linje. Den er redigerbar kontaktinfo, aldri hashet, og
serveren leser den aldri når en linje lagres — linjen bærer det som ble
sendt. Å endre standardrabatten flytter derfor ingen utstedt faktura,
tilbud eller mal. Bare en kunde har standardrabatt.

### Logo og dokumenttekster (#93)

Salgsdokumentet kan bære selskapets **logo** og en **fri tekst** under
summene (betalingsbetingelser, leveringsvilkår, en takk). Layouten er den
samme; logoen og tekstene er data, ingen malmotor.

**Logoen** (`company_logo`, migrasjon 0137) lastes opp som PNG eller JPEG
(`PUT …/settings/logo`, rå bytes, høyst 2 MB, admin) og gjøres klar for
PDF-skriveren **én gang, ved opplasting** (`regnmed-core::image`):

| Format | Hva som lagres |
| --- | --- |
| JPEG | filen uendret, bakt inn som `DCTDecode`; bare headeren leses (bredde, høyde, 1 eller 3 fargekanaler). CMYK nektes |
| PNG | dekodet til 8-bits gråtone eller RGB og komprimert på nytt (`FlateDecode`). Gjennomsiktighet legges på **hvitt**, papiret logoen står på — et PDF-bilde har ingen alfa uten en egen maske. 16 bit og interlacing nektes |

En fil skriveren ikke kan bake inn nektes ved opplasting, ikke ved første
faktura. Største bilde er 4000 piksler på hver side og 4 millioner piksler
i alt, så en dekompresjonsbombe ikke når API-ets minnebudsjett, og
logoen får legge høyst 512 kB til hver PDF — hver utstedte faktura lagrer
sin egen kopi, så en logo i fotostørrelse ville blitt mangedoblet i
arkivet og i hver e-post.
Skriveren (`regnmed-core::pdf`) legger de lagrede bytene inn som de er og
holder seg deterministisk; bildeobjektene står sist i filen, så et
dokument uten logo er byte for byte som før. Logoen plasseres øverst til
venstre i en boks på 160 × 40 pt med sideforholdet bevart, og selgerblokken
flyttes 16 pt ned.

Fordi faktura-PDF-en **lagres ved utstedelse**, endrer en ny logo aldri en
utstedt faktura eller kreditnota — det er hele grunnen til at dette er
trygt. Tilbud og ordrebekreftelse rendres på forespørsel og får logoen
selskapet har nå, slik de allerede får dagens firmaopplysninger.

**Dokumentinnstillingene** står i `GET/PUT …/settings`:

| Felt | Hva |
| --- | --- |
| `forfall_dager` | forfallet portalen foreslår på en ny faktura (0–365, standard 14) |
| `fakturatekst`, `tilbudstekst` | teksten portalen fyller inn i skjemaet for ny faktura og nytt tilbud |
| `eposttekst` | et avsnitt over hilsenen i hver faktura som sendes på e-post |
| `har_logo` | om selskapet har en logo |

Innstillingene er **forslag**: portalen fyller dem inn, og dokumentet
lagrer det brukeren lot stå (`tekst` på `POST …/invoices`, `POST/PUT
…/quotes`, `POST …/orders`; tom tekst = ingen). Serveren leser aldri
innstillingen når et dokument lagres, så en endret standardtekst flytter
ingen faktura eller tilbud. Teksten lagres på dokumentet
(`invoice.document_text`, `salgsdokument.document_text`); på fakturaen er
den fast med resten av fakturaen. En ordre har ingen egen standardtekst:
den arver teksten fra tilbudet kunden godtok. Tekstene er høyst 2000 tegn
og brytes på ord i PDF-en. E-postteksten er selskapets egen og sendes
uoversatt også med en engelsk faktura.

## E-postutsendelse (#32)

- **One rail for all outbound mail**: regnmed publishes to the same
  JetStream stream regnid's mail workers consume (`REGNID_MAIL` /
  `regnid.mail.send` — a wire contract; regnid's `OutboundMail` gained
  serde-defaulted `reply_to` + base64 `attachments` for it). SMTP/Brevo
  stay configured in exactly one place, the worker.
- **Sending is an explicit human action**, except the reminders of a company
  that has turned on automatisk purring (docs/purring.md) (portal Send buttons, or
  `POST …/invoices/{iid}/send` / `POST …/reminders/{rid}/send`, both
  bokforing+). An invoice send answers `202` with a `job_id`: `regnmed
  work` chooses EHF or e-mail and sends it (docs/efaktura.md §3.1), and
  the outcome is in `GET …/jobs/{job_id}`. Recipient defaults to the party's stored e-mail,
  overridable per send; **reply-to is the company's own address**
  (settings), never regnmed's.
- **Insert-only utsendelseslogg** (migration 0020): who sent what to
  whom, when. The log id doubles as the queue's `Nats-Msg-Id`, so a
  retried publish deduplicates in the stream — the log row and the
  queue message are the same event. `GET …/invoices/{iid}/utsendelser`.
- The attached PDF is the stored salgsdokument (hash-checked on read) —
  the mail carries byte-exactly what oppbevaringen holds.
- Unconfigured rail (no `NATS_URL`) → the endpoints answer with a clear
  message instead of pretending.

## Repeterende faktura (#30)

- **A template is a plan, not evidence**: customer + lines + intervall
  (månedlig/kvartalsvis/årlig) + neste/slutt-dato, ordinary editable
  data. Nothing regnskapsmessig exists until generation.
- **Generation adds no posting semantics**: it issues a NORMAL invoice
  through the existing path — gap-free number, KID, posting, PDF, all
  in one transaction — with `{måned}`/`{år}` in line texts interpolated
  to the generated period ("Husleie august 2026"). Month arithmetic
  clamps into shorter months (31. jan + 1 mnd = 28. feb).
- **Idempotent and atomic**: the template row is locked, the invoice +
  run-log row + neste_dato advance commit together, and a partial
  unique index makes a period impossible to generate twice — even
  under concurrent runs. Failures roll back, log a failure row
  (insert-only log), and leave neste_dato untouched for retry. A
  template several periods behind catches up.
- **Driven by the daily CronJob** (`regnmed generate-invoices`,
  deploy/base — same pattern as anchoring); the portal's "Generer nå"
  is the same code path. `merk_utsendelse` MARKS the generated invoice
  for sending in the run log — the send itself stays a human click.
- Templates are deactivated, never deleted, once they have runs (FK
  enforces it).

| Endpoint | Purpose |
| --- | --- |
| `GET/POST /companies/{id}/invoice-templates` | list / create (`from_invoice_id` = "gjenta denne") |
| `PUT …/invoice-templates/{tid}` | edit incl. lines and aktiv |
| `POST …/invoice-templates/{tid}/generate` | generate every due period now |
| `GET …/invoice-templates/{tid}/runs` | the insert-only generation log |
| `GET/POST /companies/{id}/bulk-invoices` | massefakturering (#95): list runs / plan one (`party_nos`, `invoice_date`, `due_date`, `leveringsdato`, `tekst`, `lines`) — issues nothing; answers with the plan |
| `GET …/bulk-invoices/{run}` | the plan: per-invoice totals, lines, and per customer `has_address`, `invoice_no` or the last `error` |
| `POST …/bulk-invoices/{run}/issue` | issue to every customer in the run without an invoice; `issued`/`failed` counts plus the plan |

## Massefakturering (#95)

Repeterende faktura gjentar over TID for én kunde; massefakturering går i
BREDDEN: samme faktura til mange kunder på én gang — kontingent til
medlemmene, årsavgift til hele kundelisten.

- **En kjøring er en lagret plan** (`bulk_invoice_run`, migrasjon 0138):
  fakturadato, forfall, leveringsdato, tekst, linjene og kundene den
  fakturerer. Planen skrives én gang og endres aldri (innsettings-bare
  tabeller med triggere). Å lage den utsteder INGENTING og bruker ingen
  nummer, så portalen viser hvem som får hva før noe utstedes. Linjene
  sjekkes allerede her (mva-kode, sats på fakturadatoen, positiv sum), og
  ukjente kundenummer nektes med nummeret navngitt. Høyst 500 kunder per
  kjøring.
- **Utstedelse** gir hver kunde en VANLIG faktura gjennom
  `create_invoice_in` — eget gap-fritt fakturanummer, egen KID, egen PDF,
  eget bilag — i én transaksjon per kunde, slik at én manglende adresse
  ikke stopper de andre. Kundens faste referanse og dokumentspråk
  gjelder som på enhver faktura.
- **Ingen faktureres to ganger av samme kjøring.** Hvert forsøk logges
  (`bulk_invoice_run_item`: fakturaen, eller grunnen til at det ikke ble
  noen), og en delvis unik indeks på (kjøring, kunde) der en faktura
  finnes gjør en ny faktura til samme kunde umulig i databasen. Å utstede
  kjøringen på nytt etter en feil fakturerer derfor bare dem som mangler,
  også om to kall kommer samtidig (de serialiseres på kjøringens rad).
- **Utsendelse er en egen handling**, som etter #32: kjøringen lager
  fakturaene, et menneske sender dem fra fakturalisten.

Ikke bygget: lagrede kundegrupper (utvalget gjøres i skjemaet, med søk og
«velg alle viste»), produktvelger og rabatt i gruppeskjemaet (API-et tar
`produkt` og `rabatt_bp` på linjene som ellers), og utsendelse av hele
kjøringen med ett trykk.

## Tilbud → ordre → faktura (#31)

- The commercial chain BEFORE the invoice lives **outside the ledger**:
  nothing posts, tilbud are freely editable until akseptert/avslått, an
  ordre is a frozen confirmation. Both reuse the invoice line model, so
  conversion is lossless.
- **Own gap-free number series per kind** (same counter pattern as
  invoices) — a rejected tilbud is history, not a hole.
- **One-way statuses**: tilbud utkast → sendt → akseptert | avslått
  (accepting straight from utkast is allowed); ordre bekreftet →
  fakturert | lukket, and fakturert → bekreftet only when a credit note puts
  something back. At most one ordre per tilbud (unique index); converting an
  ordre runs the NORMAL atomic invoice path (number, KID, posting,
  stored PDF) and links the chain tilbud → ordre → invoice — the ordre
  status flip and the invoice commit together.
- **Delleveranser**: en ordre kan faktureres etter hvert som den leveres.
  `lines` på `POST …/orders/{oid}/invoice` sier hvilke linjer og hvor mye
  (`line_no`, `quantity_milli`); utelatt betyr alt som gjenstår. Hva hver
  faktura tok av hver ordrelinje står i `order_line_invoiced` (migrasjon
  0162, bare innsetting), og resten BEREGNES av den, aldri lagret.
  Ordreraden låses i fakturatransaksjonen, så to samtidige kall kan ikke
  ta det samme; mer enn det som gjenstår nektes. Ordren er `fakturert`
  først når ingenting gjenstår. Dette er for det som ER levert: en faktura
  med mva før levering er ikke lov (bokføringsforskriften § 5-2-6), og en
  forhåndsbetaling føres som forskudd (under).
- **Kreditert ordrefaktura**: en faktura som er kreditert, teller ikke mot
  ordren, så det den tok, kan faktureres på nytt. Raden i
  `order_line_invoiced` blir stående; resten beregnes uten de krediterte.
  En `fakturert` ordre blir `bekreftet` igjen i samme transaksjon som
  kreditnotaen, og ordreraden låses først, så en faktura som fullfører
  ordren samtidig, ikke kan la den stå som `fakturert`. En lukket ordre
  forblir lukket. Skal varene ikke faktureres på nytt, lukkes ordren.
- **Lukket ordre**: skal resten aldri leveres, lukkes ordren med
  `POST …/orders/{oid}/close` (status `lukket`, migrasjon 0163). Det går
  også før noe er fakturert. Fakturaene som er laget, blir stående og er
  fortsatt koblet til ordren, og det som ikke ble fakturert, vises av
  antallene på linjene. Enveis: en lukket ordre kan verken faktureres
  eller åpnes igjen, og tilbudet den kom fra får ikke en ny ordre. En
  lukking som treffer samtidig med en faktura, venter på ordreraden og
  ser statusen fakturaen etterlot.
- **PDF on demand**: TILBUD/ORDREBEKREFTELSE rendered from current
  state with the same layout (no KID, no betalingsinformasjon — not
  payable); the stored, hash-verified document arrives with the
  invoice.

| Endpoint | Purpose |
| --- | --- |
| `GET/POST /companies/{id}/quotes`, `PUT …/{qid}` | tilbud; edit while utkast/sendt |
| `POST …/quotes/{qid}/status` | sendt \| akseptert \| avslatt |
| `POST …/quotes/{qid}/order` | akseptert tilbud → ordre (lines copied) |
| `GET/POST /companies/{id}/orders` | ordrer (direct creation allowed) |
| `POST …/orders/{oid}/invoice` | ordre → faktura (ordinary path), alt eller en del |
| `POST …/orders/{oid}/close` | lukk en ordre der resten ikke skal leveres |
| `GET …/quotes/{qid}/pdf`, `…/orders/{oid}/pdf` | on-demand documents |

## Not yet (deliberate)

- **EHF dispatch** arrives with the Peppol access point (issue #14).
- Proration and seat-based metering — templates are fixed lines first.
- Rabatt som fast kronebeløp per linje (#94 tilbød det som alternativ) —
  bare prosent i v1. En kronerabatt kan føres som en negativ linje.

Purring, forsinkelsesrente og inkassovarsel: shipped — docs/purring.md.

## Web API (mutations require bokforing)

| Endpoint | Purpose |
| --- | --- |
| `POST /companies/{id}/invoices` | issue (party_no, dates, lines; defaults: journal GL, receivable 1500, VAT 2700, account 3000, quantity 1). Optional `timer_entry_ids`: selected unbilled hours appended as hour lines per (prosjekt, sats) and marked fakturert in the SAME transaction — one invoice carries products and hours (docs/timer.md; requires `TIMER_FAKTURER`, NOK only). Optional `expenses: [{expense_id, treatment}]`: billable expense claims rebilled as `resale` (cost + 25 % mva) or `disbursement` (outside the mva base), locked in the same transaction (docs/utlegg.md «Viderefakturering»; requires `UTLEGG_LES_ALLE`, NOK only, not on kontantsalg) |
| `GET /companies/{id}/invoices?status=&q=&limit=&offset=` | list with reskontro remaining and a DERIVED `status` per invoice (`open`, `overdue`, `paid`, `credited`, `credit_note` — computed in SQL from the reskontro and the due date, never stored). `status` filters (`open` = open or overdue, `credit` = kreditnotaer and what they credit), `q` matches an exact invoice number or KID or part of the customer's name, `limit` (≤ 200) pages newest first. The response carries `total` and per-status `counts` for the filter. Without `limit`: every invoice, oldest first, as before. `open=true` keeps its old meaning (anything with a remainder, kreditnotaer included) |
| `GET /companies/{id}/invoices/{iid}` | one invoice: header, status, the stored lines (`net_ore`/`vat_ore` as issued), the kreditnota link either way, the customer's e-mail, the voucher it was posted on (`voucher_id`, `voucher`) and `settlements` — every payment and kreditnota matched against the receivable, each with its voucher |
| `POST /companies/{id}/invoices/{iid}/payments` | record a payment by hand (`dato`, `belop_ore`, `konto` 19xx, default 1920): one voucher money-account / receivable WITH the party, matched against the invoice in the same transaction under the party's reskontro lock. Requires `FAKTURA_SKRIV` and `BILAG_BOKFOR`; refuses more than is open, a date in the future, a non-19xx account and a kreditnota; a currency invoice also needs `valuta_cent`, and the exchange difference is posted in the same transaction (docs/valuta.md); `?preview=true` answers the result and posts nothing; the attestation policy governs it like any manual voucher |
| `POST /companies/{id}/invoices/{iid}/refunds` | record money paid back to the customer, on a kreditnota whose invoice was already paid. Same body, rights, rules, `?preview=true` and answer as `/payments`, with the money going out: receivable WITH the party / money account, matched against the kreditnota. Refuses more than the customer has coming, and an ordinary invoice; `/payments` in turn refuses a kreditnota, so money is never booked the wrong way by aiming at the wrong document. `remaining_ore` is negative while something is left |
| `GET /companies/{id}/quotes/{qid}` | a tilbud's or ordre's lines as stored (product by number), for editing |
| `POST /companies/{id}/invoices/{iid}/credit-note` | full kreditnota |
| `GET /companies/{id}/invoices/{iid}/pdf` | the stored salgsdokument (hash-checked) |
| `GET/PUT /companies/{id}/invoices/series` | nummerserien: `next_number`, `first_number` (+ `first_number_set_by`/`_at`), `started`. PUT `{first_number}` setter neste fakturanummer før første faktura (`FAKTURA_SKRIV`; nektes når serien er i gang) |
| `GET/PUT /companies/{id}/settings` | firmaopplysninger for the PDF and the document settings (#93): `forfall_dager`, `fakturatekst`, `tilbudstekst`, `eposttekst` (PUT admin-only; a refused value saves nothing) |
| `GET/PUT/DELETE /companies/{id}/settings/logo` | the logo (#93): PUT takes the raw PNG/JPEG (admin, ≤ 2 MB), GET serves it as uploaded |
| `PUT /companies/{id}/parties/{pid}/contact` | party address/e-mail |

## I portalen

Faktura-seksjonen er bygget rundt fakturalisten (#/c/{id}/faktura): status
per faktura, søk og filter i adressen, hver rad åpner fakturaen
(#/c/{id}/faktura/{iid}) der alle handlingene bor og det naturlige neste
steget er primærknappen — send en usendt faktura, purre en forfalt.
**Ny faktura** (#/c/{id}/faktura/ny) tar så mange linjer som trengs og
viser summen mens man skriver. Før første faktura viser den hvilket
nummer fakturaen får, med «Fortsett nummerserien fra et annet system»
(`SeriesStart.svelte`); etter første faktura er kortet borte. Summen speiler `regnmed-core`s
avrunding (`invoiceMath.js`, testet mot de samme tilfellene), men med
dagens satser — serveren regner på nytt med satsen på fakturadatoen når
fakturaen utstedes, og det er dens tall som står på fakturaen. Forfall
følger fakturadato + 14 dager til brukeren endrer det; det finnes ennå
ingen lagret betalingsfrist per selskap eller kunde. Utstedelse viser en
oppsummering først, fordi en utstedt faktura aldri kan endres.

**Ingenting i Faktura utsteder en faktura uten at brukeren har sett
kunden og beløpet og bekreftet.** Det gjelder alle veiene inn: ny
faktura, ufakturerte timer (kunden er aldri forhåndsvalgt «første i
listen» — bare foreslått når timene selv sier hvem de tilhører),
ordre → faktura og «Lag forfalte nå» på repeterende fakturaer. Etter
utstedelse lander brukeren på fakturaen, der «Send til kunde» er neste
steg. Et avslått tilbud kan ikke tas opp igjen, og spør derfor også.

**Registrer tilbakebetaling** står på kreditnotaen når fakturaen alt var
betalt, så kunden har penger til gode. Det er samme skjema og samme
bokføring som en innbetaling, med pengene ut. Beløpet bokføres når det er
betalt; regnmed sender ikke betalingen.

**Registrer innbetaling** står på fakturaen for penger som ikke kommer
gjennom bankavstemmingen — kontant, Vipps, en enkeltinnbetaling. Den
bokfører bilaget og avstemmer det mot fakturaen i én transaksjon
(API-raden over), og fakturasiden viser deretter **Innbetalinger og
kreditering**: hver post som har gjort opp fakturaen, med bilaget den er
bokført på, og bilaget fakturaen selv er bokført på — sporbarheten
fakturaen → betaling → bilag og tilbake er ett klikk hver vei
(bokføringsloven §4 nr. 7).

Purringen registreres bare slik den ble forhåndsvist: endres et valg
etter forhåndsvisningen, forkastes den, og «Registrer» må vente på en ny.
Etter registrering tilbys «Send til kunde» med en gang.

Tilbud har så mange linjer som trengs og kan endres så lenge de er
utkast eller sendt (`GET`/`PUT …/quotes/{qid}`).

## Where it is tested

- Dokumentspråket (#92): `regnmed-core::fakturapdf`
  (`an_english_invoice_reads_in_english` — engelske ord og tall,
  påtegningene urørt), `regnmed-core::reminders`
  (`an_english_reminder_reads_in_english_and_keeps_the_law_norwegian`,
  og `the_bokmal_amount_column_is_unchanged` som fester bokmålskolonnene
  tegn for tegn) og `regnmed-api/tests/grupper/faktura_pdf.rs`
  (`an_english_customer_gets_english_documents_fixed_at_issue`: ukjent
  språk nektes før noe lagres, kundens språk gjelder, overstyring per
  faktura, PDF-en flytter seg ikke når kunden bytter tilbake, og
  kreditnota, purring og begge e-postene følger fakturaen. Sett feile
  med kreditnotaens språkarv fjernet).
- `regnmed-core/src/invoice.rs` — line/VAT computation, rounding, KID
  validity, voucher balance with party, credit-note sign flip.
- Linjerabatten (#94): `regnmed-core::invoice`
  (`a_discount_comes_off_before_vat_and_flips_on_a_credit_note` —
  avrunding halvt bort fra null, mva av nettoen, kreditnotaen speiler),
  `fakturapdf` (`a_discount_gets_its_own_column_only_when_a_line_has_one`),
  `ehf` (`a_line_discount_is_a_line_allowance_on_the_list_price`, og den
  rabatterte fakturaen og kreditnotaen kjøres mot UBL-XSD-en og
  Peppol-Schematron-en) og `regnmed-api/tests/grupper/invoice.rs`
  (`a_line_discount_is_shown_posted_net_and_mirrored_by_the_credit_note`:
  rabatt over 100 % nektes, standardrabatten lagres på kunden, nettoen
  posteres, PDF og EHF viser rabatten, kreditnotaen krediterer nettoen).
  `salgsdokument.rs` og `invoice_template.rs` fester at rabatten følger
  tilbud → ordre → faktura og malen. Alle tre sett feile med rabatten
  nullstilt i kopien.
- `regnmed-api/tests/grupper/invoice.rs` (real Postgres, also CI) — the whole
  loop over HTTP: issue (12 500 kr, valid KID), failed attempt burns no
  number, chain verifies, OCR payment resolves the invoice by KID,
  kreditnota auto-settles, double-credit rejected — also when the two
  requests arrive at once (seen to issue two kreditnotaer with the check
  before the transaction), and a credited invoice cannot be written off.
  `a_payment_recorded_by_hand_settles_the_invoice` also queues a payment
  behind a kreditnota (seen to answer with an error for an issued
  kreditnota when the match had its own transaction).
  `a_migrated_company_continues_its_invoice_series`: en leser kan se
  serien men ikke sette den, 0 nektes, start på 1 (telleren på null) og
  retting før første faktura, første faktura bærer 2045 med KID-en fra
  2045, og etterpå nektes enhver flytting — sett feile.
  `a_payment_recorded_by_hand_settles_the_invoice`: a part payment in
  cash leaves the rest open and shows on the invoice with its voucher;
  overpaying, a non-19xx account, a future date and zero are refused
  with an actionable message; six simultaneous attempts at the rest
  settle it exactly once (the guarantee is the party lock — the harness
  does not reliably make the attempts overlap, so the test pins the
  outcome); the chain verifies.
  The invoice page answers with status `overdue` and the stored lines
  (another company's id is 404), and the list's filters are pinned:
  `status=credit` holds the kreditnota and the invoice it credits, newest
  first, `q` matches number or name, paging keeps the true `total`, and
  an unknown status is a 400. Kunderegisteret er festet i samme test: en
  kundes `overdue_ore` er lik den forfalte fakturaen, søk og sortering
  skjer i SQL, `GET …/parties/{pid}` og `?party_no=` på fakturalisten
  svarer for én kunde, og en ny kunde med ugyldig kontonummer avvises før
  den finnes (docs/reskontro.md).
- `ui/portal/src/sections/faktura/invoiceMath.test.js` — the form's
  running sum rounds exactly like `regnmed-core` (line amounts, VAT,
  minutes to hours).
- `regnmed-core/src/pdf.rs` + `fakturapdf.rs` — valid xref structure,
  WinAnsi encoding incl. CP1252 typografi, escaping, width-based right
  alignment, determinism, lovpålagt innhold, kreditnota variant,
  pagination.
- `regnmed-api/tests/grupper/faktura_pdf.rs` (real Postgres, also CI) —
  settings over the API, the PDF exists as a verified attachment the
  moment the invoice does, served with the kontaktinfo, kreditnota
  document, purring `?format=pdf`, settings PUT rejected for
  non-admins. `logo_and_document_texts_reach_the_documents` (#93): the
  settings round-trip, a refused value saves nothing, a file the writer
  cannot embed is refused at upload, the logo and the text reach the
  invoice and the quote, and after the logo is removed the quote has
  none while the issued invoice keeps its own.
- `regnmed-core/src/image.rs` — PNG transparency flattened onto white,
  palette and 1-bit depth, all five row filters undone, a JPEG kept as
  it is, and refusals (CMYK, 16 bit, too large, truncated, not an
  image). `fakturapdf.rs` pins where the logo and the wrapped text land.
- `regnmed-api/tests/grupper/salgsdokument.rs` (real Postgres, also CI) — the
  whole chain over HTTP: tilbud edited while utkast and read back for
  the editor (another id is 404), PDF without
  KID/betalingsinfo, one-way trapp, ordre copied losslessly (one per
  tilbud), fakturering through the ordinary path (chain + stored PDF
  verify, links carried), avslått path keeps the number series
  gap-free, direct ordre. Another test invoices an ordre in parts, closes
  one, and credits a part: the quantity is back, also when the credit note
  meets the invoice that finishes the ordre, and a closed ordre stays closed.
- `regnmed-api/tests/grupper/bulk_invoice.rs` (real Postgres, also CI) —
  a run is planned without issuing (unknown customer and a non-positive
  total refused, a repeated customer billed once), issuing bills those
  with an address and names why not the rest, issuing again bills only
  the one that was fixed, the partial unique index refuses a second
  invoice directly, and two issue calls at once still bill each customer
  once. Seen to fail with the already-billed check removed.
- `regnmed-api/tests/grupper/invoice_template.rs` (real Postgres, also CI) —
  template over the API, catch-up generation with periodetekst through
  the gap-free path (chain + attachments verify), idempotence, run log
  append-only and marked til utsendelse, deactivation respected,
  "gjenta denne" copies customer + lines.
- `regnmed-api/tests/grupper/utsendelse.rs` (real Postgres + a spawned
  `nats-server`, skips without either) — the send endpoint puts a real
  JetStream message on the rail in regnid's wire format (attachment
  base64-decodes back to the stored PDF, reply-to = company),
  the log records it, and an unconfigured rail answers clearly.
  regnid's own suite pins the wire format's backward compatibility.


## Kontantsalg (#89, bokføringsforskriften §5-3)

En **kontantfaktura** dokumenterer en ytelse som er betalt ved levering
— kort, Vipps eller kontanter. Dokumentet er et annet dokument, ikke en
faktura med et flagg: `DocumentType::CashInvoice` gir tittelen
KONTANTFAKTURA, «Betalt: <betalingsmiddel>» blant dokumentfaktaene, og
**ingen KID, ingen forfallsdato og ingen betalingsinformasjon**. Å be
noen betale det de allerede har betalt er ikke en skjønnhetsfeil, det er
et krav om betaling nummer to. Testen lister de forbudte strengene og
sjekker samtidig at en vanlig faktura beholder dem alle.

**Fordringen oppstår og gjøres opp i SAMME transaksjon.** Det ville vært
enklere å postere salget rett mot bank og hoppe over 1500 — og det er
nettopp det som ikke må skje: reskontro-doktrinen sier at en kundes
posteringer bærer en part, og en sidedør forbi den ville gjort
`subledger_check` (revisors avstemming) stille ufullstendig. Kravet
finnes, bærer parten på BEGGE sider, og den åpne posten lukkes i det
øyeblikket den oppstår.

`oppgjorskonto` oppgis av kalleren — 1900 kontanter, 1920 bank eller
kortinnløserens oppgjørskonto. Vi gjetter aldri hvordan noen ble betalt.

`POST /companies/{id}/invoices` med `kontant_betalingsmiddel` +
`oppgjorskonto` tar denne veien; uten dem er alt som før.

## Forskudd fra kunde (#90)

En faktura kan trekke inn forskudd kunden har betalt før leveringen
(`forskudd_ore` på `POST /companies/{id}/invoices`). Forskuddet flyttes
fra 2900 til kundefordringen i transaksjonen som utsteder fakturaen, så
kunden skylder nøyaktig resten og KID-en gjelder det som gjenstår. PDF-en
viser «Sum», «Innbetalt forskudd» og «Å betale»; EHF-en bærer
`cbc:PrepaidAmount`. Mva-en regnes av hele leveransen som før. En
kreditnota fører forskuddet tilbake til 2900. Registrering, regler og
skillet mot a-konto i bygg og anlegg: [reskontro.md](reskontro.md#forskudd-fra-kunde-90).
