# Testoppsummering: årsregnskap til Regnskapsregisteret

Brønnøysundregistrene krever at et sluttbrukersystem oppsummerer testen
før det tas i bruk i produksjon: hva som er testet, status etter testen og
en oversikt over feil og mangler («Test og produksjon» i
[Brønnøysunds dokumentasjon](https://brreg.github.io/docs/apidokumentasjon/regnskapsregisteret/maskinell-innrapportering/test-og-produksjon/)).
Oppsummeringen sendes ikke inn. Den skal kunne legges fram når
Brønnøysundregistrene ber om det. Dette dokumentet er den oppsummeringen.

Den tekniske beskrivelsen står i [aarsregnskap.md](aarsregnskap.md).

| | |
| --- | --- |
| Leverandør | BogenTech AS (935115086) |
| System | regnmed (`systemNavn` «regnmed, versjon …») |
| Skjema | RR-0002 Årsregnskap, appen `brg/aarsregnskap-vanlig-202406` |
| Miljø | TT02 (`brg.apps.tt02.altinn.no`) |
| Testdata | Syntetiske aksjeselskap fra Tenor (311032240 og 310857734) og deres syntetiske daglige ledere, innlogget med TestID |
| Oppdatert | 2026-12-23 |

## Hva som er testet

### Innsending i TT02

Flyten er den Brønnøysunds veiledning beskriver: en person logger inn med
ID-porten, og regnmed oppretter instansen, fyller ut hovedskjema og
underskjema, laster opp notene som vedlegg, validerer, låser (`confirm`) og
signerer (`sign`) med personens token.

| Kjøring | Dato | Resultat |
| --- | --- | --- |
| 1 | 2026-12-05 | Stoppet etter validering. Appen meldte `DataElementFileScanPending` mens notene ble virusskannet, og regnmed leste det som en feil. Rettet: regnmed venter nå på skanningen. |
| 2 | 2026-12-06 | **Hele flyten gikk gjennom.** Instansen ble validert, låst og signert, og Altinn avsluttet prosessen og arkiverte den. Notene ble skannet `Clean`. |
| 3 | 2026-12-06 | **Hele flyten gikk gjennom** for et annet selskap (310857734), med `noteMaskinellBehandling` 10 og 0,5 årsverk (sendt som `0.5`). Signert og arkivert. |
| 4 | 2026-12-23 | **Korrigert årsregnskap** for 310857734, med ordinært utbytte og noter skrevet av regnmed. Ny instans, signert og arkivert. Notene ble skannet `Clean`. |

Tallene i appens PDF av den signerte innsendingen stemmer med hovedboken:
salgsinntekt 120 000, annen driftskostnad 20 000, skattekostnad 22 000,
årsresultat 78 000 overført til annen egenkapital, bankinnskudd 130 000.
I kjøring 4 er årsresultatet disponert med 50 000 til ordinært utbytte og
28 000 til annen egenkapital, og utbyttet står som kortsiktig gjeld.

### Mot skjemaene

- Hver fil regnmed lager, validerer mot JSON-skjemaet appen selv serverer.
- De samme filene validerer med xmllint mot Brønnøysunds publiserte
  XSD-er, både dagens modell og januar 2027-modellen
  (RR-0002_1266-51820 og RR-0002-U_758-51980). Filene som ble sendt i
  andre kjøring, er kontrollert på samme måte.
- Antall årsverk skrives med punktum og høyst to desimaler, slik januar
  2027-modellen krever.
- `systemNavn` følger formatet i designmalen: «Systemnavn, versjon x».

### Automatiske tester

Testene kjøres i CI ved hver endring. De dekker blant annet:

- **Kontoene:** hver konto fra 1000 til 8999 havner på nøyaktig én linje
  i skjemaet, eller avvises.
- **Avrunding:** årsresultatet avviker fra det bokførte med høyst en halv
  krone per linje.
- **Underskudd:** et underskudd vises som udekket tap.
- **Innsendingsflyten** er prøvd mot en etterligning av ID-porten og
  appen:
  - en signering uten svar sendes aldri på nytt;
  - en signering Altinn har godtatt, slettes aldri;
  - appens egen validering stopper før signering;
  - ingen lagret fil inneholder den signerendes fødselsnummer.

Hver av vaktene i innsendingsflyten er sett feile før den ble godtatt.
Hele listen står under «Testet» i [aarsregnskap.md](aarsregnskap.md).

## Status etter testen

Innsending av årsregnskap for **små aksjeselskap uten konsern** virker i
TT02 fra innlogging til arkivert innsending. Funksjonen er satt opp i
produksjon (`AARSREGNSKAP_APP_URL`), men ingen årsregnskap er sendt derfra
per 2026-12-23.

## Feil og mangler

**Funnet og rettet i testen**

- Et vedlegg som virusskannes, ble lest som en valideringsfeil (kjøring
  1). regnmed venter nå på skanningen.
- Kjøring 1 og 2 sendte `noteMaskinellBehandling` 20, verdien fra
  Brønnøysunds Postman-mal. Den gir ikke maskinell saksbehandling, så
  kjøring 3 sendte 10.
- Antall årsverk ble skrevet med komma. Det avvises av januar
  2027-modellen, så det skrives nå med punktum.

**Kjent og åpent**

- **`noteMaskinellBehandling`** må være 10 eller 20. Brønnøysund har ikke
  publisert hva verdiene betyr. Etter det Brønnøysund har bekreftet overfor
  et annet sluttbrukersystem, gir 10 maskinell saksbehandling og 20 ikke.
  Kjøring 3 brukte 10 og gikk gjennom. Om saksbehandlingen faktisk blir
  maskinell, vises ikke i TT02. Verdien er en driftsinnstilling
  (`AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING`), ikke hardkodet, og regnmed
  sender ingenting uten den.
- **`versjon="1.1"`** på underskjemaet: appens modell krever attributtet,
  men det står ikke i de publiserte XSD-ene. regnmed sender det, og appen
  godtok det i kjøring 2.
- **Januar 2027-modellen** er ikke tatt i bruk i TT02 ennå. Filene
  validerer mot XSD-en, men er ikke sendt til en app som bruker den.
- **To innsendinger for samme år:** kjøring 4 viser at en korrigering blir
  tatt imot og arkivert. Hvordan Regnskapsregisteret behandler den mot den
  første innsendingen, vises ikke i TT02.
- **Tilleggsutbytte og ekstraordinært utbytte** har egne linjer i skjemaet,
  og regnmed fyller dem ut, men de er ikke sendt i TT02. Bare ordinært
  utbytte er prøvd (kjøring 4).

**Ikke støttet** (avvises i regnmed, sendes aldri halvt)

- foretak som ikke er små, konsernregnskap, IFRS og oppstilling etter
  funksjon;
- begrenset regnskapsplikt, ideelle organisasjoner, NUF og andre
  organisasjonsformer enn AS;
- årsberetning og bærekraftsvedlegg;
- korrigering etter 31.12. året etter regnskapsåret, eller når neste års
  årsregnskap er sendt fra regnmed. Den sendes i Altinn.

regnmed lager et utkast til notene fra hovedboken. Kunden retter og
godkjenner det, eller legger ved en egen PDF.
