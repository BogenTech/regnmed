# E-faktura ut fra 1. januar 2027 — forslag

**Status: FORSLAG, ikke bygget** (2026-11-13). Utsendelsen (fase 1) og
frivillig mottak (fase 3, §3.8, 2026-11-30) er siden bygget. Oppfølger til #14
(dokumenttieren, docs/ehf.md) og #69 (transporten). Dokumentet sier hva
loven krever, hvilke veier som finnes, hvordan det passer inn i
regnmed, og hva som må gjøres utenfor koden. Avgjørelsene som står åpne
er samlet i §6.

## 1. Hva loven krever

### 1.1 Kildene

| Kilde | Hva | Verifisert |
| --- | --- | --- |
| LOV-2026-06-19-39 | endrer bokføringsloven §§ 3, 7, 10, 11, 13 | endringsteksten lest på Lovdata (LTI) |
| Res. 19. juni 2026 nr. 1154 | ikrafttredelse: §§ 3, 10, 11, 13 fra 1.1.2027, § 7 fra 1.1.2030 | via Lovdatas endringsnoter, ikke resolusjonen selv |
| FOR-2026-09-25-1913 | utsetter **mottaksplikten** til 1.1.2030 | lest på Lovdata (LTI) |
| FOR-2026-09-29-1933 | endrer bokføringsforskriften §§ 1-1, 1-2, 5-1-2, 5-2-1, 5-2-9, 7-7, 7-8, 8-13-2, 8-14-2 | lest på Lovdata (LTI), gjengitt i sammendrag |
| Skatteetaten, «Plikt til å sende e-faktura fra 1. januar 2027» + uttalelse 30.9.2026 | etatens tolkning, bl.a. ELMA-regelen | lest 2026-11-13 |

### 1.2 Plikten

**Bokføringsloven § 3 nr. 3** (ny): elektronisk faktura er «et
salgsdokument som kan utstedes, sendes og mottas i et strukturert,
elektronisk format, som er egnet for automatisert behandling i
regnskapssystemet». En PDF på e-post er altså **ikke** e-faktura.

**Bokføringsloven § 10 annet ledd** (ny, i kraft 1.1.2027):
«Dokumentasjon for salg av varer og tjenester til andre
bokføringspliktige skal utstedes i elektronisk fakturaformat, jf. § 3
nr. 3.» Annet punktum gir kjøperen tilsvarende plikt til å **motta** —
utsatt til **1.1.2030** av FOR-2026-09-25-1913.

**Hvem det gjelder fram til 2030 — ELMA-regelen.** Lovteksten selv
betinger ikke plikten av at kjøperen kan motta, og nevner ikke ELMA.
Det gjør Skatteetaten: fordi mottaksplikten først gjelder fra 2030, vil
utstedelsesplikten «i praksis bare gjelde når den bokføringspliktige
mottakeren har funksjonalitet for å motta slike fakturaer», og
«Du kan derfor bare bruke PDF-faktura når kjøperen ikke er registrert i
ELMA-registeret» (eller tilsvarende Peppol-register/SMP). Dette er
**etatens tolkning, ikke forskriftstekst** — men det er den regelen
kontrollen vil bruke, og den er den regnmed må bygge etter.

Praktisk regel for regnmed fra 1.1.2027:

> Er kjøperen registrert som mottaker av dokumenttypen i Peppol-nettet
> (ELMA eller en annen SMP), skal fakturaen/kreditnotaen sendes som EHF.
> Ellers er PDF tillatt.

Salg til forbrukere og kontantsalg er utenfor (Skatteetaten).

**Formatet — forskriften § 5-2-9 nytt annet ledd** (i kraft 1.1.2027):
EHF Fakturering, Peppol BIS Billing, EHF Selvfakturering og Peppol BIS
Self-Billing, **versjon 3.0 eller nyere**. Det vi rendrer i dag
(`regnmed-core::ehf`, BIS Billing 3.0) er godkjent format.

**Overgangsregel 1.1.2027–31.12.2029** (endringsforskriften): partene
kan **avtale** et annet e-fakturaformat (Skatteetaten nevner EDIFACT og
E2B, og at nettbaserte fakturaløsninger kan brukes ut 2029). Ingen av
dem er aktuelle for regnmed; vi trenger bare BIS 3.0.

### 1.3 Unntaket for lav omsetning — forskriften § 1-2

Ny § 1-2 (i kraft 1.1.2027): bokføringspliktige som leverer
skattemelding for formues- og inntektsskatt og har **omsetning på
høyst 50 000 kr per kalenderår**, er unntatt fra bokføringsloven
§§ 5–9 og § 13b (men ikke dokumentasjonsreglene). Plikten til å
**utstede** e-faktura gjelder for dem **bare hvis faktureringssystemet
støtter det**, og fra 1.1.2030 er de unntatt fra **mottaksplikten**.
Unntaket faller bort fra det tidspunktet terskelen overskrides, og
gjelder ikke regnskapspliktige, mva-registrerte (skatteforvaltningsloven
§ 8-3) med flere.

Konsekvens for regnmed: når regnmed støtter EHF-utsendelse **for
kunden**, gjelder utstedelsesplikten også for disse kundene — unntaket
«hvis systemet støtter det» slår ikke inn. Det forutsetter at EHF er
inkludert for alle; blir EHF et betalt tillegg eller får et tak
(beslutning 2 i §6), støtter systemet det *ikke* for en kunde uten
tillegget, og da gjelder unntaket for kunder under terskelen. Med EHF
inkludert trengs **ikke noe flagg før 2030**, og da bare for
mottaksplikten. (Skill-notatet foreslo et flagg; for utsendelse ville
det vært et flagg ingen ting leser — så lenge beslutning 2 er «inkludert».)

### 1.4 Det som kommer etter

| Dato | Regel | Konsekvens i regnmed |
| --- | --- | --- |
| 1.1.2027 | § 13 annet ledd (ny): «Elektronisk faktura, jf. § 3 nr. 3, skal likevel oppbevares i sitt opprinnelige format» | mottatt EHF i innboksen lagres allerede uendret (docs/bilagsinnboks.md) ✅; den **sendte** XML-en lagres — se §3.5 |
| 1.1.2027 | § 7-7 tredje ledd (ny): ved avvikling skal bokførte opplysninger være elektronisk tilgjengelige i minst seks måneder etter opphøret | en kunde som avvikler, må kunne beholde tilgang eller få full eksport (SAF-T + bilag) — gjelder utover denne saken |
| 1.1.2028 | § 5-1-2: kjøperens **orgnr skal alltid** stå på salgsdokumentet ved salg til bokføringspliktig | utstedelse uten orgnr til en virksomhet må nektes eller advares |
| 1.1.2028 | § 5-2-1 fjerde ledd: salgsdokumentet **skal sendes** til bokføringspliktige kjøpere | «usendt faktura» blir et avvik; se §5 om abonnementsfakturaene |
| 1.1.2030 | § 10 annet ledd annet punktum: **motta** e-faktura; § 7 fjerde ledd: bokføring i elektronisk regnskapssystem | hvert selskap registreres som mottaker i ELMA og innkommende EHF går til bilagsinnboksen |

### 1.5 Det jeg ikke har kunnet verifisere

- **Resolusjonen 19. juni 2026 nr. 1154** er lest bare gjennom Lovdatas
  endringsnoter, ikke i fulltekst.
- **Forskriftsendringene** er lest i Lovdatas LTI-versjon, men verktøyet
  gjengir dem i sammendrag; ordlyden i § 1-2 og overgangsregelen bør
  leses ordrett før koden siterer dem.
