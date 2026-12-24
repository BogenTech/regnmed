# Årsregnskap til Regnskapsregisteret

Regnskapspliktige skal sende årsregnskapet til Regnskapsregisteret i
Brønnøysund. Issue #12. For regnskapsåret 2026 er siste frist uten
forsinkelsesgebyr **31. juli 2027**.

regnmed lager tallene til skjemaet RR-0002 fra hovedboken. De vises i
portalen og kan lastes ned som underskjemaet i Brønnøysundregistrenes eget
XML-format. **Innsendingen er bygget** etter mva-meldingens mønster: en
person godkjenner med ID-porten, og regnmed fyller ut og signerer skjemaet i
Altinn med personens innlogging ([Innsending fra regnmed](#innsending-fra-regnmed)).
Den er **av** til den som drifter regnmed, har satt `AARSREGNSKAP_APP_URL`
og `noteMaskinellBehandling` (`AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING`,
10 for maskinell saksbehandling, se under).
Til da laster kunden ned tallene og sender i Altinn selv, og den veien
virker uten noen godkjenning.

## Regelverket

Kilder: regnskapsloven (LOV-1998-07-17-56, sist endret ved
LOV-2025-06-20-106), regnskapsforskriften kap. 8 (FOR-2006-09-07-1062) og
brreg.no. Lest 2026-11-29.

- **Fastsettelse, § 3-1 annet ledd.** Årsregnskapet skal fastsettes senest
  seks måneder etter regnskapsårets slutt. For et kalenderår er det
  30. juni.
- **Underskrift, § 3-5.** Årsregnskapet skal underskrives av alle
  styremedlemmene og daglig leder. Dette gjelder selve årsregnskapet.
  Altinn krever ikke at det innsendte dokumentet er underskrevet («Det er
  ikke krav om at årsregnskapet er underskrevet», info.altinn.no). Én
  person med rett til det signerer innsendingen.
- **Innsendingsplikt, § 8-1.** Den regnskapspliktige sender årsregnskapet,
  og der det kreves også årsberetning og revisjonsberetning, til
  Regnskapsregisteret.
- **Frist, § 8-2.** Innen én måned etter fastsettelsen.
- **Forsinkelsesgebyr, § 8-3 og forskriften § 8-3-1.** Gebyret løper hvis
  ingenting er mottatt **før 1. august** året etter regnskapsåret. Det er
  ett rettsgebyr per uke i 8 uker, to per uke i 10 uker og tre per uke i
  8 uker. Det blir 52 rettsgebyr. Med rettsgebyret på 1 345 kr er det
  69 940 kr (brreg.no).
- **Elektronisk innsending, forskriften § 8-2-1.** Gjennom Altinn.
- **Størrelsesgrenser, § 1-5** (endret ved LOV-2024-06-21-42, i kraft
  1. november 2024). De gamle grensene på 70/35/50 gjelder ikke lenger.
  - *Små foretak*: overskrider på balansedagen høyst én av tre grenser:
    balansesum 84 mill. kr, salgsinntekt 168 mill. kr og 50 årsverk i
    gjennomsnitt.
  - *Mikroforetak*: grensene er 5 mill. kr, 10 mill. kr og 10 årsverk.
    Mikroforetak følger reglene for små foretak.
  - Et foretak skifter kategori først når grensene er passert to år på
    rad (§ 1-5 åttende ledd).
  - Altinn-skjemaets hjelpetekst har byttet om de to beløpene. Loven sier
    balansesum 84 mill. kr og salgsinntekt 168 mill. kr.
  - Foretak av allmenn interesse følger reglene for store foretak (§ 1-6).
- **Sammenligningstall, § 6-6.** Fjorårets tall skal vises ved siden av.

Overgangsregelen for hvilket regnskapsår de nye grensene første gang
gjelder, er ikke kontrollert. regnmed regner ikke ut størrelseskategorien.
Kunden svarer selv i skjemaet om reglene for små foretak er fulgt.

## Innsendingsveien

Alt under er lest fra primærkilder 2026-11-29. Ingenting er sendt inn,
bestilt eller godtatt.

**Skjemaet er en Altinn 3-app.** Brønnøysundregistrene har ikke noe eget
API. Appen for vanlige selskaper er `brg/aarsregnskap-vanlig-202406`,
«Årsregnskap RR-0002»:

- Produksjon: `https://brg.apps.altinn.no/brg/aarsregnskap-vanlig-202406`
  (lenket fra
  [info.altinn.no](https://info.altinn.no/skjemaoversikt/bronnoysundregistrene/arsregnskap/))
- Test: `https://brg.apps.tt02.altinn.no/brg/aarsregnskap-vanlig-202406`,
  med samme metadata som produksjon

Søsterappene `-begr-202405` (begrenset regnskapsplikt), `-funk-202405`
(oppstilling etter funksjon) og `-ideelle-202402` (ideelle organisasjoner)
dekker andre tilfeller. regnmed lager bare `vanlig`.

Altinn 2-tjenesten gikk parallelt til 31. mars 2026 ifølge Brønnøysunds
webinar 9. september 2025. Digdir oppgir 31. mai 2026 for når hele
Altinn II stenger for innsending. Ingen side på brreg.no bekrefter den
faktiske stengedatoen, men begge datoene er passert.

**Datatypene** står i appens `applicationmetadata`, vendored i
`aarsregnskap/applicationmetadata.json`:

| Datatype | Innhold | Antall |
| --- | --- | --- |
| `Hovedskjema` | XML, modell `RR0002H_M`, dataFormatId 1266, versjon 51820 | 1 |
| `Underskjema` | XML, modell `RR0002U_M`, dataFormatId 758, versjon 51980 | 1–2 (selskap, eventuelt konsern) |
| `Vedlegg` | pdf, doc(x), xls(x), rtf, odt, ods, jpg, png, tif. Høyst 30 MB | 0–20 |
| `VedleggBaerekraft` | zip | 0–1 |

**Prosessen** står i `aarsregnskap/process.bpmn`. Først kommer oppgaven
`Utfylling`, med handlingen `confirm`. Så kommer `Signering`, en
signeringsoppgave med handlingene `sign` og `reject`, og til slutt
avslutning.

**API-flyten** er Altinns vanlige app-API. Altinns egen dokumentasjon
bruker nettopp årsregnskapet som eksempel
([sbs/apis](https://docs.altinn.studio/nb/altinn-studio/v8/guides/integration/sbs/apis/)):

1. opprett instans
2. last opp `Hovedskjema` og `Underskjema`, og eventuelle vedlegg
3. `process/next` til signering
4. signer
5. hent kvitteringen

Det er samme maskineri som mva-meldingen allerede bruker
([mva.md](mva.md)).

**Hvem kan handle** står i Altinns ressursregister. Rollene er REPR,
KONT, MEDL, FFØR, NEST og KNUF. Tilgangspakkene er
`regnskap-okonomi-rapport`, `regnskapsforer-med-signeringsrettighet`,
`regnskapsforer-uten-signeringsrettighet`, `regnskapsforer-lonn`,
`ansvarlig-revisor`, `revisormedarbeider`, `forretningsforer-eiendom` og
`tjenester-nuf`. Utdraget er vendored i
`aarsregnskap/resourceregistry.policy-subjects.json`.

### Signeringen krever en person i ID-porten

Brønnøysund skriver i webinaret 9. september 2025: «Signering krever at
man er autentisert som person via ID-Porten». De omtaler det som et
formkrav. En **systembruker** kan opprette instansen, fylle den ut, laste
opp vedlegg og låse skjemaet («komplett innsending»), men ikke signere.
Altinns oppsettsside sier det samme: sluttbrukeren hos kunden må
fortsatt signere årsregnskapet etter at det er ferdig utfylt.

Det gir to veier:

1. **Systembruker fyller ut, personen signerer i Altinn.** regnmed sender
   et komplett, låst skjema. Daglig leder eller en annen med rett åpner
   det i Altinn og signerer. Systembrukeren er allerede bygget for
   a-meldingen ([gov.md](gov.md), #180).
2. **Hele innsendingen på personens ID-porten-token.** Webinaret kaller
   dette «Systeminnsending med signering ID-porten». Det er samme mønster
   som mva-meldingens «Godkjenn og send» ([mva.md](mva.md)). Personen
   logger inn med ID-porten for akkurat denne innsendingen, og regnmed
   oppretter instansen, laster opp, bekrefter og signerer på personens
   vegne. Scopene er de samme som mva-meldingen bruker:
   `altinn:instances.read` og `altinn:instances.write`. ID-porten-klienten
   har dem allerede.

**Valgt: vei 2**, med mva-meldingens godkjenningsflyt gjenbrukt (#186).
Personen ser tallene, logger inn med ID-porten og har signert når flyten
er ferdig. Det er det samme løftet regnmed allerede gir for
mva-meldingen. Appen håndhever personkravet selv: tekstressursen
`SigningValidator.message01` sier «Du må være logget inn som person for å
signere dokumenter».

### Hva appen krever, lest fra TT02

Hentet uten innlogging 2026-11-30 fra
`https://brg.apps.tt02.altinn.no/brg/aarsregnskap-vanlig-202406`. Ingen
instans er opprettet, ingenting er sendt.

**Verifisert** (lest direkte fra appen):

- `applicationmetadata`, `process.bpmn` og begge JSON-skjemaene i TT02 er
  identiske med produksjonskopiene vendored i `aarsregnskap/`.
- `Hovedskjema` og `Underskjema` har `autoCreate: true`. De opprettes
  sammen med instansen og fylles derfor med PUT, ikke legges til.
- `Vedlegg` hører til oppgaven `Utfylling`, tar blant annet PDF og har
  høyst 20 filer på 30 MB.
- Når oppgaven `Signering` avsluttes, skriver appen datatypen `signature`
  (`signatureDataType`). Den signerer `ref-data-as-pdf`, `Hovedskjema`,
  `Underskjema`, `Vedlegg` og `VedleggBaerekraft`.
- Knappen som går fra utfylling til signering er en `ActionButton` med
  handlingen `confirm`. Knappen «Signer og send inn» har handlingen `sign`
  (`api/layouts/hovedskjema` og `api/layouts/Signering`).
- Knappen `reject` vises bare når `systemNavn` er «Altinn». Et skjema
  fylt ut av et sluttbrukersystem kan altså ikke sendes tilbake til
  utfylling fra signeringen.
- Tekstressursene sier at `noteMaskinellBehandling` er påkrevd og «må
  enten være 10 eller 20», og at `systemNavn` ikke kan være «altinn». Hva
  10 og 20 betyr, står ingen steder.
- Feltet `noteMaskinellBehandling` finnes ikke i appens egne
  utfyllingssider. Appen setter det altså selv når en person fyller ut i
  Altinn.

**Antatt, bekreftet i TT02 2026-12-06** (Altinns generelle app-API, se
andre kjøring under):

- Prosessen flyttes med `PUT …/process/next` og body
  `{"action": "confirm"}` og så `{"action": "sign"}`, slik appens egne
  knapper gjør det.
- `GET …/validate` gir appens egne valideringsfeil før noe flyttes.
  Alvorlighet 1 er en feil som stopper.
- Etter `sign` går prosessen gjennom gatewayen til slutthendelsen, og
  instansen står som avsluttet (`process.ended` satt, ingen
  `currentTask`).
- Kvitteringen er Altinns egen oppføring av den avsluttede instansen.
  Appen har ingen tilbakemeldingsoppgave slik mva-meldingen har.

Det antatte ble prøvd i TT02 etter at brukeren sa ja, og alle fire
punktene holdt. Ett funn kom i tillegg: `/validate` melder et vedlegg som
fortsatt virusskannes som en feil (første kjøring under).

**Første kjøring i TT02** (2026-12-05, innsending `01a2462e`, 311032240,
regnskapsår 2025, `noteMaskinellBehandling` 20 som prøveverdi): innlogging
med selskapets syntetiske daglige leder, instans opprettet
(`51615996/0e1ea921…`), skjemaene og notene lastet opp. Appens
`/validate` svarte da `DataElementFileScanPending`: Altinn virusskanner
et opplastet vedlegg, og til skanningen er ferdig, står den som en feil.
regnmed leste den som et avvik, slettet utkastet og stoppet. Siden venter
valideringen på skanningen (inntil 30 sekunder, så stopper innsendingen
som en feil som kan prøves igjen) i stedet for å melde avvik
(`regnmed-gov::altinn_app::AppClient::validate`).

**Andre kjøring i TT02** (2026-12-06, innsending `01a24adb`, samme selskap,
år og prøveverdi, image `sha-cf555911`): **hele flyten gikk gjennom.**
Instans `51615996/f1390e3f…` opprettet 10:18:10, validert, bekreftet og
signert 10:18:16, og Altinn avsluttet prosessen (`EndEvent_1`) og arkiverte
instansen. Notene ble skannet `Clean`. regnmed lagret kvitteringen og
appens PDF av skjemaet (fem sider, «Årsregnskap RR-0002»), og tallene i
PDF-en stemmer med hovedboken: salgsinntekt 120 000, annen driftskostnad
20 000, skattekostnad 22 000, årsresultat 78 000 overført til annen
egenkapital, bankinnskudd 130 000. Fastsettelsesdato og navnet på den som
bekrefter (selskapets syntetiske daglige leder) står som sendt. ID-porten
ba om nytt samtykke for Altinn-scopene, som varer i to timer.

**Tredje kjøring i TT02** (2026-12-06, innsending `01a24d11`, 310857734,
regnskapsår 2025, image `sha-a403c2b8`): første kjøring med
`noteMaskinellBehandling` **10**, og første med desimaler i antall årsverk
(0,5 i portalen, sendt som `0.5`). Innlogging med selskapets syntetiske
daglige leder, instans `51600592/b9dc4392…` opprettet 20:36:12, validert,
bekreftet og signert 20:36:19, og Altinn avsluttet prosessen
(`EndEvent_1`) og arkiverte instansen. Notene ble skannet `Clean`. Appen
godtar altså 10. Om Brønnøysund faktisk behandler innsendingen maskinelt,
vises ikke i TT02.

**Fjerde kjøring i TT02** (2026-12-23, innsending `01a2a38d`, 310857734,
regnskapsår 2025, image `sha-fe264b80`): den første **korrigeringen**, det
første årsregnskapet med **utbytte** og de første **notene skrevet av
regnmed**, i samme innsending. Perioden ble åpnet igjen, et utelatt foreslått
utbytte på 50 000 kr ført med bilag datert 31.12.2025 (2050 mot 2800), og
perioden låst. Innlogging med selskapets syntetiske daglige leder, ny instans
`51600592/10e33b7e…` opprettet 16:39:25, signert 16:39:31, og Altinn avsluttet
prosessen (`EndEvent_1`) og arkiverte den. Notene ble skannet `Clean`.
Innsendingen peker på den fra tredje kjøring (`korrigerer`), og appens PDF
viser tallene fra hovedboken: årsresultat 78 000, ordinært utbytte 50 000,
28 000 til annen egenkapital, utbytte 50 000 som kortsiktig gjeld,
egenkapital 58 000 og 0 årsverk. Hvordan Regnskapsregisteret behandler to
innsendinger for samme år, vises ikke i TT02.

### Brønnøysunds egen dokumentasjon

Lest 2026-12-06 fra
[brreg.github.io/docs](https://brreg.github.io/docs/apidokumentasjon/regnskapsregisteret/maskinell-innrapportering/hvordan-sende-inn/)
og kildefilene i [brreg/docs](https://github.com/brreg/docs):
veiledningen, «Test og produksjon», designmalene (`.xlsx`) og
Postman-samlingen.

- **Flyten** er den regnmed bruker: instans, fyll ut, lås (`confirm`),
  signer (`sign`). Signering krever ID-porten, og å signere sender inn.
  Scopene er `altinn:instances.read` og `altinn:instances.write`.
- **Før produksjon** skal leverandøren **oppsummere testen**: hva som er
  testet, status etter testen og en oversikt over feil og mangler.
  Brønnøysund kan be om dokumentasjon på hvordan integrasjonen er testet.
  Bare syntetiske data fra Tenor i test.
- **Hjelpekanal:** Slack-kanalen
  [C08HF9DEALT](https://digdir-samarbeid.slack.com/archives/C08HF9DEALT) i
  Digdirs samarbeidsslack.
- **`noteMaskinellBehandling`: 10 gir maskinell saksbehandling, 20 gir
  det ikke.** Brønnøysund har ikke publisert det. Designmalen sier bare
  «Her gjelder reglene som er definert nedenfor», og reglene står ikke
  der. Svaret kom fra et annet sluttbrukersystem: Wenche skrev i commit
  [96c7855e](https://github.com/olefredrik/Wenche/commit/96c7855e)
  (2026-05-04) at Brønnøysund hadde bekreftet at 10 gir automatisk
  saksbehandling og 20 ikke, og byttet fra 20 til 10 etter Brønnøysunds
  anbefaling. Det stemmer med kvitteringsteksten i designmalen: et AS uten
  revisjonsplikt som følger reglene for små foretak og har kalenderår som
  regnskapsår, «får årsregnskapet godkjent maskinelt». Brønnøysunds egen
  Postman-mal sender 20, og de to første kjøringene over gjorde det samme.
  regnmed sender 10 i test fra tredje kjøring. Kilden er annenhånds, så
  verdien er fortsatt en driftsinnstilling og ikke kode.
- **Antall årsverk** er `Integer` i designmalen, men XSD-en og appen tar
  desimaler (`decimalScale: 2`). Januar 2027-modellen gjør feltet til
  `xs:decimal` med høyst to desimaler.
- **Summene:** appens kontroller av sum overføringer mot årsresultat og
  sum eiendeler mot sum egenkapital og gjeld er **myke** og godtar et
  avvik på 2. regnmeds tall går opp på kronen, så de slår ikke ut.
- **Kvitteringsteksten:** et AS uten revisjonsplikt som følger reglene for
  små foretak og har kalenderår som regnskapsår, får årsregnskapet
  **godkjent maskinelt**. regnmed sender bare AS som følger reglene for
  små foretak og har kalenderår, så det gjelder alle som også har valgt
  bort revisjon.
- **Januar 2027-modellen** endrer, for det regnmed sender, bare
  desimalfeltene i notene (nå `xs:decimal`) og valutakoden (nå en
  kodeliste der NOK står). Ja/nei-typen bytter navn, verdiene er de
  samme. Hverken TT02 eller produksjon kjører den ennå (sjekket mot appens
  JSON-skjema 2026-12-06).

## Formatet

Begge dokumentene er XML i Altinns orid-dialekt: `<felt
orid="1340">verdi</felt>`.

- Hovedskjemaet har navnerommet
  `http://schema.brreg.no/regnsys/aarsregnskap_vanlig`.
- Underskjemaet har
  `http://schema.brreg.no/regnsys/aarsregnskap_vanlig/underskjema`.
- Rotelementet er `melding` i begge.

**XSD-ene er offentlige**, i Brønnøysunds utviklerdokumentasjon
([brreg.github.io/docs](https://brreg.github.io/docs/apidokumentasjon/regnskapsregisteret/),
kilden i [brreg/docs](https://github.com/brreg/docs/tree/master/content/apidokumentasjon/regnskapsregisteret)).
Der ligger de siden februar 2026, sammen med designmaler, en
Postman-samling og veiledningen for systeminnsending. Denne
dokumentasjonen sa tidligere at XSD-ene ikke var offentlige. Det var feil,
og det ble funnet 2026-12-06 ved å lese Brønnøysunds egne sider på nytt
(se [Brønnøysunds egen dokumentasjon](#brønnøysunds-egen-dokumentasjon)).

Det som også er vendored er **JSON-skjemaene appen selv serverer**, i
`aarsregnskap/Hovedskjema.schema.json` og
`aarsregnskap/Underskjema.schema.json`, hentet fra
`…/api/jsonschema/{datatype}`. Altinn Studio genererer dem fra XSD-ene, og
de beholder XSD-ens metadata:

- navnerom og rotelement
- attributter
- orid-konstanter
- `minOccurs`/`maxOccurs`
- elementrekkefølgen

Testene validerer mot dem og i tillegg med xmllint mot Brønnøysunds
XSD-er, både dagens og modellen for januar 2027. Ett avvik mellom dem:
appens modell krever `versjon="1.1"` på underskjemaets rotelement, og
TT02 tok det imot, men ingen av de publiserte XSD-ene deklarerer det.
Testen fjerner det attributtet før xmllint, og bare det.

**Rekkefølgen betyr noe.** Appen leser XML-en inn i en .NET-modell.
Elementer i feil rekkefølge kan bli forkastet uten feilmelding. Skjemaet
setter dessuten noen summer **først** i gruppen: driftsresultatet før
inntektene, sum eiendeler før anleggsmidlene. Testene sjekker
rekkefølgen mot skjemaet, og de er sett feile på et element i feil
rekkefølge.

Appens egne regler som ikke står i skjemaet:

- `noteMaskinellBehandling` er påkrevd og «må enten være 10 eller 20».
  Hva verdiene betyr, er ikke publisert. Brønnøysunds egen Postman-mal
  sender 20.
- `systemNavn` er påkrevd. Det skal være en konstant fra den som drifter
  programvaren og kan ikke være «altinn».
- Valør `H` betyr hele kroner. Med `T` eller `M` ganger
  Regnskapsregisteret tallene med 1 000 eller 1 000 000.
- `regnskapsreglerSelskap`: `nei` betyr regnskapslovens alminnelige
  regler og `ja` betyr IFRS. Det står i appens kodeliste
  `…/api/options/regnskapsregler`.
- Små foretak skal gi én note **i skjemaet**: gjennomsnittlig antall
  årsverk. Andre noter kan fylles ut i skjemaet eller legges ved som fil.
  Små foretak legger hverken ved årsberetning eller
  kontantstrømoppstilling. Revisjonsberetningen legges ved når foretaket
  har revisor.

### Vendorede filer

Filene ble hentet uten innlogging 2026-11-29 og ligger uendret i
`aarsregnskap/`.

| Fil | Kilde |
| --- | --- |
| `Hovedskjema.schema.json` | `https://brg.apps.altinn.no/brg/aarsregnskap-vanlig-202406/api/jsonschema/Hovedskjema` |
| `Underskjema.schema.json` | `…/api/jsonschema/Underskjema` |
| `applicationmetadata.json` | `…/api/v1/applicationmetadata` |
| `process.bpmn` | `…/api/v1/meta/process` |
| `resourceregistry.policy-subjects.json` | `https://platform.altinn.no/resourceregistry/api/v1/resource/app_brg_aarsregnskap-vanlig-202406/policy/subjects` |
| `RR-0002_1266-51820.xsd`, `RR-0002-U_758-51980.xsd` | [brreg/docs, RR-0002-Vanlig](https://github.com/brreg/docs/tree/master/content/apidokumentasjon/regnskapsregisteret/dokumentasjon-datamodeller-og-designmaler/RR-0002-Vanlig), hentet 2026-12-06 |
| `…_januar_2027.xsd` (begge) | samme sted, modellen for januar 2027 |

Hent dem på nytt når Brønnøysund publiserer en ny app (appnavnet bærer
årstallet), og sjekk dem ved den årlige regelverksrevisjonen.

## Hva regnmed bygger

### Tallene

`regnmed-core::annual_accounts` lager underskjemaet fra saldoene i
hovedboken. Saldoene er de samme `SUM`-spørringene som resultatregnskapet
og balansen bruker ([rapporter.md](rapporter.md)).

**Hver NS 4102-kontoserie hører til nøyaktig én linje.** Tabellen står ett
sted (`RANGES`). En test går gjennom alle kontoer fra 1000 til 8999 og
krever at hver av dem treffer én linje, eller at den står på listen over
kontoer som nektes.

| Kontoer | Linje i RR-0002 |
| --- | --- |
| 1000–1019 | Forskning og utvikling |
| 1020–1069 | Konsesjoner, patenter, lisenser, varemerker o.l. |
| 1070–1079 | Utsatt skattefordel |
| 1080–1099 | Goodwill |
| 1100–1199 | Tomter, bygninger og annen fast eiendom |
| 1200–1219 | Maskiner og anlegg |
| 1220–1229 | Skip, rigger, fly o.l. |
| 1230–1299 | Driftsløsøre, inventar, verktøy, kontormaskiner o.l. |
| 1300–1309 | Investeringer i datterselskap |
| 1310–1319 | Investeringer i annet foretak i samme konsern |
| 1320–1329 | Lån til foretak i samme konsern |
| 1330–1339 | Investeringer i tilknyttet selskap |
| 1340–1349 | Lån til tilknyttet selskap og felles kontrollert virksomhet |
| 1350–1359 | Investeringer i aksjer og andeler |
| 1360–1369 | Obligasjoner |
| 1370–1399 | Andre fordringer (anleggsmidler) |
| 1400–1499 | Lager av varer og annen beholdning |
| 1500, 1502–1529 | Kundefordringer |
| 1501, 1560–1564 | Fordringer på foretak i samme konsern |
| 1780–1789 | Krav på innbetaling av selskapskapital |
| 1530–1559, 1565–1779, 1790–1799 | Andre fordringer (1565 er fordring på eier eller styremedlem, ikke konsern) |
| 1810–1819 | Markedsbaserte aksjer |
| 1820–1839 | Markedsbaserte obligasjoner |
| 1800–1809, 1840–1899 | Andre finansielle instrumenter (Skatteetatens 1800 er ikke-markedsbaserte aksjer) |
| 1900–1999 | Bankinnskudd, kontanter o.l. |
| 2000–2009 | Selskapskapital |
| 2010–2019 | Egne aksjer |
| 2020–2029 | Overkurs |
| 2030–2039 | Annen innskutt egenkapital |
| 2040–2049 | Fond |
| 2050–2079 | Annen egenkapital (udekket tap når saldoen er negativ) |
| 2080–2099 | Udekket tap |
| 2100–2119 | Pensjonsforpliktelser |
| 2120–2129 | Utsatt skatt |
| 2180–2199 | Andre avsetninger for forpliktelser |
| 2200–2209 | Konvertible lån (langsiktig) |
| 2210–2219 | Obligasjonslån |
| 2220–2249 | Gjeld til kredittinstitusjoner (langsiktig) |
| 2260–2269 | Langsiktig gjeld til foretak i samme konsern |
| 2280–2289 | Ansvarlig lånekapital |
| 2130–2179, 2250–2259, 2270–2279, 2290–2299 | Øvrig langsiktig gjeld (2130 derivater og 2160 uopptjent inntekt er gjeld, ikke avsetninger) |
| 2300–2319 | Konvertible lån (kortsiktig) |
| 2350–2359 | Sertifikatlån |
| 2360–2399 | Gjeld til kredittinstitusjoner (kortsiktig) |
| 2400–2459 | Leverandørgjeld |
| 2500–2599 | Betalbar skatt |
| 2600–2799 | Skyldige offentlige avgifter |
| 2800–2899 | Utbytte |
| 2460–2469, 2920–2929 | Kortsiktig gjeld til foretak i samme konsern |
| 2320–2349, 2470–2499, 2900–2919, 2930–2999 | Annen kortsiktig gjeld |
| 3000–3399 | Salgsinntekt |
| 3400–3999 | Annen driftsinntekt |
| 4000–4999 | Varekostnad |
| 5000–5999 | Lønnskostnad |
| 6000–6049 | Avskrivning |
| 6050–6099 | Nedskrivning |
| 6100–7999 | Annen driftskostnad |
| 8000–8029 | Inntekt på investering i datterselskap og tilknyttet selskap |
| 8030–8039 | Renteinntekt fra foretak i samme konsern |
| 8040–8053 | Annen renteinntekt |
| 8080–8089 | Verdiøkning av finansielle instrumenter |
| 8090–8099 | Inntekt på andre investeringer |
| 8054–8079 | Annen finansinntekt (8054/8059 er garantiinntekter) |
| 8100–8104 | Verdireduksjon av finansielle instrumenter |
| 8110–8119 | Nedskrivning av finansielle eiendeler |
| 8130–8139 | Rentekostnad til foretak i samme konsern |
| 8140–8153 | Annen rentekostnad |
| 8105–8109, 8120–8129, 8154–8199 | Annen finanskostnad |
| 8300–8399 | Skattekostnad |
| 8800–8999 | Disponering. Inngår ikke i resultatet ([arsavslutning.md](arsavslutning.md)) |

Grensene følger NS 4102 og Skatteetatens grupperingskodeliste, som
SAF-T-eksporten alt bruker (`saft/naeringsspesifikasjon_2025-2026.csv`).
Kontoplanen regnmed sår, er den samme listen. En test går gjennom hver kode
i listen og krever to ting:

- koden havner i delen kodelistens egen kategori sier, for eksempel
  kortsiktig gjeld eller finanskostnad
- konsernlinjene har nøyaktig de kodene som sier «samme konsern». Unntaket
  er garanti- og finansposter mot konsern (8054, 8075, 8154, 8175), som
  oppstillingsplanen ikke har egen konsernlinje for

Testen er sett feile på 1565 lagt på konsernfordringer.
Kontoplanen er standard, men hvilken linje en kontoserie hører til, er en
vurdering. Tabellen bør derfor gås over av en regnskapsfører før første
innsending.

**Det som ikke kan plasseres, stopper innsendingen.** Det gjelder 8200–8299,
8400–8799, klasse 0 og 9, og kontonumre som ikke begynner med
fire sifre. Har en slik konto saldo, vises den som en hindring, og filen
lages ikke (bokføringsloven § 4 nr. 2). Den forsvinner aldri i stillhet.

**Fortegn:** Inntekter, finansinntekter, egenkapital og gjeld vises
positive. Kostnader og eiendeler vises som bokført.

**Hele kroner:** Hver linje rundes av én gang, med halve kroner bort fra
null. Hver sum er summen av de avrundede linjene, så skjemaet går opp.
Avrundingen kan gi noen kroner forskjell mellom eiendelene og egenkapital
og gjeld. Forskjellen legges på annen egenkapital, og beløpet vises i
portalen. Hver balanselinje kan flytte summen med høyst en halv krone, så
en forskjell større enn halvparten av antall balanselinjer er ikke
avrunding. Da er balansen feil, og det vises som en hindring.

Årsresultatet er summen av de avrundede resultatlinjene. Det kan derfor
avvike fra det bokførte resultatet med høyst en halv krone per linje. Den
samme forskjellen havner i annen egenkapital gjennom avrundingen over.

**Disponeringen** følger det årsavslutningen bokfører
([arsavslutning.md](arsavslutning.md)): årsresultatet føres på 2050, minus
det foreslåtte utbyttet, som føres på 2800.

| Linje | Kommer fra |
| --- | --- |
| Overføringer til/fra fond | 890x |
| Ordinært utbytte | utbyttet disponeringen satte av på 2800, eller på 892x i importert historikk, med rettelser ført etter avslutningen. Vedtok generalforsamlingen et annet beløp enn avsatt året før, kommer forskjellen med her |
| Tilleggsutbytte, ekstraordinært utbytte | utbyttevedtakene ført i året, etter type ([aksjonaer.md](aksjonaer.md)) |
| Mottatt og avgitt konsernbidrag | 893x, etter fortegn |
| Fondsemisjon | 895x |
| Udekket tap | endringen i negativ annen egenkapital |
| Overføringer til/fra annen egenkapital | resten |

Er 2800 ført mot egenkapitalen uten et registrert vedtak eller en
disponering, stopper det filen: regnmed vet ikke hvilken type det er.
**Grense:** et slikt bilag i importert historikk nevnes ikke, siden ingen kan
registrere vedtaket nå. Kontroller disponeringen for et importert år.

Navnene på 89xx følger NS 4102. Andre 88xx- og 89xx-kontoer, som 8940,
8960 og 8990, er del av resten. En historikk som disponerer på 89xx, kan
derfor sendes inn.

- En negativ annen egenkapital vises i balansen som udekket tap
  (rskl. § 6-2). Flyttingen gjøres etter avrundingen, så en
  avrundingsrest ikke kan stå igjen som −1 kr annen egenkapital.
- Disponeringen sier det samme som balansen. Den delen av resultatet som
  endret det udekkede tapet, står på «Udekket tap». Resten står på
  «Overføringer til/fra annen egenkapital».
- Inngangen regnes som annen egenkapital ved årets slutt minus den delen
  av årsresultatet som ikke gikk til en annen linje i tabellen. Andre
  bevegelser på 2050 i året gjør dette anslaget unøyaktig.
- Ubetalt tilleggs- eller ekstraordinært utbytte står på 2800 og vises
  derfor som «Utbytte» i balansen. NRS 8 punkt 6.2.1.7.1 vil ha det under
  annen kortsiktig gjeld. Summene er de samme.
- Et AS med 30 000 kr i aksjekapital som taper 20 000 kr første år, får
  udekket tap −20 000 både i balansen og i disponeringen.
- Fortegnet på disponeringens «Udekket tap» følger av Brønnøysunds egen
  sumformel: «Sum overføringer og disponeringer» legger sammen alle
  postene (designmalen, endret 2022, bare konsernbidrag trekkes fra), og
  summen skal være lik årsresultatet. Ved underskudd er altså udekket tap
  negativt, slik regnmed skriver det.

**Hindringer.** Filen lages ikke før alle disse er borte:

- regnskapsåret er ikke over
- resultatet er ikke disponert, det vil si at året ikke er avsluttet.
  Det gjelder også fjoråret når fjorårstallene er med
- en konto som ikke kan plasseres har saldo
- balansen går ikke opp

**Fjorårets tall** kommer med når hovedboken har noe for fjoråret
(rskl. § 6-6). For et nytt selskap er det ingen fjorårskolonne.

### Hovedskjemaet

`render_main_form` lager hovedskjemaet for et selskapsregnskap etter
regnskapslovens alminnelige regler, og bare for selskaper som ikke er
morselskap.

- **Fra kunden:** fastsettelsesdato, hvem som bekrefter fastsettelsen, om
  reglene for små foretak er fulgt, om revisjonen er valgt bort og om
  regnskapet er utarbeidet av autorisert regnskapsfører. Alt dette er
  kundens egne opplysninger og utledes aldri.
- **Kontroller:** fastsettelsesdatoen må være etter regnskapsårets slutt,
  organisasjonsnummeret må ha ni sifre, og systemnavnet kan ikke være
  «altinn».
- **`noteMaskinellBehandling`** settes av den som drifter regnmed, i
  `AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING` (10 eller 20). 10 gir maskinell
  saksbehandling (se «Brønnøysunds egen dokumentasjon»), og test bruker
  10. Uten verdien lages hovedskjemaet ikke, og innsendingen sier hvorfor.
- **`systemNavn`** er «regnmed, versjon vX.Y.Z», formatet designmalen
  ber om («Systemnavn, versjon x») så Brønnøysund kan spore et problem til
  en release.
- **`antallAarsverk`** skrives med desimalpunktum og høyst to desimaler,
  selv om brukeren skriver komma. Dagens modell tar begge, men
  januar 2027-modellen gjør feltet til `xs:decimal`, som bare tar punktum
  (testen er sett feile på komma).
- **Bare aksjeselskap (AS) og små foretak.** Andre organisasjonsformer og
  foretak som ikke følger reglene for små foretak, nektes med en
  forklaring. De skal sende i Altinn.

### API og portal

| Endepunkt | Rett |
| --- | --- |
| `GET /companies/{id}/reports/arsregnskap?year=` | `RAPPORT_LES` |
| `GET …/reports/arsregnskap?year=&format=xml[&aarsverk=]` | `RAPPORT_LES` |
| `GET …/reports/arsregnskap/noter?year=[&format=pdf]` | `RAPPORT_LES` |
| `PUT …/reports/arsregnskap/noter` | `ARSREGNSKAP_SEND` |
| `GET /companies/{id}/annual-accounts-filings?year=` | `RAPPORT_LES` |
| `POST /companies/{id}/annual-accounts-filings` | `ARSREGNSKAP_SEND` |
| `GET …/annual-accounts-filings/{fid}` | `RAPPORT_LES` |
| `POST …/annual-accounts-filings/{fid}/authorize` | `ARSREGNSKAP_SEND` |
| `POST …/annual-accounts-filings/{fid}/approve` | `ARSREGNSKAP_SEND` |
| `POST …/annual-accounts-filings/{fid}/abandon` | `ARSREGNSKAP_SEND` |
| `POST …/annual-accounts-filings/{fid}/close-unresolved` | `ARSREGNSKAP_SEND` |
| `GET …/annual-accounts-filings/{fid}/files/{navn}` | `RAPPORT_LES` |

`ARSREGNSKAP_SEND` ligger i rollene `bokforing` og `admin`, og den kan
ikke gis til en maskin eller en egendefinert rolle: signaturen skal være en
persons ([auth.md](auth.md)).

**Forhåndsvisningen** (`?year=`) svarer med:

- `linjer`: linje, ledetekst, del, om den er en sum, `ar_kr` og `fjor_kr`
- `hindringer`
- `avrunding_kr`
- `frist`
- `innsending_mulig`: om tallene kan sendes fra regnmed nå
- `innsending`: hvorfor ikke, når det er noe annet enn tallene

Uten `year` gjelder svaret fjoråret.

**Filen** (`&format=xml`) er underskjemaet. Den svarer `400` med
hindringene så lenge det finnes noen. `aarsverk` er notelinjen om antall
årsverk.

**Portalen:** fanen **Årsregnskap** under Rapporter. Den åpner på
fjoråret, siden inneværende år aldri kan sendes inn. Den viser linjene i
skjemaets rekkefølge med årets og fjorårets tall, delt i
resultatregnskap, disponering, eiendeler og egenkapital og gjeld.
Hindringene står øverst. Nedlastingen er sperret så lenge det finnes
hindringer. Under tallene står **Noter**, der utkastet redigeres og lagres,
og **Send til Regnskapsregisteret** med status,
filene som er sendt og mottatt, og skjemaet for godkjenning.

### Notene

regnmed skriver et **utkast** fra regnskapet, og en person gjør det ferdig.
Notene legges ved som PDF, ikke i skjemaets egne notefelt. Bare antall
årsverk står også i skjemaet. Reglene er rskl. kapittel 7 for små foretak,
lest gjennom NRS 8 kapittel 8 (november 2026).

| Note | Kilde | Regel |
| --- | --- | --- |
| Regnskapsprinsipper | Standardtekst, og bare prinsipper for poster selskapet har | § 7-35 |
| Lønnskostnader og årsverk | 50–53 og 58 lønninger, 5400–5419 folketrygdavgift, 5420–5429 og 5940–5959 pensjon, resten av klasse 5 andre ytelser, begge år | § 7-38, § 7-43 |
| Immaterielle eiendeler, Varige driftsmidler | Anleggsregisteret, sammenlignet med balansen. Goodwill over mer enn fem år gir et åpent felt for begrunnelsen | § 7-39 |
| Lån og sikkerhet til ledende personer | Saldo på 1370–1379 og 1565–1569 | § 7-45 |
| Fordringer over ett år | Saldo på 1320–1329, 1340–1349 og 1390–1399. 133x er tilknyttet selskap, ikke konsern | § 7-40 |
| Aksjekapital og aksjonærer | Aksjeeierboken per 31.12, de 20 største ved navn | Ikke påkrevd for små foretak |
| Egne aksjer | Aksjeeierboken, når selskapet selv står der | § 7-42 |
| Langsiktig gjeld og pant | Saldo på 2200–2299 | § 7-40 |
| Konsern | Mellomværende med konsernselskaper, begge år | § 7-36 |
| Fortsatt drift | Når egenkapitalen er negativ | § 7-46 |

- **Det regnskapet ikke vet, blir et åpent felt,** `[FYLL UT: …]`. Notene kan
  lagres med åpne felt, men ikke sendes. Er anleggsregisteret og balansen
  uenige, står begge tallene i et slikt felt.
- **Det regnskapet ikke viser tegn til, blir et spørsmål.** Pant, garantier,
  lån til styret, fortsatt drift og konsern kan ikke utelukkes fra
  hovedboken, så portalen spør og tilbyr noten.
- **Endres regnskapet etterpå, nektes innsendingen** til notene er sett over
  og lagret på nytt. Portalen sender med forslaget personen hadde på
  skjermen (`forslag`). Det ligger i `basis` (`annual_accounts_notes`,
  migrasjon 0153) og sammenlignes med dagens, så en endring mens noen skriver
  også oppdages.
- **Ulagrede endringer** stopper innsendingen i portalen, og et bytte av år
  eller rapport spør først.
- Utkastet kan endres fritt. Det som ble sendt, er PDF-en i innsendingen, som
  er låst med hash.
- Kunden kan fortsatt legge ved sin egen PDF. Da brukes ikke notene i regnmed.
- PDF-en skriver bare vesteuropeiske tegn. Andre tegn avvises ved lagring, så
  ingen navn blir til spørsmålstegn. Tekst i en tabellcelle brytes over flere
  linjer, og et ord som er bredere enn kolonnen, avvises ved lagring.

**Grenser.** Prinsippene er standardtekst som personen må kontrollere.
Regnskapsloven § 7-38 er endret fra 1. januar 2027 (lov 18. desember 2026
nr. 79). Endringen er ikke lest, og må sjekkes før regnskapsåret 2027.
At antall årsverk i noten og i skjemaet er like, kontrolleres ikke.

### Innsending fra regnmed

Samme regel som for mva-meldingen ([mva.md](mva.md)): **det som sendes,
lagres før det sendes, og et usikkert steg gjentas aldri i blinde.**

1. **Personen fyller ut det bare selskapet vet:** fastsettelsesdato (etter
   regnskapsårets slutt og ikke fram i tid, med én dags slingringsmonn
   siden serveren regner i UTC), hvem som bekrefter
   fastsettelsen, om reglene for små foretak er fulgt, om revisjonen er
   valgt bort, om en autorisert regnskapsfører har utarbeidet regnskapet,
   og antall årsverk. Notene er de som er lagret i regnmed, eller en egen
   PDF, og revisjonsberetningen
   også når regnskapet er revidert. Ingenting av dette utledes.
2. **regnmed lagrer innsendingen** (`annual_accounts_filing`, migrasjon
   0116): hovedskjemaet, underskjemaet og PDF-ene, hver med SHA-256 som
   databasen selv regner ut (`check (sha256 = sha256(content))`). Alt er
   innsettings-bart. Status regnes ut av hendelsene, som i mva-meldingen.
3. **Personen logger inn med ID-porten** for akkurat denne innsendingen.
   Innloggingen går gjennom samme klient, samme registrerte
   tilbakeadresse og samme identitetsbinding (`idporten_identity`) som
   mva-meldingen, men ber bare om `altinn:instances.read` og
   `altinn:instances.write`, ikke mva-meldingens valideringsscope. `state` bærer en fjerde del, `arsregnskap`, så portalen
   finner tilbake til riktig side. Bare den som startet innloggingen kan
   fullføre den. Er regnskapet endret siden personen så tallene, nektes
   godkjenningen.
4. **En jobb gjør resten** med personens token, vekslet til et
   Altinn-token: oppretter instansen (id lagres før noe lastes opp), legger
   de lagrede bytene inn i `Hovedskjema` og `Underskjema`, legger ved
   PDF-ene som `Vedlegg` (bare hvis instansen ikke alt har en fil med samme
   navn), spør appens egen validering, bekrefter (`confirm`) og signerer
   (`sign`). Hovedboken sjekkes mot det lagrede underskjemaet før
   instansen lages, før bekreftelsen og før signeringen.
5. **Signert:** regnmed lagrer Altinns oppføring av den avsluttede
   instansen (`kvittering`) og appens PDF av skjemaet (`skjema_pdf`), med
   hash. Altinns signaturdokument navngir den som signerte med
   fødselsnummer, så det lagres **ikke**. Bare SHA-256-en av det står på
   hendelsen `signert` (`signatur_sha256`), slik at det kan sammenlignes
   med Altinns kopi. Mangler noe av dette, står det i statusen.
   Innsendingen er signert uansett.

**Det som kan gå galt:**

- Appens validering finner feil: utkastet slettes, og feilene vises.
  Ingenting er sendt.
- Altinn avviser et steg etter at instansen finnes (utfylling, vedlegg,
  bekreftelse eller signering): de samme bytene ville blitt avvist igjen,
  så utkastet slettes, innsendingen avbrytes med Altinns svar, og en rettet
  innsending kan startes. Mangler personen retten i Altinn (401/403), står
  utkastet igjen, slik at en som har retten kan logge inn og fortsette.
- Personen endrer noe (noter, revisjonsberetning, fastsettelse, årsverk)
  mens en innsending står åpen: den gamle avbrytes, og den nye sletter den
  gamles utkast i Altinn før den gjør noe annet. Gamle noter blir aldri
  signert i stedet for nye. Det gjelder også når den gamle selv var en
  erstatning som aldri kom i gang: utkastet den skulle slette, går videre.
  Er en signering sendt uten et sikkert avslag, nektes det til en person
  har sjekket Altinn. En signering Altinn avviste, kan ikke lande og
  stopper ingenting.
- Altinn svarer ikke sikkert på signeringen: innsendingen blir
  **uavklart**. Neste innlogging leser instansen. Er den avsluttet, er den
  signert. Står den fortsatt på signering, sendes signeringen **ikke** på
  nytt: utkastet slettes først, og personen godkjenner på nytt. Lykkes
  ikke slettingen, forblir den uavklart.
- Altinn **godtar** signeringen, men instansen leses ikke som avsluttet:
  innsendingen blir uavklart, og den slettes aldri og signeres aldri på
  nytt. Et skjema Altinn har godtatt, er ikke et utkast. En person sjekker
  Altinn og lukker den.
- En uavklart innsending kan lukkes av en person som har sjekket Altinn,
  med funnet og et notat. Funnet lagres som personens, ikke som en
  kvittering regnmed har sett.
- Et år som er signert, eller lukket som levert, nektes en ny innsending uten
  `korriger: true`. Se «Korrigert årsregnskap» under.

**Slå på:** `AARSREGNSKAP_APP_URL` (for eksempel
`https://brg.apps.tt02.altinn.no/brg/aarsregnskap-vanlig-202406`) på både
API-et og arbeideren, sammen med ID-porten-oppsettet mva-meldingen bruker
([secrets.md](secrets.md)), og `AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING`
når Brønnøysundregistrene har svart. Uten adressen er innsendingen av.
Uten verdien lagres ingenting, og forhåndsvisningen sier hvorfor.

### Korrigert årsregnskap

En korrigering er et nytt, fullstendig årsregnskap for et år som er sendt
inn. Skjemaet har ikke noe felt for det, så Regnskapsregisteret får to
innsendinger, og den siste gjelder.

- **Den må sies uttrykkelig** (`korriger: true`). Uten det nektes et år som er
  sendt inn, så ingen sender på nytt ved et uhell.
- **Den må være endret.** Er alle filene like dem som er sendt inn, nektes den.
- **Fristen er 31.12. året etter regnskapsåret.** Brønnøysundregistrene tar
  imot en korrigering inntil fem måneder etter innsendingsfristen 31.7.
  Etterpå krever de begrunnelse, ny protokoll fra generalforsamlingen og ny
  revisjonsberetning når selskapet revideres. Den sendes i Altinn
  ([brreg.no](https://www.brreg.no/innsending-av-arsregnskap/korrigering-av-tidligere-innsendt-arsregnskap/),
  lest 2026-12-23). Datoen er regnet ut fra «fem måneder»; siden oppgir ingen.
- **Er neste års årsregnskap sendt fra regnmed**, nektes korrigeringen.
- **Begge grensene prøves på nytt ved innlogging og godkjenning**, så en
  korrigering som har ligget åpen, ikke signeres for sent. Svaret sier hvorfor
  i `korrigering_stengt`. Den kan fortsatt avbrytes. En signering som alt er
  sendt uten sikkert svar, slippes gjennom, siden neste innlogging bare
  avklarer den.
  Brønnøysund beskriver muligheten som svært begrenset da.
- Den nye innsendingen peker på den den erstatter (`korrigerer`), og begge
  beholdes med filer og hash. Portalen viser hvilket årsregnskap som gjelder.
- Portalen ber om en ny fastsettelsesdato. Siden sier ikke om et årsregnskap
  korrigert innen fristen må fastsettes på nytt, men årsregnskapet skal være
  fastsatt av generalforsamlingen før det sendes inn.

**Er det tallene som er feil,** rettes hovedboken først. En administrator
åpner perioden igjen ([perioder.md](perioder.md)), rettelsen føres som et nytt
bilag datert i året, og perioden låses. Endrer rettelsen resultatet, står
forskjellen udisponert og stopper filen. Den disponeres med et manuelt bilag
på 8800 mot 2050, siden et år bare avsluttes én gang
([arsavslutning.md](arsavslutning.md)). Feil som ikke krever et nytt
årsregnskap, rettes i året de oppdages.

En korrigering med noter fra regnmed gikk gjennom i TT02 2026-12-23 (fjerde
kjøring over).

### Testet

- `regnmed-core::annual_accounts`:
  - alle kontoer fra 1000 til 8999 treffer nøyaktig én linje eller nektes
  - hver kode i Skatteetatens standardliste havner i sin egen kategori, og
    konsernlinjene har nøyaktig konsernkodene
  - et underskudd utover annen egenkapital disponeres som udekket tap, og
    et senere overskudd dekker det
  - en negativ avrundingsrest blir udekket tap, ikke −1 kr annen
    egenkapital
  - saldo på klasse 9 stopper filen
  - årsresultatet avviker fra det bokførte med høyst en halv krone per
    linje
  - et avsluttet år går opp og validerer mot skjemaet
  - hver fil som validerer mot appens skjema, validerer også med xmllint
    mot Brønnøysunds XSD-er, dagens og januar 2027-modellen
  - antall årsverk skrives med punktum og høyst to desimaler; januar
    2027-XSD-en avviser komma (sett feile)
  - årsresultatet stemmer med resultatregnskapet
  - fjorårstallene er med og validerer
  - alle linjene samtidig validerer, så hver sti og orid er prøvd
  - valideringen er sett feile på feil orid, ukjent element, feil
    rekkefølge og et desimaltall
  - en konto utenfor planen nektes
  - et udisponert resultat stopper filen
  - avrunding per linje, og forskjellen havner i annen egenkapital
  - en balanse som ikke går opp, kalles ikke avrunding
  - negativ annen egenkapital vises som udekket tap
  - hver type utbytte får sin linje, med tallene fra eksempelet i NRS 8
    punkt 5.3.1
  - importerte disponeringskontoer (89xx) havner på linjene sine
  - hovedskjemaet validerer, og det nekter det appen nekter
- `regnmed-api` (`grupper/statements.rs`):
  - forhåndsvisningen og filen fra en ekte hovedbok, med fjoråret
  - filen nektes før disponeringen
  - et år som ikke er over
  - `404` for en som ikke har tilgang
- `regnmed-api` (`grupper/annual_accounts_filing.rs`, mot en etterligning
  av ID-porten og appen):
  - hele veien: de lagrede bytene havner i appens egne elementer, notene
    som `Vedlegg`, så `confirm` og `sign`, og bare det vekslede
    Altinn-tokenet når appen. Hver lagret fil har hashen av sine egne
    byter, og hverken token eller fødselsnummer blir liggende igjen
  - en signering uten svar sendes aldri igjen: neste innlogging sletter
    utkastet. Sett feile med sjekken fjernet: da ble den signert to ganger
  - en signering Altinn har godtatt, slettes aldri og signeres aldri på
    nytt, selv om instansen ikke leses som avsluttet. Sett feile uten
    regelen: da ble skjemaet slettet
  - signaturdokumentet, som navngir den som signerte, lagres ikke. Bare
    hashen beholdes, og ingen lagret fil inneholder fødselsnummeret
  - appens egen validering stopper før signeringen, og utkastet slettes
  - et steg Altinn avviser etter at instansen finnes, sletter utkastet, og
    en ny innsending for året kan sendes
  - nye filer erstatter en åpen innsending, og den nye sletter den gamles
    utkast før noe annet, så de nye notene er de som signeres
  - et sendt år korrigeres med en ny innsending som peker på den første, og
    revisjonsrapporten merker den. Like filer, et år som ikke er sendt, og en
    dato etter fristen nektes. En lagret korrigering kan ikke godkjennes når
    neste år er sendt eller fristen er ute
  - notene fra regnmed sendes som PDF. Uten lagrede noter, med et åpent felt
    og etter at regnskapet er endret, også mens notene ble skrevet, nektes
    innsendingen
  - en uavklart innsending som en person fant levert i Altinn, stenger året
  - en avvist signering hindrer ikke nye filer, og utkastet går videre
    gjennom en kjede av erstatninger
  - hver av de fem vaktene over er sett feile
  - innloggingen ber bare om Altinn-scopene
  - vakten: `les` får `403`, en fremmed `404`, og bare den som startet
    innloggingen kan fullføre den. Sett feile med feil rettighet i vakten
  - det selskapet ikke har oppgitt, nektes: ikke små foretak, ingen
    årsverk, noter som ikke er PDF, revidert uten revisjonsberetning,
    fastsettelse fram i tid
  - uten `noteMaskinellBehandling` lagres ingenting, og forhåndsvisningen
    sier hvorfor
- `regnmed-db::annual_accounts_filing`: statusreglene (en signering uten
  svar er aldri trygg å avbryte) og at kodeverdien aldri gjettes
- `regnmed-gov::altinn_app`: bare valideringsfeil med alvorlighet 1
  stopper, og bare en prosess ved slutthendelsen er avsluttet

## Hva som gjenstår

### Spørsmål til Brønnøysundregistrene

Brønnøysund publiserer ingen e-postadresse for systemleverandører. Deres
egen dokumentasjon viser til Slack-kanalen
[C08HF9DEALT](https://digdir-samarbeid.slack.com/archives/C08HF9DEALT)
for hjelp, og til nyhetsarkivet og RSS for endringer. Ingen henvendelse
er nødvendig for å komme i produksjon. Etter at dokumentasjonen ble lest
på nytt (2026-12-06), gjenstår ett spørsmål:

- **Gjelder `noteMaskinellBehandling` 10 også når notene er en PDF, og
  når årsregnskapet er revidert?** At 10 betyr maskinell saksbehandling,
  vet vi annenhånds (over). Kvitteringsteksten tyder på at Brønnøysund selv
  avgjør hvem som godkjennes maskinelt, og appen godtok 10 med notene som
  PDF i tredje kjøring. Men om saksbehandlingen faktisk blir maskinell,
  vises ikke i TT02. Spørsmålet er valgfritt og kan stilles i
  Slack-kanalen.

Strøket som spørsmål:

- **Januar 2027-modellen:** når den tas i bruk, kunngjøres det i
  nyhetsarkivet og i dokumentasjonen
  ([brreg/docs](https://github.com/brreg/docs)). Dette følges med ved
  regelverksrevisjonen. Filene validerer allerede mot den.
- **`versjon="1.1"`:** appen er det som tar imot, og den godtok
  attributtet i andre kjøring.

Besvart av dokumentasjonen og TT02, og derfor strøket: komma eller
punktum (punktum, 2027-XSD-en), avrunding (myke kontroller med avvik på
2), fortegnet på udekket tap (sumformelen), virksomhetssertifikat (TT02
krevde det ikke), signering med personens token (veiledningen og andre
kjøring), noter som PDF (appens egen tekst). Skjemaet har egne
utbyttelinjer i disponeringen, og regnmed fyller dem ut (ordinært utbytte
prøvd i fjerde kjøring).

### Det brukeren må gjøre

1. **Valgfritt: stille spørsmålet over** i Slack-kanalen. Ingen e-post:
   lab@brreg.no står ingen steder i Brønnøysunds dokumentasjon.
2. **Prøve i TT02**, med et syntetisk aksjeselskap fra
   [Tenor](https://www.skatteetaten.no/testnorge/) og en TestID-person som
   daglig leder eller styreleder. ID-porten-klienten har allerede
   `altinn:instances.read` og `altinn:instances.write`. Sett
   `AARSREGNSKAP_APP_URL` og, for prøven, en verdi i
   `AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING` på API-et og arbeideren i
   test. Det antatte over blir verifisert eller rettet der. **Gjort
   2026-12-06** (andre kjøring over): innsendingen er signert og arkivert
   i TT02. Tredje kjøring samme kveld brukte `noteMaskinellBehandling` 10
   og gikk også gjennom.
3. **Produksjon** følger samme port som de andre skjemaene (#186):
   - Altinns
     [bruksvilkår for sluttbrukersystemleverandører](https://samarbeid.digdir.no/altinn/bruksvilkar-sluttbrukersystemleverandorer-i-altinn/3002)
   - [Maskinportens bruksvilkår](https://samarbeid.digdir.no/maskinporten/bruksvilkar-private-virksomheter/73)
   - produksjonsklienter
   - [registreringsskjemaet for sluttbrukersystemleverandører](https://forms.office.com/Pages/ResponsePage.aspx?id=D1aOAK8I7EygVrNUR1A5kcdP2Xp78HZOttvolvmHfSJUOFFBMThaOTI1UlVEVU9VM0FaTVZLMzg0Vi4u)

   Brønnøysund har ikke noe eget `brreg:`-scope og ingen egen avtale,
   men krever en **skriftlig testoppsummering** før produksjon: hva som er
   testet, status og kjente feil og mangler («Test og produksjon» i
   Brønnøysunds dokumentasjon). Den sendes ikke inn, men legges fram når
   Brønnøysund ber om det. Den står i
   [aarsregnskap-testoppsummering.md](aarsregnskap-testoppsummering.md)
   og oppdateres ved hver ny kjøring.

   Brønnøysund fjernet sine egne Altinn-roller for årsregnskapstjenester
   3. november 2026
   ([nyhet](https://www.brreg.no/nyhet/altinn-rollene-fases-ut/)). Det
   gjelder ikke rollene fra Enhetsregisteret. Dokumentasjonen lister
   fortsatt blant andre daglig leder og styreleder som roller som kan
   sende inn, og daglig leder signerte i TT02 6. desember.

### Det som må avgjøres før det bygges videre

- **Konsern og andre varianter.** Morselskap, konsernregnskap, IFRS,
  oppstilling etter funksjon, begrenset regnskapsplikt, ideelle
  organisasjoner, utenlandske foretak (NUF) og andre organisasjonsformer
  enn AS er ikke støttet.

### Ikke bygget

- **Årsberetning og bærekraftsvedlegg.** Bare små foretak sendes, og de
  har ingen av delene.
