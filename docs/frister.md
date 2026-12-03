# Frister fra Skatteetaten

**Status** (2026-12-03): **bevist mot testmiljøet** for kjeden —
Maskinporten, systembrukertokenet, rettighetspakken i adressen, lesing og
lagring — men bare med tomme lister, for to testselskaper; testmiljøet
ser ikke ut til å ha fristdata (§4). Tilgangen er gitt i både test
og produksjon (SSV-6690, 2026-12-02); i produksjon står scopet og
Altinn-rettigheten igjen.

Selskapets frister for mva-melding og skattemelding slik Skatteetaten har
dem, vist på Oversikt og brukt til å kontrollere mva-fristene regnmed
beregner selv.

## 1. Kilden

Lest 2026-12-02: Skatteetatens API-dokumentasjon, `docs/api/frister.md` i
[Skatteetaten/api-dokumentasjon](https://github.com/Skatteetaten/api-dokumentasjon),
OpenAPI-spesifikasjonen (SwaggerHub `skatteetaten/frister-api`, versjon
1.0.0) og [tjenestebeskrivelsen for sluttbrukersystemer](https://www.skatteetaten.no/samarbeidspartnere/sluttbrukersystemer/frister-sbs/).

- **To kall**, begge med systembrukertokenet for selskapet og
  rettighetspakken `regnskapssystem` i adressen:
  `GET {base}/regnskapssystem/{orgnr}/kommende?fraOgMed=` (frister fra en
  dato, elleve måneder fram når `tilOgMed` mangler) og
  `GET {base}/regnskapssystem/{orgnr}/forfalte`.
- **Adresser**: `https://frister.api.skatteetaten-test.no/v1` (test) og
  `https://frister.api.skatteetaten.no/v1` (produksjon). `FRISTER_URL`
  velger; uten den brukes TEST — produksjon velges, den faller man aldri
  inn i.
- **Svaret** er gruppert per kilde (`skatt`, `merverdiavgift`), hver med
  sin `status` («OK» eller «Feilet») og sine frister: `tittel`,
  `aktivitetsbeskrivelse`, `aktivitetstype` (`betalingskrav`,
  `rapporteringskrav`, `dokumentasjonskrav`, `registreringskrav`, `ukjent`)
  og `frist`.
- **`404 FRI-007`** betyr «ingen frister funnet for angitt
  organisasjonsnummer». Det er et tomt svar, ikke en feil.
- **Vilkårene for tilgang** (tjenestebeskrivelsen): leverandøren må være
  integrert mot minst ett innrapporterings-API (a-melding, mva-melding
  eller skattemelding), kunden må ha rapportert minst én gang gjennom
  systemet, og opplysningene kan bare hentes på vegne av kunden og brukes
  til å vise dem for kunden i systemet. Leverandøren er databehandler for
  kunden. Tjenestebeskrivelsen setter ingen grense for hvor ofte det kan
  hentes eller hvor lenge svaret kan lagres.
- **Altinn-ressursen** for systembrukeren er `ske-frister` («Frister»).
  `ske-delegeringsplan-frister` («Frister API - På vegne av») er
  Maskinporten-delegeringen en virksomhet gir en leverandør, ikke den
  systembrukeren trenger. For en regnskapsfører gir
  tilgangspakkene `regnskapsforer-med-signeringsrettighet` og
  `regnskapsforer-uten-signeringsrettighet` tilgang.

## 2. Bygget slik

- **Klienten** er `regnmed-gov::deadlines`: de to kallene, og `parse`, som
  leser et svar. Et svar for et annet organisasjonsnummer, eller en frist
  uten dato, forkaster hele svaret — en delvis liste ville fått en frist
  som falt ut, til å se ut som den ikke finnes. En kilde med annen status
  enn OK sies fra om, den vises aldri som en kilde uten frister. Et avslag
  er en `CallRefused` med Skatteetatens egen `Feil` som én setning, som
  for betalinger til selvstendig næringsdrivende (docs/selvstendig.md).
- **Sporet** (migrasjon 0118) er trekkpålegg-mønsteret:
  `deadline_fetch` skrives **før** kallene, `deadline_fetch_outcome`
  etterpå, begge bare innsetting. Ved suksess lagres begge svarene
  ordrett og leses når de vises, så en bedre lesing gjelder også gamle
  svar. En feil lagrer Skatteetatens ord i `detail`, og et svar som ikke
  kunne leses, som bevis. Fristene inneholder ingen personopplysninger,
  bare selskapets organisasjonsnummer.
- **Hva som vises** (`regnmed-db::deadlines::view`) er den nyeste
  vellykkede hentingen, og den nyeste feilen når den er nyere enn den. En
  feilet henting skjuler aldri det som ble hentet før. Et lagret svar som
  en strengere lesing senere avviser, vises som en feil, aldri som «ingen
  frister».
- **Feil som vises**: kundevilkårene, Skatteetatens avslag og et svar som
  ikke kan leses er brukerens sak og kommer tilbake som 400 med teksten
  (`NotFetched`); alt annet er en feil hos oss og gir 500.
- **Kommende frister lagres som de kom.** En frist som har passert siden
  hentingen, blir stående under «kommende» til neste henting flytter den.
  Den daglige hentingen holder dette til ett døgn.
- **Kundevilkårene** sjekkes i `regnmed-db::deadlines::fetch`, så både
  portalen og den daglige jobben stopper når en nyere vilkårsversjon ikke
  er godtatt (docs/vilkar-teknisk.md).
- **Hvem gjør hva**: å lese det som er hentet krever `RAPPORT_LES`, som
  nøkkeltallene. Å hente krever `MVA_SEND`: det er et kall til
  Skatteetaten på selskapets vegne, og den som leverer mva-meldingen er
  den som har noe der å gjøre.
- **Daglig henting** (`deadline_fetch`, docs/jobs.md): den første
  vellykkede hentingen fra portalen setter opp jobben. Den kjøres bare når
  selskapet har sin egen godkjente systembruker; Skatteetaten avgjør
  resten (har kunden rapportert gjennom regnmed?) og sier det i svaret.
  Et selskap som hentes gjennom regnskapsførerens klient-systembruker,
  hentes bare når noen trykker «Hent frister», og portalen lover ikke mer.

## 3. Kontrollen av mva-fristene

Nøkkeltallene (docs/rapporter.md) beregner de to neste mva-fristene etter
selskapets terminordning (docs/mva.md). Hver av dem bærer nå
`skatteetaten`:

- `true`: Skatteetatens liste har en frist fra kilden `merverdiavgift`
  samme dag.
- `false`: listen er hentet, men har ingen slik frist den dagen.
- `null`: ingenting er hentet, eller kilden `merverdiavgift` feilet.

Sammenligningen er på dato alene, fordi titlene ikke er dokumentert.
Portalen skriver «bekreftet av Skatteetaten» eller «men Skatteetaten har
ingen mva-frist den dagen» bak fristen i «Til oppfølging». `false` er et
spørsmål, ikke en dom: det kan bety en feil terminordning hos oss, eller
en frist Skatteetaten ikke har lagt ut ennå.

## 4. Prøvd mot testmiljøet

Gjort 2026-12-03, i denne rekkefølgen:

1. `skatteetaten:frister` lagt til Maskinporten-klienten `regnmed-test`
   i Samarbeidsportalen (scopet sto under «Tildelt meg»).
   `scripts/maskinporten-scope-test.py skatteetaten:frister` svarte
   GRANTED, også med `--systemuser 311032240`.
2. `ske-frister` lagt til i `scripts/altinn-system.py` og i
   `altinn_system_user::RESOURCES` i samme endring, `update` kjørt mot
   TT02, og en endringsforespørsel (`change 311032240`) godkjent av
   selskapets daglige leder med TestID. De to listene endres sammen med
   `update`: Altinn avviser en systembrukerforespørsel som ber om en
   rettighet systemet ikke har, så å legge ressursen i `RESOURCES` først
   ville stoppet alle nye tilkoblinger.
3. «Hent frister» for 311032240 på test.regnmed.no. Begge kallene svarte
   200, med begge kildene `OK` og tomme lister:

   ```json
   {"kilder": [{"kilde": "merverdiavgift", "status": "OK", "frister": []},
               {"kilde": "skatt", "status": "OK", "frister": []}],
    "virksomhet": "311032240"}
   ```

   Det stemmer med selskapet: det er ikke mva-registrert i Skatteetatens
   testregister, så det har ingen mva-frister, og
   nøkkeltallenes beregnede mva-frist får `skatteetaten: false`. Et tomt
   svar fra en kilde er altså 200 med en tom liste; `404 FRI-007` er ikke
   sett ennå.

**Andre selskaper med systembruker** har ikke ressursen før de godkjenner
sin egen endringsforespørsel («Oppdater tilgang i Altinn» i portalen,
docs/gov.md «Godkjenning fra portalen»);
til da avviser Skatteetaten hentingen, og avslaget vises på kortet. Det
gjelder i test blant andre 313807487. En regnskapsførers
klient-systembruker kan ikke endres slik — Altinn krever at den slettes
og opprettes på nytt (docs/gov.md) — men pakkene den alt har, gir tilgang
til Frister.

**Prøvd også for 310857734** samme dag, et selskap som er mva-registrert
i Skatteetatens testregister og har levert mva-melding for 5. termin
2026: systembruker godkjent (først med de tre rettighetene fra en
forespørsel fra 2026-11-21, så alle åtte gjennom en endringsforespørsel),
kundevilkårene godtatt, og «Hent frister» svarte igjen 200 med begge
kildene `OK` og tomme lister — også for forfalte. At den leverte 5.
terminen mangler, sier lite (en levert termin har ingenting å gjøre),
men 6. termin (10.02.2027) og skattemeldingen for 2026 manglet også.

**Ikke bevist**: et svar med innhold. Skatteetatens testmiljø ser ikke
ut til å ha fristdata for syntetiske selskaper — API-dokumentasjonen sier
selv at det ikke finnes Tenor-søk for tjenesten — så et svar med frister
kan trolig bare sees i produksjon. Lesingen av et slikt svar er testet
mot dokumentasjonens eksempel (§5), ikke mot et ekte svar.

**Produksjon**: scopet på produksjonsklienten og `ske-frister` på
produksjonssystemet i Altinn når produksjonsintegrasjonen settes opp.

## 5. Testet

- `regnmed-gov::deadlines` (enhetstester): dokumentasjonens eget eksempel,
  en kilde som feilet, sortering, svar som forkastes helt, og at
  `404 FRI-007` er et tomt svar mens et annet avslag blir Skatteetatens
  ord.
- `crates/regnmed-api/tests/grupper/frister.rs` mot en etterligning av de
  to endepunktene: uten oppsett, rettigheter, kundevilkårene (også for
  jobben), et avslag som vises, en vellykket henting med
  systembrukertokenet og `fraOgMed` = i dag, nøkkeltallenes `skatteetaten`
  (`null`, `true` og `false`), den daglige planen og at begge kallene står
  i vilkårenes §7.1-register uten feilteksten. Testen er sett feile med
  FRI-007-håndteringen slått av.
