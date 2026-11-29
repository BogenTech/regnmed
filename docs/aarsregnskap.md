# Årsregnskap til Regnskapsregisteret

Regnskapspliktige skal sende årsregnskapet til Regnskapsregisteret i
Brønnøysund. Issue #12. For regnskapsåret 2026 er siste frist uten
forsinkelsesgebyr **31. juli 2027**.

regnmed lager tallene til skjemaet RR-0002 fra hovedboken. De vises i
portalen og kan lastes ned som underskjemaet i Brønnøysundregistrenes eget
XML-format. **Innsending fra regnmed er ikke bygget.** Den venter på
leverandørtilgangen og på at signeringen er avklart, se
[Hva som gjenstår](#hva-som-gjenstår). I mellomtiden fører kunden tallene
inn i Altinn-skjemaet selv.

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

**Anbefaling: vei 2**, med mva-meldingens godkjenningsflyt gjenbrukt.
Personen ser tallene, logger inn med ID-porten og har signert når flyten
er ferdig. Det er det samme løftet regnmed allerede gir for
mva-meldingen. Policyen gir også tilgangspakkene `sign`, men det er ikke
avklart om appen håndhever personkravet i egen logikk. Det må prøves i
TT02.

## Formatet

Begge dokumentene er XML i Altinns orid-dialekt: `<felt
orid="1340">verdi</felt>`.

- Hovedskjemaet har navnerommet
  `http://schema.brreg.no/regnsys/aarsregnskap_vanlig`.
- Underskjemaet har
  `http://schema.brreg.no/regnsys/aarsregnskap_vanlig/underskjema`.
- Rotelementet er `melding` i begge.

**XSD-ene er ikke offentlige.** De ligger ikke på GitHub (brreg har bare
regnskapsregister-API-et der), ikke på brreg.no og ikke i
Altinn Studio-repoet uten innlogging. Brønnøysund deler leverandørpakken
med XSD-er, Postman-samling og PDF-veiledning i en Slack-kanal. Man får
tilgang ved å skrive til lab@brreg.no.

Det som er vendored i stedet er **JSON-skjemaene appen selv serverer**, i
`aarsregnskap/Hovedskjema.schema.json` og
`aarsregnskap/Underskjema.schema.json`, hentet fra
`…/api/jsonschema/{datatype}`. Altinn Studio genererer dem fra XSD-ene, og
de beholder XSD-ens metadata:

- navnerom og rotelement
- attributter
- orid-konstanter
- `minOccurs`/`maxOccurs`
- elementrekkefølgen

Testene validerer mot dem. Når XSD-pakken er hentet, skal den vendores
her og testene få en xmllint-validering ved siden av, slik
aksjonærregisteroppgaven har.

**Rekkefølgen betyr noe.** Appen leser XML-en inn i en .NET-modell.
Elementer i feil rekkefølge kan bli forkastet uten feilmelding. Skjemaet
setter dessuten noen summer **først** i gruppen: driftsresultatet før
inntektene, sum eiendeler før anleggsmidlene. Testene sjekker
rekkefølgen mot skjemaet, og de er sett feile på et element i feil
rekkefølge.

Appens egne regler som ikke står i skjemaet:

- `noteMaskinellBehandling` er påkrevd og «må enten være 10 eller 20».
  Hva verdiene betyr, er ikke publisert.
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
| 8800 | Disponering. Inngår ikke i resultatet ([arsavslutning.md](arsavslutning.md)) |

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
8400–8799, 8801–8999, klasse 0 og 9, og kontonumre som ikke begynner med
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
([arsavslutning.md](arsavslutning.md)): årsresultatet føres på 2050.

- En negativ annen egenkapital vises i balansen som udekket tap
  (rskl. § 6-2). Flyttingen gjøres etter avrundingen, så en
  avrundingsrest ikke kan stå igjen som −1 kr annen egenkapital.
- Disponeringen sier det samme som balansen. Den delen av resultatet som
  endret det udekkede tapet, står på «Udekket tap». Resten står på
  «Overføringer til/fra annen egenkapital».
- Inngangen regnes som annen egenkapital ved årets slutt minus
  årsresultatet. Andre bevegelser på 2050 i året, for eksempel utbytte,
  gjør dette anslaget unøyaktig.
- Et AS med 30 000 kr i aksjekapital som taper 20 000 kr første år, får
  udekket tap −20 000 både i balansen og i disponeringen.
- Fortegnet på disponeringens «Udekket tap» er ikke bekreftet av
  Brønnøysund. Det er lagt til spørsmålene nedenfor.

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
- **Ikke i API-et ennå:** det gjelder til innsendingen bygges, fordi
  `noteMaskinellBehandling` ikke kan fylles ut før det er avklart hva
  verdiene betyr.

### API og portal

| Endepunkt | Rett |
| --- | --- |
| `GET /companies/{id}/reports/arsregnskap?year=` | `RAPPORT_LES` |
| `GET …/reports/arsregnskap?year=&format=xml[&aarsverk=]` | `RAPPORT_LES` |

**Forhåndsvisningen** (`?year=`) svarer med:

- `linjer`: linje, ledetekst, del, om den er en sum, `ar_kr` og `fjor_kr`
- `hindringer`
- `avrunding_kr`
- `frist`
- `innsending_mulig`, som er `false` til innsendingen er bygget

Uten `year` gjelder svaret fjoråret.

**Filen** (`&format=xml`) er underskjemaet. Den svarer `400` med
hindringene så lenge det finnes noen. `aarsverk` er notelinjen om antall
årsverk.

**Portalen:** fanen **Årsregnskap** under Rapporter. Den åpner på
fjoråret, siden inneværende år aldri kan sendes inn. Den viser linjene i
skjemaets rekkefølge med årets og fjorårets tall, delt i
resultatregnskap, disponering, eiendeler og egenkapital og gjeld.
Hindringene står øverst. Nedlastingen er sperret så lenge det finnes
hindringer.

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
  - hovedskjemaet validerer, og det nekter det appen nekter
- `regnmed-api` (`grupper/statements.rs`):
  - forhåndsvisningen og filen fra en ekte hovedbok, med fjoråret
  - filen nektes før disponeringen
  - et år som ikke er over
  - `404` for en som ikke har tilgang

## Hva som gjenstår

### Det brukeren må gjøre

Ingenting av dette er gjort. regnmed har ikke kontaktet Brønnøysund eller
Altinn.

1. **Skrive til lab@brreg.no** og be om tilgang til Slack-kanalen
   `brg-sbs-årsregnskap-med-systembruker` for sluttbrukersystemer. Der
   ligger XSD-pakken, Postman-samlingen og veiledningen. Spør samtidig om
   dette:
   - Hva betyr `noteMaskinellBehandling` 10 og 20?
   - Skal `antallAarsverk` skrives med komma eller punktum?
   - Krever appen at summene går opp, og hvordan behandles avrunding?
   - Krever testmiljøet virksomhetssertifikat på syntetiske
     organisasjonsnumre? Webinaret 13. mars 2025 sier det.
   - Kan signeringen gjøres med et personlig ID-porten-token gjennom
     API-et (vei 2 over)?
   - Hvilket fortegn skal disponeringens «Udekket tap» (orid 185) ha
     ved underskudd?
2. **Velge signeringsvei** (vei 1 eller 2 over). Anbefalingen er vei 2,
   som gjenbruker mva-meldingens ID-porten-godkjenning.
3. **Til test i TT02:** et syntetisk aksjeselskap i
   [Tenor](https://www.skatteetaten.no/testnorge/) med en TestID-person
   som daglig leder eller styreleder. regnmed har alt slike
   ([mva.md](mva.md)).
   - Vei 2 trenger ingen ny bestilling. ID-porten-klienten har
     `altinn:instances.read` og `altinn:instances.write` fra
     mva-meldingen.
   - Vei 1 krever at systemet i Altinns systemregister får
     tilgangspakken `regnskap-okonomi-rapport`, og
     `regnskapsforer-med-signeringsrettighet` for byråer. Kunden må så
     godkjenne de nye rettighetene på systembrukeren
     ([gov.md](gov.md),
     [systembruker](https://docs.altinn.studio/nb/authorization/getting-started/systemuser/)).
4. **Produksjon** følger samme port som de andre skjemaene (#186):
   - Altinns
     [bruksvilkår for sluttbrukersystemleverandører](https://samarbeid.digdir.no/altinn/bruksvilkar-sluttbrukersystemleverandorer-i-altinn/3002)
   - [Maskinportens bruksvilkår](https://samarbeid.digdir.no/maskinporten/bruksvilkar-private-virksomheter/73)
   - produksjonsklienter
   - [registreringsskjemaet for sluttbrukersystemleverandører](https://forms.office.com/Pages/ResponsePage.aspx?id=D1aOAK8I7EygVrNUR1A5kcdP2Xp78HZOttvolvmHfSJUOFFBMThaOTI1UlVEVU9VM0FaTVZLMzg0Vi4u)

   Brønnøysund har ikke noe eget `brreg:`-scope og ingen egen avtale.

### Det som må avgjøres før det bygges videre

- **Notene.** Små foretak skal ha noter om blant annet
  regnskapsprinsipper, antall årsverk, lønn og ytelser,
  aksjekapital og aksjonærer, egne aksjer, lån til ledende personer og
  gjeld med pant (rskl. kap. 7). regnmed lager bare tallet for antall
  årsverk, og kunden skriver det selv. Mye av resten kan utledes:
  - aksjonærene fra aksjeeierboken ([aksjonaer.md](aksjonaer.md))
  - lønn og ytelser fra lønn ([lonn.md](lonn.md))
  - anleggsmidlene fra anleggsregisteret ([anlegg.md](anlegg.md))

  Om regnmed skal lage notene, og om de skal fylles ut i skjemaet eller
  lages som PDF-vedlegg, er ikke avgjort. Til da skriver kunden notene og
  legger dem ved i Altinn.
- **Utbytte i disponeringen.** Årsavslutningen fører hele resultatet til
  annen egenkapital. Et foreslått utbytte, ført som avsatt utbytte per
  31.12. (2050 mot 2800), vises riktig i balansen som kortsiktig gjeld.
  Disponeringslinjen viser det likevel som overført til annen egenkapital,
  ikke som utbytte. Det må avgjøres om årsavslutningen skal ta utbyttet
  som egen linje.
- **Disposisjonskontoene 8900–8999.** regnmed disponerer på 8800
  ([arsavslutning.md](arsavslutning.md)). En historikk som bruker NS 4102s
  egne disposisjonskontoer, for eksempel 8960 overføringer annen
  egenkapital eller 8920 avsatt utbytte, får i dag hindringen «hører ikke
  til noen linje», også når den bare står i fjorårstallene. Om de skal
  leses som disponering og fordeles på overføringslinjene, er ikke
  avgjort.
- **Konsern og andre varianter.** Morselskap, konsernregnskap, IFRS,
  oppstilling etter funksjon, begrenset regnskapsplikt, ideelle
  organisasjoner og utenlandske foretak (NUF) er ikke støttet.

### Ikke bygget

- **Innsendingen.** `regnmed-gov::annual_accounts` har bare målet:
  - appen og datatypene
  - adressen fra `AARSREGNSKAP_APP_URL`, som er TT02 hvis den ikke er satt

  Kallene bygges når punkt 1–3 over er på plass. Det blir mva-meldingens
  flyt med en annen app og en signeringsoppgave i stedet for
  bekreftelsen.
- **Hovedskjemaet i API-et og portalen.** Det venter på avklaringen av
  `noteMaskinellBehandling`.
- **Validering mot den offisielle XSD-en.** Den venter på XSD-pakken.
- **Vedlegg:** noter, revisjonsberetning og årsberetning.