- **ELMA-regelen** finnes bare i Skatteetatens veiledning og uttalelse,
  ikke i lov eller forskrift. Hvis Finansdepartementet eller
  Skattedirektoratet senere gjør den til forskriftstekst, kan ordlyden
  avvike.
- **Om selgerens egen kopi** av en utstedt e-faktura må oppbevares som
  XML etter § 13 annet ledd tredje punktum, er ikke avklart. Teksten
  sier «elektronisk faktura» uten å skille mellom sendt og mottatt.
  Forslaget lagrer den uansett (§3.5) — det er billig og kan ikke være
  feil.
- **Unntaket i § 7-7 for omsetning under 5 mill.** skal ifølge
  sekundærkilder falle bort fra 1.1.2027; endringsforskriftens § 7-7
  tredje ledd handler derimot om avvikling, og jeg har ikke sett teksten
  som fjerner unntaket.
- **Kreditnota til en mottaker som er registrert for faktura, men ikke
  for kreditnota** i SMP: ingen kilde sier noe uttrykkelig. Forslaget
  sender da PDF og logger hvorfor.

## 2. Transporten: eget aksesspunkt eller leverandør

Peppol er et fire-hjørners nettverk: selgerens system (C1) → selgerens
aksesspunkt (C2) → kjøperens aksesspunkt (C3) → kjøperens system (C4).
Mottakeren slås opp via SML (DNS) → SMP, som sier hvilket aksesspunkt og
hvilke dokumenttyper deltakeren `0192:<orgnr>` tar imot. **ELMA** er den
norske SMP-en (forvaltet av Digdir ifølge anskaffelser.no). Norsk
Peppol-myndighet er **DFØ**.

### 2.1 Eget aksesspunkt

Krever, så vidt jeg har kunnet bringe på det rene:

- OpenPeppol-medlemskap og tjenesteleverandøravtale med Peppol-
  myndigheten (DFØ), inkludert de norske myndighetsspesifikke kravene.
- Peppol PKI-sertifikat, bestått testprosess, og deretter drift av AS4
  (ebMS3 med WS-Security-signering og -kryptering) med høy
  tilgjengelighet — avsendere prøver ikke i det uendelige.
- Kjenn-din-kunde for hver sluttbruker, og OpenPeppols månedlige
  rapportering (TSR/EUSR) — **ikke verifisert i detalj**, men del av
  dagens tjenesteleverandørkrav slik jeg forstår dem.
- Egen SMP, eller registrering i ELMA via avtale, for mottak.

**Frugalitet:** det finnes ingen moden AS4-stabel i Rust. De som brukes
(phase4, Oxalis) er Java, og en JVM-sidevogn sprenger budsjettet i
docs/frugality.md (API-et har 64 MB RSS-tak og måler 13 MB). Å skrive
AS4 + WS-Security selv er et prosjekt på størrelse med alt annet i
denne lista til sammen, og sertifiseringen er kalenderstyrt.

**Konklusjon: ikke mulig innen 1.1.2027, og ikke frugalt.** Vurderes på
nytt bare hvis dokumentavgiftene til en leverandør blir en reell
kostnadspost (se §6, beslutning 2).

### 2.2 Sertifisert leverandør med API (anbefalt)

regnmed blir et **sluttbrukersystem** som kobler seg til et eksisterende
aksesspunkt — en vei DFØ selv beskriver. Leverandøren eier AS4,
sertifikat, Schematron-validering ved innsending og ofte SMP-
registrering for mottak. regnmed får:

- én REST-klient i `regnmed-gov` (samme form som `stripe`: håndrullet
  over `reqwest`, som allerede er avhengighet) — ingen ny tjeneste,
  ingen JVM;
- et eget SML/SMP-oppslag (§3.2): SMP-en leses med `reqwest`, mens SML
  krever en DNS NAPTR-spørring som `reqwest` ikke gjør. Den håndrulles
  over `tokio` i `regnmed-gov`, så heller ikke dette gir **nye crates**;
- ett webhook-endepunkt i API-et som bare verifiserer signaturen og
  legger hendelsen i en JetStream-arbeidskø (§3.7);
- all annen EHF-kommunikasjon i `regnmed work`: oppslag, sending,
  statusbehandling og avstemming (§3.3, §3.7);
- en avtale, en API-nøkkel og en dokumentpris.

**Valgt som start: Recommand (BRBX BV), operatørbeslutning 2026-11-21.**
Valget vurderes på nytt når vi har erfaring med drift og volum; §2.3 sier
hva som er sjekket, og hva regnmed må gjøre selv. Andre leverandører med
dokumentert REST-API for systemleverandører, funnet 2026-11-13: Unit4
Access Point, Maventa (Visma), Tickstar (Galaxy Gateway), Storecove,
Pagero og Ademico. DFØ lenker til OpenPeppols liste over sertifiserte
tjenesteleverandører. Kravene leverandøren må måles mot:

| Krav | Hvorfor |
| --- | --- |
| Partner-/flerkunde-API: mange avsendere (våre kunder) under én avtale, opprettet maskinelt | hver regnmed-kunde er sin egen juridiske avsender |
| Oppslag av mottaker per dokumenttype | ELMA-regelen avgjøres per dokumenttype (§1.2) |
| Idempotensnøkkel på innsending | omsending etter tapt svar skal ikke bli to fakturaer |
| Synkron eller tidlig validering med lesbare feil | XSD ≠ Schematron (§3.4) |
| Webhook for status, MLR og fakturasvar (IMR) | status skal ikke polles |
| Mottak (C3) med SMP-registrering i ELMA via API | 2030-plikten, og kunder som vil motta før det |
| Testmiljø med simulert levering, og helst Peppol-testnett | integrasjonstesten kjører mot det |
| Data lagret i EØS + databehandleravtale | forskriften § 7-5 og docs/kundevilkar.md §8 |
| Pris per dokument og fast månedspris | pakkene (49/129/299 kr/mnd) inkluderer «alt» (§6) |

### 2.3 Recommand målt mot kravene

Lest 2026-11-21 i Recommands egen dokumentasjon, vilkår og kildekode
(`recommand/recommand-peppol`, commit `31110814`). Det som er merket
**prøvd** uten annen dato, er kjørt mot deres playground 2026-11-21 med en
syntetisk faktura, der leveransen simuleres.

**Levering på Peppol-testnettet er prøvd 2026-11-22.** Arbeideren i
testklyngen sendte en faktura fra et eget verifisert selskap til BOGENTECH AS
gjennom Recommands test-aksesspunkt. XML-en hos Recommand hadde samme SHA-256 som
vedlegget vårt, og mottakerens kopi hadde de samme 46 feltene. Statusen ble
`levert`. Begge selskapene ligger hos Recommand.

**Levering til et annet aksesspunkt er prøvd samme dag.** En faktura på 1 kr,
merket som test, gikk fra BOGENTECH AS til en offentlig oppført testmottaker
hos en annen leverandør. Recommand fikk en AS4-kvittering fra mottakerens
aksesspunkt med referanse til vår meldings-id, og XML-en hadde samme SHA-256
som vedlegget vårt. Kvitteringen viser at aksesspunktet tok imot meldingen,
ikke at mottakerens system har behandlet fakturaen. Avsenderkoblingen for
BOGENTECH AS ble lagt inn for hånd i testdatabasen, fordi oppsettet nekter et
selskap som er publisert som mottaker.

