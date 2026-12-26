# Inntektsmelding til Nav

**Status: BYGGET** (2026-12-16, #184). regnmed henter forespørslene fra
Nav hver dag, foreslår et svar, og sender inntektsmeldingen når et
menneske har kontrollert den (§6, «Skinnen»). Nav svarer `GODKJENT` på
både `Ny` og `Endring` i testmiljøet. I produksjon peker skinnen på Navs
produksjonsadresse (deploy/prod/gov-addresses.env), og stegene i §6 er
gjort der også: ressursen i systemets `rights` i Altinn 2026-12-18 og
scopet på produksjonsklienten 2026-12-22. Ingen kall er gjort mot Nav i
produksjon ennå. Den daglige hentingen starter ikke av seg selv: den settes
opp første gang noen i selskapet trykker «Hent fra Nav nå» (§6, «Rutene»).
To ting i §3 er
bevisst ikke bygget: varsling (steg 2) og henting av inntektsmeldinger
sendt utenfor regnmed (steg 6). Bokføringen av refusjonen og Navs
oppgjørsrapport er en egen sak (§4).

Når en ansatt er syk lenger enn arbeidsgiverperioden (16 dager), ber Nav
arbeidsgiveren om en **inntektsmelding**: hvilken arbeidsgiverperiode
som ble brukt, hva den ansatte tjener i måneden, og om arbeidsgiveren
krever refusjon. Nav bruker den til å beregne sykepengene. Kommer den
ikke, kan utbetalingen bli forsinket (nav.no, under). For foreldre- og
svangerskapspenger og for omsorgs-, pleie- og opplæringspenger finnes
tilsvarende inntektsmeldinger.

## 1. Kilden

Alt i dette avsnittet er lest 2026-11-26. Kildene er Navs egne:

- **Wikien** til [navikt/sykepenger-im-lps-api](https://github.com/navikt/sykepenger-im-lps-api/wiki),
  sist endret 2026-11-04. Den er Navs dokumentasjon for lønns- og
  personalsystemer (LPS) og har sidene om tilgang, forespørsel,
  inntektsmelding, inntekt, Dialogporten, testdata og vilkår.
- **OpenAPI-spesifikasjonen** for sykepenge-API-et i Navs testmiljø,
  `https://sykepenger-api.ekstern.dev.nav.no/swagger/documentation.yaml`
  (OpenAPI 3.1.1, «Sykepenger API» 1.0.0). Der den sier noe wikien ikke
  gjør, står det under med «spesifikasjonen».
- **Driftskonfigurasjonen** i Navs repoer (`.nais/prod.yaml`,
  `.deploy/prod-gcp*.json`, `application-prod-gcp.properties`) for
  vertsnavn, scope og Altinn-ressurs, og **kildekoden** der wikien ikke
  sier nok (`InnsendingUtils.kt`, `ForespoerselRepository.kt`). Det er
  Navs egen kode, men ikke dokumentasjon. Det som står under med
  «koden», må bekreftes i testmiljøet.
- READMEene til [navikt/fp-inntektsmelding-api](https://github.com/navikt/fp-inntektsmelding-api)
  og [navikt/k9-inntektsmelding-api](https://github.com/navikt/k9-inntektsmelding-api).
- [Sende inntektsmelding på nav.no](https://www.nav.no/arbeidsgiver/sende-inntektsmelding)
  (oppdatert 11. juni 2026) og [Inntektsmelding](https://www.nav.no/arbeidsgiver/inntektsmelding)
  (oppdatert 2. november 2026).
- Altinns metadata for tilgangspakker,
  `https://platform.altinn.no/accessmanagement/api/v1/meta/info/accesspackages/…`.

### Tre API-er, ett mønster

| Ytelse | Scope | Altinn-ressurs | Produksjon |
| --- | --- | --- | --- |
| Sykepenger | `nav:helseytelser/sykepenger` | `nav_sykepenger_inntektsmelding` | `https://sykepenger-api.nav.no` |
| Foreldre- og svangerskapspenger | `nav:inntektsmelding/foreldrepenger` | `nav_foreldrepenger_inntektsmelding` | `https://foreldrepenger-inntektsmelding-api.nav.no` |
| Omsorgs-, pleie- og opplæringspenger | `nav:inntektsmelding/sif` | `nav_sykdom-i-familien_inntektsmelding` | `https://k9-inntektsmelding-api.nav.no` |

Alle tre tar et Maskinporten-token for **systembruker** og sjekker i
Altinn at systemet har ressursen for organisasjonen i kallet. Alle tre
har forespørsel, innsending og henting av innsendte meldinger. k9-API-et
har i tillegg refusjonskrav for omsorgspenger, som ikke krever en
forespørsel.

Bare sykepenge-API-et er dokumentert for leverandører. Wikiens FAQ sier
at «kun sykepenger» har besluttet å ha API, og nav.no (juni 2026) sier at
inntektsmelding for de andre ytelsene «kan kun sendes inn manuelt». De
to andre repoene har likevel produksjonsadresser og ble endret denne
uken. Om de er åpne for leverandører, er ikke avklart (§5).

Resten av avsnittet gjelder sykepenger.

### Tilgang

- **Scope.** `nav:helseytelser/sykepenger` er åpent for alle
  (`accessibleForAll` i Navs konfigurasjon). Det legges på
  Maskinporten-klienten i Samarbeidsportalen («Tilgjengelig for alle»
  må hukes av for å finne det) og trenger ingen søknad.
- **Bare det ene scopet.** API-et godtar bare tokens med nøyaktig
  `nav:helseytelser/sykepenger`. Et token med flere scope avvises, og
  tokenet skal ikke veksles til et Altinn-token (wikien, «Autentisering
  og autorisasjon»).
- **Systembruker.** Systemet i Altinns systemregister må ha
  `access` til `nav_sykepenger_inntektsmelding`. Den ene ressursen
  dekker å hente forespørsler, sende inn og hente innsendte
  inntektsmeldinger og `GET /v1/inntekt`. Sykmelding, søknad og
  Dialogporten er egne ressurser (`nav_sykepenger_sykmelding`,
  `nav_sykepenger_soeknad`, `nav_sykepenger_dialog`), som regnmed ikke
  trenger (§4).
- **Selskap som rapporterer selv.** Ressursen
  `nav_sykepenger_inntektsmelding` legges i systemets `rights`, ved
  siden av Skatteetatens. Tilgangspakken «Lønn med personopplysninger av
  særlig kategori» (`lonn-personopplysninger-saerlig-kategori`), som
  wikien foreslår, er ikke et alternativ for regnmed: systemregisteret
  tar bare REGN-, REVI- og forretningsførerpakker (regel 2 i
  docs/gov.md), og pakken ville også gitt sykmelding og søknad, som
  regnmed ikke skal ha (§4).
- **Regnskapsfører.** Alle tre REGN-pakkene systemet er registrert med
  (`scripts/altinn-system.py`) inneholder
  `nav_sykepenger_inntektsmelding`, `nav_foreldrepenger_inntektsmelding`
  og `nav_sykdom-i-familien_inntektsmelding` (Altinns metadata for
  produksjon; `regnskapsforer-lonn` er sjekket i TT02, se under). Nav
  bekreftet 2026-12-18 at API-et godtar systembruker for klientsystem,
  så byrået kan bruke sin klient-systembruker (docs/gov.md). Prøvd i
  Navs testmiljø samme dag (§6, «Klient-systembruker mot Nav»).
- **Vilkår.** Bruken reguleres av Navs «Bruksvilkår – Nav sitt API for
  sykepenger – V1» (PDF lenket fra wikiens side «Vilkår for bruk av
  API-et»). Nav anser ikke vilkårene som oppfylt før leverandørens
  kontaktinformasjon er sendt til nav.prosjekt.2.inntektsmelding@nav.no.
  BogenTechs kontaktinformasjon ble sendt 2026-12-16, og Nav bekreftet
  2026-12-18 at den er notert.
- **Spørsmål til Nav.** Tekniske spørsmål går i Navs åpne Slack-kanal
  for leverandører (invitasjonen kom i e-posten fra Nav 2026-12-18), ikke
  som GitHub-issues, som Nav knapt besvarer.
- **Testmiljø.** `https://sykepenger-api.ekstern.dev.nav.no`, mot
  Altinn TT02 og test-Maskinporten. Testpersoner med sykmelding lages i
  Navs testdataverktøy Dolly. Tilgang til Dolly bestilles ved å sende
  leverandørens organisasjonsnummer til dolly@nav.no, og deretter gi
  hver person tilgang til tjenesten «Dolly» i Altinn (wikien,
  «Testdata»).

### Forespørselen

Når en sykmeldt søker sykepenger og fraværet går utover
arbeidsgiverperioden, lager Nav en **forespørsel** til arbeidsgiveren.
Den har en `navReferanseId`, og **inntektsmeldingen kan bare sendes
som svar på en forespørsel**:

> «Det er ikke mulig å sende inntektsmelding via APIet uten å ha først
> mottatt en forespørsel.» (wikien, «Forespørsel om Inntektsmelding»)

Feltene er `navReferanseId`, `loepenr`, `orgnr` (underenheten), `fnr`,
`status`, `sykmeldingsperioder`, `egenmeldingsperioder`,
`inntektsdato`, `arbeidsgiverperiodePaakrevd`, `inntektPaakrevd` og
`opprettetTid` (spesifikasjonen). Ingen diagnose.

Status er `AKTIV` (Nav venter), `BESVART` (Nav har godkjent en
inntektsmelding for den; kan fortsatt korrigeres) eller `FORKASTET`
(trukket tilbake, kan ikke besvares; som oftest kommer en ny `AKTIV`).

Nye forespørsler finnes på to måter: `POST /v1/forespoersler`, eller et
abonnement på Altinn-hendelser fra Dialogporten (webhook, scope
`altinn:events.subscribe` og `subscribe` på `nav_sykepenger_dialog`).
Om spørringen:

- `orgnr` er **underenheten**, og den må stemme nøyaktig (koden).
  Selskapets eget organisasjonsnummer gir ingen treff.
- `fraLoepenr` gir forespørsler med høyere `loepenr`. Men `loepenr` er
  radnummeret, og når status endres, skrives den på samme rad (koden).
  Et vannmerke på `loepenr` ser altså bare **nye** forespørsler, aldri at
  en blir `BESVART` eller `FORKASTET`.
- Høyst 1 000 per svar, med `X-Warning-limit-reached`
  (spesifikasjonen).

### Uten forespørsel

API-et tar ikke imot inntektsmeldinger Nav ikke har bedt om. Nav sier
grunnen er å slippe meldinger de ikke trenger (wikiens FAQ). I disse
tilfellene kommer ingen forespørsel, og meldingen sendes på nav.no:

- den ansatte har ikke meldt egenmeldingsdager, så Nav vet ikke at
  fraværet går utover arbeidsgiverperioden;
- arbeidsgiveren skal ikke betale hele eller deler av
  arbeidsgiverperioden, og fraværet er under 16 dager;
- søknaden er ikke elektronisk (ofte utenlandske sykmeldinger);
- sykmelding for enkeltstående behandlingsdager.

Flere arbeidsforhold i samme underenhet sendes som én samlet melding
gjennom API-et, med ett unntak som går på nav.no: gradert fravær fra
bare noen av arbeidsforholdene, med ulik lønn (wikien, «Flere
arbeidsforhold i samme underenhet»). regnmed har én ansatt per
fødselsnummer per selskap (migrasjon 0035) og kan ikke uttrykke flere
arbeidsforhold i dag.

En inntektsmelding sendt på nav.no kan **hentes** gjennom API-et:
`typeInnsending` skiller `FORESPURT_EKSTERN` (fra et system) fra
`ARBEIDSGIVER_INITIERT` (uten forespørsel) og meldinger sendt i Navs
eget skjema (koden; wikien, «Testdata»). regnmed kan altså se det som er
sendt utenfor regnmed.

### Inntektsmeldingen

`POST /v1/inntektsmelding` (spesifikasjonen). Påkrevd:
`navReferanseId`, `sykmeldtFnr`, `aarsakInnsending` (`Ny`/`Endring`),
`arbeidsgiverTlf`, `avsender` (systemnavn og -versjon), `agp`, `inntekt`,
`refusjon` og `naturalytelser`. `kontaktinformasjon` (navn på
kontaktperson) er valgfri. `agp`, `inntekt` og `refusjon` må være med,
men kan være `null`, og forespørselens to flagg styrer hvilke. Nav
avviser meldingen med en gang (`400`, koden) når:

- `arbeidsgiverperiodePaakrevd` er sann og `agp` mangler;
- `inntektPaakrevd` er sann og `inntekt` mangler, **eller** den er usann
  og `inntekt` er med;
- `aarsakInnsending` er `Endring` mens forespørselen er `AKTIV`, eller
  `Ny` når den er `BESVART`;
- forespørselen er `FORKASTET`, eller `sykmeldtFnr` ikke er forespørselens.

En `agp` Nav ikke ba om, tas imot, men bare hvis den viser minst én
arbeidsdag i starten av sykmeldingen (wikien, «Validering av
ikke-forespurt AGP»). `refusjon: null` betyr at arbeidsgiveren ikke
krever refusjon.

- **`agp`**: periodene i arbeidsgiverperioden, og `redusertLoennIAgp`
  (beløp og en av 15 begrunnelser) bare når arbeidsgiveren ikke betalte
  full lønn.
- **`inntekt`**: `beloep` er **månedsinntekten etter folketrygdloven
  § 8-28**, `inntektsdato` og `endringAarsaker`. Hovedregelen er
  gjennomsnittet av det som er rapportert i a-ordningen de tre siste
  kalendermånedene før `inntektsdato`, delt på tre også om en måned
  mangler. Fravikes den, oppgis årsaken: `VarigLoennsendring`, `Ferie`,
  `Permisjon`, `Nyansatt`, `NyStillingsprosent` og sju til, med datoer.
  Wikien har en tabell over hvilke inntektstyper som teller (fastlønn
  og timelønn ja; feriepenger, overtid og naturalytelser nei).
- **`refusjon`**: `beloepPerMaaned` når arbeidsgiveren betaler lønn
  under sykefraværet og krever pengene tilbake, og `endringer` (beløp
  0 fra en dato stopper refusjonen).
- **`naturalytelser`**: naturalytelser som faller bort under fraværet.

Beløpene er `number` i spesifikasjonen, altså kroner med desimaler.

Nav tar imot meldingen med `201` og en `innsendingId` (`409` ved
duplikat). Status er så `MOTTATT`, og etter noen minutter `GODKJENT`
eller `FEILET` med `valideringsfeil`. Den eneste regelen som kjøres
etterpå, er at inntekten må stemme med a-ordningen, eller ha en årsak.
Ellers `INNTEKT_AVVIKER_FRA_A_ORDNINGEN`. `GET /v1/inntekt?navReferanseId=…&inntektsdato=…`
gir de tre månedene og gjennomsnittet Nav selv validerer mot, og
wikien anbefaler å vise dem før innsending.

En **korrigering** sendes som en ny, komplett melding på samme
`navReferanseId` med `aarsakInnsending: Endring`. Den siste
`GODKJENT`-meldingen gjelder. En melding som `FEILET`, lar forespørselen
stå `AKTIV`, så den nye meldingen er `Ny`, ikke `Endring`.

### Regelen fra nav.no

- Inntektsmeldingen sendes «som hovedregel kun» etter at Nav har bedt om
  den, og for sykepenger så snart arbeidsgiverperioden er over.
- A-melding må være levert for alle de tre månedene før første
  fraværsdag.
- Refusjon: arbeidsgiveren oppgir alltid **full** lønn det kreves
  refusjon for, også ved gradert fravær.

### Loven

- **Arbeidsgiverperioden.** Arbeidsgiveren betaler sykepenger de første
  16 kalenderdagene (folketrygdloven § 8-19). Inntektsmeldingen sier
  hvilke dager det var, og om arbeidsgiveren betalte full lønn i dem
  (`agp`, `redusertLoennIAgp`).
- **Månedsinntekten.** For en arbeidstaker er grunnlaget gjennomsnittet
  av inntekten rapportert etter a-opplysningsloven de tre siste
  kalendermånedene før arbeidsuførheten (folketrygdloven § 8-28 annet
  ledd). Tredje ledd lister unntakene (ny arbeidstaker, varig
  lønnsendring, ny stilling og så videre), og det er dem
  `endringAarsaker` koder.
- **Refusjon.** Betaler arbeidsgiveren lønn under sykefraværet, kan
  sykepengene utbetales til arbeidsgiveren (folketrygdloven § 22-3).
  Kravet står i `refusjon`.
- **Helseopplysninger.** At noen er sykmeldt, og når, er
  helseopplysninger, en særlig kategori etter personvernforordningen
  art. 9. Arbeidsgiveren behandler dem for å oppfylle sine plikter
  etter arbeids- og trygderetten (art. 9 nr. 2 bokstav b). regnmed
  behandler dem som databehandler, og kundevilkårene (docs/kundevilkar.md,
  bilag 1) lister kategorien. Se §6 for hvordan regnmed holder dem små.

## 2. Hva regnmed har, og hva som mangler

| Inntektsmeldingen trenger | I regnmed i dag |
| --- | --- |
| Underenhet (`orgnr` i forespørselen) | `employee.business_unit_orgnumber` (migrasjon 0073). Kolonnen kan være tom, og en ansatt uten underenhet blir aldri spurt etter |
| Den sykmeldte | `employee.fodselsnummer`, matchet mot `fnr` i forespørselen |
| Arbeidsgiverperioden | **Forslag.** regnmed registrerer ikke fravær selv. De første 16 fraværsdagene i forespørselens egenmeldings- og sykmeldingsperioder foreslås (`regnmed-core::sick_pay::employer_period`, § 8-19), og et menneske bekrefter eller retter |
| Redusert lønn i arbeidsgiverperioden | **Mangler.** Lønnskjøringen betaler fast månedslønn eller førte timer og vet ikke om noen ble trukket for fravær |
| Månedsinntekt (§ 8-28) | **Delvis.** `payroll_line` har det regnmed selv har utbetalt, per utbetalingsmåned som i a-meldingen. Feriepenger skal ikke med, så regnmeds tall må skille lønn fra feriepenger, ikke summere alt. Måneder fra før selskapet tok i bruk regnmed finnes ikke. `GET /v1/inntekt` gir Navs eget tall |
| Årsak til å fravike hovedregelen | **Delvis.** `employee.last_salary_change` (0073) kan foreslå `VarigLoennsendring`, og `ansatt_fra` (0035) `Nyansatt`. Stillingsprosenten finnes (0073), men bare den gjeldende, så en endring har ingen dato. Ferie og permisjon er ikke registrert |
| Refusjon | **Felt i skjemaet**, forhåndsutfylt med avtalt månedslønn. Om selskapet betaler lønn under sykefraværet er en avgjørelse per ansatt. Kravet og Navs utbetaling bokføres (§8) |
| Naturalytelser | Lønnen har ingen naturalytelser (docs/lonn.md), så listen er alltid tom. Det er riktig for regnmeds lønn |
| `arbeidsgiverTlf` (påkrevd) | `company.phone` (migrasjon 0142), satt under Firmaopplysninger og sjekket med Navs egen regel |
| `kontaktinformasjon` | Navnet på personen som sender, speilet fra regnid og tilpasset Navs tegnsett `[.A-Za-zæøåÆØÅ0-9, _-]{2,64}` (`regnmed_core::sick_pay::contact_name`: «André» blir «Andre», andre tegn faller bort, og et navn med under to tegn igjen sendes ikke). Navs skjema sier ikke dette; det ble funnet da test-Nav avviste «André Biseth» med 400 `UGYLDIG_INNSENDING` 2026-12-16 |
| Tilgang | `LONN_SYKEPENGER_LES` og `LONN_SYKEPENGER_SEND` (§4) |
| Token | `regnmed-api` bygger én `TokenProvider` per skinne med skinnens egne scope (`amelding::SCOPES`, `tax_card::SCOPES`, i `main.rs`). Sykepenger blir én til, med `nav:helseytelser/sykepenger` alene |

## 3. Flyten i regnmed

1. **Hent forespørsler.** En jobb i arbeideren kaller
   `POST /v1/forespoersler` daglig for hvert selskap med systembruker,
   én gang per **underenhet** de ansatte står på, uten vannmerke:
   hele listen hentes, som for trekkpålegg. Et selskap har en håndfull
   forespørsler, og bare hele listen viser at en er blitt `BESVART` eller
   `FORKASTET` (§1). En forespørsel lagres ordrett og innsettings-bart,
   og en endring — ny status eller nytt innhold med samme status — blir
   en ny rad. Den knyttes til den ansatte på
   `fnr` og underenhet. En forespørsel uten ansatt vises som et avvik og
   forsvinner ikke, og en ansatt uten underenhet vises som en mangel,
   siden ingen forespørsel for den ansatte kan finnes.
2. **Varsle** dem som har den nye retten (§4), med frist «så snart
   arbeidsgiverperioden er over».
3. **Forslag.** regnmed fyller ut et utkast og følger forespørselens
   flagg (§1): arbeidsgiverperioden fra egenmeldings- og
   sykmeldingsperiodene bare når den er forespurt, og inntekten bare når
   den er forespurt — fra `GET /v1/inntekt`, med regnmeds egne tall ved
   siden av. `VarigLoennsendring` eller `Nyansatt` foreslås når
   `last_salary_change` eller `ansatt_fra` faller i beregningsperioden.
   Et avvik mellom Navs og regnmeds tall vises, og ingen av dem velges
   stille.
4. **Et menneske sender.** Inntektsmeldingen er en erklæring fra
   arbeidsgiveren og sendes aldri automatisk. Agenter kan lage utkast,
   men ikke sende, på samme måte som forslagsretten i docs/agent.md.
   Én innsending per forespørsel om gangen: sjekken og innsettingen går
   under samme lås, og en innsending som venter på Nav (`MOTTATT`, eller
   uten svar ennå de første ti minuttene) stopper en ny. Går kallet uten
   at et lesbart svar kommer tilbake, lagres `ukjent`, ikke `ikke_sendt`:
   Nav kan ha den, og sendes den samme på nytt, avviser Nav den som
   duplikat (`409`).
5. **Lagre kvitteringen.** Det som ble sendt, og svaret, lagres
   innsettings-bart. Jobben henter status til meldingen er `GODKJENT`
   eller `FEILET`, og `FEILET` vises med Navs `valideringsfeil`. En
   korrigering er en ny innsending, aldri en retting, med
   `aarsakInnsending` etter forespørselens status (`Ny` etter `FEILET`,
   §1).
6. **Ingen forespørsel.** Portalen sier at meldingen må sendes på nav.no
   og lister tilfellene fra §1. Jobben i steg 1 henter også
   inntektsmeldinger sendt utenfor regnmed (`POST /v1/inntektsmeldinger`),
   så det som er sendt på nav.no, står ved siden av det regnmed sendte.

## 4. Avgjørelser

Tatt av brukeren 2026-12-16: alle forslagene under, telefonnummeret på
selskapet, oppbevaring i fem år som lønn, og bokføringen av refusjonen
som egen sak. Begge rettighetene ligger også i `lonn`-rollen: den kjører
lønn, og sykepenger er lønnsarbeid.

- **Bare sykepenger i første omgang?** Forslaget er ja: det er det eneste
  API-et Nav dokumenterer for leverandører. Foreldre- og pleiepenger
  følger samme mønster, med egne scope, og tas når Nav bekrefter at de er
  åpne (§5).
- **Polling eller hendelser.** Forslaget er daglig polling av hele
  listen (§3, steg 1). Hendelser krever et offentlig webhook-endepunkt,
  et ekstra scope og ressursen `nav_sykepenger_dialog`. Sykepenger
  venter ikke på minuttet.
- **Hente sykmelding og søknad?** API-et tilbyr det, men regnmed trenger
  dem ikke til inntektsmeldingen. Forslaget er nei, fordi det er
  helseopplysninger regnmed da ville lagret uten grunn.
- **To nye rettigheter**, fordi delegerbarhet er per rett
  (`Right::can_be_delegated`): én for å se forespørsler og lage utkast,
  som kan delegeres til en agent, og én for å sende, som ikke kan det —
  samme grunn som `MVA_SEND`: en innsending skal ha en person bak seg.
  Begge legges i `bokforing`-bunten (og dermed `admin`), men **ikke**
  hos `revisor`. Revisor har `LONN_LES`, men trenger ikke vite hvem som
  er syk.
- **Telefonnummer.** Enten et telefonnummer på selskapet (firmaopplysninger),
  eller på personen som sender. Forslaget er selskapet: Nav spør etter
  «telefonnummer arbeidsgiver».
- **Refusjon** er med i inntektsmeldingen fra start, som et felt
  brukeren fyller ut. Bokføringen av refusjonskravet og Navs utbetaling
  er en egen sak (#490, bokføringen av kravet er bygget, §8): Nav betaler med en oppgjørsrapport (Altinn-ressursen
  `nav_utbetaling_oppgjorsrapport-refusjon-arbeidsgiver`, i de samme
  pakkene), og den må avstemmes mot banken.
- **Oppbevaring.** Forespørsler og inntektsmeldinger er særlige
  kategorier (docs/kundevilkar.md, bilag 1). Inntektsmeldingen
  dokumenterer et refusjonskrav og er dermed regnskapsmateriale
  (bokføringsloven § 13): den oppbevares i fem år som lønnen, i
  innsettings-bare tabeller uten sletting.

## 5. Før noe kan prøves i Navs testmiljø

1. Maskinporten-testklienten har fått `nav:helseytelser/sykepenger`
   (selvbetjent i Samarbeidsportalen, ingen søknad).
2. regnmeds system i Altinns systemregister (TT02) har fått ressursen
   `nav_sykepenger_inntektsmelding` (`scripts/altinn-system.py update`),
   og testselskapets systembruker har godkjent endringen
   (`altinn-system.py change`, godkjennes med TestID).
3. Navs bruksvilkår er akseptert, og kontaktinformasjon er sendt til
   nav.prosjekt.2.inntektsmelding@nav.no.
4. BogenTech har tilgang til Dolly (organisasjonsnummer til
   dolly@nav.no, deretter tjenesten «Dolly» delegert i Altinn), og en
   forespørsel er laget slik wikiens side «Testdata» beskriver:
   - daglig leder for testselskapet (311032240) er importert i Dolly fra
     Tenor;
   - en testperson har arbeidsforhold i Aa-registeret og inntekt i
     Inntektstub på en **underenhet** av testselskapet (begge påkrevd);
   - sykmeldingen er tilbakedatert, sendt til arbeidsgiveren, og
     søknaden er sendt i «Ditt sykefravær» med TestID, med sykmelding og
     egenmelding over 16 dager til sammen;
   - samme person er ansatt i regnmed med samme fødselsnummer og
     underenhet.
5. Avklart med Nav: om foreldrepenger- og k9-API-ene er åpne for
   leverandører.

Inntekten Nav validerer mot i testmiljøet, er den som er lagt inn i
Dolly, ikke a-meldingene regnmed har levert til Skatteetatens
testmiljø. En `GODKJENT` i test viser derfor at veien gjennom API-et
virker, ikke at regnmeds eget tall etter § 8-28 er riktig. Det siste
testes mot regnmeds egne lønnslinjer.

## 6. Hva som er bygget (2026-11-29)

### Månedsinntekten fra lønnslinjene

`regnmed-core::sick_pay::monthly_income` regner § 8-28 fra regnmeds egne
lønnslinjer, ren og uten I/O. Lovteksten (lovdata.no, lest 2026-11-29)
sier at «de tre siste kalendermånedene før arbeidstakeren ble arbeidsufør
legges til grunn», og forkorter perioden i to tilfeller som begge er
regnet med:

- **Kort arbeidsforhold.** «I et arbeidsforhold som har vart så kort tid
  at det ikke er rapportert inntekt til a-ordningen for tre hele
  kalendermåneder, skal dette kortere tidsrommet legges til grunn.»
- **Varig lønnsendring** i eller etter beregningsperioden, men før
  arbeidsuførheten: «tidsrommet etter lønnsendringen legges til grunn».

Slik regnes det:

- **Månedene** er de tre kalendermånedene før måneden inntektsdatoen
  ligger i. Inntektsdato 1. oktober gir juli, august og september.
  Inntektsdatoen kommer fra Navs forespørsel og er vanligvis første
  fraværsdag, men kan være en tidligere dag når sykefraværet kommer
  tilbake innen 16 dager.
- **Hvilken måned en lønn hører til** er UTBETALINGSmåneden, samme som
  `kalendermaaned` i a-meldingen regnmed lager (docs/lonn.md,
  «A-meldingen»). Nav sammenligner med a-ordningen, og der ligger lønnen
  på utbetalingsmåneden.
- **Hva som teller** er `payroll_line.brutto_ore`: fastlønnen eller
  timelønnen a-meldingen rapporterer som `fastloenn`/`timeloenn`.
  Feriepenger (§ 8-29: «Feriepenger tas ikke med»), kjøregodtgjørelse og
  diett ligger i egne kolonner og teller ikke.
- **Hovedregelen deler på tre**, også når en måned mangler. En måned uten
  lønnskjøring vises som «ingen lønnskjøring i regnmed», ikke som null,
  fordi den vanligste grunnen er at lønnen ble kjørt i et annet system den
  måneden. Da er regnmeds tall for lavt, og portalen sier det.
- **Kortere tidsrom.** Begynte den ansatte, eller fikk varig
  lønnsendring, etter første dag i perioden, teller bare **hele**
  kalendermåneder etter den datoen, og summen deles på antallet. En måned
  den ansatte begynte midt i, teller ikke: loven snakker om «hele
  kalendermåneder», og en halv måneds lønn delt som en hel ville gitt for
  lavt tall. Hvordan en delvis måned skal regnes om, sier verken loven
  eller nav.no («Du må regne om inntekten i perioden til 1
  månedsinntekt»), så regnmed lar den ligge og viser den som «teller
  ikke». Navs rundskriv til § 8-28 kunne ikke leses (lovdata.no kutter
  siden før paragrafen) og er ikke sjekket.
- **Ingen hel måned ennå**: da brukes den avtalte månedslønnen
  (`manedslonn_ore`), slik nav.no beskriver for en ny arbeidsgiver
  («ut fra lønn og startdato»). En timelønnet uten hel måned får ikke noe
  tall; beløpet må settes av en person.
- **`siste_lonnsendring` lik startdatoen** er ingen lønnsendring. Det er
  a-meldingens konvensjon for «ingen endring siden start» (docs/lonn.md),
  og ble ellers foreslått som `VarigLoennsendring` for hver nyansatt.
- **Ferietrekk.** «Hvis det i beregningsperioden er utbetalt feriepenger
  i stedet for lønn […] skal beregningsgrunnlaget settes lik den ordinære
  lønnen» (nav.no, «Inntektsmelding», oppdatert 2. november 2026). En
  måned der feriepenger ble utbetalt, merkes, og `Ferietrekk` foreslås.
  Beløpet endres ikke: regnmed vet ikke om lønnen faktisk ble trukket den
  måneden, så den ordinære lønnen settes av en person.
- **Avrunding** til hele øre, halvt bort fra null, som ellers i lønnen.
  På vei ut blir øre til Navs `number` kroner med to desimaler, bare i
  `regnmed-gov::sick_pay::kroner`. Testen viser at tallet Nav får er
  nøyaktig ørebeløpet.

Forslagene (`Nyansatt`, `VarigLoennsendring`, `Ferietrekk`) er de
regnmed kan se i registeret og lønnslinjene. Ferie uten lønn, permisjon
(§ 8-28 fjerde ledd: «Lovlig fravær uten lønn skal holdes utenfor
beregningsperioden») og endret stillingsprosent er ikke registrert med
dato og foreslås aldri.

### Navs modeller og klienten

`regnmed-gov::sick_pay` har Navs modeller med Navs JSON-nøkler:
`InntektsmeldingRequest` med alle 12 `endringAarsaker`, forespørselen,
kvitteringen, statusen og `GET /v1/inntekt`. Testene validerer dem mot
Navs egen OpenAPI-spesifikasjon, vendored i docs/inntektsmelding/ med
kilde og hash, med en ekte JSON Schema-validator, og er sett feile på en
feilstavet årsak, en ukjent nøkkel, en ukjent begrunnelse og en dato i
feil format. `agp`, `inntekt` og `refusjon` sendes som `null`, ikke
utelatt, når de ikke er forespurt.

Skjemaet har ingen grenser, men Navs felles domenebibliotek
(navikt/hag-domene-inntektsmelding, `ValidateUtils.kt`, som API-et er
avhengig av) avviser blant annet: telefonnummer som ikke er 8–15 sifre
(eller `00`/`+` og 10–17 sifre), beløp på 1 000 000 kr eller mer, en
arbeidsgiverperiode over 16 dager, refusjon over inntekten, og en
refusjonsendring før inntektsdatoen. Om API-et kjører akkurat disse
reglene ved innsending, er lest av avhengigheten, ikke sporet i koden.
regnmed sjekker dem ikke ennå; de hører hjemme i skjemaet for innsending
og skal håndheves der, før Nav ser meldingen.

Klienten (`SickPayClient`) har de fire kallene regnmed trenger: hent
forespørsler for en underenhet, hent Navs inntektstall, send og hent
status. Et svar som ikke lar seg lese, siteres aldri i feilmeldingen:
en forespørsel bærer fødselsnummer og sykmeldingsperioder. Den leser `SYKEPENGER_API_URL` og faller tilbake til TESTmiljøet.
**Den er ikke koblet til noe**, ingen rute og ingen jobb kaller den.
Den er prøvd mot Navs testmiljø (se «Det du må gjøre før noe kan prøves
mot Nav» under), og testen er `crates/regnmed-gov/tests/sick_pay_live.rs`.
Den bruker en
systembruker-token med nøyaktig `nav:helseytelser/sykepenger`, så skinnen
trenger sin egen `TokenProvider` når den kobles inn.

### Forhåndsvisningen

`GET /companies/{id}/employees/{eid}/income-report?inntektsdato=` gir
de tre månedene, gjennomsnittet, foreslåtte årsaker og `inntekt`-blokken
akkurat slik Nav ville fått den. Den krever `LONN_SYKEPENGER_LES` og
sjekkes uten abonnementssperren: et utløpt abonnement stopper endringer,
aldri lesing (docs/abonnement.md). Inntektsdatoen lagres ikke, og svaret
bærer ikke fødselsnummeret (integrasjonstesten fester begge deler).

### Skinnen

**Lagring** (migrasjon 0142, alle tabeller innsettings-bare med
`forbid_ledger_mutation`):

| Tabell | Hva |
| --- | --- |
| `sick_pay_fetch` + `_outcome` | Ett kall per underenhet, skrevet **før** kallet; svar eller feil etterpå |
| `sick_pay_request` | Forespørselen ordrett (`raw`), en ny rad hver gang Navs innhold avviker fra den nyeste lagrede: også nye perioder med samme status, og en status som går tilbake |
| `sick_pay_submission` + `_event` | Inntektsmeldingen slik den ble sendt, skrevet **før** kallet; `MOTTATT`, `GODKJENT`, `FEILET`, `ikke_sendt` (Nav avviste, eller kallet gikk aldri) eller `ukjent` (kallet gikk, men uten lesbart svar) etterpå |
| `sick_pay_lookup` + `_outcome` | Navs inntektstall til et utkast og statusen til en innsending, skrevet **før** kallet |
| `sick_pay_access_log` | Hver lesing av lagrede forespørsler (listen og utkastet) |

regnmed henter aldri sykmelding eller søknad. Fødselsnummeret brukes til
å finne den ansatte (sammen med underenheten) og til innsendingen, og
står aldri i et API-svar. Registeret i vilkårene §7.1 viser kallene, men
aldri hvem de gjelder (docs/vilkar-teknisk.md).

**Rettighetene.** `LONN_SYKEPENGER_LES` gir listen, hentingen, utkastet
og statusoppdateringen, og kan delegeres til en agent.
`LONN_SYKEPENGER_SEND` sender, og kan ikke delegeres: inntektsmeldingen
er en erklæring fra arbeidsgiveren med en person som kontakt. Begge
ligger i `lonn`, `bokforing` og `admin`, aldri hos `revisor` eller `les`.

**Rutene** (docs/api.md):

- `GET …/payroll/sick-pay`: forespørslene med siste status og
  innsendinger, ansatte uten underenhet, og siste henting per underenhet.
- `POST …/payroll/sick-pay/fetch`: henter nå, og setter opp den daglige
  jobben (`sick_pay_fetch`, i arbeideren). Jobben gjelder bare selskaper
  med godkjent systembruker og minst én ansatt med underenhet. Samme
  henting spør Nav på nytt om innsendinger som står på `MOTTATT`.
- `GET …/payroll/sick-pay/{navReferanseId}/draft`: forslaget —
  arbeidsgiverperioden, Navs inntektstall og regnmeds ved siden av
  hverandre (ingen velges stille), foreslåtte endringsårsaker, avtalt
  månedslønn som refusjon, og telefonnummeret.
- `POST …/payroll/sick-pay/{navReferanseId}/submit`: bygger
  inntektsmeldingen, sjekker Navs egne regler **før** Nav ser den
  (`Request::check`: telefonnummer, beløp under 1 000 000 kr, høyst 16
  dager arbeidsgiverperiode, refusjon høyst inntekten, endringer ikke før
  inntektsdatoen), og sender. `aarsakInnsending` følger forespørselen:
  `Ny` mens den er `AKTIV`, `Endring` når den er `BESVART` eller en
  tidligere melding er `GODKJENT`. En ny melding nektes mens den forrige
  står på `MOTTATT`. Blokkene sendes bare når Nav har bedt om dem.
- `POST …/payroll/sick-pay/submissions/{id}/status`: spør Nav nå.

Kallene går gjennom samme veivalg som de andre skinnene
(`altinn_agent::route`): selskapets egen systembruker, eller
regnskapsførerens klient-systembruker når vilkårene for det holder.
Uten godtatte kundevilkår kalles ikke Nav. Portalen viser det hele som
kortet «Sykepenger: inntektsmelding til Nav» under Lønn.

Integrasjonstesten (`tests/grupper/sick_pay_rail.rs`) går hele veien mot
en etterligning av Nav: henting, forslag, avvist telefonnummer, Navs
regel som stopper en for høy refusjon før kallet (sett feile med
sjekken fjernet), `Ny`, status, `BESVART`, `Endring`, registeret og
lesingsloggen.

### Det du må gjøre før noe kan prøves mot Nav

**Status 2026-12-16:** steg 1 og 2 er gjort. Scopet ligger på
testklienten `regnmed-test`, ressursen ligger i systemets `rights` i
TT02, og testselskapet (311032240) godkjente endringen med TestID.
Et systembruker-token for 311032240 med scopet fikk svar 200 og en tom
liste fra `POST /v1/forespoersler` i Navs testmiljø for underenheten
314752538: veien gjennom Maskinporten, Altinn og Nav virker, men det
finnes ingen forespørsel å svare på før testdataene i steg 4 er laget.
E-postene i steg 3, 4 og 5 ble sendt samme dag: kontaktinformasjonen
til nav.prosjekt.2.inntektsmelding@nav.no (med spørsmålet om klientsystem,
siden ingen annen kanal er navngitt for leverandører og GitHub-issuene i
repoet knapt besvares), og organisasjonsnummeret til dolly@nav.no.

**Steg 4 gjort samme dag.** Dolly svarte med tilgang, og tjenesten
«Tilgang til NAVs Dolly for samarbeidspartnere» ble delegert i Altinn.
Dolly-varianten med BankID kan bare **importere** personer fra Tenor,
ikke opprette dem. I gruppen «regnmed inntektsmelding» ligger to
importerte personer, begge med Aa-registeret i Q1 og Q2:

- daglig leder for 311032240, med arbeidsforhold på 314752538;
- en sykmeldt testperson (41 år, så sykepengene ikke er stoppet av
  aldersgrensen) med arbeidsforhold, fastlønn 50 000 kr i måneden i
  Inntektstub fra november 2025 og en 100 % sykmelding
  16.11.–06.12.2026 (21 dager), alle på 314752538.

Personen logget inn i «Ditt sykefravær» med TestID, sendte sykmeldingen
til arbeidsgiveren uten egenmeldingsdager (21 dager er over 16 alene)
og sendte søknaden. Kort etter svarte `POST /v1/forespoersler` for
314752538 med én forespørsel: status `AKTIV`, sykmeldingsperioden
over, `inntektsdato` 2026-11-16 og `arbeidsgiverperiodePaakrevd: true`.
**Klienten mot Navs testmiljø, samme dag.** `tests/sick_pay_live.rs`
(kjøres for hånd, aldri i CI) leste forespørselen og Navs eget
inntektstall: 50 000 kr for august, september og oktober 2026, snitt
50 000. Første kjøring fant en feil ingen test kunne fange: Nav sender
`opprettetTid` som lokal tid uten tidssone (`2026-12-16T10:40:16.536710`),
selv om skjemaet sier `date-time`, og modellen avviste derfor alle
svar. Feltet leses nå ordrett som tekst, siden ingenting i regnmed
bruker tidspunktet, og enhetstesten leser både formen Nav faktisk
sendte og formen skjemaet beskriver. Deretter svarte klienten på forespørselen med en
inntektsmelding (`Ny`: arbeidsgiverperiode 16.11.–01.12., inntekt og
refusjon 50 000 kr), som ble `GODKJENT` etter 8 sekunder, og
forespørselen ble `BESVART`. En korrigering (`Endring`: refusjonen
stopper 07.12.2026) ble også `GODKJENT`, etter 12 sekunder.

Samme person er ansatt i regnmeds testmiljø (311032240, underenhet
314752538, samme fødselsnummer). Forhåndsvisningen gir 0 kr, fordi
regnmed ikke har lønnskjøringer for de tre månedene, og viser dem som
«ingen lønnskjøring i regnmed». Det er riktig etter §6, og viser hvorfor
Navs tall må stå ved siden av regnmeds.

§7 var da oppfylt for KLIENTEN, men ikke for regnmed. Skinnen over ble
bygget samme dag. En lokal regnmed med samme selskap hentet den samme
forespørselen gjennom «Hent fra Nav nå» og viste forslaget med Navs
50 000 kr og arbeidsgiverperioden 16.11.–01.12.

**Svar fra Nav 2026-12-18** (Seksjon for helseytelser) på e-posten i
steg 3:

- Kontaktinformasjonen er notert. Dermed er vilkåret i steg 3 oppfylt.
- API-et godtar systembruker for klientsystem. Regnskapsførerens vei
  (§6, «Skinnen», `altinn_agent::route`) er altså åpen hos Nav. Den er
  prøvd samme dag (under).
- Sykmelding og søknad krever at brukeren har fått delegert
  tilgangspakken `lonn-personopplysninger-saerlig-kategori`. regnmed
  henter dem ikke (§4), så det endrer ingenting.
- Underenheten må oppgis i kallet. regnmed spør allerede per underenhet
  (`employee.business_unit_orgnumber`).

Navs wiki (lest 2026-12-16) svarer på to av spørsmålene i steg 5. FAQ-en
sier at bare sykepenger har API for inntektsmelding («pr nå så er det kun
sykepenger»; siden er fra juli 2025), så foreldre- og pleiepenger er
utenfor inntil Nav sier noe annet. Om API-et godtar systembruker for
klientsystem, sto ikke noe sted. Det ble spurt om i e-posten i steg 3 og
besvart 2026-12-18 (over).

I rekkefølge:

1. **Maskinporten (test):** huk av `nav:helseytelser/sykepenger` på
   testklienten i Samarbeidsportalen («Tilgjengelig for alle» må være
   avhuket for å finne det). Ingen søknad.
2. **Altinn systemregister (TT02):** legg ressursen
   `nav_sykepenger_inntektsmelding` i systemets `rights`
   (`scripts/altinn-system.py update`), og godkjenn endringen for
   testselskapets systembruker med TestID (`altinn-system.py change`).
3. **Navs bruksvilkår:** les «Bruksvilkår – Nav sitt API for
   sykepenger – V1» (lenket fra wikien til navikt/sykepenger-im-lps-api,
   «Vilkår for bruk av API-et»), og send leverandørens kontaktinformasjon
   til nav.prosjekt.2.inntektsmelding@nav.no. Nav regner ikke vilkårene
   som oppfylt før det er gjort.
4. **Testdata i Dolly:** send BogenTechs organisasjonsnummer til
   dolly@nav.no, deleger tjenesten «Dolly» i Altinn til dem som skal
   bruke den, og lag en sykmeldt testperson på en underenhet av
   testselskapet slik §5 punkt 4 beskriver.
5. **Spør Nav** (ekstern.datautveksling@nav.no) om foreldrepenger- og
   k9-API-ene er åpne for leverandører. (Klient-systembruker er
   besvart: Nav godtar det, svar 2026-12-18.)

De samme stegene i produksjon er gjort, etter at testen ble `GODKJENT`
(§7): ressursen 2026-12-18 og scopet 2026-12-22.

### Klient-systembruker mot Nav (prøvd 2026-12-18)

Regnskapsførerens vei er prøvd mot Navs testmiljø med syntetiske data
fra Tenor. FATTIG FORNEM TIGER AS (313248593) er registrert
regnskapsfører (REGN) for testselskapet 311032240 i Enhetsregisteret
(ppe).

1. `scripts/altinn-system.py request-agent 313248593 regnskapsforer-lonn`
   ga en klient-systembrukerforespørsel. Byråets daglige leder godkjente
   den med TestID, og status ble `Accepted`.
2. Daglig leder la 311032240 til som klient på systemtilgangen i Altinn
   (Systemtilganger → RegnMed → Legg til klienter).
3. Et systembrukertoken for BYRÅET (`systemuser_org` 313248593,
   `externalRef: regnmed-klient`) med `nav:helseytelser/sykepenger` ble
   utstedt av Maskinporten uten noen endring på klienten.
4. `POST /v1/forespoersler` for 311032240s underenhet 314752538 svarte
   **200** med den samme forespørselen som selskapets egen systembruker
   ser (løpenr 2433, `BESVART`). Navs API lærer klienten av `orgnr` i
   kallet, slik docs/gov.md beskriver.
5. Samme token for en underenhet som ikke er delegert (byråets egen,
   214256312) svarte **401** `IKKE_TILGANG_TIL_RESSURS`. Nav sjekker
   altså delegeringen per kall, og feiler lukket. `SickPayClient` gir
   `feilkode` videre uendret.

Dette viser også at `regnskapsforer-lonn`, den smaleste REGN-pakken,
dekker `nav_sykepenger_inntektsmelding` i TT02. Innsending gjennom
byrået (`Ny`/`Endring`) er ikke prøvd. Hentingen er også prøvd
gjennom hele kjeden i regnmed samme dag (byråkobling, «Sjekk i Altinn»,
ruten): «Hent fra Nav nå» gikk gjennom byrået 313248593 (docs/gov.md,
«Hele kjeden gjennom regnmed i TT02»).

## 7. Ferdig når

En forespørsel fra Navs testmiljø blir hentet, besvart med en
inntektsmelding fra regnmed, og får status `GODKJENT`, og en korrigering
av den samme meldingen blir også `GODKJENT`. Samme krav som for
a-meldingen og trekkpålegg.

## 8. Refusjonskravet (#490)

**Bygget 2026-12-19:** kravet bokføres, og Navs oppgjørsrapport hentes
og bokføres som innbetalingen (§8.4). Arbeidsgiveravgiften av det Nav
refunderte, faller bort i samme måned (#524, docs/lonn.md «Refusjon fra
Nav»).

### 8.1 Når kravet bokføres

Avgjort av brukeren 2026-12-19: **ved kravet, per selskap**.
Skattedirektoratets prinsipputtalelse om refusjon av sykepenger sier at
kravet «skal bokføres som en fordring på NAV på det tidspunktet det
rettmessig fremsettes», og at beløpet må kunne fastslås «med rimelig
sikkerhet». Det er standarden (`company.sick_pay_refund_basis = 'claim'`,
migrasjon 0148). Regnskapsføreren kan velge `'payment'`, og da bokføres
ingenting før Nav betaler. Valget gjøres med
`PUT /companies/{id}/payroll/sick-pay/refund-basis`, som krever
`LONN_SYKEPENGER_SEND`: den som krever refusjonen, bestemmer hvordan den
føres, og en maskin bestemmer aldri et regnskapsprinsipp.

Kravet føres som **debet 1576 «Krav på refusjon fra Nav», kredit 5800
«Refusjon av sykepenger»** (NS 4102). 1570 brukes alt til kortoppgjør i
regnmed, derfor en egen konto. Kontoene opprettes ved første bruk.

### 8.2 Beløpet

`regnmed-core::sick_pay::refund_claims` regner per kalendermåned:

- **Dagene:** virkedager (mandag til fredag, folketrygdloven § 8-11)
  i sykmeldingsperiodene i den nyeste versjonen av forespørselen, etter
  siste dag i arbeidsgiverperioden og bare i måneder som er **over**.
  Overlappende perioder telles én gang.
- **Dagsatsen:** refusjonsbeløpet som gjelder den dagen
  (`beloepPerMaaned`, så hver endring fra sin dato; 0 stopper) × 12 / 260,
  høyst 6G / 260 (§ 8-10). G hentes fra satsregisteret; mangler den,
  feiler beregningen i stedet for å kreve uten tak.
- **Avrunding:** én gang per måned, halvt bort fra null.

Det er et **anslag**. Forespørselen sier ikke sykmeldingsgraden, så en
gradert sykmelding kreves som full, og Navs oppgjørsrapport avgjør. En
differanse blir stående synlig på 1576 og skrives aldri av av regnmed.

Grunnlaget er den nyeste innsendingen for forespørselen der Navs siste
svar er `GODKJENT`. En senere `Endring` som `FEILET`, erstatter den
ikke. Sender en `Endring` `agp: null`, brukes arbeidsgiverperioden fra
en tidligere godkjent innsending for samme forespørsel.

### 8.3 Et mål, ikke en strøm av tillegg

Kravet for en måned er summen av radene i `sick_pay_refund_claim`
(innsettings-bar). Hver kjøring regner hva kravet skal være nå, og
bokfører **differansen** som et nytt bilag, samme mønster som
aga-avsetningen i lønn. En `Endring` som endrer eller stopper
refusjonen, eller en lengre sykmelding, gir derfor et nytt bilag
(«Endret refusjonskrav sykepenger MM/ÅÅÅÅ»). Ingenting redigeres.
Bilaget bærer aldri den ansattes navn. Kjøringene holder en lås per
forespørsel, så to samtidige kjøringer kan ikke bokføre samme differanse.

Første bilag for en måned dateres siste dag i måneden. En endring, eller
en måned som alt er låst, dateres i dag, i en åpen periode.

Kravet bokføres når Nav svarer `GODKJENT` på en statusforespørsel, og i
den daglige hentejobben (`sick_pay_fetch`), som tar månedene som har
endt siden sist. Feiler bokføringen ved statusforespørselen, står
statusen. Feiler den for én forespørsel, bokføres de andre likevel, og
hentingen fra Nav regnes ikke som feilet: hentingen melder forespørselen og
grunnen i `failed` («refusjonskrav …»), og `refund_claims` teller bilagene.
Både den daglige jobben og «Hent fra Nav nå» bokfører kravene.

Testen `a_forespoersel_is_fetched_answered_and_corrected` fører oktober og
november (10 virkedager hver, 1 846 154 øre), stopper refusjonen fra
9. november med en `Endring` og ser differansen på −923 077 øre bli et
nytt bilag, og ser at en revisor ikke kan endre grunnlaget.

### 8.4 Oppgjørsrapporten

Nav betaler med en oppgjørsrapport, «Oppgjørsrapport arbeidsgiver –
refusjoner fra Nav» (`ref-arbg`, tidligere K27), Altinn-ressursen
`nav_utbetaling_oppgjorsrapport-refusjon-arbeidsgiver`. API-et er
navikt/sokos-oppgjorsrapporter (OpenAPI `rapport-v1.yaml` 1.2.1), klienten
er `regnmed-gov::nav_settlement`:

- `POST /api/rapport/v1` søker med `orgnr` (som en klient-systembruker
  alltid må sende), `etterId`, `rapportTyper: ["ref-arbg"]` og
  `inkluderArkiverte: true` (en rapport noen har arkivert i Navs portal,
  er like fullt betalt). Svaret gir id, utbetalingsdato (`datoValutert`),
  bankkonto og beløp i kroner som tekst.
- `GET /api/rapport/v1/{id}/innhold` med `Accept: text/csv` gir rapporten:
  ISO-8859-1, semikolon, ingen overskrift, tolv felt og én linje per
  ansatt og ytelse, beløpet som ti sifre i øre pluss fortegn
  (`regnmed-core::nav_settlement::parse`).
- Tokenet er et systembruker-token med scopet
  `nav:utbetaling/oppgjorsrapporter`, ikke vekslet til et Altinn-token, fra
  en egen `TokenProvider` på samme Maskinporten-klient (`sick_pay::Rail`).
  Adressen er `NAV_SETTLEMENT_API_URL`, og uten den er hentingen AV.
  Det er med vilje motsatt av de andre adressene: til scopet står på
  Maskinporten-klienten og ressursen på systembrukeren, ville hver
  henting meldt oppgjørskallet som feilet. Variabelen settes når de
  stegene er gjort (test: `https://sokos-oppgjorsrapporter.ekstern.dev.nav.no`,
  produksjon: `https://sokos-oppgjorsrapporter.nav.no`), og portalen sier
  «ikke satt opp» så lenge den mangler. I testmiljøet er den satt
  (2026-12-20): scopet står på `regnmed-test`, og systembrukeren til
  311032240 har ressursen etter en godkjent endringsforespørsel.

Rapportene hentes i samme kjøring som forespørslene, både i den daglige
jobben og fra «Hent fra Nav nå». Hvert kall skrives i
`nav_settlement_fetch` FØR kallet og utfallet i `_outcome`, og vises i
kallregisteret (vilkårene §7.1) som `oppgjorsrapport`. Feiler hentingen,
står den i hentingens `failed` («oppgjørsrapport …»), og forespørslene er
hentet like fullt.

**Bokføringen** (`regnmed-db::nav_settlement`, migrasjon 0149): ett bilag
per rapport, i én transaksjon med rapportraden:

- debet **1920** Bankinnskudd for summen av linjene,
- kredit **1576** for sykepengelinjene (ytelseskode `4`) når selskapet
  bokfører ved kravet. En differanse mellom Navs beløp og anslaget blir
  stående synlig på 1576 (§8.2),
- kredit **5800** for resten: feriepenger, foreldrepenger og de andre
  ytelsene, som regnmed ikke krever og derfor inntektsfører ved
  utbetaling.

Bokfører selskapet ved utbetaling, går sykepengene også til 5800, men
bare etter at det som ennå står åpent på 1576 fra FØR et bytte av
grunnlag er gjort opp. Ellers ville refusjonen blitt inntekt to ganger.

Bilaget dateres utbetalingsdagen, eller i dag om den dagen ligger i en
låst periode. **Bilaget navngir ingen.** Hvem som fikk sykepenger, er
helseopplysninger (personvernforordningen art. 9), og et bilag leses av
alle med `BILAG_LES`. Vedlegget (`oppgjorsrapport-{id}.txt`,
`regnmed-core::nav_settlement::summary`) viser derfor bare rapportens id,
utbetalingsdato, sum per ytelseskode, delingen mellom 1576 og 5800 og
SHA-256 av Navs fil. Navs fil, med navn og fødselsnummer, ligger byte for
byte i `nav_settlement_report` (innsettings-bar, fem års oppbevaring som
bilaget) og lastes ned med
`GET /companies/{id}/payroll/sick-pay/settlements/{nav_id}`, som krever
`LONN_SYKEPENGER_LES` og logger lesingen i `sick_pay_access_log`. En
revisor som skal etterprøve bilaget, sammenligner hashen. Bankimporten
avstemmer innbetalingen mot posteringen på 1920 som enhver annen.
Bruker selskapet en annen bankkonto enn 1920, må posteringen flyttes med
et ordinært bilag.

**En rapport som lagres uten å bokføres** sier hvorfor i `not_booked`:

- `before_start`: utbetalt før selskapet tok i bruk skinnen, det vil si
  før det tidligste av første henting fra Nav og første bokførte
  refusjonskrav. Første henting (`etterId` 0) gir hele historikken, og
  den er alt bokført i selskapets forrige system. Å bokføre den på nytt
  ville doblet 1920 og 5800.
- `refused`: rapporten kan ikke bokføres maskinelt, og `refused_reason`
  sier hvorfor. Det gjelder en rapport for et annet organisasjonsnummer
  eller av en annen type (da lastes filen aldri ned, så et annet
  selskaps opplysninger lagres ikke), en linje for en annen hovedenhet,
  en linje som ikke har Navs format, og en rapport der linjene ikke
  summerer til beløpet Nav oppgir. Grunnen siterer aldri en linje, som
  bærer fødselsnummer. Portalen viser den med rødt, og en person
  bokfører den for hånd.

**Krav mot utbetaling per ansatt.** 1576 er én sum for selskapet, så en
rest der sier ikke hvem den gjelder. `regnmed-db::nav_settlement::by_employee`
setter derfor kravene opp mot sykepengelinjene i de bokførte rapportene,
koblet på fødselsnummeret i forespørselen og i Navs fil. Summen av krav
minus utbetalt er alltid det kravene og rapportene har latt stå på 1576.
To rader kan mangle navn: en utbetaling for noen som ikke er registrert som
ansatt, og det som ble gjort opp samlet etter et bytte til
utbetalingsgrunnlag («ikke fordelt»). Portalen viser også saldoen på 1576
og sier fra når den er en annen, for eksempel fordi noen har ført en
differanse bort for hånd. Tallene ligger i `refusjon.per_ansatt` og
`refusjon.saldo_ore` på `GET /companies/{id}/payroll/sick-pay`, bak
`LONN_SYKEPENGER_LES`; fødselsnummeret forlater aldri serveren.

**Vannmerket er Navs id.** Neste henting spør etter id over den høyeste
som er lagret, og rapportene behandles i stigende rekkefølge. Hver
rapport blir lagret, bokført eller ikke, så én rapport som ikke kan
bokføres, holder aldri de neste tilbake. Bare et kall eller en databasefeil
stopper kjøringen, før rapporten lagres, og da hentes den på nytt neste
gang. Samme rapport kan ikke lagres to ganger (unik
`(company_id, nav_id)`).

Testen `a_forespoersel_is_fetched_answered_and_corrected` ser at
hentingen ikke kaller Nav før den er satt opp. Så henter den, mot en
etterligning av Navs API, en rapport utbetalt før start (lagret, ikke
bokført) og en med sykepenger og feriepenger, og ser 1920, 1576 og 5800 i
hovedboken, datoen, at vedlegget ikke navngir noen, at Navs fil lastes ned
byte for byte med rettigheten og ikke av en revisor, og at neste henting
bare spør etter nyere id-er. Den ser en rapport som ikke summerer, bli
lagret som `refused` uten navn eller fødselsnummer i grunnen, og en
rapport etter bytte til utbetalingsgrunnlag gjøre opp det som stod åpent
på 1576. Til slutt betaler Nav for en person uten krav, og testen ser at
oppstillingen per ansatt skiller de tre radene og summerer til saldoen.

I Navs testmiljø finnes en rapport bare når Nav har laget den for
organisasjonen.
