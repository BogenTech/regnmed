# Skattemelding og næringsspesifikasjon (#11)

**Bygget (2026-11-29):** næringsspesifikasjonen for aksjeselskap fra
hovedboken — resultatregnskap og balanse, validert mot Skatteetatens
XSD — som forhåndsvisning i portalen, og klienten som henter gjeldende
skattemelding og validerer hos Skatteetaten.
**Bygget (2026-12-04):** «Godkjenn og send» — en person godkjenner med
ID-porten, arbeideren henter skattemeldingen, får konvolutten kontrollert
av Skatteetaten, og sender den gjennom Altinn-appen
`skd/formueinntekt-skattemelding-v2` (avsnittet «Innsendingen» under).
**Godtatt i TT02 (2026-12-05):** tre syntetiske aksjeselskap sendt fra
test.regnmed.no og kvittert `validertOK`, den sjuende kjøringen uten avvik
og uten merknader (kjøringene står under). Innsendingen er av til
`SKATTEMELDING_APP_URL` settes. Den er satt i produksjon, men
skattemeldingen kan ikke sendes derfra ennå: Skatteetatens scope
`skatteetaten:formueinntekt/skattemelding` legges på ID-porten-klienten når
SSV-7015 er innvilget ([produksjon.md](produksjon.md), avsnitt 2.2 og 5).
Ingen er sendt per 2026-12-24.
**Bygget (2026-12-19, #420):** enkeltpersonforetak — næringsspesifikasjonen
med beregnet personinntekt sendes med innehaverens egen skattemelding som
`ikkeKomplett`, godkjent av innehaveren selv (avsnittet
«Enkeltpersonforetak» under). **Godtatt i TT02 (2026-12-19):** et
syntetisk enkeltpersonforetak sendt fra test.regnmed.no, godkjent av
innehaveren innlogget med TestID, kontrollert uten avvik (`validertOK`)
og sendt, kvittert av Skatteetaten med understatusen «Tilgjengelig»;
næringsspesifikasjonen står i innehaverens skattemelding på
skatt-test.sits.no med beløpene regnmed sendte.

| Del | Status | Hvor |
| --- | --- | --- |
| Næringsspesifikasjon (resultat + balanse) fra hovedboken | bygget, XSD-validert | `regnmed-core::tax_return` |
| Versjonsregister per inntektsår, med kilde | bygget; 2025 dekket, 2026 nektes | `tax_return::VERSIONS` |
| Forhåndsvisning | bygget | `GET /companies/{id}/reports/skattemelding?year=`, Rapporter → Skattemelding |
| Hent gjeldende skattemelding, konvolutt, validering | bygget, kjørt mot TT02 | `regnmed-gov::tax_return` |
| Godkjenning med ID-porten og innsending via Altinn | bygget, godtatt i TT02 2026-12-05 | `regnmed-db::tax_return_filing`, `regnmed-api::tax_return`, migrasjon 0120 |
| ENK: næringsspesifikasjon, personinntekt, innehaverens skattemelding (`ikkeKomplett`) | bygget, godtatt i TT02 2026-12-19 | `BusinessSpecification::for_sole_proprietor`, migrasjon 0147 |
| Selskap med deltakerfastsetting (ANS/DA) | ikke bygget, nektes | — |

## Hvorfor en person må godkjenne

Skatteetaten skriver det selv: validering og innsending av skattemeldingen
gjøres med ID-porten, fordi de må vite hvilket menneske som sendte inn.
Maskinporten bærer bare organisasjonsnummer. Det er samme grunn som for
mva-meldingen (docs/gov.md), og samme løsning gjelder: en person godkjenner
hver innsending med ID-porten rett fra regnmed (docs/mva.md, «Godkjenn og
send»). Mva-flyten ble kjørt mot TT02 uten avvik 2026-11-22 og 2026-11-23.

| Innsending | Skinne |
| --- | --- |
| Mva-melding | ID-porten + Altinn 3-app |
| **Skattemelding + næringsspesifikasjon** | **ID-porten + Altinn 3-app `skd/formueinntekt-skattemelding-v2`** |
| Aksjonærregisteroppgaven, a-melding, skattekort | Maskinporten + Altinn systembruker |

## Scopet på klienten

Godkjenningen må be ID-porten om `skatteetaten:formueinntekt/skattemelding`
i tillegg til `altinn:instances.read` og `.write`. Scopet ble tildelt i
test 2026-11-30 (SSV-6691, DM-30, sammen med `…/skattemelding/eiendom`;
docs/gov.md) og lagt på ID-porten-test-klienten samme dag, og Altinn-ressursen
`app_skd_formueinntekt-skattemelding-v2` ligger i systemets `rights`.

**Sjekket 2026-11-29, før tildelingen:** test-klienten i ID-porten hadde
ikke scopet. En
autorisasjonsforespørsel uten innlogging mot `login.test.idporten.no` med
`scope=openid skatteetaten:formueinntekt/skattemelding` svarer
`error=invalid_scope`, «not registered on client», mens
`skatteetaten:mvameldingvalidering` på samme klient gir vanlig
innloggingsside. Den samme forespørselen sier fra om scopet nå er
registrert; ingenting sendes og ingen logger inn. Det er ikke kjørt på
nytt etter tildelingen, og en innlogging med scopet er ikke prøvd.

## Versjon per inntektsår

Skatteetaten lager én ny versjon av XSD-ene per inntektsår, uten året i
filnavnet. `tax_return::VERSIONS` har én rad per år med kilden for raden.
Et år uten rad gir en hindring i forhåndsvisningen og feil i renderen, ikke
en gjetning (#50).

| Inntektsår | Næringsspesifikasjon | Skattemelding upersonlig | Kilde |
| --- | --- | --- | --- |
| 2021 | v2 | v1 | `docs/informasjonsmodell/Inntektsår 2021/` og `eksempler/2021/` |
| 2022 | v3 | v2 | `docs/informasjonsmodell/Inntektsår 2022/` |
| 2023 | v4 | v3 | `docs/informasjonsmodell/Inntektsår 2023/` |
| 2024 | v5 | v4 | `eksempler/2024/upersonligSkattemeldingOgNaeringsspesifikasjonRequest.xml` |
| **2025** | **v6** | **v5** | **`docs/informasjonsmodell/Inntektsår 2025/uml_naeringsspesifikasjon_v6.pdf` og `uml_skattemelding_upersonlige_v5.pdf`** |
| **2026** | **v7** | **v6** | **tabellen «Oversikt over inntektsår og XSD-versjoner» i [API-dokumentasjonen](https://skatteetaten.github.io/api-dokumentasjon/anvendelsesomraader/skattemelding/skattemelding-innsending?tab=Informasjonsmodeller)** |

Stiene er i
[Skatteetaten/skattemeldingen](https://github.com/Skatteetaten/skattemeldingen),
lest 2026-11-29 (commit `c2a945e6`). API-dokumentasjonen ble lest
2026-12-24, og XSD-ene for 2026 er hentet samme dag (commit `7ddc9500`).
2025 og 2026 er i registeret: eldre år er ikke aktuelle for nye kunder, og
hver rad krever at XSD-en vendores og testes.
`every_year_validates_against_its_official_xsds` rendrer hvert år i
registeret, med skattekostnad og med skatteinntekt, og kjører begge
dokumentene mot årets egne XSD-er.

**Endret fra v6 til v7 av det regnmed skriver:** `permanentForskjell` er
delt i `inntektsoekendePermanentForskjell` og
`inntektsreduserendePermanentForskjell`, og den reduserende står etter
summene. `sumEgenkapital` er flyttet bak seksjonene i `gjeldOgEgenkapital`.
De andre typene regnmed skriver, og alt regnmed skriver i skattemeldingen
(v5 → v6), er uendret. Kodelistene regnmed bruker har de samme kodene i
2025 og 2026.

**Skjermingsrenten for 2026 mangler.** Skattedirektoratet fastsetter den
for enkeltpersonforetak i januar 2027. Til den er lagt inn i `VERSIONS`, får
et enkeltpersonforetak med skjermingsgrunnlag en hindring for 2026, ikke en
rente på null. Et foretak uten skjermingsgrunnlag trenger den ikke.

**2026 er ikke prøvd mot Skatteetaten.** Skjemaene stemmer, men kontrollen
i TT02 har bare sett 2025. Skatteetaten hadde ikke publisert kontrollene
for 2026 (`kontrolldefinisjoner_eksterne_2026.json` var tom 2026-12-23).

## Næringsspesifikasjonen fra hovedboken

`BusinessSpecification::from_ledger` leser samme to saldolister som
årsregnskapet (docs/aarsregnskap.md): året for resultatkontoene og alt fram
til 31.12. for balansen. `render_business_specification` skriver XML-en.

- **Linjene er Skatteetatens kodeliste.** Næringsspesifikasjonens kodeliste
  `{år}_resultatregnskapOgBalanse` er den samme listen SAF-T bruker til
  gruppering (`docs/saft/naeringsspesifikasjon_2025-2026.csv`), og
  kategoriene i listen er seksjonene i XSD-en. Hver linje har `id` og
  `type` lik kodens kontonummer, slik Skatteetaten krever.
- **Kontoer som ikke står i listen** plasseres etter en eksplisitt tabell
  over NS 4102-intervaller (`NS4102` i koden): 4300 varekjøp → 4005,
  6800 kontorkostnad → 6995, 7770 bankgebyr → 7700, 2700/2710 mva → 2740,
  2930/2940 skyldig lønn og feriepenger → 2949, og så videre. Hver
  plassering vises som en advarsel, så den som kontrollerer ser den.
  Nærmeste kode etter nummer brukes **ikke**: det er godt nok som hint i
  SAF-T, men 4300 ligger ved siden av 4295, som er
  beholdningsendring for egenproduserte varer. En konto som ikke dekkes av
  tabellen er en hindring. Tabellen er bevisst smal der valget ikke er
  opplagt: påløpte inntekter (1750–1799) kan høre til 1530 og
  naturalytelser (52xx) til 5300, så de står igjen som hindringer til en
  person har flyttet saldoen.
- **Beløp i kroner med to desimaler**, som næringsspesifikasjonen tillater.
  Øre føres eksakt, ingenting avrundes. Inntekter, egenkapital og gjeld
  vises positive.
- **Hindringer** (forhåndsvisningen viser dem, renderen nekter): året er
  ikke over, året er ikke avsluttet (udisponert resultat), balansen går
  ikke opp, en konto kan ikke plasseres, hovedboken er tom, versjonen er
  ikke bekreftet, eller selskapet er ikke et AS.
- **Virksomhet:** `fullRegnskapsplikt` (et AS er alltid regnskapspliktig,
  rskl. § 1-2) og `oevrigSelskap`. `regeltypeForAarsregnskap` (små foretak
  eller alminnelige regler) er valgfri i XSD-en og settes bare når den er
  oppgitt; det er kundens valg, som i årsregnskapet.
- `skalBekreftesAvRevisor` er `false`. Revisors bekreftelse er et eget steg
  i Altinn-appen og er ikke bygget.

Testene: et lite AS med salg, varekjøp, lønn, renter og skatt rendres til et
låst dokument (`golden_2025.xml`) som valideres mot
`docs/skattemelding/naeringsspesifikasjon_v6_ekstern.xsd` med xmllint, i
enhetstester og CI. Testen er sett feile på et feil elementnavn.
Integrasjonstesten i `tests/grupper/statements.rs` bokfører et år, ser
hindringen før årsavslutningen, ser tallene etter, og sjekker at et medlem
uten `RAPPORT_LES` får 403 og en fremmed 404. Vakten er sett feile.

## Valideringen (bygget, kjørt i TT02)

`regnmed-gov::tax_return` følger Skatteetatens dokumentasjon
(api-dokumentasjon, «Innrapportering skattemelding», lest 2026-11-29):

1. `GET /api/skattemelding/v2/{år}/{orgnr}` henter skattemeldingen
   Skatteetaten har laget (utkast eller fastsatt). Svaret gir
   dokumentreferansen og partsnummeret, som næringsspesifikasjonen bruker
   som `partsreferanse` (det er ikke organisasjonsnummeret).
2. Konvolutten `skattemeldingognaeringsspesifikasjonrequest_v2` bærer
   skattemeldingen med næringsinntekten fylt inn (se under) og
   næringsspesifikasjonen vår, begge base64.
3. `POST /api/skattemelding/v2/valider/{år}/{orgnr}` svarer
   `validertOK` eller `validertMedFeil`, med årsaker, avvik og veiledning.

Vertsnavnet i test er `idporten-api-test.sits.no` (samme som for mva),
overstyrbart med `SKATTEMELDING_API_URL`. Konvolutten valideres mot XSD-en,
og tolkningen av svaret testes mot Skatteetatens eget eksempelsvar
(`docs/skattemelding/eksempel-valideringsrespons-2021.xml`). Kallene er ikke
kjørt mot Skatteetaten ennå, bare mot etterligningen i integrasjonstesten.

**Valgt strategi: komplett innsending.** Den første planen var
«ikke-komplett innsending med valideringstjeneste kun for
næringsspesifikasjon», der personen fullfører skattemeldingen på
skatteetaten.no. Den finnes ikke for et AS. Fjerde kjøring i TT02
(2026-12-04, innsending `01a2413c`) gikk gjennom kontrollen
(`validertOK`) og ble sendt i Altinn, og svaret var `validertMedFeil` med
`kunKomplettTillatt` (kodelisten `avvikskodeVedValidertMedFeil`): Altinn
tar bare `komplett` for et AS. Skatteetatens egne AS-eksempler sender
`komplett`; `ikkeKomplett` står bare i eksemplene for personer og ENK.
Visningen `til-midlertidig-lagret-skattemelding-for-visning-upersonlig`
lagrer bare en visning i 24 timer, den kan ikke fullføres.

Konvolutten er derfor alltid `komplett`
(`regnmed-gov::tax_return::render_request`), og skattemeldingen regnmed
sender er den Skatteetaten fastsetter skatten fra. Det regnmed ikke kan stå
inne for, nektes i stedet for å utelates: forskjellene og
underskuddsårene under, formuesposter som ikke er bokført til
formuesverdi, endringer i egenkapitalen regnmed ikke kan navngi, og det
personen må bekrefte: at selskapet ikke har fremførbart underskudd eller
konsernbidrag, ikke er børsnotert og ikke har ytelser mellom selskapet og
en personlig aksjonær.

**Skattemeldingen kan likevel ikke sendes tom.** Første kjøring i TT02
(2026-12-04) viste at kontrollen nekter en næringsspesifikasjon ved siden
av utkastet Skatteetaten gir ut, som bare har `partsnummer` og
`inntektsaar`: `UP_HAR_NÆRINGSSPESIFIKASJON_MANGLER_SKATTEMELDING`
(«Selskapet mangler skattemelding»). regnmed fyller derfor inn
`inntektOgUnderskudd` slik Skatteetatens eget AS-eksempel gjør:
`naeringsinntekt`, `inntektFoerFradragForEventueltAvgittKonsernbidrag` og
`samletInntekt`, alle lik **resultatet før skattekostnad**, i hele kroner
(`regnmed-core::tax_return::fill_corporate_return`, validert mot
`docs/skattemelding/skattemeldingUpersonlig_v5_ekstern.xsd`).

Det er riktig bare når regnskap og skatt er like. Derfor:

- En konto i Skatteetatens kodeliste som betyr en forskjell mellom regnskap
  og skatt, er en **hindring**, med grunnen: avskrivninger og nedskrivninger
  (6000–6054), representasjon, gaver og kontingenter uten fradragsrett
  (7370, 7440, 7490), tap og gevinst på fordringer, driftsmidler og aksjer,
  gevinst- og tapskonto, fritaksmetoden (8074, 8090, 8091, 8174),
  egenkapitalmetoden (8005, 8105) og utsatt skatt (8321, 8322). Listen er
  `TAX_DIFFERENCES` og gjennomgås med kodelisten hvert år.
- Et år uten overskudd før skatt nektes; underskudd er ikke bygget.
- Har utkastet noe annet enn `partsnummer`, `inntektsaar` og Skatteetatens
  eget `skattemeldingOpprettet`, overskriver regnmed det ikke.
- Tre ting kan ikke ses i hovedboken, og personen **bekrefter** dem når
  innsendingen opprettes, alle påkrevd
  (`regnmed-db::tax_return_filing::STATEMENTS`):
  - `uten_underskudd_og_konsernbidrag`: ikke fremførbart underskudd, og
    verken gitt eller mottatt konsernbidrag;
  - `ikke_boersnotert`: ikke børsnotert eller heleid av et børsnotert
    selskap;
  - `uten_ytelser_mellom_aksjonaer_og_selskap`: ingen ytelser mellom
    selskapet og en personlig aksjonær eller nærstående som skal
    rapporteres. Skatteetatens hjelpetekst er «Skal selskapet rapportere
    opplysninger om ytelser mellom selskap og personlig aksjonær …», og
    næringsspesifikasjonens `andreForhold` lister hva det er: lån,
    sikkerhetsstillelse, realisasjon og utleie, og utdelt utbytte.

  Bekreftelsene lagres i `opprettet`-hendelsen, og arbeideren sender ikke
  en innsending som mangler én av dem. De to siste blir svarene i
  `opplysningOmSkattesubjekt` (`erBoersnotert` og
  `harYtelseMellomAksjonaerEllerNaerstaaendeOgSelskapEllerSelskapetsDatterselskap`,
  begge `false`). Stemmer ikke alle tre, leveres skattemeldingen på
  skatteetaten.no.

**Formue og gjeld.** Et AS betaler ikke formuesskatt, men Skatteetaten
verdsetter aksjene i selskapet ut fra formuen i skattemeldingen (sktl.
§ 4-12). regnmed fyller inn `formueOgGjeld` per 31.12 fra balansen: ett
`formuesobjekt` av typen `formuesobjektIkkeOmfattetAvVerdsettingsrabatt`
(fra `2025_formuesobjekttypeUpersonligSkattepliktig`) lik omløpsmidlene, og
`gjeld/annenGjeld` lik langsiktig og kortsiktig gjeld, i hele kroner,
**uten utbyttet årsavslutningen satte av** (ingen skylder det før
generalforsamlingen har vedtatt det året etter), og
summene Skatteetaten avleder og sammenligner:
`samletVerdiFoerEventuellVerdsettingsrabatt`, `samletGjeld` og
`verdsettingAvAksje/samletVerdiBakAksjeneISelskapet` (formue minus gjeld;
utelatt når den ikke er positiv, fordi regelen for en negativ verdi ikke er
sett). Uten dem svarte Skatteetaten `manglerSkattemelding` på alle tre
(femte kjøring, under). Det stemmer bare der bokført
verdi er formuesverdien, altså penger, fordringer og gjeld. En saldo på
anleggsmidler (10xx–13xx), varelager (14xx), finansielle investeringer
(18xx) eller avsetninger for forpliktelser (21xx) er en **hindring**:
driftsmidler og aksjer har verdsettingsrabatt og egne regler, og en
avsetning er ikke gjeld. Forskuddsbetalte kostnader og opptjente inntekter
(17xx) regnes som fordringer, slik Skatteetatens kodeliste fører dem (1570
andre kortsiktige fordringer). Det samme er negative
omløpsmidler eller negativ gjeld, også når gjelden er negativ fordi en
gjeldskonto har debetsaldo (for eksempel mva til gode): det nektes heller
enn å omklassifiseres.

**Kundefordringer har sin egen spesifikasjon.** Kundefordringer (1500) og
opptjente, ikke fakturerte inntekter (1530) føres både som balanselinjer og
i `spesifikasjonAvOmloepsmiddel/spesifikasjonAvSkattemessigVerdiPaaFordring`,
med skattemessig verdi lik pålydende og null konstatert tap, slik
Skatteetatens eget eksempel gjør det (2023, «H SDF med to personlige
deltakere»). Uten spesifikasjonen holdt kontrollen 1500-linjen utenfor
omløpsmidlene og meldte summene som `avvikNaeringsopplysninger` (TT02
2026-12-19, ENK 313200361: 160 000 kr mottatt, 110 000 kr beregnet). Ingen av
AS-kjøringene hadde kundefordringer, så feilen gjaldt dem også. En
avsetning til tap (158x) er en **hindring**: da regnes den skattemessige
verdien etter sktl. § 14-5 (4) e av to års tap og kredittsalg, og det gjør
ikke regnmed. Tap konstatert i fjor (7830 forrige år) leses ikke; et slikt
tap ville gitt nedskrivning, så det som sendes er da en for høy verdi,
aldri en for lav. Nedskrivningen for nyetablert virksomhet kreves ikke. Negative kundefordringer (en kunde har betalt på forskudd) er også en hindring: beløpet hører hjemme i gjeld (2900).

En innsending fra før bekreftelsen fantes kan ikke
godkjennes; den avbrytes eller erstattes av en ny.

**Skattekostnaden tilbakeføres.** Andre kjøring i TT02 (samme dag) viste
at Skatteetaten regner næringsinntekten selv ut fra næringsspesifikasjonen
og sammenligner: uten forskjeller ble den årsresultatet, 117 000 kr, mot
skattemeldingens 150 000 kr (`avvikSkattemelding`), og
`N_AVVIK_TILBAKEFØRT_SKATTEKOSTNAD` krevde skattekostnaden tilbakeført.
Næringsspesifikasjonen fører derfor skattekostnaden som permanent forskjell
(`positivSkattekostnad`, eller `negativSkattekostnad` når den er negativ,
fra `{år}_permanentForskjellstype`) med `sumTilleggINaeringsinntekt`, og
`beregnetNaeringsinntekt` med `skattemessigResultat` og det fordelte
resultatet, alle lik resultatet før skatt. Andre forskjeller kan ikke
oppstå, fordi `TAX_DIFFERENCES` nekter året.

**Egenkapitalavstemmingen** (`N_EGENKAPITALAVSTEMMING_MANGLER`): inngående
egenkapital, endringene i året og utgående egenkapital. regnmed regner
endringen fra bevegelsen på 20xx i året og navngir den med typer fra
`2025_egenkapitalendringstype` (listen for 2026 er lik). Utbyttet leses fra
bevegelsen på 2800 i hovedboken, og typen fra utbyttevedtakene: `avsattEllerForventetUtbytte`,
`tilleggsutbytte` og `ekstraordinaertUtbytte`. Vedtok generalforsamlingen
et annet beløp enn avsatt, blir forskjellen `annenNegativEndringIEgenkapital`
eller `annenPositivEndringIEgenkapital`. Resten er `aaretsOverskudd` (eller
`aaretsUnderskudd`), som årsavslutningen disponerer til 2050, og
`kontantinnskudd`, økning på 2000 aksjekapital og 2020 overkurs (stiftelse
og kapitalforhøyelse). Inngående egenkapital er utgående minus årets
bevegelse; en åpningsbalanse datert i året (manuell, eller SAF-T-historikk
som starter etter 1.1) regnes som utgangspunktet, ikke som en endring. Er
egenkapitalen endret på noen annen måte, for eksempel ved konsernbidrag, er det
en **hindring**: typen står ikke på noen konto. Det samme gjelder
aksjekapital eller overkurs ført i et bilag uten bankkonto (19xx): det er
konvertert gjeld, tinginnskudd eller fondsemisjon, ikke kontantinnskudd
(`regnmed-db::tax_return_filing::business_specification`). regnmed skriver
`utgaaendeEgenkapital` som kontroll, og `sumTilleggIEgenkapital`
(kontantinnskudd og overskudd) og `sumFradragIEgenkapital` (underskudd og utbytte)
som de andre avledede summene. Skatteetaten regner dem ut selv, men sjette
kjøring viste at en tom `sumTilleggIEgenkapital` gir et avvik;
`sumFradragIEgenkapital` skrives likt, og ble godtatt med utbytte i åttende
kjøring. Med underskudd er den ikke prøvd i TT02.

**Femte kjøring i TT02** (2026-12-05, innsending `01a2435e`, 314048679,
inntektsår 2025) var den første som ble godtatt: komplett, kontrollert,
sendt i Altinn og kvittert `validertOK` etter 49 sekunder. Svaret hadde
ingen feil, bare `avvikEtterBeregning` av typen `manglerSkattemelding` for
de tre avledede summene over (Skatteetatens tall var like regnmeds) og
merknadene `N_EGENKAPITALAVSTEMMING_MANGLER` og
`N_MANGLER_OPPLYSNINGER_OM_SELSKAPET` (`merknadStandard`). Summene,
egenkapitalavstemmingen og svarene om selskapet er fylt inn siden.

**Sjette kjøring i TT02** (2026-12-05, innsending `01a2457e`, 310857734,
inntektsår 2025) var en ny innsending for et annet selskap. 2025 for
314048679 var allerede levert, og regnmed sender ikke samme år to ganger.
Selskapet fikk et lite, lukket år: aksjekapital 30 000 kr innbetalt til
bank, 120 000 kr i inntekt, 20 000 kr i husleie og årsavslutning med
22 000 kr i skatt. Innloggingen ble gjort med selskapets syntetiske
daglige leder (TestID). Kvittert `validertOK` etter 68 sekunder **uten
merknader**: de fem fra femte kjøring var borte, og innskuddet var den
første kjøringen med `kontantinnskudd`. Eneste avvik var
`manglerNaeringsopplysninger` på `sumTilleggIEgenkapital`, der
Skatteetatens tall (108 000 kr, innskudd pluss resultat) var likt
regnmeds. Summen fylles inn siden.

**Sjuende kjøring i TT02** (2026-12-05, innsending `01a2460f`, 311032240,
inntektsår 2025, image sha-65c30fbf) gjentok sjette kjøring med
`sumTilleggIEgenkapital` utfylt, for et tredje selskap med samme lille år
(innskudd 30 000 kr, inntekt 120 000 kr, husleie 20 000 kr, skatt
22 000 kr). Innloggingen ble gjort med selskapets syntetiske daglige
leder. Kvittert `validertOK` etter 58 sekunder **uten avvik og uten
merknader**, og Skatteetatens beregnede skatt (22 000 kr) var lik
skattekostnaden i årsavslutningen. Dette er den første innsendingen der
svaret ikke har noe å utsette.

**Åttende kjøring i TT02** (2026-12-24, innsending `01a2a71e`, 311777378,
inntektsår 2025, image `sha-fe264b80`) var den første med **utbytte**: samme
lille år som før, men årsavslutningen avsatte 50 000 kr i foreslått utbytte.
Innloggingen ble gjort med selskapets syntetiske daglige leder. Kvittert
`validertOK` etter 45 sekunder **uten avvik og uten merknader**. Endringen
gikk som `avsattEllerForventetUtbytte`, og Skatteetatens tall var like
regnmeds: `sumFradragIEgenkapital` 50 000, `sumTilleggIEgenkapital` 108 000 og
`utgaaendeEgenkapital` 58 000. Utbyttet er ikke med i den skattemessige
gjelden (22 000 kr), og beregnet skatt var 22 000 kr.

Næringsspesifikasjonen fører nå alltid `regeltypeForAarsregnskap`: XSD-en
tillater å utelate den, kontrollen gjør det ikke
(`N_REGELTYPE_AARSREGNSKAP_MANGLER`). Personen oppgir reglene når
innsendingen opprettes (`smaa_foretak`, samme felt som for årsregnskapet);
valget lagres i `opprettet`-hendelsen og er del av `grunnlag`, så et
annet valg er en ny innsending.

## Innsendingen

Samme regel som for mva-meldingen og årsregnskapet: **det som sendes,
lagres før det sendes, og et usikkert steg gjentas aldri i blinde.**
Innsendingen og alle filene er innsettings-bare (migrasjon 0120), hver fil
med en SHA-256 som databasen selv regner ut, og status regnes ut av
hendelsene.

| Steg | Hva skjer | Lagret |
| --- | --- | --- |
| 1. Godkjenn | Personen ser næringsspesifikasjonen og inntekten, formuen og gjelden som fylles inn, oppgir reglene for årsregnskapet, bekrefter at selskapet ikke har underskudd fra tidligere år eller konsernbidrag, ikke er børsnotert og ikke har ytelser mellom selskapet og en personlig aksjonær, og trykker «Godkjenn og send». | `grunnlag`: næringsspesifikasjonen med `partsreferanse` 0; `opprettet` med `smaaforetak` og de tre bekreftelsene. Inntekt, formue og gjeld regnes fra samme hovedbok, som må være uendret ved kontrollen. |
| 2. ID-porten | Personen logger inn med scopet `skatteetaten:formueinntekt/skattemelding` og `altinn:instances.*`, nivå høyt. Bare den som startet innloggingen kan fullføre den. | hendelsen `godkjent` med ID-portens parvise `sub`, aldri fødselsnummeret |
| 3. Hent og kontroller | Arbeideren henter skattemeldingen Skatteetaten har laget, setter Skatteetatens partsnummer inn i næringsspesifikasjonen, fyller inn inntekt, formue og gjeld i skattemeldingen, bygger konvolutten (`komplett`) og sender den til Skatteetatens kontroll, med personens eget ID-porten-token. | `konvolutt` og `validering`, før noe finnes i Altinn |
| 4. Avvik | `validertMedFeil` stopper innsendingen. Ingenting er sendt. | hendelsen `avvik` med årsak, avvik og veiledning |
| 5. Altinn | Instans med `inntektsaar`, konvolutten som `skattemeldingOgNaeringsspesifikasjon` (`text/xml`, `filename=skattemelding.xml`, som Skatteetaten skriver), `Utfylling` → `Bekreftelse`. Kallene bærer Altinn-tokenet personens ID-porten-token ble vekslet til. | instans-id før første opplasting |
| 6. Bekreft | `confirm` i `Bekreftelse` er steget som leverer. Det noteres før det sendes, og en bekreftelse uten sikkert svar sendes aldri igjen: utkastet slettes, eller innsendingen står som uavklart til en person har sjekket Altinn. | `bekrefter`, så `sendt` |
| 7. Svar | Skatteetaten legger `tilbakemelding` på instansen etter noen minutter. Altinn-tokenet holdes forseglet så lenge det gjelder, og arbeideren henter svaret hvert tiende sekund; et svar som kommer senere, hentes ved en ny innlogging (portalen tilbyr den etter 30 minutter). Et svar som leses som en avvisning, lukker innsendingen som `avvist`, og året kan da sendes på nytt; alt annet er `kvittert`. | `tilbakemelding` og `kvittering` (instansen som JSON) |

Prosessen er lest fra appen i TT02 2026-12-04 og ligger i
`docs/skattemelding/altinn/` (`applicationmetadata.json` fra
`…/api/v1/applicationmetadata`, `process.bpmn` fra `…/api/v1/meta/process`):
`Task_1` Utfylling → `Task_2` Bekreftelse (`confirm`) → `Task_3`
Tilbakemelding → slutt. `Task_2Revisor` tas bare når instansen sier
`skalBekreftesAvRevisor`, som regnmed aldri setter.

**Hva som hindrer innsendingen, og hvorfor:**

- Regnskapet endres etter godkjenningen: næringsspesifikasjonen regnes ut
  på nytt og sammenlignes med `grunnlag` før kontrollen, før opplastingen
  og før bekreftelsen. Ulik betyr avbrutt, og utkastet slettes.
- Én skattemelding per inntektsår fra regnmed. Etter `sendt` gjøres
  endringer på skatteetaten.no.
- Personen mangler rett i Altinn: 401/403 gir en melding om hvem som kan
  godkjenne. Rollene Altinn krever for skattemeldingen er Skatteetatens.
- Skatteetaten nekter å gi ut skattemeldingen: meldingen siterer
  Skatteetatens egen begrunnelse, for eksempel «Skatteplikt ikke
  registrert», i stedet for å gjette på en manglende rett.
- **`klargjoerpart` gjelder bare upersonlige parter.** For en person
  svarer den `PART_TYPE_ER_IKKE_STOETTET` (TT02 2026-12-19, ENK 313613739),
  og innsendingen feiler med «Skattemeldingen er ikke tilgjengelig ennå».
  Et ENK prøves derfor med en Tenor-person som alt har et utkast for
  året (Tenor: `tenorRelasjoner.testinnsendingSkattPerson`).
- **Testmiljøet har ikke utkast for de fleste testparter.** Første kjøring
  i TT02 (2026-12-04, 314048679, inntektsår 2025) fikk 403 «Skatteplikt ikke
  registrert» ved hentingen. Skatteetatens svar er
  `POST /api/skattemelding/v2/klargjoerpart/{år}/{orgnr}` med personens
  ID-porten-token: det gjør parten klar, og utkastet kommer noen sekunder
  etter `{"status":"OK"}`
  ([api-dokumentasjon](https://github.com/Skatteetaten/api-dokumentasjon/blob/main/docs/api/innrapportering-skattemelding-klargjoer-part.md)).
  Arbeideren gjør det selv, én gang, og venter inntil 40 sekunder på
  utkastet, men **bare** når `SKATTEMELDING_API_URL` er Skatteetatens
  testvert. I produksjon endrer regnmed aldri noe hos Skatteetaten uten at
  en person har bedt om det, så der står 403-en som den er.

**Avklart i TT02:** kontrollen godtar en komplett skattemelding med bare
inntekt, formue og gjeld, og `tilbakemelding` ved godkjent innsending er et
valideringssvar med `validertOK`, eventuelle `avvikEtterBeregning` og
merknader (femte kjøring, 2026-12-05). Ved avvisning er det samme svar med
`validertMedFeil`, og innsendingen står da som `avvist`.

**Ikke prøvd:**

- **Bekreftet utenfor regnmed.** Finner arbeideren instansen ferdig
  bekreftet uten at regnmed sendte `confirm`, er den bekreftet direkte i
  Altinn. `sendt` får da ikke noe navn (`utenfor_regnmed`), for regnmed vet
  ikke hvem som gjorde det.
- **Hvilken rolle i Altinn som kreves** for å levere skattemeldingen for et
  AS, og om en regnskapsfører når klientens skattemelding.

**Slå på:** `SKATTEMELDING_APP_URL`
(`https://skd.apps.tt02.altinn.no/skd/formueinntekt-skattemelding-v2` i
test) på API-et og arbeideren, i tillegg til ID-porten-oppsettet
mva-meldingen bruker. `SKATTEMELDING_API_URL` er standard
`https://idporten-api-test.sits.no`. Variabelen er med vilje **ikke** lagt
inn i `deploy/`: settes den i testklyngen, kan hvem som helst med
`SKATTEMELDING_SEND` sende til TT02.

### API

| Endepunkt | Rett |
| --- | --- |
| `GET /companies/{id}/reports/skattemelding?year=` | `RAPPORT_LES` |
| `GET /companies/{id}/tax-return-filings?year=` | `RAPPORT_LES` |
| `POST /companies/{id}/tax-return-filings` (AS: `{year, smaa_foretak, uten_underskudd_og_konsernbidrag, ikke_boersnotert, uten_ytelser_mellom_aksjonaer_og_selskap}`; ENK: `{year, uten_regnskapsplikt, annen_naering, hele_inntekten_til_innehaveren, drevet_hele_aaret, erstatter_mellomlagrede_endringer}`) | `SKATTEMELDING_SEND` |
| `GET …/tax-return-filings/{fid}` | `RAPPORT_LES` |
| `POST …/tax-return-filings/{fid}/authorize` | `SKATTEMELDING_SEND` |
| `POST …/tax-return-filings/{fid}/approve` | `SKATTEMELDING_SEND` |
| `POST …/tax-return-filings/{fid}/abandon` | `SKATTEMELDING_SEND` |
| `POST …/tax-return-filings/{fid}/close-unresolved` | `SKATTEMELDING_SEND` |
| `GET …/tax-return-filings/{fid}/files/{navn}` | `RAPPORT_LES` |

`SKATTEMELDING_SEND` ligger i rollene `bokforing` og `admin`, og den kan
ikke gis til en maskin eller en egendefinert rolle: innsendingen må kunne
tilskrives en person ([auth.md](auth.md)).

**Testene** (`crates/regnmed-api/tests/grupper/tax_return_filing.rs`)
kjører hele veien mot etterligninger: kontrollert konvolutt er lagret
konvolutt er opplastet konvolutt, skattemeldingen får bare inntekten,
formuen og svarene om selskapet lagt til, konvolutten er `komplett`, en
innsending uten én av de tre bekreftelsene nektes, og en innsending fra før
de fantes kan ikke godkjennes, næringsspesifikasjonen skiller seg fra `grunnlag` bare i
partsnummeret,
Skatteetatens API får personens token og Altinn bare det vekslede, en
kontroll med avvik når aldri Altinn, en bekreftelse uten svar sendes ikke
igjen (vakten er sett feile), et sent svar hentes ved ny innlogging, og
rettighetene holder.

## Enkeltpersonforetak (#420)

Et ENK har ingen egen skattemelding. Næringsspesifikasjonen leveres med
**innehaverens personlige skattemelding**, og Skatteetaten og Altinn
adresserer den med innehaverens fødselsnummer, ikke organisasjonsnummeret:
instansen opprettes med `instanceOwner.personNumber`, og dokumenttypen er
`skattemeldingPersonlig` (Skatteetatens
[api-dokumentasjon](https://github.com/Skatteetaten/api-dokumentasjon) og
eksemplene i `Skatteetaten/skattemeldingen`).

**`ikkeKomplett`, ikke `komplett`.** En persons skattemelding har mye
regnmed ikke vet noe om (lønn, bolig, bank utenfor foretaket, fradrag), så
regnmed sender Skatteetatens utkast urørt sammen med næringsspesifikasjonen,
og innehaveren sjekker og sender selv på skatteetaten.no. Status `sendt` og
`kvittert` betyr derfor at utkastet er levert, **ikke at skattemeldingen er
levert**, og portalen sier det. En `ikkeKomplett` får heller ikke noe
svardokument i Altinn-instansen, slik en `komplett` får: Skatteetaten
setter instansens understatus (`status.substatus.label`) til
«Tilgjengelig» når utkastet er klart for innehaveren
(`docs/test/testinnsending/person-enk-2022.ipynb` i
`Skatteetaten/skattemeldingen`), og det er kvitteringen for et ENK;
«Avvist» gjør innsendingen avvist. Instansen lagres som `kvittering`; en
annen understatus logges og venter videre. Skatteetaten skriver at en ny `ikkeKomplett`
erstatter den forrige, og at endringer innehaveren har mellomlagret på
skatteetaten.no blir overskrevet; innehaveren må bekrefte det før
innsendingen opprettes. Fristen er 31. mai, som for aksjeselskap: en
personlig skattepliktig med næringsinntekt har den samme fristen (sktfvf. § 8-2).

**Bare innehaveren godkjenner.** Skattemeldingen er personens egen, så en
regnskapsfører eller en annen bruker med `SKATTEMELDING_SEND` kan ikke
godkjenne for innehaveren. Ved godkjenningen leses `pid` fra ID-porten, og
fødselsdatoen i nummeret (`regnmed-core::nin::birth_date`, også D- og
syntetiske nummer) må være innehaverens fødselsdato i Enhetsregisterets
rolleregister (`/enheter/{orgnr}/roller`, rolle `INNH`). Registeret har bare
fødselsdatoen, så en person med tilgang til foretaket og samme fødselsdato
som innehaveren slipper gjennom. Det er grensen for kontrollen, og
utkastet som da sendes, er likevel ikke levert før innehaveren selv
sender den på skatteetaten.no.

**Fødselsnummeret lagres bare forseglet, og bare kort.** Det ligger kryptert
ved siden av ID-porten-tokenet i `tax_return_filing_grant.sealed_national_id`
(migrasjon 0147) til arbeideren har opprettet instansen og byttet til
Altinn-tokenet, og slettes da. Det står aldri i hendelsene, filene eller
loggene; testen leter etter det i alt som lagres.

**Hva næringsspesifikasjonen inneholder for et ENK**
(`BusinessSpecification::for_sole_proprietor`):

- Resultat og balanse som for AS, men `regnskapspliktstype`
  `ingenRegnskapsplikt` og `virksomhetstype` `enkeltpersonforetak`, uten
  `regeltypeForAarsregnskap`. Skatteetaten regner da selv ut formue og
  gjeld til skattemeldingen (`samletGjeldOgFormuesobjekter` utelates).
- Egenkapitalavstemmingen med årets privatuttak (2060) som `privatkonto`
  og privat innskudd (2065) som `kontantinnskudd`. Andre endringer i
  egenkapitalen er en hindring.
- `fordeltBeregnetNaeringsinntekt` og `beregnetPersoninntekt` med hele
  inntekten på innehaveren (andel 100 %, `annenNaering`). Personinntekten
  er næringsinntekten minus kapitalinntekter (finansinntekter unntatt
  forsinkelsesrente på kundefordringer, som hører til virksomheten) minus
  skjermingsfradraget. Skjermingsgrunnlaget er gjennomsnittet av inngående
  og utgående kundefordringer (150x, 158x) minus leverandørgjeld (24xx),
  så minus foretaksgjeld (22xx, 238x), aldri under null; renten er
  4,6 % for 2025 (Skatteetaten, «Skjermingsrente for aksjer og
  enkeltpersonforetak»), lagret i versjonsregisteret med kilden.

**Nektes i første versjon, med begrunnelse i forhåndsvisningen:**
finanskostnader (renter på foretaksgjeld skal behandles ulikt etter om
gjelden er hos en finansinstitusjon, og regnmed skiller dem ikke),
skattekostnad (ENK betaler skatt gjennom innehaveren), anleggsmidler og
varelager (som for AS). Innehaveren bekrefter ved opprettelsen at foretaket
ikke har regnskapsplikt, at næringen ikke er jordbruk, skogbruk, fiske,
reindrift, familiebarnehage eller skiferproduksjon, at ingenting skal
fordeles på ektefelle, og at foretaket var i drift hele året. Det siste
fordi Skatteetaten reduserer skjermingsfradraget for månedene foretaket
ikke var i drift (`antallMaanederDrevetIAar`, som regnmed fyller ut med 12);
et foretak startet eller avviklet i løpet av året leverer på
skatteetaten.no.

**Testene:** `tax_return::tests::a_sole_proprietor_gets_personinntekt_and_privatkonto`
regner personinntekt og skjermingsfradrag for hånd og validerer mot XSD;
`tax_return_filing::a_sole_proprietor_files_with_the_owners_own_return`
går hele veien mot etterligningene (fødselsnummer mot API-et og Altinn,
`ikkeKomplett`, utkastet urørt, nummeret ingen steder i det som lagres),
og `only_the_owner_approves_a_sole_proprietors_return` nekter en annen
person (vakten er sett feile).

**Kjøringene i TT02** (2026-12-19, STRENG REALISTISK KATT FALK, 313200361,
syntetisk innehaver fra Tenor med utkast for 2025; kontantsalg, husleie,
privatuttak 100 000 kr og et kredittsalg på 50 000 kr):

- Første kjøring (innsending `01a28bac`): kontrollen fant
  `avvikNaeringsopplysninger` fordi kundefordringene manglet sin egen
  spesifikasjon (avsnittet «Kundefordringer har sin egen spesifikasjon»
  over). Ingenting ble sendt.
- Andre kjøring (innsending `01a28d71`, etter #520): kontrollert med
  `godkjent: true` på dokumenttypen `skattemeldingPersonligFastsatt`,
  `validertOK`, instans opprettet med innehaverens fødselsnummer og sendt.
  Innlogget som innehaveren på skatt-test.sits.no viste skattemeldingen
  «Næringsspesifikasjonen er rapportert inn fra et regnskapssystem» med
  næringsinntekt 260 000 kr, personinntekt 258 850 kr og formue fra
  næringsvirksomhet 50 000 kr: det regnmed sendte. Innsendingen ble
  likevel stående som `sendt`, fordi arbeideren ventet på et svardokument
  som ikke kommer for `ikkeKomplett`, til Altinn-tokenet gikk ut. Rettet
  ved å lese understatusen (over, #521). Etter rettingen hentet en ny
  innlogging («Logg inn og hent svaret») svaret på samme instans:
  `kvittert`, med `status.substatus` lik `{"label": "Tilgjengelig",
  "description": "Skattemeldingen er tilgjengelig for innsending"}` lagret
  som `kvittering`. Etiketten fra Skatteetatens notatbok stemmer altså med
  TT02.

## Neste steg

1. Innlogging med scopet: gjort i TT02-kjøringene.
2. Innsending i TT02: godtatt uten avvik og uten merknader 2026-12-05
   (sjuende kjøring). **Ingen innsending, heller ikke i TT02, uten
   uttrykkelig godkjenning fra prosjekteieren først.**
3. Versjonene for 2026: bekreftet og bygget 2026-12-24. Gjenstår:
   skjermingsrenten i januar 2027, og en innsending for 2026 i TT02 når
   Skatteetaten åpner året.
4. ENK i TT02: godtatt 2026-12-19 med et syntetisk enkeltpersonforetak
   fra Tenor, innlogget som innehaveren (#420).

## Ikke i målgruppen

ANS/DA leverer selskapsmelding: et annet dokument, andre personer.
Forhåndsvisningen sier fra for alt annet enn AS og ENK. De spesialiserte delene
(kraftverk, petroleum, rederibeskatning, bank og forsikring, IFRS) fylles
ikke ut; kontoer i de kategoriene kan ikke plasseres og blir hindringer.
Skattemessige verdier (`spesifikasjonAvAnleggsmiddel`,
`forskjellMellomRegnskapsmessigOgSkattemessigVerdi`) er valgfrie og ikke
bygget, selv om saldogruppene finnes i `regnmed-db::asset`.

## Årsregnskap til Regnskapsregisteret (#12)

En annen innsending til en annen mottaker (Brønnøysundregistrene), se
docs/aarsregnskap.md.