| Krav | Funn | Hva regnmed gjør |
| --- | --- | --- |
| Sertifisering | Recommand oppgir selv at de er sertifisert aksesspunkt og SMP. Oppføringen i OpenPeppols liste er **ikke kontrollert** | Kontrolleres før signering (fase 0) |
| Flerkunde-API | Oppfylt: ubegrenset antall selskaper i ett team, felles volum, ingen pris per selskap. **Prøvd:** norsk AS uten mva-nummer godtas, men sending gir 403 til en representant har fullført identitetssjekken | Arbeideren oppretter avsenderen, kunden verifiserer (§3.6) |
| Oppslag per dokumenttype | Delvis. **Kildekoden:** SML → SMP for alle skjemaer, uten særregel for `0192`. Interne SML-/SMP-feil blir likevel HTTP 200 med `isValid: false`, så «ikke registrert» og «oppslaget feilet» kan ikke skilles | Eget SML/SMP-oppslag før e-post velges (§3.2) |
| Idempotensnøkkel ved innsending | **Mangler** i `POST /api/v1/{companyId}/send`. **Prøvd:** samme XML sendt to ganger ble levert to ganger, uten `duplicate` | Aldri automatisk omsending etter tapt svar (§3.3) |
| Avstemming av sendt XML | **Prøvd:** XML-en lagres byte-identisk og kan hentes per dokument. Sendt rå-XML fikk `type: unknown`, og søk på fakturanummer fant bare den mottatte kopien. Listen over dokumenter bærer ikke XML-en | Sammenligner SHA-256 av hvert dokument i tidsvinduet (§3.3) |
| Tidlig validering | Oppfylt: `errors` per feltsti. **Prøvd:** feil sluttsum ble avvist med `BR-CO-16` | Vises som `avvist` |
| Status, MLR og IMR | Delvis. **Kildekoden:** innkommende MLR gir `document.received`, men bare for et selskap med `isSmpRecipient: true` som er registrert for MLR, og den endrer ikke leveringsstatusen. Et rent avsenderselskap får ingen MLR gjennom Recommand. **Invoice Response (IMR) har ingen tolker** | Fase 1 bygger ikke på MLR. Fakturasvar utgår inntil videre (§4, fase 2) |
| Webhook | **Prøvd:** `document.sent` og `document.received` kom signert med HMAC-SHA256. Etter et 500-svar kom samme levering igjen etter omtrent 40 sekunder med samme `X-Idempotency-Key`. **Kildekoden:** 2xx godtas, tidsavbrudd og 5xx prøves på nytt, alt annet er endelig. Antall forsøk, ventetid og rekkefølge står ikke i repoet, og API-et har ingen avspilling | Regner med minst én levering i vilkårlig rekkefølge, aldri 4xx ved forbigående feil (§3.7) |
| Mottak med ELMA | Oppgitt støttet: norske mottakere publiseres i ELMA | Fase 3, fortsatt et uttrykkelig valg |
| Testmiljø | Oppfylt med en grense. **Prøvd 2026-11-22:** et verifisert selskap med `isSmpRecipient: true` på Peppol-testnettet publiseres i test-SMP-en og kan motta. En vanlig playground simulerer leveransen mellom egne selskaper | Integrasjonstesten bruker vanlig playground. Testklyngen bruker testnettet, med `PEPPOL_SML_ZONE` i samme secret som nøkkelen. Levering til et annet aksesspunkt er prøvd mot en offentlig oppført testmottaker |
| EØS og databehandleravtale | Plattform og sikkerhetskopier i EU. Databehandleravtalen inngås ved aksept av vilkårene (DPA §16.1). **Lest 2026-12-18:** underleverandørene i USA (Postmark, Apollo.io, GitHub, Slack) og Cloudflare («EU/Global») | Recommand står i kundevilkårenes bilag 1 punkt 8, og punkt 11 dekker underleverandørene (docs/kundevilkar-gjennomgang.md) |
| Pris | €0 for 25 dokumenter, €29 for 200, €99 for 1 000, €199 for 2 500, €349 for 5 000 per måned, eks. mva. Sendte og mottatte dokumenter teller begge | §6, beslutning 2 |

Kildekoden er lest ved commit `31110814`. Webhook-motoren (`@core`) og
det private aksesspunktet ligger utenfor repoet, og den driftede tjenesten
kan avvike. Designet er derfor laget slik at de åpne detaljene ikke
avgjør noe.

**Bare ett spørsmål må besvares av Recommand, og bare hvis vi vil unngå
identitetssjekk per kunde:** Kan teamet få `canVerifyCompaniesByContract`
for norske kunder, på hvilke vilkår, og hvem bærer da den norske plikten
til å kontrollere signaturrett? Kontraktsveien krever én PDF per selskap
og hopper over signaturkontrollen i koden, men det betyr ikke at plikten
forsvinner. Den kan gå over på oss.

## 3. Integrasjonen i regnmed

### 3.1 Flyten

```
Faktura utstedt (uendret: nummer, bilag, PDF og EHF lagret i én tx)
  │
  ├─ POST …/invoices/{iid}/delivery-check     ← hvilken kanal gjelder?
  │      API: tilgang + jobb `peppol_lookup` → 202 + job_id
  │      GET …/jobs/{job_id} → { "kanal", "grunn", "mottaker" }
  │
  └─ POST …/invoices/{iid}/send               ← SAMME adresse som i dag
         API: tilgang + jobb `invoice_dispatch` → 202 + job_id
         regnmed work:
           oppslag → kanal
           peppol → utsendelsesrad + `sendeforsok`, deretter POST til
                    leverandøren med de lagrede EHF-bytene
           epost  → utsendelsesrad + PDF på den eksisterende e-postkøen
```

**API-et snakker aldri med leverandøren.** Det sjekker tilgangen,
skriver en rad i `job` og ringer på `regnmed.jobs`, akkurat som de andre
bakgrunnsjobbene (docs/jobs.md). Jobbraden er fasiten og NATS er bare
dørklokken, så et NATS-brudd forsinker sendingen uten å miste den: feien
i `regnmed work` finner raden. Oppslag, kanalvalg, sending, omsending og
avstemming gjøres av arbeiderne, og en treg leverandør holder ingen
forespørsel åpen. Bare en feil som beviser at forespørselen aldri nådde
fram, kan prøves på nytt; er utfallet ukjent, gjelder §3.3.

Tre ting følger av at kanalen først avgjøres i arbeideren:

- **`POST …/send` svarer `202` med `job_id`**, ikke `200` med
  `utsendelse_id`. Regnmed har ingen kunder ennå (2026-11-21), så endringen
  gjøres uten versjonering. Portalen og docs/api.md følger med.
- **Dobbeltklikk blir ikke to jobber.** `job` får en valgfri
  `dedup_key` (faktura-id-en) og en delvis unik indeks over
  `(company_id, kind, dedup_key)` mens status er `queued` eller
  `running`. Arbeideren sjekker dessuten under lås på fakturaen at den
  ikke har en Peppol-utsendelse som kan ha gått. Omsending er en egen,
  uttrykkelig bestilling (§3.3). Et brudd på indeksen er ingen feil:
  endepunktet svarer `202` med den åpne jobbens id.
- **Lokale feil svarer fortsatt med én gang.** API-et sjekker det som
  ikke krever leverandøren før jobben lages, som en ugyldig
  e-postoverstyring, og svarer `400`. Feil som først oppdages i
  arbeideren, står i jobbens `result`, og portal og MCP må vise dem.
- **Et `uavklart` utfall er en ferdig jobb.** Jobben ender som `done`
  med utfallet i `result`, slik at jobbmaskineriets tre forsøk aldri kan
  bli en ny POST. En arbeider som overtar en jobb følger regelen i §3.3.

Sending forblir **uttrykkelig menneskelig handling** (docs/faktura.md),
og `Right::InvoiceSend` vokter fortsatt. Ingen ny rettighet: kanalen er
en konsekvens av mottakeren, ikke et valg som krever egen tillatelse.

### 3.2 Oppslaget (ELMA/SMP)

