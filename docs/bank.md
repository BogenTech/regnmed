# Bank reconciliation

Reconciliation proves that the ledger's bank account and the bank's own
records agree — bokføringsforskriften expects bankavstemming as part of
ajourhold, and unexplained differences are the classic audit finding.

## Connectivity tiers (how statements reach regnmed)

| Tier | Mechanism | Status |
| --- | --- | --- |
| 1. File upload | **camt.053** (ISO 20022) exported from any Norwegian nettbank — no bank agreement needed | **Implemented** |
| 1b. CSV upload | Bank CSV exports, layout auto-detected from headers | **Implemented** |
| 2. PSD2 / open banking | Account feeds through an aggregator (Enable Banking) — the add-on «Bankkobling» | **Built, on in RESTRICTED mode** (2026-11-19) — see «Bankkobling» below; the production app reaches only accounts we link ourselves (BogenTech's), so customers need a contract with Enable Banking first |
| 3. Direct filutveksling | SFTP/ISO 20022 agreements per bank or via Mastercard Payment Services (also OCR-giro, issue #16) | Later — per-customer onboarding |

All tiers feed the **same** reconciliation engine; only the transport
differs. A company card's statement is imported the same way, on the
card's own ledger account — also a credit card account in class 2,
which the account list then includes (docs/utlegg.md «Firmakort»). Building file-first was deliberate: it works for every customer
on day one with zero agreements.

## Bankkobling (tier 2, migration 0096, #70)

Kontoutdrag hentet fra banken i stedet for lastet opp. Det er TRANSPORT rundt
den samme motoren: det som kommer inn blir et vanlig `bank_statement` og
matches som en fil.

**Ikke bundet til én leverandør.** Alt leverandørspesifikt ligger bak
`regnmed-gov::bankfeed::BankFeed` (banker, start samtykke, økt, transaksjoner,
avslutt økt). API-et holder de konfigurerte leverandørene i prioritert rekkefølge
(`BankFeeds`), tilbyr bankene fra alle, tar en bank som flere har fra den første,
og hver kobling husker hvilken leverandør den ble laget gjennom
(`bank_connection.provider`, fritekst med vilje: en ny leverandør skal ikke kreve
migrasjon). En ny leverandør er én modul som implementerer traitet, pluss én
blokk i `main.rs`. Testen kjører med to leverandører.

**Første leverandør: Enable Banking.** Aggregatoren holder eIDAS-sertifikatene;
vi har en applikasjons-id og en RSA-nøkkel og signerer en kort JWT per kall
(`regnmed-gov::enablebanking`). Valgt først fordi den har sandkasse og lar oss
teste mot egne kontoer i produksjon før kontrakt. **Transaksjonslisten er prøvd
mot ekte trafikk**: et svar fra Nordea (BogenTechs egen konto, 2026-11-19) ligger
anonymisert i `docs/bank/enablebanking-nordea-transactions.json`, og testen
`a_real_nordea_response_reads_as_the_statement_shows_it` leser det
(Stripe-lærdommen, CLAUDE.md punkt 56). Det lærte oss tre ting API-referansen
ikke sier: beløp kommer som `"11"` og `"5.5"`, ikke bare med to desimaler;
`reference_number` er Nordeas arkivreferanse («600101 100003 Ovf»), ikke KID;
og en ventende post har verken `booking_date` eller `entry_reference`. Svaret
på `/sessions` (kontolisten ved tilkobling) er fortsatt bare lest i
referansen.

**Andre veier inn.** Hver PSD2-leverandør er en egen implementasjon av samme
trait, så flere kan legges til. En bankkanal med filutveksling har ingen
180-dagers samtykke, men krever en bankavtale per kunde, og passer derfor ikke
i traitet. Filene (tier 1 og 1b) er alltid reserveveien.

**Tre regler, alle testet og sett feile:**

1. *Uten konfigurert leverandør finnes ikke funksjonen.* `ENABLEBANKING_APP_ID`
   sammen med `ENABLEBANKING_KEY` (PEM-tekst) eller `ENABLEBANKING_KEY_FILE` (alt
   eller ingenting; nøkkelen ligger utenfor repo og image, docs/secrets.md). Uten dem svarer status `konfigurert: false`,
   portalen viser ikke kortet, og hvert kall nekter.
2. *Uten tillegget kan selskapet verken koble til eller hente.* `company_addon`
   er dekningsrader per tillegg (som `abonnement`): tildeling er en innsetting,
   avslutning setter `valid_to`. Raden skrives foreløpig av systemadmin i
   plattformkonsollen (selskapssiden, «Tilleggstjenester»;
   `POST /platform/companies/{id}/addons`, med referanse);
   kjøp i portalen og fakturering av tillegget er ikke bygget.
3. *Kontoen banken gir tilgang til må være den brukeren oppga.* Brukeren oppgir
   kontonummeret (standard: selskapets eget fra Firmaopplysninger) før de sendes
   til banken; ved retur må økten inneholde nettopp den kontoen (IBAN eller
   BBAN), i NOK. Ellers lukkes økten hos leverandøren og ingenting kobles.

**Flyten.** `connect` skriver en ventende `bank_connection` (id-en er `state`) og
gir en URL hos banken, der brukeren godkjenner med BankID. Banken sender
nettleseren til `/bank/callback`, som er åpen av nødvendighet og derfor ikke gjør
annet enn å gi parameterne videre til portalen; den innloggede brukeren fullfører
med `complete`. Vi lagrer leverandørens øktreferanse, aldri bankens
påloggingsdata. Samtykket varer det banken tillater, høyst 180 dager, og må så
fornyes: å koble til en konto som alt har en kobling ERSTATTER den i samme
transaksjon (aldri to strømmer inn i én konto).

**Henting.** Bare bokførte transaksjoner (`BOOK`; ventende hoppes over som PDNG i
camt.053). En transaksjon som ikke kan leses feiler hele hentingen: en halv
import ville skjult en manglende linje. To slags hentede transaksjoner blir
likevel aldri en linje: nullbeløp (informasjonsposter; CSV-importen hopper også
over dem), og det som alt ligger på kontoen fra en opplastet fil — samme dag,
samme beløp, én fillinje «tar» én hentet transaksjon, og den hentede merkes som
sett (`bank_feed_seen.absorbed`) uten å bli en ny linje.

Hver transaksjon får en nøkkel (`regnmed-core::bankfeed::dedupe_keys`). Med
bankens referanse er nøkkelen referanse + dato + beløp + retning — teksten er
utelatt, for banker beriker beskrivelsen etter bokføring og det skal ikke bli en
kopi. Uten referanse er den en hash av innholdet. I begge tilfeller legges et
ordenstall blant LIKE transaksjoner den dagen til, så to like betalinger er to
nøkler, også når banken gjenbruker en referanse. Nøklene skrives i
`bank_feed_seen` per HOVEDBOKSKONTO i samme transaksjon som utdraget. Vinduene
overlapper med vilje (banker bokfører sent), og dette er det som hindrer at
overlapp blir en kopi.

Første henting starter PÅ dagen til nyeste linje som alt ligger på kontoen
(opplastet historikk hentes ikke om igjen, mens den siste dagen gjør det: en fil
eksportert klokken tolv mangler ettermiddagen). Ligger det ingenting der, går den
tilbake til starten av inneværende regnskapsår — året som skal bokføres, og
banklinjene er arbeidslisten — men ikke inn i historikk hovedboken alt har: dagen
etter nyeste importerte bilag (IMP-journalen, avstemt i det gamle systemet) eller
datoen for en manuell åpningsbalanse. Aldri senere enn i dag. Det er den FØRSTE
hentingen som skal nå langt tilbake: etter PSD2 gir bankene som regel mer enn 90
dager bare kort tid etter at kunden har logget inn med BankID.

«Hent eldre» (`?fra=` på «Hent nå») henter bakover fra en valgt dato én gang,
så langt banken gir historikk. Den forlenger bare vinduet, kutter det aldri, og
det som alt er hentet eller lastet opp, importeres ikke på nytt. Nekter banken perioden
(`WRONG_TRANSACTIONS_PERIOD`), får brukeren beskjed om å velge en senere dato, og
koblingen merkes ikke med feil. Nekter den første hentingens start på året, henter
den de siste 90 dagene i stedet (PSD2-gulvet), så en ny kobling aldri står tom. Sier banken at samtykket er borte, regnes det som utløpt fra
det øyeblikket, med beskjed om å koble til på nytt; andre feil noteres på raden PÅ NORSK (leverandørens
egne ord går til loggen, aldri til portalen) og neste henting prøver igjen.

**Vi holder ikke samtykker vi ikke bruker.** En økt som ikke blir koblet (feil
konto, feil valuta, tapt kappløp), økten en fornyelse erstatter, og økten bak
«Koble fra» lukkes hos leverandøren.

**Automatisk henting.** Når en kobling fullføres, får selskapet en tidsplan
(`bank_sync`, docs/jobs.md «Tidsplaner») til et nattlig standardtidspunkt spredt
per selskap, så ikke alle spør leverandøren i samme minutt. Den som har
`BANK_AVSTEM` kan endre klokkeslettene (høyst fire i døgnet: bankene begrenser
henting uten at brukeren er til stede) eller sette den på pause. Jobben kjører
NØYAKTIG samme funksjon som «Hent nå» (`regnmed-db::bank_feed::sync`) for hver
kobling. En kobling som feiler, feiler ikke jobben — nye forsøk ville bare brukt
opp bankens dagskvote — den står i resultatets `feil`, på norsk. Arbeideren
trenger de samme leverandørinnstillingene som API-et: begge leser dem fra den
valgfrie hemmeligheten `bank-feed` (`ENABLEBANKING_APP_ID`, `ENABLEBANKING_KEY`).

Planen skriver ingen jobb når det ikke er noe å hente fra: uten en levende
kobling, uten tillegget, eller mens abonnementet er sperret, flyttes den bare
videre — og begynner igjen av seg selv når vilkåret holder. Et samtykke som er
gått ut på dato spørres det ikke banken om.

**Varsel om samtykket.** En kobling med utløpt samtykke avsluttes ikke av seg
selv, heller ikke når banken trekker samtykket før tiden: den blir stående som
`utlopt` til brukeren fornyer den eller kobler den fra, så en strøm aldri stopper
uten at noe sier det. Fra 14 dager før utløp tilbyr kortet «Forny samtykke», og
«Forny samtykket» står i «Til oppfølging» på Oversikt og i byråets arbeidskø
(docs/marketplace.md), merket som haster den siste uken. Regelen er ett sted,
`ui/portal/src/lib/bankkobling.js`. Uten tillegget varsles det ikke. Det sendes
ingen e-post.

To hentinger som kappløper om de samme linjene
(«Hent nå» mens nattjobben kjører) gir ikke en feil: den som taper, melder null
nye, og linjene står der én gang.

**Ikke bygget:** kjøp og fakturering av tillegget,
og saldo fra banken (utdraget har ingen inn-/utgående saldo, som CSV).
**Kjente begrensninger:**
laster noen opp en fil for dager koblingen ALT har hentet, kommer de linjene to
ganger (filimporten kjenner ikke strømmen); og sidestørrelsen hos leverandøren er
ikke dokumentert — klienten stopper først etter 1000 sider, og nekter da heller
enn å importere halvt.

## Data model (migration 0007)

- `bank_statement` — one imported statement per ledger bank account.
  Statements are dokumentasjon: insert-only for the app role, and
  re-import of the same bank statement id (`Stmt/Id`) is rejected —
  imports are idempotent.
  A DIFFERENT file covering days already on the account (an overlapping
  export, or days the bank connection fetched) is not a second copy
  either: each line already there — same day, same amount, from any
  file or the bank connection — is skipped one for one, and the answer
  says how many (`skipped`). The bank connection applies the same rule
  the other way. Counting one for one keeps a file exported at noon and a
  later full-day export right: the afternoon's second payment of the same
  amount still comes in. What day-and-amount cannot see is two files that
  each hold a DIFFERENT payment of the same amount on the same day —
  bank exports of a day are supersets of each other, so this needs a
  hand-edited file.
- `bank_transaction` — statement lines. Amounts are stored in **ledger
  sign for the bank account**: money in (CRDT) = debit = positive, so a
  bank transaction equals its ledger entry exactly.
- `bank_match` — links one bank transaction to one ledger entry
  (`method` auto/manual, who, when). Unique on both sides.
  **"Unmatched" is always computed as the absence of a match row** —
  never stored mutable state, same philosophy as balances.

## The pieces

- **camt.053 parser** (`regnmed-core::camt053`, pure): tolerant,
  version-agnostic (`camt.053.001.0x`), reads only what reconciliation
  needs (statement id, IBAN, OPBD/CLBD balances, booked entries with
  date/amount/direction/reference/description). Pending (`PDNG`) entries
  are skipped. Amounts parse to integer øre.
- **CSV parser** (`regnmed-core::bankcsv`, pure): tier 1b. Detects the
  layout from the header row instead of maintaining per-bank profiles —
  delimiter (`;`/tab/`,`), date column ("dato"/"bokføringsdato"/…,
  never "rentedato"), one signed beløp column or separate inn/ut
  columns, Norwegian number formats ("1 234,56"), optional
  KID/referanse. A file it cannot understand fails loudly with the
  headers it saw — never a silent half-import. Output is the same
  statement shape as camt.053, so storage, matching and reconciliation
  are one engine; the statement ref is the file's content hash, so
  re-import stays idempotent, and balances are absent (a CSV has none —
  shown as absent, never zero). Same endpoint: the import
  distinguishes XML from CSV by content.
- **Matching engine** (`regnmed-core::bank`, pure, deterministic):
  equal amount + same day first, then equal amount within a ±5-day
  window. Each side is used at most once. **Ties are never guessed** —
  two equally close candidates fall to manual review. KID/reference
  matching arrives with reskontro (entries don't carry payment
  references yet).
- **Forslag, aldri gjetting** (`regnmed-core::bank::suggest_entries`):
  for hver bankpost motoren lot ligge, inntil tre åpne poster med
  NØYAKTIG samme beløp (fortegn inkludert), nærmeste dato først — og
  hver post foreslås for bare ÉN bankpost (den nærmeste), som i
  auto-matchingen, så tre like gebyrer og ett bilag ikke gir tre like
  knapper. Et
  annet beløp foreslås aldri — og en manuell kobling av ulike beløp
  avvises i databasen-laget (`manual_match`) med beløpene navngitt, så
  en feilkobling ikke kan skje med ett klikk.
- **Bokfør fra banklinjen**: en bankpost uten bilag bak seg (gebyr,
  renter) bokføres og kobles i ÉN transaksjon
  (`post_from_bank_line`): bankkontoen mot valgt konto på
  bokføringsdatoen, med kontoutskriftens referanse og tekst
  på banklinjen som dokumentasjon (referanse, bokføringsdato, beløp og
  tekst står på bilagslinjen; kontoutskriftsradene er innsettings-bare
  og oppbevares). Samme attesteringsport som manuelt
  bilag (`refuse_if_attestation_required`, docs/attestering.md) — med
  aktiv policy over grensen må det gå via innboksen. Krever både
  `BANK_AVSTEM` og `BILAG_BOKFOR`. Med en mva-kode (#98) skilles mvaen
  ut av motposten etter satsen på BOKFØRINGSDATOEN (samme daterte
  oppslag og `split_gross` som utlegg): penger ut får inngående mva på
  2710, penger inn utgående på 2700, og en kode som peker feil vei
  (utgående mva på penger ut og omvendt) NEKTES. Registreringskravet
  håndheves av posteringen selv. Uten kode: ingen mva, som før. Finnes
  kvitteringen, hører den fortsatt hjemme i innboksen.
- **Én banklinje på flere kontoer**: en utbetaling fra Vipps, Stripe eller
  en kortterminal kommer som ÉN sum, salget minus gebyret. Med `linjer`
  føres banklinjen mot flere kontoer i samme bilag: salget 1 000 og gebyret
  −30 for en utbetaling på 970. Beløpene har bankens fortegn (positivt er
  penger inn), og hver linje har sin egen mva-kode, som må passe med
  retningen på linjens eget beløp. Summen MÅ være banklinjens beløp, ellers
  avvises bilaget med begge tallene. Ett nettobeløp ført rett på
  salgskontoen ville gitt for lav omsetning og for lite utgående mva.
  Banklinjen dokumenterer ikke salget; det gjør oppgjørsrapporten, som skal
  ligge ved bilaget.
- **Oppgjørsrapporten fyller ut linjene** (`regnmed-core::payout_report`,
  `POST …/bank/transactions/{tid}/payout-report`): regnmed leser
  oppgjørsrapporten fra Vipps MobilePay (CSV, norsk eller engelsk) og
  «Payout reconciliation» (itemized CSV) fra Stripe, kjent igjen på
  kolonnenavnene. Svaret er salg, refusjoner, gebyr og annet for akkurat
  denne utbetalingen. Kravene er strenge, for tallene blir omsetning: rapporten
  må ha nøyaktig én utbetaling i NOK på banklinjens beløp, og radene bak den
  må summere til beløpet på øret. Hos Vipps er det radene siden forrige
  utbetaling på samme salgssted, så en rapport som begynner for sent avvises.
  Står «Vippsnr» i bankteksten, må også utbetalingens nummer stå der; ellers
  kunne forrige ukes like store utbetaling blitt brukt. Hos Vipps teller bare
  «Gebyrer fratrukket» som gebyr, for fakturerte gebyrer er aldri trukket fra
  utbetalingen. Korreksjoner, tvister og alt regnmed ikke kjenner igjen kommer
  på egen linje, som brukeren må plassere. Endepunktet lagrer og bokfører
  ingenting. Portalen fyller ut skjemaet, men aldri hva slags salg det var:
  mva-satsen står ikke i rapporten. Når bilaget er ført, legger portalen
  rapporten ved. Feiler det, står bilaget, og brukeren får beskjed om å legge
  den ved selv. Svaret deler også summene per år og to-måneders mva-termin
  (`periods`), etter rapportens egne datoer, så skjemaet kan føre hver del i
  riktig termin (neste punkt). Leseren er prøvd mot Vipps' tre publiserte eksempelfiler (dagens format og
  det fra 12. januar 2027). Stripe-delen er prøvd
  31.12.2026 med en rapport fra Stripes eget testmiljø (11 utbetalinger,
  22 salg): alle ble lest på øret, også tre like store. Når beløpet
  ikke sier hvilken utbetaling det er, velger regnmed den som Stripe ventet i
  banken på bankpostens dato (`automatic_payout_effective_at`), og avviser hvis
  ingen eller flere passer. Refusjoner og tvister er bare prøvd med
  konstruerte rader. Datoene i Stripes rapport følger tidssonen som er valgt
  der, og filen sier ikke hvilken: i UTC havner et salg den første timen av
  året på 31. desember, så brukerveiledningen ber om Europe/Oslo. Excel-filer
  og andre leverandører leses ikke.
- **Salg føres i perioden det ble gjort i, ikke når pengene kom**: et salg
  31. desember som utbetales 4. januar hører til desember, både i
  mva-meldingen og i årsregnskapet. En linje i `linjer` kan derfor ha en egen
  `dato`, tidligere enn bankdatoen. Alt med samme tidligere dato får sitt eget
  bilag den dagen, med mva-satsen som gjaldt da, mot 1570 «Andre kortsiktige
  krav/fordringer». Banklinjens bilag krediterer 1570 med samme beløp, så
  kontoen går i null, og de to bilagene viser til hverandre i linjetekstene.
  Alle bilagene føres i samme transaksjon: er desember låst, avvises hele
  posteringen og ingenting er ført. Attesteringsgrensen prøves på hvert bilag.
  Portalen setter datoen selv når rapporten viser salg fra en tidligere
  termin (siste salgsdag i terminen), og ellers på knappen «Salget var en
  annen dag». Rapporten legges ved alle bilagene. En dato etter bankdatoen
  avvises, og en faktura betales alltid den dagen pengene kom. Er det
  tilbakebetalt mer enn det er solgt for i en termin, er linjen negativ, og
  en konto i klasse 3 kan da ha utgående mva med minus.
- **Standardkontoer legges til av seg selv**: er motkontoen i
  standardkontoplanen, men ikke brukt i selskapet før, blir den opprettet i
  samme transaksjon. Det gjelder likt for portalen, API-et og agenter. En
  deaktivert konto, og et nummer utenfor standarden, avvises.
- **Én banklinje på flere fakturaer**: en linje i `linjer` kan i stedet for
  `konto` peke på en utstedt faktura (`invoice_id`). Slik føres én
  innbetaling for flere fakturaer, også fra ulike kunder, og en utbetaling
  der fakturert salg kommer inn minus gebyret. Hver faktura får sin egen
  linje mot kundereskontroen, med kunden som part og «Innbetaling faktura N»
  som tekst, og avstemmes i samme transaksjon. Reglene er de samme som når
  innbetalingen registreres på fakturaen (én felles kontroll,
  `invoice::check_invoice_payment`): beløpet må være positivt og høyst det
  utestående, ingen kreditnota, ingen valutafaktura. Et lavere beløp er en
  delbetaling. Samme faktura kan ikke stå på to linjer, og linjen kan ikke ha
  mva-kode, for mvaen er ført med fakturaen.
- **Forslag til fakturaer** (`suggestInvoices` i portalen): skjemaet fylles ut
  når to ting stemmer samtidig. Bankteksten eller referansen må nevne
  fakturaene, med fakturanummer eller KID, eller ellers kundens navn. Og
  nøyaktig ett utvalg av dem må gi hele beløpet på øret. Beløpet alene er
  aldri nok, og nevner teksten et fakturanummer, foreslås aldri en annen
  faktura. Passer flere utvalg, er to kunder nevnt, eller har kunden flere
  enn tolv åpne fakturaer, foreslås ingenting. Forslaget bokfører aldri noe:
  brukeren ser fakturaene og trykker selv.
- **Innbetaling på faktura fra banklinjen (#419 F13)**: en
  innbetaling med fakturaens KID tilbyr «Registrer innbetaling på
  faktura N», og ett klikk bokfører innbetalingen, lukker kundeposten
  og avstemmer banklinjen i ÉN transaksjon
  (`settle_invoice_from_bank_line` → `register_invoice_payment_in`,
  samme regler som Registrer innbetaling på fakturaen: ingen
  overbetaling, ingen kreditnota, ingen valutafaktura, samme
  attesteringsport). Forslaget gis BARE på KID-en, aldri på beløp:
  referansen må være et rent tall (2–25 sifre), nøyaktig én åpen
  NOK-faktura må ha den KID-en, og beløpet må være positivt og høyst
  restbeløpet — en delbetaling er lov, en overbetaling foreslås ikke.
  Penger UT med samme KID er ingen innbetaling og avvises. Bilaget
  dateres på bankens bokføringsdato, bankkontoen er kontoutskriftens
  konto, og kontoutskriftens referanse og tekst står på
  banklinjen som dokumentasjon. Banklinjen låses først; en linje
  som alt er koblet kan ikke føres mot en faktura. Krever `BANK_AVSTEM`
  og `BILAG_BOKFOR`.
- **Differansen regnes på kontoutskriftens dato**: hovedboken summeres
  til og med siste kontoutskrifts sluttdato
  (`ledger_at_statement_ore`) og sammenlignes med bankens utgående
  saldo. Dagens saldo ville tatt med alt bokført etterpå. CSV har ingen
  saldo, og differansen vises da som ukjent, aldri som null.
- **Åpne poster i hovedboken** vises bare innenfor perioden
  kontoutskriftene dekker (en måned på hver side): historikk fra før
  første kontoutskrift er ikke avstemmingsarbeid, og ville ellers blitt
  hele den importerte hovedboken.
- **Web API** (engagement-guarded; revisor 'les' may read, importing and
  matching require bokforing/admin):
  - `POST /companies/{id}/bank/statements?account=1920` — camt.053 XML
    body; imports and auto-matches, returns counts.
  - `GET /companies/{id}/bank/accounts` — selskapets bankkontoer
    (aktive 19xx) med saldo, siste kontoutskrift og antall uavstemte.
  - `GET /companies/{id}/bank/reconciliation?account=1920` — ledger
    balance (today and on the statement's end date) vs latest statement
    closing balance, matched count, unmatched bank lines WITH their
    `suggestions`, open ledger entries within the statements' period,
    the statements, and the 50 newest matches (`recent_matches`).
  - `GET /companies/{id}/bank/entries?account=1920&q=` — søk i åpne
    poster på kontoen: bilagsnummer («2026-14»), tekst, eller beløp
    slik det skrives («1 290,00»; `regnmed-core::money::parse_kroner`,
    samme regler som bank-CSV-en). Maks 20.
  - `POST /companies/{id}/bank/transactions/{tid}/post` `{konto, tekst, vat_code?}`
    — bokfør banklinjen og koble den. Med flere kontoer: `{linjer: [{konto,
    belop_ore, vat_code?}], tekst}` i stedet for `konto`. En linje som betaler
    en faktura er `{invoice_id, belop_ore}`.
  - `POST /companies/{id}/bank/transactions/{tid}/settle-invoice`
    `{invoice_id}` — registrer innbetalingen på fakturaen og koble
    banklinjen; avstemmingen bærer forslaget som `invoice`
    (`invoice_id`, `invoice_no`, `customer`, `remaining_ore`) per ukoblet
    bankpost. Endepunktet tar enhver av selskapets fakturaer, ikke bare
    den KID-en peker på — alle reglene sjekkes på nytt i transaksjonen,
    så forslaget er en snarvei og aldri en tillatelse.
  - `POST /companies/{id}/bank/matches` + `DELETE
    /companies/{id}/bank/matches/{bank_transaction_id}` — manual
    match/unmatch; cross-company and cross-account pairings are rejected
    in the database layer.

## OCR giro (KID-innbetalinger)

OCR files from Mastercard Payment Services (tidligere Nets/BBS) carry
KID-tagged incoming payments — the detail behind the lump-sum "OCR
innbetaling" line on the bank statement.

- **Parser** (`regnmed-core::ocr`, pure): the official fixed-width
  80-character record format (service 09), layouts verified against the
  published systemspesifikasjon and the netsgiro reference
  implementation. Control records are enforced (transaction count and
  sum must match, so truncated or tampered files are rejected);
  reversal signs are honored; **invalid KIDs are flagged, never
  rejected** — the bank accepted the payment, so it must be recorded.
- **KID check digits** (`regnmed-core::kid`): MOD10 and MOD11
  validation, plus check-digit generation for faktura (issue #13).
- **Storage** (migration 0008): batches insert-only and idempotent per
  (forsendelse, oppdrag) — a re-uploaded file errors instead of
  duplicating payments.
- **Web API**: `POST /companies/{id}/ocr/files?account=1920` (file
  body), `GET /companies/{id}/ocr/payments?from=&to=`. Same access
  rules as bank reconciliation.
- With **reskontro** (issue #3), payments auto-apply to open invoices by
  KID; until then the payment list is the working view, and OCR batch
  sums reconcile against the statement's lump-sum line.

## Where it is tested

- `regnmed-core/src/camt053.rs` — parsing (balances, signs, pending
  skipped, entities, øre), malformed input.
- `regnmed-core/src/bank.rs` — matching rules, window, no-reuse,
  ambiguity-goes-to-manual.
- `regnmed-api/tests/grupper/bank.rs` (real Postgres, also CI) — the whole flow
  over HTTP: revisor 403 on import, import + auto-match, duplicate
  import rejected, revisor reads reconciliation, manual match to full
  reconciliation, unmatch, stranger 404.
  `a_bank_line_is_posted_from_the_statement_and_amounts_must_agree`:
  bankkontolisten, ingen forslag med annet beløp, kontoutskriftslisten,
  hovedboken på kontoutskriftens dato, søk på beløp som skrevet,
  kobling av ulike beløp avvist, forslaget er posten med likt beløp,
  revisor 403 på bokføring, attesteringsporten, bokført og koblet i ett
  steg (og ikke to ganger), avstemt på øret, kjedeverifikasjon.
  `a_payout_is_split_into_the_sale_and_the_fee`: salg med mva og gebyr i
  ett bilag på øret, og at feil sum, nullinje, mva-kode mot retningen og
  `konto` sammen med `linjer` avvises.
  `one_bank_line_pays_several_invoices`: to fakturaer med hver sin kunde
  lukket av samme bilag, den ene som delbetaling, og at for høyt eller
  negativt beløp, samme faktura to ganger, mva-kode, `konto` på samme linje
  og en ukjent faktura avvises.
  `a_payment_with_a_kid_settles_its_invoice_from_the_bank_line`:
  KID-forslaget på innbetalingen og ikke på penger ut, revisor 403,
  penger ut avvist, fakturaen betalt på bankens dato av bilaget som ble
  bokført, linjen koblet, og linjens egen vakt (ikke
  overbetalingssjekken) avviser andre forsøk — sett feile.

## Portal

**Bank** (`#/c/{id}/bank/…`) har fanene Avstemming (forsiden),
Betalinger og Valutakurser. Avstemming: bankkontovelger når selskapet
har flere, «Last opp kontoutskrift» (eller dra filen inn), statuslinje
med banken og hovedboken på samme dato og differansen, og hver
uavstemte bankpost med det som kan lukke den — ett klikk på forslaget
med likt beløp, «Bokfør» (på én konto eller delt på flere kontoer og fakturaer; konto foreslått: 7700 for penger ut; for penger inn
foreslås ingen konto, fordi det oftest er en kunde som betaler — den
innbetalingen registreres på fakturaen og kobles her, og et forslag om
8050 bokførte den som renteinntekt; «Hva var dette?» velger konto og
mva på forretningsspråk, #98, se docs/hovedbok.md), eller «Finn
bilag» (søk; poster med annet beløp kan ikke kobles). Under: åpne
poster i hovedboken uten bankpost, de koblede med «Fjern kobling»
(bekreftes), og kontoutskriftene. Knappene følger rettighetene.
