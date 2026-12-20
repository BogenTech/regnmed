# The government rail: Maskinporten and Skatteetaten's APIs

Everything regnmed sends to Norwegian authorities rides on
**Maskinporten** (Digdir's machine-to-machine OAuth2 server). The client
lives in `crates/regnmed-gov` and is shared by every government
integration — mva-melding first, later skattemelding and årsregnskap.

## Maskinporten (crates/regnmed-gov/src/maskinporten.rs)

Flow (RFC 7523): sign a short-lived JWT grant with the key registered on
our Maskinporten client → POST to the token endpoint → receive an access
token carrying the requested scopes → cache until shortly before expiry.
Grant constraints honored: `exp − iat ≤ 120 s`, unique `jti`, `aud` =
the Maskinporten issuer.

Configuration (environment):

| Variable | Example |
| --- | --- |
| `MASKINPORTEN_TOKEN_ENDPOINT` | `https://test.maskinporten.no/token` |
| `MASKINPORTEN_AUDIENCE` | `https://test.maskinporten.no/` |
| `MASKINPORTEN_CLIENT_ID` | client UUID from Samarbeidsportalen |
| `MASKINPORTEN_KEY_FILE` | path to the RS256 private key (PEM) |
| `MASKINPORTEN_KID` | key id, if several keys are registered |
| `MASKINPORTEN_SCOPES` | `skatteetaten:mvameldingvalidering` |

Production uses `https://maskinporten.no`. **No secrets in the repo,
ever** — keys live outside git and outside container images. That rule
is absolute, in test as well as production — there is no encrypted-secrets
carve-out. Where the keys actually live is recorded in docs/secrets.md.

### Operational setup (one-time, per environment)

**Status: TILDELT 2026-08-10** — svar på sak SSV-5760: BogenTech AS
(935115086) har fått følgende tilganger i **test**: Innrapportering
A-melding (DM-1), Innrapportering aksjonærregisteroppgave (DM-8), MVA
Melding Validering (DM-39), Skattekort til arbeidsgiver (DM-41).
Bestillingen ble sendt 2026-08-06 på brukerstøttedesken
(eksternjira.sits.no, kategori Innrapportering), tjenesteområder
A-meldingen, Aksjonærregisteret, MVA-melding og Skattekort til
arbeidsgiver, akseptert bruksvilkår. Skjemaet spør aldri om klient-id —
tilgangen gis organisasjonen, og scopene legges på klienten i
Samarbeidsportalen etterpå. Historikken bak: den
opprinnelige bestillingen 2026-07-24 gikk via skriv-til-oss, som
2026-08-06 svarte at kanalen ikke behandler slike saker; omveien
kostet lite, siden juli-bestillingen ba om
`skatteetaten:mvameldinginnsending` som ikke finnes (innsending går
via Altinn 3, se tabellen under).

Veien inn, for neste gang (dette var det som stanset bestillingen):
**det finnes ikke noe registreringsskjema** — daglig leder/styreleder
har automatisk tilgang til brukeradministrasjonsverktøyet
(<https://skatt.skatteetaten.no/web/sakservice-web/>), oppretter
brukerkontoene der (gjort 2026-08-06, andre@bogentech.no), og første
pålogging på desken går via «Har du glemt passordet ditt?». Skal
andre enn daglig leder administrere: deleger Altinn-tjenesten
«Brukeradministrasjon – brukerstøtte for bruk av Skatteetatens
opplysninger» først.

Gjenstår:

1. ~~Legg de fire tildelte scopene på testklienten~~ **GJORT
   2026-08-10** (alle fire GRANTED, se under). Legg de fire tildelte scopene på testklienten i Samarbeidsportalen
   (tildelingen gjelder organisasjonen; klienten må fortsatt bære
   scopene), registrer denne maskinens nye nøkkel (se nøkkelnotatet
   under), og kjør valideringsrundturen (steg 4 under) — empirisk
   sjekk: `scripts/maskinporten-scope-test.py <scope>` skal svare
   GRANTED for alle fire.
2. `skatteetaten:frister` og `skatteetaten:trekkpaalegg` er **BESTILT
   2026-11-26, sak SSV-6690** (test). De står ikke i
   Innrapportering-skjemaet, men under desken sin kategori **Hente data
   → Søknad om tilgang**, som har avkrysning for Frister, Krav og
   betalinger og Trekkpålegg (utleggstrekk), test/produksjon og aksept
   av tjenestebeskrivelsen. Trekkpålegg-dokumentasjonen ber om e-post
   til fremtidensinnkreving@skatteetaten.no, men skjemaet er den
   sporbare veien og gir en sak som SSV-5760.
   `skatteetaten:mvaregisteravgiftssubjekt` får vi **ikke**: API-siden
   sier «Tjenesten er ikke tilrettelagt for systembrukerløsningen og
   visning i sluttbrukersystem», og tilgang krever et lovregulert
   behandlingsgrunnlag. Mva-registreringen forblir et manuelt flagg i
   firmaopplysningene (docs/faktura.md).
   `Krav og betalinger` (`skatteetaten:kravogbetalinger`, rettighetspakken
   «regnskapssystem» med systembruker) ble ikke krysset av i skjemaet,
   men er **bedt om som kommentar på SSV-6690 2026-11-27**, ikke som ny
   sak: likviditetsoversikten (#36) kan vise kundens egne krav og
   innbetalinger. Tjenesten er i pilot; kommentaren spør om vi heller
   skal gå via fremtidensinnkreving@skatteetaten.no. Vilkår fra
   API-dokumentasjonen (lest 2026-11-27): leverandøren må være integrert
   mot minst ett innrapporterings-API, og kunden må ha rapportert gjennom
   oss minst én gang. Tilgangspakkene er `ansvarlig-revisor`,
   `krav-og-utlegg`, `regnskapsforer-med-signeringsrettighet`,
   `-uten-signeringsrettighet` og `revisormedarbeider`: regnskapsfører-
   ruten virker med pakkene systemet alt har, mens egen-virksomhet-ruten
   trenger en ressurs-id i systemets `rights` som dokumentasjonen ikke
   oppgir — spør om den når scopet tildeles.
3. **Innrapportering, sak SSV-6691** (test) — bestilt 2026-11-27,
   **besvart 2026-11-30, betalinger-scopet rettet 2026-12-01:** `skatteetaten:innleveringkontroll` (#183),
   `skatteetaten:formueinntekt/skattemelding` (#11),
   `skatteetaten:skattdialogdokument` og
   `skatteetaten:innrapporteringbetalingerselvstendignaeringsdrivende`
   (RF-1321), pluss en kontrollsak på en syntetisk Tenor-organisasjon.
   `skattdialogdokument` har ingen egen tjeneste i skjemaet og ble bedt
   om i beskrivelsen — sjekk at tildelingen faktisk tar den med.
   Tjenesteområdene i skjemaet er Kontrollopplysninger, Skattemeldingen
   og Tredjepartsopplysninger. Kontrollopplysninger og RF-1321 burde
   vært med i SSV-5760: juli-kartleggingen leste bare `docs/api/` i Skatteetatens
   dokumentasjon, og kontrollopplysninger står under
   `docs/anvendelsesomraader/`. Skattemelding-scopet var derimot
   bevisst utsatt til innsendingsveien fantes (se under). RF-1321 ble feilplassert som
   bank/forsikring — plikten gjelder **alle næringsdrivende som kjøper
   tjenester fra selvstendig næringsdrivende uten fast forretningssted**
   (skatteetaten.no, lest 2026-11-27). **Regelen: én sak per KATEGORI
   (Innrapportering, Hente data, Deling), ikke per tilgang** — hvert
   skjema har sin egen tjenesteliste, og én sak kan ta mange
   tjenesteområder. Kartlegg alle 114 sidene (begge mappene) før neste
   bestilling.
   **Svar 2026-11-30:** saken behandlet nøyaktig de tre avkryssede
   tjenestene — DM-51 (kontrollopplysninger), DM-30 (skattemelding) og
   DM-14 (betalinger til næringsdrivende). Det som bare sto i
   fritekstfeltet (`skattdialogdokument`, kontrollsaken, spørsmålene)
   ble ikke behandlet. DM-30 ga også
   `skatteetaten:formueinntekt/skattemelding/eiendom`. Status samme dag,
   sjekket i Samarbeidsportalen og med `scripts/maskinporten-scope-test.py`:
   `innleveringkontroll` lagt på Maskinporten-klienten og **tildelt**;
   `formueinntekt/skattemelding` og `…/eiendom` lagt på ID-porten-klienten
   (kan bare bevises med en ekte innlogging), og `formueinntekt/skattemelding`
   senere samme dag også på Maskinporten-klienten (`regnmed-test`), der et
   token ble utstedt; betalinger-scopet oppgitt som
   tildelt og lagt på Maskinporten-klienten, men **avvist som ikke tildelt** («Tilgang
   mangler» i portalen) — meldt som kommentar på SSV-6691 2026-11-30.
   Fagsupport svarte 2026-12-01 at rettigheten ikke hadde gått gjennom
   og nå er på plass; samme dag ga skriptet **tildelt**, både uten og med
   systembruker for Tenor-selskapet 311777378.
   **Regelen: sjekk Samarbeidsportalen før ny bestilling** — klient →
   Scopes → Legg til, filtrert på «Tildelt meg». En tilgangspakke kan dekke
   mer enn navnet sier (DM-30 → `eiendom`), og «Delegerte» beviser ingenting.
4. ~~Altinn 3-tilgangen for mva-melding-INNSENDING~~ **BESVART
   2026-08-11**: `altinn:instances.read`/`write` bestilles i Digdirs
   registreringsskjema for sluttbrukersystem, ikke hos Skatteetaten.
   Den opprinnelige noten sto slik, og var riktig om skjemaet vi da
   så på:
   (`altinn:instances.read`/`write` mot mva-melding-appen) hadde ikke
   noe felt i skjemaet — still spørsmålet som oppfølging på SSV-5760
   når saken får en behandler.
5. Produksjon bestilles i samme skjema når testintegrasjonen er
   verifisert.

The **test client exists** with an RS256 keypair registered on it; its
id and the rest of the `MASKINPORTEN_*` configuration live outside git
in `~/.config/regnmed/maskinporten-test.env` (docs/secrets.md).
**Nøkkelnotat 2026-08-10:** denne utviklingsmaskinen hadde ingen
`~/.config/regnmed/`, så en ny nøkkel ble generert etter
per-maskin-oppskriften (`scripts/maskinporten-key.sh`) og registrert
på klienten samme dag (kid = RFC 7638-thumbprinten — portalen beholdt
JWK-ens egen kid denne gangen, utløper 10.08.2027). Den gamle nøkkelen
(kid `6e9b86f2-…`, utløper 24.07.2027) er fortsatt I BRUK på den andre
MacBook-en — to maskiner, to nøkler, akkurat slik docs/secrets.md
foreskriver.

The aksjonærregisteroppgave scope rides in SSV-5760 — and additionally
needs an Altinn systembruker, see below.

1. Get access to Digdir's **Samarbeidsportalen** (requires the
   organization's Altinn roles).
2. Create a Maskinporten client in the test environment; register a
   public key (or virksomhetssertifikat) on it.
3. Request the Skatteetaten scopes. **Verified against Skatteetatens
   own API-dokumentasjon 2026-07-27** — the earlier note here was partly
   wrong, so check the API's own page before ordering:

   | Trenger | Scope |
   | --- | --- |
   | Mva-melding, validering | `skatteetaten:mvameldingvalidering` |
   | Mva-melding, **innsending** | ingen `skatteetaten:`-scope — går via Altinn3 med `altinn:instances.read` / `altinn:instances.write` |
   | A-melding (#46) | `skatteetaten:innrapporteringamelding` |
   | Skattekort (#46) | `skatteetaten:skattekorttilarbeidsgiver` |
   | Aksjonærregisteroppgaven (#43) | `skatteetaten:innrapporteringaksjonaerregisteroppgave` |

   Merk at `skatteetaten:mvamelding` er et ANNET API — det *leverer
   fastsatte* mva-meldinger (leser inn), ikke innsending. Navnelikheten
   er en felle.

   **Alle Skatteetaten-scopene bestilles ett sted.** Verifisert
   2026-07-28: hver SBS-side («mva-melding», «a-meldingen»,
   «aksjonarregisteroppgaven») lenker under «trenger du hjelp» til den
   SAMME brukerstøttetjenesten, med samme setning — *«Send oss en
   henvendelse her hvis du har spørsmål knyttet til en tjeneste, skal
   bestille tilgang til en ny tjeneste eller vil melde inn
   endringsønsker»*:

   <https://eksternjira.sits.no/plugins/servlet/desk/site/global>

   Én henvendelse kan altså be om alle scopene samtidig. En tidligere
   utgave av dette dokumentet listet én rad per scope med lenke til
   API-ets egen side; det var å notere hvilken side man går *fra*, ikke
   hvor den fører — og fikk bestillingen til å se ut som fire søknader.

   Tjenesten krever egen brukerkonto (ikke ID-porten): virksomheten må
   først opprette en brukeradministrator som lager kontoene. Førstegangs
   pålogging går via «Har du glemt passordet ditt?».

   Oppgi alltid **organisasjonsnummer**, **miljø** (test/prod) og
   **klient-id**, og bestill test og produksjon hver for seg.

### Hele scope-behovet, ikke bare det neste

Kartlagt 2026-07-27 ved å gå gjennom Skatteetatens API-dokumentasjon i
sin helhet (99 API-sider), fordi å bestille ett scope om gangen er den
dyreste måten å gjøre dette på: hver tildeling har ukers ledetid.

**Bestilles nå — dekker kode som finnes eller er neste steg:**

| Scope | Til | Status |
| --- | --- | --- |
| `skatteetaten:mvameldingvalidering` | mva-melding, validering (#8) | koden finnes |
| `skatteetaten:innrapporteringamelding` | a-melding **og** avstemmingsrapporten (#46) | koden mangler |
| `skatteetaten:skattekorttilarbeidsgiver` | skattekort → forskuddstrekk (#46) | koden finnes (`regnmed-gov::tax_card`, docs/lonn.md); prøvd mot testmiljøet 2026-11-12 |
| `skatteetaten:innrapporteringaksjonaerregisteroppgave` | RF-1086 (#43) | rendringen finnes |
| `skatteetaten:frister` | offisielle frister | vi *beregner* mva-frister selv (`Terminordning`); en autoritativ kilde er en kryssjekk, ikke en erstatning. Gitt i test og produksjon 2026-12-02, SSV-6690 |
| `skatteetaten:trekkpaalegg` | trekkpålegg i lønnskjøringen (#334, docs/trekkpalegg.md) | koden finnes (`regnmed-gov::garnishment`); gitt i test 2026-12-07, SSV-6690, lagt på Maskinporten-testklienten 2026-12-10; bevist i testmiljøet 2026-12-10 (docs/trekkpalegg.md §5); gitt i produksjon 2026-12-11 etter testoppsummeringen |
| `skatteetaten:kravogbetalinger` | kundens egne krav og innbetalinger i likviditetsoversikten (#36) | gitt i test 2026-12-02, SSV-6690, lagt på Maskinporten-testklienten 2026-12-10; tjenesten er i pilot |
| `skatteetaten:innleveringkontroll` | SAF-T levert ved kontroll (#183) | eksporten finnes; krav og flyt i docs/saft/README.md. **Tildelt i test 2026-11-30** (DM-51, SSV-6691), på Maskinporten-klienten, token utstedt; levering bygget 2026-12-16 og prøvd mot en etterligning (docs/saft/README.md). Kontrollsak i test bedt om i SSV-6958 (2026-12-16) |
| `skatteetaten:formueinntekt/skattemelding` | skattemelding m/ næringsspesifikasjon (#11) | næringsspesifikasjon og valideringsklient bygget, innsending ikke (docs/skattemelding.md); krever ID-porten, samme godkjenningsflyt som mva-meldingen. Tildelt i test 2026-11-30 (DM-30, SSV-6691, sammen med `…/skattemelding/eiendom`); begge lagt på ID-porten-test-klienten samme dag, ikke prøvd med innlogging ennå. `…/skattemelding` også lagt på Maskinporten-test-klienten 2026-11-30, token utstedt (dekker `skattdialogdokument` i overgangen, raden under) |
| `skatteetaten:skattdialogdokument` | dokumentene i Skatteetatens dialoger (skattekort, skatteoppgjør, forskuddsskatt) | skattemelding-scopet dekker det bare i en overgangsperiode. Bedt om i beskrivelsen av SSV-6691 (ingen egen tjeneste i skjemaet), **ikke tildelt**. Ikke etterspurt på nytt: i overgangen dekker skattemelding-scopet det, men bare på Maskinporten-klienten. Det ble lagt dit 2026-11-30 og et token ble utstedt; at det faktisk gir dokumentene, er ikke prøvd (ingen kode henter dem ennå) |
| `skatteetaten:innrapporteringbetalingerselvstendignaeringsdrivende` | betalinger til selvstendig næringsdrivende (tidligere RF-1321), frist 15. februar | rendring, skjemavalidering, nedlasting og innsending bygget (docs/selvstendig.md, #363); **første levering, en korrigering med 0 kr og en mottaker med D-nummer godkjent i test 2026-12-01** (311777378, BENA27103, BENA27106 og BENA27111), **og en leveranse med ukjent organisasjonsnummer avvist samme dag** (BENA27118). Tildelt i test (DM-14, SSV-6691): avvist som «ikke tildelt» 2026-11-30, rettet av Skatteetaten 2026-12-01, og token utstedt samme dag, også som systembruker for 311777378; Altinn-ressursen ligger i systemets `rights`, og i forespørselen portalen sender kundene (2026-11-30); kunder som godkjente før det, mangler den |

De fire nederste radene ble bestilt før koden fantes (svaret står i
punkt 3 under «Gjenstår»), og det var et bevisst unntak fra overskriften: én sak per kategori og ukers ledetid
gjør det dyrere å bestille hver for seg (punkt 3 under «Gjenstår»).
Tre av dem er innrapportering — vi sender, vi henter ingenting.
`skattdialogdokument` henter bare dokumenter i dialogene til kunden
som har gitt oss systembruker, altså kundens egne opplysninger, ikke
andres; dataminimeringsregelen under gjelder opplysninger om andre.
Det har heller **ingen egen Altinn-ressurs**: tilgangen sjekkes mot
ressursen dialogen tilhører (API-dokumentasjonen, lest 2026-11-27).
Skattemelding og skattekort ligger alt i systemets `rights`, så bare
de dokumentene kan hentes i dag — skatteoppgjør og forskuddsskatt fra
raden over krever sine egne ressurser først. De andre dialogtypene — blant annet
`ske-skatteoppgjoer-upersonlig`, `ske-forskuddsskatt-upersonlig` og
`ske-trekkontroll-forskuddstrekk` — legges bevisst ikke til før noe i
regnmed leser dem; det er en `update` og en endringsforespørsel, ikke
en ny bestilling.

`skatteetaten:mvaregisteravgiftssubjekt` sto her til 2026-11-26, men
tilbys ikke sluttbrukersystemer (punkt 2 under «Gjenstår»).

**Vent til saken er planlagt** — ikke bestill tilgang til opplysninger
uten et sted å bruke dem; det er både dataminimering og noe
Skatteetaten spør om:

| Scope | Til |
| --- | --- |
| `skatteetaten:skattemeldingupersonlig`, `skatteetaten:naeringsspesifikasjon` | skattemelding m/ næringsspesifikasjon (#11, «later») |

⚠️ **Men innsending av skattemelding går ikke på denne skinnen i det
hele tatt.** Skatteetaten skriver selv, om overgangen til Altinn 3:
*«Validering og innsending må fortsatt gjøres med ID-porten»*. For
inntektsår 2025 gir Maskinporten bare **lesetilgang** — hente gjeldende
skattemelding og PDF av den fastsatte. Å bestille scopene over gir
altså ikke en innsendingsvei; den krever en innlogget person.
Konsekvensene for #11 står i docs/skattemelding.md. Siden
mva-meldingen nå sendes inn etter at en person godkjenner med
ID-porten (#8, docs/mva.md), finnes veien, og
`skatteetaten:formueinntekt/skattemelding` ble derfor bestilt
2026-11-27 (SSV-6691, tabellen over).

**Ikke aktuelt for regnmed:** primærnæringsscopene (med mindre et
kundesegment krever det), oppdragsregisteret (bygg/anlegg),
innkrevings- og utleggsscopene (inkasso overlates bevillingshavere,
docs/purring.md), og tredjepartsrapporteringen for bank/forsikring —
men **ikke** betalinger til selvstendig næringsdrivende (RF-1321), som
gjelder alle næringsdrivende oppdragsgivere (tabellen over).
Oppdrag utenlandske oppdragstakere gjelder bare bygge- og
monteringsplasser og er ikke bestilt.

### Nav: inntektsmelding

Navs scope er åpne for alle (`accessibleForAll`) og hukes av på klienten
i Samarbeidsportalen uten søknad. Tilgangen ligger i Altinn-ressursen på
systembrukeren. Sykepenge-API-et godtar bare tokens med nøyaktig sitt
eget scope, så det får sin egen token-leverandør (docs/inntektsmelding.md).
Klienten (`regnmed-gov::sick_pay`), med modellene validert mot Navs
publiserte OpenAPI (docs/inntektsmelding/), er koblet til skinnen
(docs/inntektsmelding.md §6) og prøvd mot Navs testmiljø.

| Scope | Altinn-ressurs | Til | Status |
| --- | --- | --- | --- |
| `nav:helseytelser/sykepenger` | `nav_sykepenger_inntektsmelding` | inntektsmelding for sykepenger (#184) | på testklienten og godkjent for testselskapet 2026-12-16; ekte forespørsel besvart og `GODKJENT` 2026-12-16; klient-systembruker prøvd 2026-12-18 |
| `nav:utbetaling/oppgjorsrapporter` | `nav_utbetaling_oppgjorsrapport-refusjon-arbeidsgiver` | oppgjørsrapport for refusjoner, tidligere K27 (#490, docs/inntektsmelding.md §8.4) | bygget mot Navs OpenAPI 1.2.1; scopet og ressursen er ennå ikke lagt til i test |
| `nav:inntektsmelding/foreldrepenger` | `nav_foreldrepenger_inntektsmelding` | foreldre- og svangerskapspenger | ikke åpent for leverandører (Navs FAQ, juli 2025) |
| `nav:inntektsmelding/sif` | `nav_sykdom-i-familien_inntektsmelding` | omsorgs-, pleie- og opplæringspenger | ikke åpent for leverandører (Navs FAQ, juli 2025) |

### Det som IKKE er Skatteetaten-scope

Den fellen som kostet en runde: to av behovene løses ikke med et
`skatteetaten:`-scope i det hele tatt, og må søkes hos Digdir/Altinn
**parallelt**, ikke etterpå.

| Behov | Krever |
| --- | --- |
| Mva-melding, **innsending** | Altinn3-instansflyten med `altinn:instances.read` / `altinn:instances.write` |
| Aksjonærregisteroppgaven | **Altinn systembruker** med tilgangspakke, i tillegg til scopet |

`altinn:instances.read` / `altinn:instances.write` er synlige i
Samarbeidsportalens scope-velger og kan hukes av — men det gir ingen
tilgang, akkurat som for Skatteetaten-scopene (verifisert 2026-07-28:
klienten fikk dem lagt til, og portalen svarte «Det er lagt til scopes
på klienten som virksomheten din ikke har tilgang til»).

**LØST 2026-08-11.** Skatteetaten bekreftet på SSV-5760 at innsending
krever nettopp `altinn:instances.write` / `.read`, og bestillingsveien
er Digdirs **registreringsskjema for sluttbrukersystem** (steg 1.1 i
deres onboarding) — funksjonsområdet «Innsending av skjema/data» ER
`altinn:instances.write`. Altså samme skjema som systembruker-scopene,
ikke en egen kanal. Avsnittet under sto som åpent spørsmål til da:

Altinns egen dokumentasjon beskriver bare hvordan **tjenesteeiere** får
disse scopene delegert, ikke hvordan et sluttbrukersystem får dem. Vi
hadde altså **ingen verifisert bestillingsvei** for dem — ikke skriv
en inn her før den er prøvd. Det praktiske første forsøket er å spørre i
samme henvendelse til Skatteetatens brukerstøtte: innsendingsflyten er
deres, så de vet hvilken delegering den krever.

4. ~~Point the env variables above at the test environment and run
   `regnmed mva-melding … --validate`.~~ Valideringen vil ha et
   ID-porten-token (se under), så flagget er fjernet fra CLI-en.
   Validering og innsending skjer i portalen («Godkjenn og send»,
   docs/mva.md).

For a regnskapsfører acting on behalf of clients, the client company
**delegates** the scope to the accounting firm in Altinn (Altinn
Autorisasjon). This maps 1:1 onto regnmed's engagement model — the same
firm→client relationship, expressed in the government's registry.

## A-melding API (crates/regnmed-gov/src/amelding.rs)

`AmeldingClient` sender en a-melding og henter tilbakemeldingen, begge
med kundens **systembrukertoken**
(`TokenProvider::token_for_systemuser`, scopene i `amelding::SCOPES`:
`skatteetaten:innrapporteringamelding digdir:dialogporten`). Kroppen er
`regnmed_core::amelding::render_json` (docs/lonn.md).

- `submit` → `POST {AMELDING_URL}/v1/innsending/{periode}/{opplysningspliktig}`
  med `idempotencyKey`; svaret er en kvittering (`dialogId`,
  `forsendelseId`, `meldingsId`), ikke en dom. Feil fra Skatteetaten
  (`kode`, `melding`, `spesifisering`) sendes videre ordrett.
- `feedback` → dialogen i Dialogporten (`DIALOGPORTEN_URL`), den
  `Information`-transmissionen som er relatert til innsendingen, og
  dens `Api`-URL. `None` til den finnes.
- `from_env` peker på TESTMILJØET når variablene mangler — produksjon
  velges uttrykkelig, aldri ved et uhell.

**Prøvd mot ekte testmiljø 2026-11-11**:
`crates/regnmed-gov/tests/amelding_live.rs` rendrer en melding med
regnmeds egen kode, sender den med klienten og venter på dommen —
`mottatt`, `avvik: []`, etter 24 s. Testen hopper over seg selv uten
`AMELDING_LIVE=1` og kjører aldri i CI; hver kjøring er en ekte
innsending i test (og legges til periodens summer — se docs/lonn.md om
hvorfor en ny melding for samme måned ADDERER).

Koblingen til lagrede lønnskjøringer — innsendingssporet med
idempotensnøkkel, meldingsId og erstatningsmelding, API-endepunktene og
portalknappene — står i docs/lonn.md («Innsendingssporet»), og
tilbakemeldingen som Altinn-hendelse (`regnmed-gov::altinn_events`,
webhook `/webhooks/altinn`) i «Tilbakemelding som hendelse». Merk:
Events-API-et krever et VEKSLET Altinn-token, ikke Maskinporten-tokenet.

## Mva-melding APIs (crates/regnmed-gov/src/vat_return.rs)

- **Validering** (bygget): meldingen postes til Skatteetatens
  valideringstjeneste (test:
  `https://idporten-api-test.sits.no/api/mva/grensesnittstoette/mva-melding/valider`,
  overstyres med `MVA_VALIDATION_URL`) med personens ID-porten-token.
  `valideringsresultat` lagres ordrett — det er dokumentasjon av en
  kontroll — og avvik stopper innsendingen.
- **Innsending** (bygget, #311/#312): Altinn 3-instansflyten (opprett
  instans → last opp konvolutt og melding → bekreft → hent
  tilbakemelding), kjørt av arbeideren etter at en person har godkjent
  meldingen med ID-porten. Hele flyten står i docs/mva.md.

## Aksjonærregisteroppgaven (crates/regnmed-core::shareholder_return)

RF-1086 rides the same rail, and is the most urgent of them:
**from June 2026 an end-user system is the only way to file** — Altinn.no
and paper are gone (docs/aksjonaer.md).

- **Rendering** (implemented): hovedskjema + one underskjema per
  shareholder, validated against Skatteetatens official XSDs (vendored
  in `docs/aksjonaer/`) in unit tests, the integration test and CI.
- **Submission** (implemented, #182): `regnmed-gov::shareholder_return`
  — POST hovedskjema → POST underskjema (×N) → POST bekreft, each call
  with its own stored `idempotencyKey`, all under the company's
  systembruker token. First live filing accepted by the test environment
  2026-11-11 (Tenor company 311032240) and **approved** — the answer is
  an `Acceptance` transmission in the receipt's Dialogporten dialog, so
  the rail's token also carries `digdir:dialogporten`. The record, the
  retry rules and the verified transaction codes are in
  docs/aksjonaer.md. The API turns the rail on whenever
  MASKINPORTEN_* is set, against the TEST base URL unless
  `AKSJONAERREGISTER_URL` points elsewhere.

## Er scopet faktisk tilgjengelig? Spør Maskinporten

Samarbeidsportalen viser en **katalog** over alle registrerte scope —
ikke en liste over hva virksomheten har fått tildelt. At et scope er
synlig betyr altså ikke at det kan brukes. (Katalogen inneholder blant
annet Skatteetatens egne skrape-scope som `skatteetaten:frodetest657`
«frode tester create» og `skatteetaten:kjetiltest` «kun for test» —
ingen har delegert dem til noen.)

`scripts/maskinporten-scope-test.py <scope>` gjør spørsmålet empirisk,
og skiller de tre tilstandene som ellers blandes sammen:

| Svar | Betyr |
| --- | --- |
| `GRANTED` | virker |
| `IKKE TILDELT` | «Consumer has not been granted access» — Skatteetaten har ikke gitt virksomheten tilgang. **Må bestilles.** |
| `IKKE PÅ KLIENTEN` | «invalid scopes for client» — scopet er ukjent for klienten |
| `OPPSETTFEIL` | `invalid_grant`: nøkkel, kid eller klient-id |
| `INGEN SYSTEMBRUKER` | MP-303, bare med `--systemuser <orgnr>`: grantet er gyldig, men kunden har ikke godkjent noen systembruker for systemet vårt i Altinn |

**Å huke av et scope i Samarbeidsportalen gir ingen tilgang.** Det er
den viktigste lærdommen her, og den er testet: da a-melding-scopet ble
lagt til på klienten, endret svaret seg fra «invalid scopes for client»
til «Consumer has not been granted access» — altså fra én blokkering til
en annen. Katalogen viser hva som *finnes*, tildelingen avgjør hva som
kan *brukes*, og bare Skatteetaten kan gjøre det siste.

**Status 2026-07-27:** klient og nøkkel autentiserer (kid `6e9b86f2-…`,
satt i `~/.config/regnmed/maskinporten-test.env`) — hele JWT-grant-kjeden
virker. `skatteetaten:innrapporteringamelding` og
`skatteetaten:skattekorttilarbeidsgiver` svarer **IKKE TILDELT**, altså
ligger bestillingen hos Skatteetaten. Bestill med de verifiserte
navnene i tabellen over, ikke fra hukommelsen.

**Status 2026-08-10:** tildelingen fra Skatteetaten er bekreftet på
SSV-5760 (DM-1, DM-8, DM-39, DM-41 — se øverst), og **empirisk
verifisert samme dag**: alle fire scopene svarer **GRANTED** med den
nye maskinnøkkelen. Hele kjeden nøkkel → grant-JWT → token virker.

### Valideringsrundturen: mva-melding vil ha ID-PORTEN, ikke Maskinporten

Dette er dagens viktigste funn (2026-08-10), og det flytter #8.
Meldings-XML-en bygges fint fra demo-boken, men rundturen fullfører
ikke — av to grunner som ble blandet sammen i første diagnose:

**1. Vi leste feil dokumentasjonssted, og URL-en var utdatert.**
`idporten-api-sbstest.sits.no` — verten på mva-meldingens eget
dokumentasjonsnettsted — fullfører TLS-håndtrykket (gyldig
Sectigo-sertifikat) og RESETTER så ALLE forespørsler: hver sti, også
`/` og port 80, med og uten token, TLS 1.2 og 1.3, fra tre uavhengige
nett (hjemme bak Check Point-VPN, homelab, amerikansk sky). Verten er
åpenbart avviklet. Den riktige er `idporten-api-**test**.sits.no`
(uten `sbs`), som svarer 401 som seg hør og bør, og den står i
**api-dokumentasjon-katalogen** — `Skatteetaten/api-dokumentasjon`,
`docs/api/*.md`. **Den katalogen er fasiten**, ikke de eldre
per-tjeneste-nettstedene: den har ett oppslag per API med scope,
token-type, testvert og lenke til OpenAPI-spesifikasjonen på
SwaggerHub. Vi brukte flere timer på et feilsøk som ett oppslag der
ville avsluttet.

**2. Og da svarer API-et hva som faktisk er galt:**

```json
{"feilkode":"IDPORTEN_TOKEN_FEIL_FORMAT","feilmelding":"Ingen tilgang",
 "tekniskeDetaljer":"403 - Forbidden"}
```

Valideringstjenesten vil ha et **ID-porten-token**, ikke vårt
Maskinporten-token. Skatteetatens egen dokumentasjon sier det samme,
lest på nytt etterpå: scopene for validering og innsending listes
sammen med **`openid`** — som bare en brukerpålogging bærer — og om
Maskinporten står det gjennomgående *«det kommer senere»*. Maskinporten
er dokumentert for **innsynstjenestene** (`mp-test.sits.no`,
`.../innsyn/...`), altså det som LESER fastsatte meldinger.

**Konsekvens: #8s gjenstående halvdel er nedstrøms #26**
(ID-porten-føderering via regnid) — nøyaktig samme funn som
docs/skattemelding.md alt hadde gjort for #11, men ROADMAP-en fanget
det ikke for mva-meldingen. Selve klienten er ikke bortkastet: formen
på kallet er riktig, det er token-KILDEN som må byttes.

### Hva hver av de fire tildelingene faktisk krever

Prøvd med ekte token mot testmiljøet 2026-08-10 — ikke lest, kjørt.
Svarene skiller seg fra hverandre på en måte som er verdt å merke seg:
**401 betyr at selve token-TYPEN ble avvist, 403 at den ble godtatt og
noe annet mangler.**

| Tildeling | Skinne | Svar i dag | Mangler |
| --- | --- | --- | --- |
| DM-39 mva-validering | **ID-porten** | 401 | brukerpålogging (#26) |
| DM-1 a-melding | Maskinporten | 403 `AMLD_1063` | systembruker |
| DM-41 skattekort | Maskinporten | 403 | systembruker |
| DM-8 aksjonærregister | Maskinporten | (dok.) | systembruker |

A-meldingen sier det rett ut, og er derfor kilden til hele
konklusjonen: *«Tokenet mangler informasjon om systembruker i
`authorization_details`»*.

### Skatteetatens svar (SSV-5760, 2026-08-11): det er loven, ikke etterslep

Vi spurte, og svaret er entydig — og viktigere enn selve blokkeringen:

> «Støtte for Maskinporten er IKKE på veikartet pga lovregulering.
> MVA-loven krever å vite hvem (fnr) som har sendt inn melding (noe
> maskinporten ikke støtter — maskinporten oppgir kun orgnr)»

**Dette er altså ikke et hull som tettes senere.** Den eldre
dokumentasjonen sa «vi ser på Maskinporten, det kommer» — det er
foreldet, og premisset er nå navngitt: mva-meldingen må kunne
tilskrives et **menneske**, og Maskinporten bærer per konstruksjon bare
et organisasjonsnummer. Ingen tidsplan kan endre det; det ville krevd
en lovendring.

Skatteetaten bekreftet samtidig de tre andre punktene: at vi leste
utgått GitHub-dokumentasjon (fasiten er
`skatteetaten.github.io/api-dokumentasjon`), at valideringsverten er
`idporten-api-test.sits.no` — nøyaktig den vi selv fant og rettet til
2026-08-10 — og at innsending krever `altinn:instances.write`/`.read`.

**Konsekvensen er en ren linje gjennom hele regjeringsskinnen**, og den
er verdt å holde fast ved når nye API-er dukker opp:

| Familie | Tilskrives | Skinne | Kan automatiseres? |
| --- | --- | --- | --- |
| **Fastsetting** — mva-melding, skattemelding | et **menneske** (fnr) | ID-porten | **Nei.** En innlogget person, hver gang |
| **Innrapportering** — a-melding, skattekort, RF-1086 | en **virksomhet** (orgnr) | Maskinporten + systembruker | Ja |

Den linjen faller heldigvis sammen med hvordan regnmed alt er bygget:
utsendelse, betaling og attestering er allerede uttrykkelige
menneskehandlinger, aldri CronJobs. En mva-melding som sendes inn av
seg selv klokka 03:00 ville vært feil design uansett hva loven sa —
her sier loven det samme.

**#8 er derfor permanent nedstrøms #26**, ikke midlertidig. Det samme
gjelder #11 (docs/skattemelding.md). Valideringsklienten er ikke
bortkastet: formen på kallet er bekreftet riktig, og den venter bare på
en token-kilde vi skal bygge uansett.

**Bygget 2026-11-22: «Godkjenn og send»** (docs/mva.md). En person
godkjenner én mva-melding med ID-porten, og arbeideren validerer og sender
gjennom Altinn. Det er en egen godkjenning, ikke innlogging i regnmed, så
#8 trenger ikke lenger vente på føderering gjennom regnid (#26). Hver
godkjenning krever ny innlogging (`prompt=login`), og en regnmed-bruker er
bundet til én ID-porten-identitet per klient. Det som kan ha nådd Altinn
forblir `uavklart` til det er lest der eller en person har sjekket Altinn og
lukket det med notat. Flyten er **kjørt mot TT02** 2026-11-22 og
2026-11-23 med TestID: to testselskaper fikk kvittering uten avvik
(M-2026-3456 og M-2026-3463). Hva det beviste, og hva som ikke er
bekreftet ennå, står i docs/mva.md. Produksjon er ikke satt opp.

**Altså: ÉN ting låser opp tre av fire — Altinn systembruker.** Det er
Digdirs nyere mekanisme, den samme docs/aksjonaer.md alt hadde notert
for RF-1086, og den gjelder hele den reetablerte Altinn-generasjonen av
Skatteetatens API-er. Oppskriften står i api-dokumentasjonens
`docs/om/systembruker.md`: bestill Digdir-scopene
(`altinn:authentication/systemregister.write`,
`…/systemuser.request.read`, `…/systemuser.request.write`,
`digdir:dialogporten`) via Digdirs skjema, registrer systemet i
systemregisteret knyttet til vår klient-id, og oppgi tilgangspakkene
API-ene krever. Det er nå det høyest prioriterte neste steget på denne
skinnen — ikke fordi det haster mest, men fordi det låser opp mest.

**Bestilt 2026-11-11** (sporet i #180): Digdirs registreringsskjema
«Sluttbrukersystem i Altinn 3» sendt for **test**, med
funksjonsområdene Innsending av skjema/data, Overvåke/hente fra innboks,
Systembruker og Klientdelegering. Samme dag signerte BogenTech
**bruksvilkårene for sluttbrukersystemleverandører i Altinn** i
Samarbeidsportalen. Vilkårene kreves først før produksjon (§1.1), men
§1.2 legger et krav på oss før vi går dit: kunden er fullt ansvarlig
for det vi gjør i Altinn på deres vegne, så hver kunde må ha en avtale
med oss som viderefører vilkårene. De står i docs/kundevilkar.md,
gjennomgått internt og gjeldende fra 2026-12-19, og kunden
godtar dem i portalen.

**Token-siden er klar før tildelingen** (2026-11-11):
`TokenProvider::token_for_systemuser(orgnr)` i
`crates/regnmed-gov/src/maskinporten.rs` legger Digdirs RAR-utvidelse
i grantet — `authorization_details` med `type: urn:altinn:systemuser`
og kundens orgnr som `0192:<orgnr>` (docs.digdir.no, «Systembruker for
virksomheter») — og cacher ett token per kunde, adskilt fra vårt eget.
Formen er festet i enhetstest. Prøvd mot ekte test-Maskinporten samme
dag med `scripts/maskinporten-scope-test.py <scope> --systemuser
935115086`: svaret er **MP-303** `invalid_altinn_customer_configuration`
(«No access or invalid configuration of the requested system-user»),
mens samme scope uten systembruker svarer GRANTED. Grantet er altså
godtatt; det som mangler er systemet i systemregisteret og en godkjent
systembruker — nøyaktig det bestillingen over låser opp. `externalRef`
er bevisst utelatt (én systembruker per kunde per system).

Den fjerde, mva-valideringen, låses ikke opp av systembruker i det hele
tatt — den er fastsetting, og venter på #26 for godt (se over).

**Lærdommen, to hakk dypere enn den forrige i dette dokumentet:**
katalogen viser hva som *finnes*, tildelingen avgjør hva som kan
*utstedes*, **API-et avgjør hvilken token-TYPE det godtar** — og selv
riktig type kan mangle **systembruker**. At DM-39 ble tildelt og at
scope-testen svarer GRANTED beviser bare de to første leddene. Bare et
ekte kall beviser resten.

### Systembruker: hvilke tilgangspakker, og hvorfor det er to systemer

Kartlagt 2026-08-10 mot Altinns egen dokumentasjon og deres levende
tilgangspakke-API
(`platform.tt02.altinn.no/accessmanagement/api/v1/meta/info/accesspackages/export`).
Skatteetatens advarsel om å «ikke kombinere tilgangspakker på tvers av
fullmaktsområder» er et symptom; **den egentlige regelen er strengere og
står hos Altinn**.

**Regel 1 — klientpakker er OG, ikke ELLER.** Altinn skriver at
tilgangspakker for klientforhold *«fungerer kun for AND-tilfeller»*: har
systembrukeren flere pakker, må klienten ha **alle** for at den skal
virke i det hele tatt. Å bunte pakker gjør altså systemet mindre
brukbart, ikke mer. Derfor er regnskapsfører- og revisorpakker
utelukket fra samme system — et selskaps regnskapsfører og revisor er
to forskjellige foretak, så ingen klient vil noensinne ha begge.

**Regel 2 — systemregisteret godtar bare klientpakkene.** Feilkoden
`AUTH.VLD-00008` sier at pakker må være del av **REGN/REVI/
Forretningsfører**. `a-ordning`, `lonn`, `skattegrunnlag` og
`skatt-naering` — som API-ene ellers godtar — kan altså **ikke**
registreres som `accessPackages`. De hører til fullmaktsområdene
Personale og «Skatt, avgift, regnskap og toll», som en virksomhet
delegerer direkte.

Det er nettopp derfor regnmed trenger **to systemregistreringer**, én
per kundeform vi allerede har i produktet (#77s to ruter):

| Rute | Mekanisme | Registreres med |
| --- | --- | --- |
| «Egen virksomhet» — selskapet rapporterer selv | standard systembruker | `rights` med Skatteetatens ressurser |
| «Regnskapsfører» — byrået rapporterer for klientene | klient-systembruker | `accessPackages` fra REGN |

Ressursene til den første (fra API-dokumentasjonen, ikke gjettet):
`ske-innrapportering-amelding`, `ske-skattekort-til-arbeidsgiver`,
`ske-innrapportering-aksjonaerregisteroppgave`, og senere
`ske-informasjon-om-trekkpaalegg` (2026-11-26), `ske-kontroll`,
`app_skd_formueinntekt-skattemelding-v2` og
`ske-innrapportering-betalinger-selvstendig-naeringsdrivende` (alle
2026-11-27), og `ske-frister` (2026-12-03). Den ruten berøres ikke av regel 1 i det hele tatt.

Til den andre gir ER-rollen «Regnskapsfører» disse tre pakkene, og
API-ene godtar dem slik:

| Pakke | a-melding | skattekort | aksjonærreg. | trekkpålegg |
| --- | --- | --- | --- | --- |
| `regnskapsforer-med-signeringsrettighet` | ✓ | ✓ | ✓ | — |
| `regnskapsforer-uten-signeringsrettighet` | ✓ | ✓ | ✓ | — |
| `regnskapsforer-lonn` | ✓ | ✓ | — | ✓ |

**Anbefaling (vår slutning, ikke Altinns instruks): én pakke per
klient-system.** Med OG-semantikken er et system med `med-` OG `uten-
signeringsrettighet` ubrukelig for begge slags byråer, mens to systemer
med én pakke hver virker for hver sin. De to signeringsvariantene
dekker alle tre API-ene alene, så det er nok å begynne med.

**Revisor er bevisst utelatt.** regnmeds revisoroppdrag er lesetilgang
+ kjedeverifikasjon (CLAUDE.md), og alle tre API-ene er
rapportering. Skulle det endres, blir det et eget system i
revisorområdet — aldri blandet inn i regnskapsførersystemet.

### Registrert 2026-11-11: ÉTT system, ikke to

To funn under selve registreringen i TT02 endret planen over, og
begge er Altinns egne regler, ikke vår slutning:

1. **Én Maskinporten-klient kan bare knyttes til ett system**
   (`AUTH.VLD-00004`). Systembrukertokenet finner systemet gjennom
   klient-id-en, så to systemer ville krevd to klienter med hver sin
   nøkkel og hver sin `TokenProvider`.
2. **Forespørselen velger pakkene, ikke systemet.** En
   klient-systembrukerforespørsel (`…/systemuser/request/vendor/agent`)
   har sin egen `accesspackages`-liste. OG-regelen (regel 1) gjelder
   altså pakkene på SYSTEMBRUKEREN — og den får én pakke, den
   forespørselen ber om. Anbefalingen «én pakke per system» over løser
   derfor et problem som ikke oppstår når forespørselen alltid ber om
   én.

Derfor er regnmed registrert som **ett system, `935115086_regnmed`**,
med begge kundeformene: `rights` med Skatteetatens ressurser (tre ved
registreringen, sju fra 2026-11-27)
(egen virksomhet) og `accessPackages` med de tre REGN-pakkene
(regnskapsfører). Hver forespørsel ber om sin del: en standard
systembruker om rettighetene, en klient-systembruker om ÉN pakke.
Registreringen godtok ressursene (`AUTH.VLD-00003` ville sagt fra om
noen ikke fantes).

**`isVisible` må være `false`** når systemet har klientpakker
(`AUTH.VLD-00018`). Systemet listes da ikke i Altinn for en kunde å
velge selv — hver systembruker starter som en forespørsel regnmed
sender, og kunden godkjenner den via `confirmUrl`. Det var planen
uansett: tilgangen skal begynne i regnmed, der kunden alt er.

Registreringen er kode, ikke klikk: `scripts/altinn-system.py`
(`show`/`register`/`update`) holder hele definisjonen, så produksjon
registreres med samme innhold når testen er verifisert. Etter
registreringen svarer `scripts/maskinporten-scope-test.py <scope>
--systemuser 935115086` fortsatt **MP-303** — riktig, ingen kunde har
godkjent en systembruker ennå.

**Første systembruker, 2026-11-11.** Forespørsel
(`scripts/altinn-system.py request <orgnr>`, rettighetene til egen
virksomhet) sendt for det syntetiske Tenor-selskapet KREATIV INNESLUTTET
TIGER AS (311032240) og godkjent av dets daglige leder med TestID i
TT02 (`status <id>` → `Accepted`). Deretter utstedte test-Maskinporten
systembrukertoken for alle tre scopene (a-melding, skattekort,
aksjonærregister) med `--systemuser 311032240`, og tokenet bærer
`authorization_details` med `systemuser_id` og
`system_id: 935115086_regnmed` — samme form som Skatteetatens eget
eksempel. Hele kjeden fra registrering til token er dermed prøvd mot
ekte testmiljø; neste ledd er et ekte kall mot et av Skatteetatens
API-er med tokenet.

**Ny ressurs på en godkjent systembruker, 2026-11-26.** Trekkpålegg
(`ske-informasjon-om-trekkpaalegg`, docs/trekkpalegg.md) er lagt i
`rights` og systemet oppdatert i TT02 (`update`, bekreftet med
`show`). Det når bare nye systembrukere: en systembruker som alt er
godkjent, får ressursen gjennom en **endringsforespørsel**
(`scripts/altinn-system.py change <orgnr>`, Altinns
`systemuser/changerequest/vendor`), som selskapet godkjenner på samme
måte som den første forespørselen. Forespørselen ber om alle
ressursene i `rights` og er idempotent, så de systembrukeren alt har,
endres ikke. Sendt for 311032240 samme dag og **godkjent** av dets
daglige leder med TestID (`change-status <id>` → `Accepted`).
Godkjenningssiden lister alle fire ressursene under «vil legges til»,
også de tre systembrukeren alt hadde — slik Altinn viser en
endringsforespørsel, ikke et tegn på at de manglet. Første klikk etter
innloggingen er ikke godkjenningen: siden venter på «Godkjenn
oppdatert systemtilgang». Klient-systembrukere (regnskapsfører)
kan ikke endres slik — Altinn krever at de slettes og opprettes på
nytt.

**`ske-kontroll` lagt til 2026-11-27** (kontrollopplysninger, #183,
docs/saft/README.md) på samme måte: `rights` + beskrivelse i
`scripts/altinn-system.py`, `update` mot TT02 (bekreftet med `show`),
og en endringsforespørsel for 311032240 som ber om alle fem
ressursene (id `6a10e8d6-a8cd-4e02-aaf7-df2c927a7651`), **godkjent**
samme dag av selskapets daglige leder med TestID (`change-status` →
`Accepted`, alle fem ressursene). TestID ber om den syntetiske
personens fødselsnummer, ikke selskapets organisasjonsnummer. Scopet
`skatteetaten:innleveringkontroll` er tildelt i test (DM-51, SSV-6691, 2026-11-30).

**`app_skd_formueinntekt-skattemelding-v2` lagt til 2026-11-27**
(skattemelding, #11): Skatteetatens Altinn 3-app for skattemeldingen,
som ifølge onboardingsguiden kreves både for Skatteetatens API og for
Altinns, og som en standard systembruker kan få direkte uten
tilgangspakker. For regnskapsførerruten gir
`regnskapsforer-med-signeringsrettighet` og `-uten-signeringsrettighet`
tilgang (ikke `regnskapsforer-lonn`), men bare den med
signeringsrettighet kan bekrefte i signeringssteget. `update` mot TT02
og ny endringsforespørsel for 311032240 (id
`b33296a4-83e8-436a-ae1c-af8f1d58102d`, alle seks ressursene),
**godkjent** samme dag med TestID (`Accepted`).

**`ske-innrapportering-betalinger-selvstendig-naeringsdrivende` lagt
til 2026-11-27** (betalinger til selvstendig næringsdrivende, tidligere
RF-1321): enkeltrettigheten API-dokumentasjonen oppgir for en standard
systembruker. Regnskapsførerruten dekkes av de to
signeringspakkene systemet alt har; dokumentasjonens femte pakke,
`skattegrunnlag`, kan ikke registreres som `accessPackages` (regel 2)
og trengs ikke. `update` mot TT02 og ny endringsforespørsel for
311032240 (id `98812aa0-4510-469e-87fd-0697965ef942`, alle sju
ressursene), **godkjent** samme dag med TestID (`Accepted`).

**`ske-frister` lagt til 2026-12-03** (frister, docs/frister.md): ressursen
for Skatteetatens Frister API, scope `skatteetaten:frister` (SSV-6690).
For regnskapsførerruten gir `regnskapsforer-med-signeringsrettighet` og
`-uten-signeringsrettighet` tilgang, og begge har systemet alt. `update`
mot TT02 og ny endringsforespørsel for 311032240 (id
`781afa77-daef-4206-b189-9af45f11858c`, alle åtte ressursene),
**godkjent** samme dag med TestID (`Accepted`). Ressursen lå i
`RESOURCES` først i den endringen som kjørte `update`: Altinn avviser en
ny systembrukerforespørsel som ber om en rettighet systemet ikke har.

Tre ting å vite til neste gang:

- **Tenor-listen blander hovedenheter og underenheter.** En
  systembruker gis av den juridiske enheten; underenhetens
  «Relasjoner»-fane peker til hovedenheten, og daglig leder står i
  hovedenhetens kildedata (`rollegrupper`, kode `DAGL`).
- **Godkjenning i TT02 skjer med TestID, ikke BankID.** Test-ID-porten
  tilbyr også BankID, men det er BankIDs testmiljø, som krever
  test-BankID med kodebrikke. Velg «TestID på nivå høyt» og skriv inn
  det syntetiske fødselsnummeret.
- **Godkjenningssiden viste «levert av N/A»** med riktig orgnr — TT02
  kjenner ikke BogenTechs navn. Sjekk at navnet vises i produksjon.

### Godkjenning fra portalen

En kunde kobler regnmed til Altinn under **Administrasjon →
Firmaopplysninger → Altinn-tilgang** (`SELSKAP_ADMIN`, og kundevilkårene må
være godtatt). `POST /companies/{id}/altinn/system-user` sender
forespørselen med alle ressursene i systemets `rights`
(`regnmed-gov::altinn_system_user::RESOURCES`, holdt lik
`scripts/altinn-system.py` av en test), og portalen lenker til Altinns
`confirmUrl`, der noen med fullmakt i selskapet godkjenner. Listen ble
utvidet fra tre til sju ressurser 2026-11-30; en kunde som godkjente før
det, beholder de tre til en endringsforespørsel er godkjent (under).
En ny forespørsel med alle sju ble prøvd i TT02 2026-11-30 for det
syntetiske Tenor-selskapet AKADEMISK AKTUELL TIGER AS (311777378, id
`6b7b7be8-9718-4a21-a32d-94e52d7efadc`): Altinn tok imot den (`201`),
godkjenningssiden listet alle sju enkelttjenestene for daglig leder, og
den ble **godkjent** med TestID 2026-12-01 (`status` → `Accepted`,
systembrukeren finnes). Et styremedlem uten signatur fikk samme side og
knapp, men Altinn svarte at personen ikke har rettighetene som trengs for
å godkjenne, og forespørselen ble stående som `New` til daglig leder
godkjente. Om styremedlemmet kunne godkjent den gamle tre-ressurslisten,
er ikke prøvd. Et nytt kall
sjekker en åpen forespørsel i stedet for å lage en ny. Unntaket er en åpen
forespørsel som ber om andre ressurser enn `RESOURCES` — en sendt før
regnmed la til en rettighet, slik `ddf35724-…` for 310857734 ba om tre av
åtte 2026-12-03. Godkjent ville den gitt en systembruker uten de nye
rettighetene. Altinns svar på forespørselen bærer `rights`, og avviker de,
blir status `Outdated` (vår, ikke Altinns): portalen viser ingen
godkjenningslenke, men ber om en ny forespørsel, og «Koble til Altinn»
sletter den gamle hos Altinn og sender en ny med alle ressursene.
`Outdated` sjekkes på nytt som `New`, så en gammel forespørsel som likevel
ble godkjent i mellomtiden, vises som godkjent. **Prøvd i TT02 2026-12-03**
for 312661802 (FORSTÅELSESFULL OVERBEVISENDE KROKODILLE), som hadde en
åpen forespørsel fra 2026-11-21 (`312d31a9-…`) med tre ressurser: kortet
viste «regnmed trenger flere tilganger enn forespørselen som venter i
Altinn» uten godkjenningslenke. Første klikk på «Koble til Altinn» ble
stoppet av kundevilkårene før noe ble sendt; etter at de var godtatt,
slettet klikket den gamle (Altinn svarer nå 404 `AUTH-00010` på id-en) og
sendte `34b2147c-…` med alle åtte, status `New`, og kortet lenket til den.
Den nye er ikke godkjent — det er samme godkjenning som før og ikke det
som ble prøvd. En avvist forespørsel
slettes hos Altinn før en ny sendes, fordi Altinn ellers svarer med den gamle
og `externalRef` må forbli standardverdien for at Maskinporten skal finne
systembrukeren. En forespørsel Altinn ikke lenger har, regnes som utløpt.
Svarer Altinn `AUTH-00004` eller `AUTH-00006`, har selskapet alt godkjent
systemet. `POST …/altinn/system-user/check` spør Altinn om en åpen
forespørsel eller en godkjenning og lager aldri en ny, så portalen kan kjøre
den hver gang kortet åpnes. Har Altinn ikke lenger en godkjent forespørsel,
har kunden fjernet systembrukeren: status blir `Revoked`, og en ny
forespørsel sendes først når noen velger «Koble til Altinn». `Revoked`
sjekkes også på nytt, så en tilfeldig 404 fra Altinn ikke blir stående.
En godkjenning
Altinn meldte uten forespørsel (`AUTH-00004`/`AUTH-00006`) har ingenting å
slå opp, så for den spør «Sjekk status» Altinn ved å be om tilgang på nytt.
Bare lenker til `altinn.no` vises.

**Nye rettigheter for en godkjent systembruker.** Legger regnmed til en
ressurs i `RESOURCES`, mangler den hos alle som godkjente før. Den kommer
gjennom en **endringsforespørsel**, som selskapet godkjenner i Altinn på
samme måte som den første. Tre ting ble prøvd i TT02 2026-12-03, og de
bestemmer formen:

- Altinn forteller ikke en leverandør hvilke rettigheter en systembruker
  har. `GET …/systemuser/vendor/byquery?system-id=&orgno=` gir
  systembrukerens id (lik id-en til forespørselen som ble godkjent) og
  ingen rettigheter; 404 når selskapet ikke har noen.
- Altinn tar imot en endringsforespørsel selv når systembrukeren alt har
  alt den ber om (`201`, status `New` og en `confirmUrl` — prøvd for
  311032240 med alle åtte, og slettet igjen). Bare en forespørsel med
  tomme lister får svaret `NoChangeNeeded`. regnmed må derfor selv vite
  hva som mangler, ellers ber den kunden godkjenne ingenting.
- Godkjenningssiden for en endring ligger på `am.ui.tt02.altinn.no`, ikke
  `authn.ui` som for den første forespørselen. Begge er `altinn.no`.

regnmed holder derfor regnskap med hva den har sett godkjent
(`altinn_system_user.granted_rights`, migrasjon 0119): rettighetene i den
godkjente forespørselen (Altinns svar bærer `rights`), pluss
`requiredRights` i hver endringsforespørsel regnmed sendte og som ble
godkjent. Listen vokser bare; Altinn viser ingen leverandør at en
rettighet tas bort igjen. Det som mangler, er `RESOURCES` minus den, og
vises med en gang regnmed legger til en ressurs. Er rettighetene ukjent —
en godkjenning Altinn meldte uten forespørsel, eller et svar uten lesbare
`rights` — sier regnmed ingenting om manglende rettigheter, heller enn å be
om en godkjenning som kanskje ikke trengs.

Mangler noe, viser portalen det på Altinn-kortet med knappen «Oppdater
tilgang i Altinn». `POST /companies/{id}/altinn/system-user/change`
(`SELSKAP_ADMIN`, kundevilkårene godtatt) sjekker først mot Altinn, slår
opp systembrukeren med `byquery` og sender
`POST …/systemuser/changerequest/vendor?correlation-id=<ny uuid>&system-user-id=<id>`
med alle ressursene i `RESOURCES` som `requiredRights` — som
`scripts/altinn-system.py change`; det som alt er godkjent, lar Altinn stå.
Portalen går rett til `confirmUrl`. Id, status og lenke lagres på
selskapets rad. En åpen endringsforespørsel sjekkes
(`GET …/changerequest/vendor/{id}`) ved hver kontroll og sendes aldri to
ganger; en som er avvist, utløpt eller borte hos Altinn, kan sendes på
nytt. Er den godkjent, telles rettighetene dens som gitt, og Altinn spørres
ikke om den igjen. Ingenting sendes når ingenting mangler. En ny første
forespørsel (etter `Revoked` eller avvisning) nullstiller alt dette.

Klient-systembrukere (byråene, under) berøres ikke: Altinn avviser
endringsforespørsler for dem (`CreateChangeRequest` svarer
`SystemUserNotFound` for en agent-systembruker), og en ny tilgangspakke
krever at byrået sletter systembrukeren i Altinn og kobler til på nytt.

To selskaper i TT02 fikk de nye rettighetene med skriptet før dette fantes
(311032240 og 310857734). regnmed har ikke sett de endringene. 311032240
har ingen forespørsel regnmed kan slå opp (godkjenningen ble meldt uten),
så rettighetene dens er ukjente og portalen ber ikke om noe.

**Prøvd i TT02 2026-12-03 for 310857734.** Den første forespørselen
(`ddf35724-…`, tre ressurser) var godkjent, og skriptet hadde gitt de
andre fem samme dag, men regnmed hadde ikke sett det. Ved første kontroll
ble `granted_rights` etter koden de tre fra forespørselen, og kortet sa «regnmed er
godkjent i Altinn, men kan nå gjøre mer …» med «Oppdater tilgang i
Altinn». Klikket opprettet endringsforespørselen `c5e971ba-…` med alle
åtte og sendte fanen rett til Altinns godkjenningsside. Første innlogging
der feilet i ID-porten («Ugyldig eller utløpt sesjon», 400 «No session
found» — trolig fordi innloggingssiden hadde stått for lenge), og tilbake i portalen
lenket kortet til den samme åpne forespørselen i stedet for å sende en ny.
Daglig leder godkjente med TestID på nivå høyt; Altinn svarte `Accepted`
med alle åtte, og raden ble `Accepted`, åtte i `granted_rights` og
endringsstatus `Accepted`. Kortet viste igjen bare «regnmed er godkjent i
Altinn og kan levere oppgaver …». Siden systembrukeren alt hadde alle
åtte, beviser dette flyten og bokføringen, ikke at Altinn legger til en
manglende rettighet. Det viste skriptets endringsforespørsel for samme
selskap tidligere samme dag: systembrukeren hadde bare tre rettigheter
før den, og Frister-hentingen, som krever `ske-frister`, lyktes etter den
(docs/frister.md §4). Etter godkjenningen sendte Altinn brukeren til portalens
forside (`redirectUrl`), ikke tilbake til selskapet.

### Klient-systembruker: byrået rapporterer for klientene

Bygget 2026-11-29 (resten av #180). Et regnskapsførerforetak som bruker
regnmed, kobler regnmed til Altinn **én gang for hele porteføljen**, i
stedet for at hver klient godkjenner sin egen systembruker. Kjeden er
delvis prøvd mot TT02 (2026-12-18, mot Nav); hva som gjenstår står nederst.

**Hvem avgjør hva.** Altinn avgjør om byrået kan rapportere for klienten
(delegeringen); regnmed avgjør om personen som handler, får gjøre det
(oppdraget, docs/marketplace.md). Begge må holde. Tokenet beviser bare
Altinns side — samme setning som for innlogging (CLAUDE.md).

**1. Byrået kobler til.** En admin i byrået (`firm_member.role =
'admin'`) velger **Altinn** i Byrå-visningen og én tilgangspakke.
`POST /firms/{id}/altinn/client-system-user` sender en
klient-systembrukerforespørsel
(`POST …/systemuser/request/vendor/agent`) med byråets orgnr som
`partyOrgNo`, `externalRef: regnmed-klient` og **én** pakke — pakkene på
en klient-systembruker er OG (regel 1 over), så forespørselen ber aldri om
flere. Valget står mellom de tre REGN-pakkene systemet er registrert med:

| Pakke | Dekker |
| --- | --- |
| `regnskapsforer-med-signeringsrettighet` (standard) | a-melding, skattekort, aksjonærregisteroppgaven, selvstendig næringsdrivende, skattemeldingens signeringssteg |
| `regnskapsforer-uten-signeringsrettighet` | det samme, uten å kunne signere skattemeldingen |
| `regnskapsforer-lonn` | a-melding, skattekort og trekkpålegg, ikke aksjonærregisteret |

Tabellen samler det som står over (avsnittene om hver ressurs).
**Trekkpålegg** (`ske-informasjon-om-trekkpaalegg`) gis bare av
`regnskapsforer-lonn`: Altinns policy for ressursen nevner den og
`lonn`, ingen av signeringspakkene (lest i ressursregisteret i både TT02
og produksjon 2026-12-18), og Altinns egen tjenesteliste for
`regnskapsforer-med-signeringsrettighet` har den ikke. Prøvd i TT02 samme
dag: med `regnskapsforer-lonn` svarer Skatteetaten 200 med klientens
pålegg, med `med-signeringsrettighet` 403 `DAS-008`. Et byrå som skal
hente trekkpålegg, må altså godkjenne regnmed med `regnskapsforer-lonn`,
og mister da aksjonærregisteroppgaven og skattemeldingen; det er
Altinns pakkeoppdeling, ikke noe regnmed kan endre. Hvilken pakke
kontrollopplysninger (`ske-kontroll`) krever, er ikke kartlagt.

Daglig leder (eller en med tilgangsstyring) i byrået godkjenner i Altinn
via `confirmUrl`, akkurat som for egen virksomhet. Bare lenker til
`altinn.no` vises. En godkjent klient-systembruker kan **ikke endres**
(Altinn krever sletting og ny forespørsel), så regnmed nekter en ny
forespørsel mens den gamle er godkjent og sier det. Svarer Altinn
`AUTH-00006` eller `AUTH-00004` (systembrukeren finnes alt), regnes
byrået som tilkoblet, men pakken vises ikke — regnmed vet ikke hvilken
Altinn har. Altinn nøkler systembrukere på (system, orgnr,
`externalRef`), så `AUTH-00004` er trolig vår; skulle det i TT02 vise
seg å være byråets EGEN standard systembruker, nekter Maskinporten
klientlisten og ingen klient regnes som delegert — feil lukket.

**`externalRef` må være satt.** Altinn setter den ellers til orgnr — som
byråets EGEN standard systembruker alt har, hvis byrået også fører sitt
eget regnskap i regnmed. Maskinporten finner systembrukeren på
(system, orgnr, externalRef), så de to ville vært like. Konstanten
`AGENT_EXTERNAL_REF` i `regnmed-gov::maskinporten` og
`scripts/altinn-system.py` må være like.

**Revisor er utelatt med vilje** (avsnittet over): alle API-ene på denne
skinnen er rapportering, og et revisjonsoppdrag i regnmed er lesetilgang.
Et revisjonsforetak får 400 med forklaring.

**2. Byrået delegerer klientene — i Altinn, ikke i regnmed.** Byrået
legger klientene til systembrukeren under «Systemtilganger» i Altinn
(klientadministrator-rollen). Altinn tilbyr bare klienter byrået faktisk
er regnskapsfører for i Enhetsregisteret, med den pakken. regnmed kan ikke
delegere: Altinns klientdelegerings-API
(`…/enduser/systemuser/clients`) krever en innlogget person i byrået
(ID-porten), ikke vår maskinklient.

**3. regnmed leser hvilke klienter som er delegert.** «Sjekk i Altinn»
(`POST …/client-system-user/check`, kjøres hver gang kortet åpnes) spør
først om forespørselens status, og — bare når den er `Accepted` — hvilke
parter byråets klient-systembruker er autorisert for:
systembrukertoken for BYRÅET (`systemuser_org` = byråets orgnr +
`externalRef`), vekslet til Altinn-token, mot
`GET /accessmanagement/api/v1/enduser/authorizedparties`. Svaret
erstatter `altinn_agent_client` i sin helhet (migrasjon 0115) — en klient
byrået fjernet i Altinn forsvinner også her. Byrået selv, dets egne
underenheter og slettede enheter regnes aldri som klienter, og heller
ikke en klients underenheter: systembrukeren delegeres av den juridiske
enheten, og Altinn lister underenhetene under den. Før 2026-12-18 ble de
tatt med, og «Sjekk i Altinn» viste underenheten 314752538 som en egen
klientrad uten oppdrag ved siden av 311032240. Svaret følges side for side
(`links.next`, bare på Altinns egen vert, siden tokenet sendes med).
**Nekter Maskinporten eller Altinn** (4xx fra Maskinporten, f.eks.
MP-303; 401/403 fra Altinn), **tømmes listen** (feil lukket), og kortet
sier fra: en slettet systembruker viser seg nettopp slik, også når
regnmed ikke har noen forespørsel å sjekke på nytt. En timeout eller en
5xx er ikke et svar om tilgangen, og den forrige listen står. Kortet viser hver klient med to
avhukinger: **oppdrag i regnmed** og **delegert i Altinn**, så byrået ser
hvem som mangler hva. Navn vises bare for selskaper byrået har oppdrag
for.

**4. Hvilket token en innsending bruker.** Alle innsendinger og
hentinger på systembrukerskinnen — a-melding, skattekort,
aksjonærregisteroppgaven, selvstendig næringsdrivende (RF-1321),
trekkpålegg og Altinn Events-abonnementene — går gjennom
`regnmed-db::altinn_agent::route`, og filingklientene i `regnmed-gov`
tar en `SystemUserTokens` (en `TokenProvider` bundet til en `Route`),
så ingen kall kan hoppe over valget. Regelen:

1. Har selskapet **sin egen** godkjente systembruker, brukes den. Selskapet
   ga den selv, og det er slik det virket før. «Godkjent» betyr her en
   godkjenning regnmed har registrert (`altinn_system_user`, status
   `Accepted`) — en systembruker godkjent utenom portalen, som
   311032240 med skriptet, teller ikke før «Koble til Altinn» har
   registrert den.
2. Ellers byråets klient-systembruker, men bare når ALT holder i dag:
   aktivt `regnskap`-oppdrag mellom byrået og selskapet (samme eksklusive
   `valid_to` som tilgangen — et avsluttet oppdrag stopper byrået samme
   dag), byrået er et regnskapsførerforetak, godkjenningen er `Accepted`,
   og selskapets orgnr var blant klientene Altinn listet ved siste
   sjekk. Når en person handler, må vedkommende i tillegg være aktivt
   medlem av DET byrået: en som kommer inn som selskapets egen ansatt,
   leverer ikke i byråets navn — heller ikke når vedkommende henter
   svaret på en innsending.
3. Ellers selskapets egen (`Route::Own`), som feiler hos Maskinporten
   (MP-303) nøyaktig som før klient-systembrukere fantes.

Tokenet nevner aldri klienten: `authorization_details` har byråets orgnr
og `externalRef`, og API-et lærer klienten av orgnr i kallet. Altinns PDP
sjekker delegeringen på nytt ved hvert kall — regnmeds liste er et
filter, ikke autoriteten.

Hvem kallet gjøres for, er en egen type (`altinn_agent::Acting`), så
hvert kallsted må si det:

- `Person` — en forespørsel med en innlogget person: regel 1–3 med
  medlemskravet. Alle portalknapper, også «hent svar».
- `FollowUp` — Altinn-webhooken som henter svaret på noe som alt er
  levert: regel 1–3 uten medlemskravet, siden ingen person er til stede.
- `Unattended` — arbeid ingen i et byrå valgte å starte: **den daglige
  trekkpåleggshentingen bruker bare selskapets egen systembruker**. Den
  er en ny, gjentatt lesing av ansattes gjeld, ikke en oppfølging, og
  tidsplanen gjelder uansett bare når selskapet selv har godkjent regnmed
  (docs/trekkpalegg.md). Et byrå henter trekkpålegg for en klient med
  knappen.

**Hvert valg logges** i `altinn_call_route` (migrasjon 0115,
innsettings-bar) før kallet: hva kallet gjaldt (`amelding`,
`shareholder_return`, `contractor_report`, `tax_card`,
`garnishment_fetch` + id), byråets orgnr eller null for selskapets egen,
og hvem (`person`/`follow_up`/`unattended` + person). Innsendingsradene
selv kan ikke si om en levering gikk gjennom et byrå; denne kan.

**5. Tilbakekalling.** Tre veier, og alle fjerner klienten fra regel 2:

- **Oppdraget avsluttes i regnmed** — virker straks, ingen sjekk mot
  Altinn trengs.
- **Byrået fjerner klienten i Altinn**, eller regnskapsførerrelasjonen
  opphører i Enhetsregisteret (da fjerner Altinn delegeringen selv) —
  klienten forsvinner ved neste sjekk.
- **Byrået sletter systembrukeren** — forespørselen finnes ikke lenger
  hos Altinn, status blir `Revoked`, og alle klientene slettes i samme
  transaksjon. `Revoked` sjekkes på nytt, så en tilfeldig 404 ikke blir
  stående.

Mellom to sjekker kan regnmeds liste ligge etter Altinn. Det er trygt i
den retningen som betyr noe: Altinn nekter kallet selv om regnmed trodde
klienten var delegert, og regnmed bruker aldri byråets token for en
klient uten oppdrag.

**Gjenstår — det brukeren må gjøre.** Steg 3 er kjørt 2026-12-18,
først med skriptet mot Navs sykepenge-API (docs/inntektsmelding.md §6,
«Klient-systembruker mot Nav»), deretter hele kjeden gjennom regnmed
(«Hele kjeden gjennom regnmed i TT02» under). `agent-clients` er kjørt
samme dag (punkt 1 og 4). Resten av listen står:

1. **Scope** `altinn:accessmanagement/authorizedparties` på
   Maskinporten-klienten (test først). Uten det feiler klientlisten, og
   regel 2 brukes aldri — feil lukket. **Gjort i test 2026-12-18:**
   scopet er «Tilgjengelig for alle» og ble lagt på `regnmed-test`
   selvbetjent, uten bestilling. Maskinporten utsteder token. Lagt på
   produksjonsklienten samme dag (docs/produksjon.md 2.1).
2. Systemregisteret trenger **ingen endring**: `accessPackages` med de
   tre REGN-pakkene og `isVisible: false` ble registrert 2026-11-11.
   Bekreft med `scripts/altinn-system.py show`.
3. Prøv kjeden i TT02 med et syntetisk regnskapsførerforetak fra Tenor
   som er regnskapsfører for 311032240:
   `scripts/altinn-system.py request-agent <byrå-orgnr>` → godkjenn
   `confirmUrl` med TestID → `agent-status <id>` → deleger 311032240 til
   systembrukeren i Altinn → `agent-clients <byrå-orgnr>` skal liste
   311032240 → `scripts/maskinporten-scope-test.py` med byråets
   systembruker og en a-melding mot 311032240. **Gjort 2026-12-18**,
   gjennom portalen i stedet for skriptene (under).
4. **Verifisert i TT02 2026-12-18:** en klient delegert til en
   klient-systembruker vises i `authorizedparties`.
   `agent-clients 313248593` listet byrået selv og underenheten
   214256312 uten pakker, og 311032240 med underenheten 314752538 med
   `regnskapsforer-lonn`. Byråets egne enheter står altså i svaret, og
   regnmed holder dem utenfor klientlisten («3. regnmed leser hvilke
   klienter som er delegert» over).
   Byråets token kan **ikke** lese klientens eksisterende Altinn
   Events-abonnement: sjekken før a-meldingen fikk 403 på abonnement
   131480, som selskapet selv opprettet (under). Et abonnement tilhører
   systembrukeren som laget det (`consumer` i svaret), og Altinn svarer
   403, ikke 404, når en annen spør. regnmed tok bare 404 som «ikke
   vårt», så en klient som gikk over til byråets rute, ble stående uten
   abonnement til selskapets egen systembruker var tilbake. Nå har hver
   rute sitt eget abonnement: `altinn_event_subscription.firm_orgnr`
   (migrasjon 0146, tom for selskapets egen systembruker) sier hvem som
   laget raden, og oppslaget tar ruten som er i bruk. Et bytte tilbake
   finner da sitt gamle abonnement i stedet for å lage et nytt, så to
   byråer som veksler, gir to abonnementer og ikke ett per bytte. 403
   regnes likevel som «ikke vårt» (`altinn_events::subscription`), for
   rader fra før migrasjonen.
   **Byråets token kan opprette et abonnement for klienten** (prøvd med
   skript 2026-12-18): `POST /events/api/v1/subscriptions` med
   `subjectFilter` 311032240 og a-meldingens ressurs, med byråets
   klient-systembruker, svarte 201 (abonnement 132492, `consumer` =
   byråets systembruker). Det ble lest tilbake (200) og slettet (200)
   med samme token.
   **`DELETE …/request/vendor/{id}` sletter også en avvist
   klient-forespørsel** (samme kveld): en klient-forespørsel til
   313248593 med en egen `externalRef`, avvist i Altinn med TestID som
   byråets daglig leder, sto som `Rejected`; slettingen svarte 202, og
   `GET …/request/vendor/agent/{id}` svarte deretter 404 `AUTH-00010`.
   Fortsatt uverifisert: hva `AUTH-00004` betyr for en
   klient-forespørsel (se under).
5. **Hele kjeden gjennom regnmed i TT02 (2026-12-18).** Testklyngen,
   med Tenor-byrået FATTIG FORNEM TIGER AS (313248593) og klienten
   311032240:
   - Byrået ble lagt rett i testdatabasen med en administrator og et
     `regnskap`-oppdrag på 311032240. Tenor-byrået står ikke i
     Finanstilsynets register, så `POST /firms` ville nektet det.
     `autorisasjon_ref` sier at det er gjort for hånd.
   - Klient-systembrukeren fra skriptprøven ble slettet i Altinn, så
     regnmed laget sin egen: «Koble til Altinn» med `regnskapsforer-lonn`
     → «Godkjenn i Altinn» med TestID som byråets daglig leder →
     311032240 delegert i Altinn → «Sjekk i Altinn» viste 311032240 med
     «Oppdrag i regnmed: Ja» og «Delegert i Altinn: Ja».
   - Selskapets egen systembruker ble satt til en annen status mens
     prøven pågikk, ellers vinner regel 1 og byrået brukes aldri. Den
     ble satt tilbake til `Accepted` etterpå.
   - Fra Lønn-siden, alle med `firm_orgnr = 313248593` i
     `altinn_call_route`: sykepengeforespørsler fra Nav (OK, ingen nye),
     skattekort (bestilling BR32995 besvart), og a-meldingen for august
     2027 sendt som erstatning, **mottatt uten avvik**. Webhooken kom to
     ganger, og begge oppfølgingene gikk også gjennom byrået
     (`follow_up`).
   - **Trekkpålegg feilet**: Skatteetaten svarte 403 `DAS-008` på
     byråets token. Årsaken var regnmeds kall, ikke pakken: regnmed
     spurte `GET /api/trekkpaalegg/v1`, som leser pålegg for den
     tokenet navngir — og et byrås token navngir byrået. API-et fikk i
     versjon 1.5 (februar 2026) `GET /api/trekkpaalegg/v1/{trekkpliktig}`,
     og med klientens organisasjonsnummer i stien svarte Skatteetaten 200
     med klientens pålegg (prøvd med skript samme dag). regnmed bruker
     nå den formen også for selskapets egen systembruker, som svarer
     likt på begge. `regnskapsforer-med-signeringsrettighet` ble prøvd
     samtidig og ga 403 også med stien; `uten-signeringsrettighet` ble
     ikke prøvd, siden Altinns policy utelater den på samme måte
     (tabellen over pakkene).
   - **Funn i portalen:** «Sjekk i Altinn» viser klientens underenhet
     314752538 som en egen klientrad («–», «Oppdrag i regnmed: Nei»),
     ved siden av 311032240. Altinn lister underenheten for seg, og
     regnmed slår den ikke sammen med hovedenheten.
6. **Utsatt:** rutevalget logges, men brukes ikke ennå. Oppfølginger
   (svarhenting, webhooken) velger på nytt i stedet for å bruke ruten
   innsendingen gikk gjennom, og Altinn Events-abonnementet er per
   selskap og ressurs uansett hvilken systembruker som opprettet det —
   det abonneres ikke på nytt når ruten skifter. Avsluttes oppdraget
   mellom innsending og svar, må selskapet selv (eller et nytt byrå)
   hente svaret.
7. Kundevilkårene (docs/kundevilkar.md) gjelder i dag per selskap.
   Klientens egne vilkår kreves fortsatt før hver innsending; om byrået
   også skal godta vilkår før det kobler til, er en avgjørelse som ikke
   er tatt.

### Første a-melding, 2026-11-11: mottatt uten avvik

Første ekte kall mot Skatteetatens a-melding-API, med
systembrukertokenet over: `POST /v1/innsending/2026-10/311032240` på
`innrapporteringamelding.api.skatteetaten-test.no`
(`innrapportering-amelding-api` 0.1.2, påkrevd header
`idempotencyKey`). Innholdet var en hel månedsmelding for det
syntetiske selskapet — underenhet 314752538, én inntektsmottaker (den
daglige lederen), fastlønn 40 000, forskuddstrekk 14 000, aga 14,1 % =
5 640 — i nøyaktig den formen `regnmed-core::amelding` rendrer, bare
som JSON. Svaret var **200** med `dialogId`, `forsendelseId` og
`meldingsId`.

Tilbakemeldingen kom 21 sekunder senere: `mottakstatus: "mottatt"`,
**`avvik: []`**, summene speilet tilbake og `kildesystem: "regnmed"`.
Den inneholder også kontonummer og KID for innbetaling av
arbeidsgiveravgift, forskuddstrekk og finansskatt — det
betalingslisten (#33) trenger for å betale dem.

Det som er verdt å vite til klienten skal bygges:

- **JSON-en er samme tre som XML-en**, felt for felt med samme navn.
  Gjentatte elementer blir lister (`virksomhet`, `inntektsmottaker`,
  `arbeidsforhold`, `inntekt`, `forskuddstrekk`,
  `loennOgGodtgjoerelse`, `sumForskuddstrekkPerLoennsutbetalingsdato`);
  `BeloepSomHeltall` er JSON-tall, `BeloepSomDesimaltall` og
  `Desimaltall` er strenger, `Boolsk` er `true`/`false`. Renderen
  trenger altså en JSON-serialisering av samme modell, ikke en ny
  modell.
- **Tilbakemeldingen slås IKKE opp med `forsendelseId`.** Den gir 404
  (`AMLD_1050`). Den finnes som en EGEN transmission i dialogen —
  type `Information`, `relatedTransmissionId` = innsendingens
  `forsendelseId` — og vedleggets URL med `consumerType: "Api"` peker
  på `ameldingtilbakemelding.api.skatteetaten-test.no/v1/forsendelser/<den
  transmissionens id>`. Veien er altså
  `GET platform.tt02.altinn.no/dialogporten/api/v1/enduser/dialogs/<dialogId>`
  → finn transmissionen → hent URL-en. Det er det Skatteetaten mener
  med «lytt på hendelser hos Dialogporten»; i drift skal det skje via
  `altinn:events.subscribe` (bruksvilkårene §1.2.4: hendelser, ikke
  polling).
- **Dialogportens sluttbruker-API godtar systembrukertokenet** når
  scope-et er `digdir:dialogporten skatteetaten:innrapporteringamelding`
  og `authorization_details` er det samme — ingen egen pålogging.
- Tokenet for innsending, tilbakemelding og Dialogporten er ett og
  samme systembrukertoken for kunden; bare scopene varierer.

## Status & verification

- Implemented and locked by tests (no credentials needed): grant-JWT
  claims (decoded and checked against the spec), the full token flow and
  its cache against a local mock endpoint, melding XSD validity.
- Requires real test credentials (next step, blocked on client
  registration): live validation round-trip, delegation, submission.