- Deltaker-id er `0192:<kjøperens orgnr>` — samme som `EndpointID` i
  dokumentet. Ingen orgnr → ikke Peppol-adresserbar → e-post (og fra
  2028: advarsel, §1.4).
- Fase 1 bruker **to oppslag**. Recommands `verify-document-support`
  svarer på om de kan levere *denne* dokumenttypen, men `isValid: false`
  sier ikke om mottakeren mangler eller om oppslaget feilet (§2.3). Etter
  et slikt svar gjør regnmed derfor et eget offentlig SML/SMP-oppslag:

  | Recommand | Eget oppslag | Utfall |
  | --- | --- | --- |
  | `isValid: true` | gjøres ikke | Peppol |
  | `isValid: false` | NXDOMAIN i SML | e-post |
  | `isValid: false` | SMP svarer, deltakeren mangler dokumenttypen | e-post; for kreditnota PDF med logget grunn (§1.5) |
  | `isValid: false` | SMP oppgir dokumenttypen | **ingen sending**: de to kildene er uenige |
  | `isValid: false` eller ikke svar | tidsavbrudd, SERVFAIL eller annet | **ingen sending**: ukjent |
  | ikke svar | hva som helst | **ingen sending**: ukjent |

- `verify-document-support` skal ha dokumenttypen **uten** skjemaprefikset.
  Recommand legger det til selv, så med prefiks svarer den `isValid: false`
  for alle mottakere (funnet på testnettet 2026-11-22).
- Recommands e-postreserve (`when: "on_peppol_failure"`) brukes **ikke**:
  kanalvalget skal være vårt, og en transportfeil beviser ikke at
  mottakeren er utenfor ELMA.
- Oppslaget gjøres **ved hver sending**, ikke fra en cache: en
  registrering kan komme og gå, og en feil kanal er et lovbrudd i den
  ene retningen og en tapt faktura i den andre. Begge oppslagene gjøres
  av arbeideren. Siste resultat vises også på partsiden («Mottar EHF» /
  «Ikke i ELMA», med tidspunkt), som visning, ikke som avgjørelse.
- **Oppslaget svarer ikke → ingen sending.** Portalen sier fra. Å falle
  tilbake til e-post når vi ikke vet, kan bryte plikten.

### 3.3 Én utsendelseslogg

`utsendelse` (migrasjon 0020) er innsettings-bar, og id-en er
meldingens id. Foreslått migrasjon (0020 endres ikke, den er applyert;
nye kolonner og tabeller får engelske navn):

```sql
alter table utsendelse
    add column channel text not null default 'epost'
        check (channel in ('epost', 'peppol')),
    add column peppol_receiver text,          -- '0192:<orgnr>'
    add column attachment_id uuid references attachment (id),
    alter column to_email drop not null;
-- riktig adressefelt per kanal; den gamle sjekken (to_email <> '') står
alter table utsendelse add check (
    (channel = 'epost'  and to_email is not null and peppol_receiver is null) or
    (channel = 'peppol' and peppol_receiver is not null and attachment_id is not null));

create table dispatch_event (
    id          uuid primary key,
    dispatch_id uuid not null references utsendelse (id),
    event_key   text not null unique,   -- dedup-nøkkel, se under
    attempt     int  not null check (attempt > 0),
    kind        text not null,
    detail      text not null default '',
    received_at timestamptz not null default now()
);  -- innsettings-bar, samme triggere som utsendelse

create table dispatch_provider_document (
    provider_document_id text primary key,  -- Recommands documentId
    dispatch_id uuid not null references utsendelse (id),
    attempt     int  not null check (attempt > 0),
    linked_at   timestamptz not null default now(),
    unique (dispatch_id, attempt)
);  -- innsettings-bar

create table peppol_sender (
    company_id          uuid primary key references company (id),
    provider_company_id text not null unique,
    is_verified         boolean not null default false,
    created_at          timestamptz not null default now(),
    updated_at          timestamptz not null default now()
);  -- driftstilstand: verifiseringen endrer seg over tid

alter table job add column dedup_key text;
create unique index job_open_dedup on job (company_id, kind, dedup_key)
    where dedup_key is not null and status in ('queued', 'running');
alter table job drop constraint job_kind_check;
alter table job add constraint job_kind_check check (kind in (
    'saft_import', 'audit_report', 'bank_sync',
    'peppol_lookup', 'invoice_dispatch', 'peppol_sender_setup'));
```

`right_for` i `regnmed-api::jobs` får de nye typene: `peppol_lookup` og
`invoice_dispatch` krever `Right::InvoiceSend`, både for å starte og for å
lese resultatet, og `peppol_sender_setup` krever `Right::CompanyAdmin`.
`utsendelse.subject` er fortsatt påkrevd; en Peppol-rad lagrer dokumentets
navn, for eksempel «Faktura 123».

`event_key` er deterministisk: `regnmed:<dispatch_id>:<attempt>:<kind>`
for våre egne hendelser og `recommand:<documentId>:<kind>` for
leverandørens. Webhookens `X-Idempotency-Key` identifiserer bare én
levering og finnes ikke for avstemmingen, så den brukes til
køduplikater (§3.7), ikke her. Webhook og avstemming som ser samme
status, gir dermed samme nøkkel. En MLR bruker MLR-dokumentets egen id.

`dispatch_provider_document` er koblingen fra Recommands `documentId`
til utsendelsen. Den skrives fra sendesvaret eller fra et treff i
avstemmingen. En webhook kan komme før koblingen finnes; §3.7 sier hva
arbeideren da gjør.

XML-en refereres gjennom vedleggsraden (§3.5), som alt bærer SHA-256 og
hash-sjekkes ved lesing — utsendelsesraden lagrer ingen egen kopi av
hashen.

**Leserne av `to_email` må følge med i samme endring.**
`regnmed_db::DispatchRow` dekoder kolonnen som `String`, og
`list_dispatches` (og dermed `GET …/invoices/{iid}/utsendelser`, feltet
`to` i svaret) ville feile på første Peppol-rad. Feltet blir
`Option<String>`, svaret får `kanal` og `to` blir mottakeradressen for
kanalen (e-post eller Peppol-id), og portalens utsendelsesliste viser
begge. Integrasjonstesten må ha en Peppol-rad i lista.

**Recommand har ingen idempotensnøkkel ved innsending** (§2.3), så en
omsending etter tapt svar kan bli to fakturaer hos kjøperen. Regelen er
derfor: **et ukjent utfall sendes aldri automatisk på nytt.**

1. Arbeideren skriver og committer `sendeforsok` for forsøket **før**
   POST-en.
2. Beviser feilen at forespørselen aldri nådde fram (DNS-feil eller
   nektet tilkobling), skrives `ikke_sendt`, og neste forsøk kan starte.
   Tidsavbrudd eller brutt forbindelse etter at forespørselen er skrevet
   gir `uavklart`.
3. **En arbeider som overtar jobben (docs/jobs.md) og finner et
   `sendeforsok` uten utfall, sender ikke.** Den forrige kan ha dødd
   etter POST-en, så den skriver `uavklart`.
4. Avstemmingen i arbeideren lister **alle sider** med utgående dokumenter
   for selskapet fra `GET /api/v1/documents`, fra det første forsøket på
   utsendelsen og fram til nå, og henter hvert dokument som
   ikke alt er koblet, og sammenligner **SHA-256 av XML-en** med
   vedleggets hash. Fakturanummer kan ikke brukes: sendt rå-XML ble ikke
   funnet av søket (§2.3). Ett treff kobler dokumentet til utsendelsen.
   Flere treff kobles ikke, men rapporteres som mulig duplikat.
5. Uten treff blir raden stående som `uavklart`, synlig i portalen.
   Omsending er et menneskelig valg og åpnes tidligst **30 minutter**
   etter forsøket, slik at en forespørsel som fortsatt er underveis
   rekker å dukke opp. Valget blir en ny `invoice_dispatch`-jobb. Rett før
   omsendingen gjør arbeideren et nytt hash-oppslag; et treff stopper
   den. Portalen sier at en liten risiko for duplikat gjenstår.
   Omsendingen sender de lagrede bytene (§3.5) som et nytt forsøk på samme
   utsendelse.

Får Recommand en idempotensnøkkel, skal den være utsendelses-id-en pluss
forsøksnummeret, og denne regelen kan da forenkles.

**Status er beregnet, aldri lagret** — samme lære som abonnement og
agentoppgaver. Den innsettings-bare hendelsestabellen over
(dispatch_event) skrives bare av arbeiderne, både fra sendingen, fra
webhook-køen og fra avstemmingen:

| `kind` | Kilde | Betyr |
| --- | --- | --- |
| `sendeforsok` | regnmed | arbeideren er i ferd med å kalle leverandøren |
| `ikke_sendt` | regnmed | forespørselen nådde beviselig aldri fram |
| `uavklart` | regnmed | utfallet er ukjent, ingen vet om C2 tok imot dokumentet |
| `akseptert` | leverandøren | validert og tatt imot av C2 |
| `leveringsfeil` | leverandøren | aksesspunktet melder feil uten bevis for at kjøperen ikke fikk dokumentet, for eksempel en transportfeil. Behandles som `uavklart` ved omsending |
| `avvist` | leverandøren | Schematron-/valideringsfeil — **detail** bærer regelen og teksten |
| `levert` | AS4-kvittering via leverandøren | fremme hos kjøperens aksesspunkt |
| `mlr` | Peppol MLR | kjøperens system avviste/godtok meldingen |
| `svar` | Peppol Invoice Response (IMR) — **ikke tilgjengelig hos Recommand** | kjøperen har akseptert, bestridt, betalt … |

Hendelsene dedupliseres på `event_key` (unik kolonne, som
`payment_intent_id` på kortbetaling, migrasjon 0043). Flere arbeidere
kan behandle hendelser i ulik rekkefølge, så statusen per forsøk regnes
etter **rang, ikke ankomst**: `levert` slår `avvist`, som slår
`leveringsfeil`, som slår `akseptert`, som slår `uavklart`, som slår
`ikke_sendt`, som slår `sendeforsok`. Bare
`ikke_sendt` og `avvist` gir lov til et nytt forsøk uten
duplikatkontroll. `GET …/invoices/{iid}/utsendelser`
viser den beregnede statusen per rad. En `avvist` er **ikke** en feil som
svelges: den vises i fakturalisten og purre-/oppfølgingsvisningen, med
regel-id og leverandørens tekst, oversatt der vi kjenner regelen.

**Webhooken er en snarvei, ikke sannheten.** Recommand dokumenterer ikke
hvor lenge de prøver, og API-et kan ikke spille av tapte hendelser. En
periodisk avstemming i `regnmed work` henter derfor status for utsendelser uten
endelig hendelse med `GET /api/v1/documents/{documentId}`, og fra fase 3
innkommende dokumenter sidevis fra `GET /api/v1/documents` med
`direction`, `from` og `to`. `GET /api/v1/inbox` brukes ikke, siden den
ikke er paginert. Én replika avstemmer om gangen (advisory lock), hvert
femte minutt, og går gjennom alle åpne utsendelser side for side, slik at
gamle rader ikke fortrenger nye. Hendelsene går inn i samme
`dispatch_event` og dedupliseres på samme nøkkel.

### 3.4 Validering: XSD er ikke Schematron

docs/ehf.md sier det ærlig: xmllint mot UBL 2.1 XSD beviser velformet
UBL, ikke at PEPPOL BIS-reglene holder. Tre lag:

1. **Før utstedelse, i Rust** — de reglene som avhenger av *data*, ikke
   av rendreren, sjekkes der dataene kommer inn, fordi en utstedt faktura
   ikke kan endres: å rette en avvisning etter utstedelse betyr kreditnota
   og ny faktura. Kjøperens orgnr, adresse og landkode, og
   **kjøperreferanse** (se under).
2. **I CI** — den offisielle Schematron-en for PEPPOL BIS Billing 3.0
   (EN16931 + PEPPOL + de norske reglene, versjon 3.0.22) hentes av
   `scripts/ehf-schematron.sh`, festet med SHA-256, og kjøres mot en matrise
   av rendrede dokumenter (faktura, kreditnota, valuta, nullsats, flere
   satser, uten KID, selger uten mva). Filene vendores ikke, fordi
   OpenPEPPOLs repo ikke oppgir en lisens vi kan videredistribuere dem under.
   Schematron-ene er XSLT 2.0, så CI trenger en XSLT 2-prosessor (Saxon
   HE) — **bare i CI**, aldri i drift, som xmllint i dag. Første kjøring
   fant to feil som ville gitt avvisning: manglende landkode på
   leveringssted (BR-57) og feil mva-kategori for selger uten mva-registrering
   (BR-Z-02). Den fant også at «Foretaksregisteret» manglet. Peppol gir bare
   en advarsel for det (NO-R-002), men opplysningen er lovpålagt, så CI
   feiler på den. Peppol slipper
   nye regelversjoner to ganger i året med fast ikrafttredelse; det legges
   på regelverksrevisjonens sjekkliste (docs/regelverk.md).
3. **Ved innsending** — leverandøren validerer; en avvisning blir en
   `avvist`-hendelse med regelen navngitt (§3.3).

**Funn: kjøperreferansen — rettet i #221.** BIS 3.0 krever
kjøperreferanse (BT-10) eller ordrereferanse (BT-13) (regel
PEPPOL-EN16931-R003). BT-10 bar **vårt eget kundenummer**; nå bærer den
«Deres referanse» fra fakturaen, eller kundens faste referanse
(docs/faktura.md). En faktura uten noen av dem faller fortsatt tilbake
til kundenummeret. Det består valideringen, men en offentlig kjøper kan
ikke rute den. Fase 1 **advarer i sendedialogen** når kjøperen mottar EHF
og ingen referanse er satt. En advarsel før utstedelse krever et
leverandøroppslag i skjemaet og er ikke bygget.

### 3.5 Lagring av det som ble sendt

**XML-en lagres allerede ved utstedelse** (#222, docs/ehf.md): som
bilagsvedlegg på fakturabilaget i objektlagringen (docs/blob-store.md,
innholdsadressert, hash sjekket ved lesing). Utsendelsesraden peker på
vedlegget, og arbeideren sender de **lagrede** bytene, både første gang
og ved omsending. Det oppfyller § 13 annet ledd hvis den gjelder
selgerens kopi (§1.5), og det gjør «hva sendte vi?» til et oppslag i
stedet for en rekonstruksjon.

En faktura utstedt før #222 har ikke noe lagret dokument. Skal den
sendes som EHF, rendrer arbeideren den og lagrer XML-en som vedlegg før
første forsøk. `invoice_ehf` godtar bare vedlegget utstedelsen selv
skrev, så dette vedlegget må leses gjennom `utsendelse.attachment_id`:
arbeideren og visningen av «hva sendte vi?» bruker den pekeren, aldri en
ny rendring.

### 3.6 Avsenderen som Peppol-deltaker

Peppol-reglene krever at aksesspunktet kjenner avsenderen sin.
Hver regnmed-kunde som skal sende EHF, opprettes derfor som avsender hos
leverandøren av en jobb i `regnmed work`, med orgnr og navn fra
Enhetsregisteret (vi onboarder allerede derfra). MLR og fakturasvar
adresseres til **avsenderens** Peppol-id.

**Opprettelsen er maskinell, verifiseringen er det ikke.** En representant
for hver kunde må fullføre Recommands identitetssjekk før selskapet kan
sende (prøvd, §2.3). For Norge sammenligner sjekken personen med
signaturdata i Enhetsregisteret: alene-signatur, prokura eller en rolle
med full rett godtas, felles signatur går til manuell behandling, og en
person som ikke står oppført, avvises. Portalen må derfor be riktig person
om dette i god tid før første EHF. Arbeideren tar imot `company.verification` gjennom
webhook-køen (§3.7). Er kjøperen i ELMA og avsenderen ikke verifisert,
stopper jobben med den grunnen. Den faller ikke tilbake til PDF, fordi
det kan bryte plikten.

Fase 1 oppretter avsenderen **alltid med `isSmpRecipient: false`**, satt
uttrykkelig: standardverdien er `true` (prøvd), og da kan selskapet bli
publisert som mottaker i ELMA. Kildekoden stopper publisering med `false`
på alle veier for Norge, og å endre fra `true` til `false` avregistrerer
selskapet. En vanlig playground gjør aldri SMP-registreringer, så dette kontrolleres
også med BogenTech i produksjon ved å lese SMP-en før noen kunde kobles
på. Et slikt selskap får ingen innkommende MLR gjennom Recommand (§2.3).

**Mottak er en egen beslutning.** Å registrere et selskap som mottaker av
faktura i ELMA betyr at leverandørene deres **må** sende EHF dit — fra
den dagen. Det kan ikke skje i stillhet. Fase 3 gjør det som et
uttrykkelig valg per selskap, med innkommende EHF inn i bilagsinnboksen
samme vei som e-post-inn (docs/epost-inn.md): logget, dedup på
dokument-id, aldri stille forkastet. Bygget 2026-11-30, se §3.8. En kunde som kommer fra et annet
system, er ofte alt registrert der; registreringen må flyttes (avregistrering
hos det gamle aksesspunktet først).

### 3.7 Webhook gjennom arbeidskøen

API-et er bare inngangen. `POST /webhooks/recommand` gjør dette og
ingenting annet:

1. Avviser en kropp over 64 KB.
2. Verifiserer `X-Signature` (HMAC-SHA256) over de **rå bytene**, med
   konstant-tids sammenligning. Feil signatur gir `401`.
3. Publiserer de rå bytene til JetStream-strømmen
   `REGNMED_PEPPOL_EVENTS` (emne `regnmed.peppol.events`, work queue,
   fillagring, duplikatvindu 120 s), med `X-Idempotency-Key` som
   `Nats-Msg-Id`, eller SHA-256 av kroppen hvis headeren mangler.
4. Svarer `200` **først når JetStream har bekreftet publiseringen**.
   Feiler den, svarer endepunktet `503`, slik at Recommand prøver igjen.

API-et skriver ingenting i databasen her. Meldingen er ikke en dørklokke
som på `regnmed.jobs`: den er hendelsen selv, fordi køen er eneste kopi
til en arbeider har behandlet den. Innholdet vi har sett, er id-er,
hendelsestype og leveringsstatus, ikke fakturadata.

Alle replikaer av `regnmed work` deler den varige konsumenten
`peppolworkers`, så JetStream gir hver melding til én av dem:

- Arbeideren kontrollerer `teamId` og **ruter på hendelsestype**.
  `document.sent` og leveringsstatus slår opp utsendelsen og skriver
  hendelsen i `dispatch_event` med `on conflict (event_key) do nothing`.
  Arbeideren committer og **ack-er først etterpå**.
- Ukjente hendelsestyper ack-es som no-op. Ugyldig JSON med gyldig
  signatur logges og avsluttes med `term`, slik at den ikke går i ring.
- Duplikatvinduet alene er ikke nok, fordi en senere levering kan komme
  etter 120 sekunder. Den varige dedupen er `event_key`.
- En databasefeil gir `nak` med forsinkelse, så meldingen forblir i køen.
- En utgående dokumenthendelse kan komme før sendesvaret har skrevet
  koblingen. Arbeideren gjør da `nak` med 5 sekunders forsinkelse, inntil fem leveringer, og
  ack-er deretter med en logglinje. Avstemmingen (§3.3) henter statusen.
- `company.verification` oppdaterer avsenderens status, og
  `document.received` henter XML-en og legger den i bilagsinnboksen
  (§3.8). Det er den eneste hendelsen som kaller leverandøren.

Er NATS nede lenger enn Recommand prøver, går webhooken tapt, men
utgående status hentes likevel av avstemmingen.

### 3.8 Mottak til bilagsinnboksen

Frivillig per selskap fra 2026-11-30 (#69 fase 3, #186). Plikten til å
motta gjelder fra 1.1.2030 (§1.2), men et selskap som tar imot, får
leverandørfakturaene rett i innboksen fra 1.1.2027, når leverandørene må
sende EHF til den som kan motta.

**Valget.** En admin (`SELSKAP_ADMIN`) slår mottak på eller av i
Administrasjon → Firma, kortet «EHF-faktura». Det krever at selskapet
alt er avsender og verifisert (§3.6): Recommand publiserer bare et
verifisert norsk selskap. `POST /companies/{id}/peppol/receiver`
`{ "mottar": true|false }` skriver beslutningen i
`peppol_receiver_change` (innsettings-bar: hvem, hva, når) og lager en
jobb. Arbeideren setter `isSmpRecipient` hos Recommand og lagrer svaret
i `peppol_sender.is_receiver`. Beslutningen er vår; om leverandøren har
**publisert** den, er leverandørens svar, og portalen viser begge.
Jobben anvender alltid den **nyeste** beslutningen og ser etter en gang
til før den slutter, så på-så-av i rask rekkefølge ender aldri på «på».
`GET` samme adresse gir status og de 20 siste endringene.

**Flyten for et dokument:**

1. Recommand sender `document.received` (`documentId`, `companyId`,
   `teamId`). API-et verifiserer signaturen og legger hendelsen på
   `REGNMED_PEPPOL_EVENTS` som alle andre (§3.7). API-et kaller aldri
   leverandøren og skriver ingenting i databasen.
2. Arbeideren henter dokumentet (`GET /documents/{id}`), finner
   selskapet gjennom `peppol_sender.provider_company_id`, og lagrer
   **XML-en uendret** som innboksdokument (`application/xml`,
   `uploaded_by` = «Peppol <avsenderens Peppol-id>»). Det er
   originalformatet bokføringsforskriften § 13 annet ledd krever, og
   innboksen gjør det uforanderlig fra ankomst (docs/bilagsinnboks.md).
   Presist: det vi lagrer, er UBL-dokumentet slik aksesspunktet har
   pakket det ut av AS4/SBD-konvolutten og leverer det i API-et
   (`document.xml`, en JSON-streng), kodet som UTF-8. **Det er IKKE de
   bytene avsenderen sendte** — se «Live-runden» under: Recommand
   serialiserer dokumentet på nytt. Innholdet (elementer, attributter,
   tekst) er det samme; skrivemåten er det ikke.
3. `peppol_received` (innsettings-bar) får én rad per leverandørdokument,
   med **dokument-id-en som primærnøkkel**. Samme dokument igjen — en
   ny levering av webhooken, eller innboksavspørringen som finner det —
   er en no-op. Samme **bytes** under en ny id peker på innboksdokumentet
   som alt har dem (samme SHA-256-regel og samme lås som en opplasting),
   med `joined = true`. En slik levering er ikke dokumentets **kilde**: en
   opplasting som får de samme bytene over Peppol etterpå, er fortsatt en
   opplasting, uten Peppol-merke og uten Peppol-advarsel.
4. **Først når transaksjonen er committet**, markeres dokumentet som lest
   hos Recommand (`mark-as-read`). Feiler det, prøves hele steget igjen,
   og steg 3 gjør det ufarlig.

**Ingenting forsvinner i stillhet.** Et dokument som ikke kan leses som
EHF-faktura eller -kreditnota, eller som er adressert til et annet orgnr
enn selskapets, havner i innboksen likevel, med en advarsel
(`peppol_received.warning`) som vises i listen og på dokumentet. Et
dokument for en leverandørkonto vi ikke kjenner, eller uten XML, lagres
ikke og blir liggende **ulest** hos Recommand: hendelsen prøves på nytt
og innboksavspørringen tar det igjen, men det skrives også **én** rad i
`peppol_unroutable` (innsettings-bar, første gang, aldri én per forsøk),
så et menneske kan se det:

```sql
select provider_document_id, provider_company_id, reason, first_seen_at
from peppol_unroutable u
where not exists (select 1 from peppol_received r
                  where r.provider_document_id = u.provider_document_id)
order by first_seen_at;
```

Rader som senere ble plassert (for eksempel etter at selskapet fikk
avsenderraden sin), faller ut av spørringen av seg selv.

**Webhooken er en snarvei også her.** Avstemmingen (§3.3) avspør i
tillegg Recommands innboks (`GET /inbox`, alt som ikke er markert lest)
hvert femte minutt og tar imot det som ligger der. En tapt webhook
forsinker altså et bilag, men mister det ikke.

**Forslaget er det samme som før.** En mottatt EHF får
bokføringsforslaget fra `GET …/inbox/{doc}/ehf` (docs/ehf.md «Inn»), og
ingenting bokføres automatisk (docs/bilagstolkning.md). Listen bærer
`kilde: "peppol"` og `peppol_advarsel`, og portalen merker dokumentet
«Peppol».

**Testet** (`tests/grupper/peppol_receive.rs`, mot en simulert
leverandør): en forfalsket hendelse avvises med 401 og når ikke køen,
XML-en leverandøren leverer (CRLF, etterfølgende mellomrom) lagres
byte-identisk, en gjentatt levering er en no-op, lest-markeringen skjer
etter lagringen, tapte webhooker hentes av innboksavspørringen, et
dokument som ikke kan plasseres står én gang i `peppol_unroutable`, og en
opplasting beholder kilden sin når de samme bytene kommer over Peppol. Hver vakt er sett feile.

**Live-runden 2026-11-30** (Peppol-testnettet, Recommands playground,
denne grenens mottakskode kjørt lokalt mot en egen database — testklyngen
ruller bare fra `main`). En 1-krones testfaktura `RX-LIVE-1` ble sendt fra
et verifisert avsenderselskap til BogenTech (`0192:935115086`, alt
registrert som mottaker), levert, og lå ulest i BogenTechs innboks hos
Recommand. `receive` hentet den, lagret den som `EHF-faktura
RX-LIVE-1.xml` med kilde `peppol` og uten advarsel, markerte den lest, og
en gjentakelse ga samme innboksdokument (`new=false`). Lagret SHA-256 var
lik leverandørens `document.xml`, og bokføringsforslaget leste
fakturanummer, selger, begge orgnr og 1,00 kr riktig. `PUT
/companies/{id}` med `isSmpRecipient: true` på et selskap som alt var
mottaker, svarte `true`. Dokumentet ble etterpå satt tilbake til ulest,
slik at testklyngen henter det når koden er rullet ut der.

**Funnet:** XML-en Recommand leverer, er **ikke** bytene som ble sendt.
Sendt: 4 252 byte med XML-deklarasjon og prefiksene `cbc:`/`cac:`.
Mottatt: 8 498 byte uten deklarasjon, med `ns0:`-prefiks og
navneromsdeklarasjon på hvert element, og med annen innrykking. Etter
kanonisering (C14N 2.0 med normaliserte prefikser) er de to like når
mellomrommet mellom elementene ses bort fra, og ulike ellers: elementer,
attributter og tekst er de samme, innrykkingen er det ikke. Utsendelsens
kopi hos Recommand er byte-identisk med det vi sendte, og dokumentet gikk
over AS4 (samme meldings- og konvolutt-id på begge sider, AS4-kvittering,
`phase4`). Omskrivingen skjer altså i Recommands AS4-gateway, som ikke er
i det åpne repoet; om det er på sende- eller mottakssiden, kan vi ikke se,
fordi begge ender var Recommand. Recommands app lagrer det gatewayen
leverer, uendret, og beholder bare en egen original når dokumentet kom i
en container (for eksempel Factur-X). For ren UBL er det etter deres
design ingen annen kopi, så `download-package` har bare den samme XML-en.
Bytene avsenderen sendte, kan vi altså ikke hente. Om dette er en feil
eller tillatt oppførsel for et aksesspunkt, har vi ikke slått fast. Om en slik
omskrevet, innholdslik XML oppfyller bokføringsforskriften § 13 annet
ledd («i sitt opprinnelige format»), er et tolkningsspørsmål for
operatøren. Formatet (strukturert UBL-XML) er bevart, men bytene er det
ikke.

**Avgjort 2026-12-18 (operatøren, #417):** det innholdslike UBL-dokumentet
aksesspunktet leverer, regnes som originalen etter § 13 annet ledd.
Kravet gjelder formatet, og formatet er bevart: strukturert EHF/UBL-XML
med de samme elementene, attributtene og tekstene, ikke en PDF eller en
tolkning. Bytene vi lagrer, er de første vi får, og innboksen låser dem
med SHA-256 fra ankomst, så ingenting endres etter mottak. Recommand ble
ikke spurt: et svar var ikke ventet før 1. januar. Vurderingen tas opp
igjen hvis Skatteetaten eller en revisor leser bestemmelsen annerledes,
eller et aksesspunkt kan levere bytene avsenderen sendte.

**Ikke bygget:** fakturasvar (IMR) og MLR (fase 2), og flytting av en
ELMA-registrering fra et annet system (må fortsatt gjøres for hånd:
avregistrering der først). **Ikke bevist ennå:** mottak i den utrullede
testklyngen, som venter på at koden er i `main`.

## 4. Fasene

**Per 2026-11-21 er det under seks uker til 1.1.2027.** Den kritiske
stien er leverandøravtalen og kundenes verifisering, ikke koden.

### Fase 0 — nå (operatøren, uke 47–48)

- Leverandør valgt: Recommand. Kontrollere oppføringen i OpenPeppols
  liste, avgjøre om kontraktsverifisering er verdt å spørre om (§2.3), lese
  og signere avtale +
  databehandleravtale. Playground og Peppol-testnettet er prøvd (§2.3). På
  testnettet virker oppslaget for `0192`, og en avsender med
  `isSmpRecipient: false` står ikke i SML-en. Levering til et annet
  aksesspunkt er prøvd (§2.3). Oppslaget og avsenderregelen må også
  bekreftes med BogenTech i produksjon.
- ~~Bekrefte datalagring i EØS og legge leverandøren til som
  underdatabehandler~~ **Gjort:** Recommand står i bilag 1 punkt 8 i
  vilkårsversjonen datert 2026-12-19, den første som rulles ut, så ingen
  kunde trenger eget varsel (docs/kundevilkar-gjennomgang.md).
- API-nøkkel og webhook-hemmelighet i klusterets secrets, aldri i repoet
  (docs/secrets.md), adressene registrert i docs/secrets.md.

### Fase 1 — minimum for 1.1.2027 (kode)

1. `regnmed-gov`-klient: opprett avsender med `isSmpRecipient: false`,
   slå opp mottaker per dokumenttype, send dokument, les dokumentstatus,
   verifiser webhook. Eget SML/SMP-oppslag for å skille fravær fra feil
   (§3.2).
   Klienten brukes bare av arbeideren; API-et bruker bare
   signaturverifiseringen.
2. Jobbene `peppol_lookup`, `invoice_dispatch` og avsenderoppsett i
   `regnmed work`, med migrasjonen og rettighetene i §3.3.
   `POST …/delivery-check` og
   `POST …/send` legger bare jobben i køen (§3.1). Oppslag som feiler
   stopper sendingen. Portalen og docs/api.md følger `202`-svaret.
3. Migrasjonen i §3.3 (kanal, Peppol-mottaker, vedleggsreferanse,
   hendelsestabell, kobling til leverandørens dokument-id), leserne av
   `to_email` oppdatert; webhook til `REGNMED_PEPPOL_EVENTS` med
   arbeiderkonsument (§3.7) og avstemming med XML-hash, `sendeforsok`
   før POST, `uavklart` og manuell omsending.
4. ~~Sendt XML lagret som vedlegg~~ — gjort i #222. Arbeideren sender de
   lagrede bytene (§3.5).
5. ~~«Deres referanse» på faktura (BT-10) og standard på kunden~~ — gjort
   i #221.
6. Schematron i CI (§3.4 lag 2), og de dataavhengige reglene sjekket før
   utstedelse.
7. Portal: «Send» viser kanalen før klikket («Sendes som EHF til
   Kunde AS (0192:…)») fra `peppol_lookup`-jobben, statuslinje med
   avvisningsgrunn, mottar-EHF-merke på kunden, og en tydelig
   oppfordring til å verifisere selskapet (§3.6).
8. **Driftsselskapets egne abonnementsfakturaer** (`abonnement-oppfolging`
   steg 1) legger samme `invoice_dispatch`-jobb — BogenTech AS er selv
   bokføringspliktig selger til bokføringspliktige kjøpere, og plikten
   gjelder oss fra samme dag. Jobben er uten menneske, så «oppslaget svarer
   ikke» (§3.2) trenger en egen regel: fakturaen står usendt, jobben
   rapporterer den slik den i dag rapporterer et selskap uten
   e-postadresse, og neste kjøring prøver igjen. **Purretrappen starter
   ikke** for en faktura uten utsendelsesrad — ellers regnes påminnelse og
   gebyr fra et forfall på en faktura kunden aldri fikk. For Peppol er
   ikke raden nok: `sendt` i `subscription_follow_up.rs` må kreve
   hendelsen `levert`. En faktura som er `uavklart` eller `avvist`, purres
   ikke, sendes ikke automatisk på nytt, og rapporteres av jobben til
   operatøren, som avgjør den etter reglene i §3.3. `unsent_invoices` må
   også lese den beregnede statusen: en Peppol-rad der siste forsøk er
   `ikke_sendt`, er usendt og får en ny jobb.
9. Integrasjonstest mot en vanlig Recommand-playground (skipper uten
   nøkkel, som nats-testene), med payload **fanget fra ekte leveranser** —
   Stripe-lærdommen (CLAUDE.md punkt 56): payloader skrevet ut fra hva
   koden leser, bekrefter bare kodens egen antakelse.

Det som ikke er med i fase 1, er bevisst: fakturasvar (IMR) finnes ikke
hos Recommand, og mottak er av.

### Fase 2 — Q1 2027

- MLR tolket og vist som forståelig status. Det krever at selskapet
  registreres som mottaker av MLR hos Recommand, at ELMA godtar det, og at
  vi selv kobler MLR-en til fakturaen (§2.3).
- Fakturasvar (IMR) **bare hvis** Recommand får støtte for det eller vi
  bytter leverandør; «betalt»-svar er informasjon, aldri bokføring
  (bankavstemmingen bokfører).
- Kreditnota-kanalen når mottakeren bare tar imot faktura (§1.5).

### Fase 3 — 2027 (frivillig mottak) — bygget 2026-11-30, §3.8

- Per selskap: «Motta EHF fra leverandørene dine» → SMP-registrering via
  leverandøren, innkommende dokumenter til bilagsinnboksen (originalen
  lagres, forslaget regnes ut — docs/ehf.md «Inn»).
- Flytting av eksisterende ELMA-registrering fra forrige system.

### Fase 4 — før 1.1.2028

- Kjøperens orgnr påkrevd ved salg til virksomhet (§ 5-1-2).
- Salgsdokumentet skal alltid sendes (§ 5-2-1 fjerde ledd): «usendte
  fakturaer» som egen visning og som revisjonskontroll. `abonnement-oppfolging`
  sender også betalte abonnementsfakturaer (rettet i #223,
  docs/abonnement.md §5.3).

### Fase 5 — før 1.1.2030

- Mottak obligatorisk: alle selskaper registrert som mottakere (med
  § 1-2-unntaket for lav omsetning som det eneste flagget, §1.3).

## 5. Funn underveis som ikke venter på denne saken

- ~~**BT-10 = vårt kundenummer**~~ — rettet i #221: «Deres referanse» på
  fakturaen og fast referanse på kunden.
- ~~**Kortbetalte abonnementsfakturaer sendes ikke**~~ — rettet i #223:
  oppgjorte abonnementsfakturaer og kreditnotaene deres sendes nå, og
  e-posten sier om fakturaen er betalt eller kreditert.
- ~~**EHF-en rendres fra kundens nåværende kontaktdata**~~ — rettet i
  #222: EHF-en rendres og lagres ved utstedelse (docs/ehf.md).

## 6. Avgjørelser operatøren må ta

1. ~~**Leverandør.**~~ Avgjort 2026-11-21: vi starter med Recommand og
   vurderer valget senere (§2.3). Avtalen er ikke signert.
2. **Hvem bærer dokumentprisen — fortsatt åpen.** Pakkevedtaket
   (docs/abonnement.md §4) sier at alt er inkludert i 49/129/299 kr/mnd. Med
   Recommand koster et dokument omtrent 0,82–1,70 kr når en betalt plan
   er fullt utnyttet (11,70 NOK/EUR), og både sendte og mottatte teller.
   Dokumenter over planen koster omtrent 3,51 kr på gratisplanen, 2,34 kr
   på €29, 1,17 kr på €99, 0,94 kr på €199 og 0,82 kr på €349. **Forslag:**
   10 EHF-dokumenter per selskap per måned inkludert, deretter 2 kr per
   dokument. **2 kr taper penger på overforbruk på gratisplanen og €29**,
   så vi må over på €99 før overforbruk faktureres til 2 kr. Til
   sammenligning (offisielle prissider, 2026-11-21):
   Tripletex tar 4 kr i 2026 og 5 kr per sendt faktura i 2027, Conta
   Standard «fra 3,38 kr», mens Fiken inkluderer sending og Conta Smart
   har ubegrenset EHF. Avgjør også når eget aksesspunkt eventuelt blir
   verdt å se på igjen.
3. ~~**Lagre sendt XML**~~ Avgjort og bygget i #222 (§3.5).
4. ~~**Mottak:**~~ Avgjort 2026-11-30: frivillig per selskap, bygget
   (§3.8).
5. **Hva hvis fase 1 ikke er i drift 1.1.2027.** Plikten er kundenes, og
   det finnes ingen innebygd utsettelse. Kundene må i så fall varsles om
   at fakturaer til ELMA-registrerte kjøpere ikke kan sendes lovlig fra
   regnmed før utsendelsen er på plass.
