# Betalinger til selvstendig næringsdrivende (tidligere RF-1321)

Tredjepartsopplysninger til Skatteetaten om hva en næringsdrivende har
kjøpt av tjenester fra selvstendig næringsdrivende **uten fast
forretningssted**. Ett beløp per mottaker per inntektsår, levert innen
**15. februar** året etter. Den første som betyr noe for kundene er
15. februar 2027, for inntektsåret 2026. Issue #363; kopien til mottakeren
er #364 (se [Kopien til mottakeren](#kopien-til-mottakeren)).

## Regelverket

Kilder: skatteforvaltningsloven § 7-10 (1) bokstav e og (2), § 7-14,
skatteforvaltningsforskriften §§ 7-10-23 til 7-10-25 og § 7-13-1, og
Skatteetatens rettledning («Betalinger til selvstendig næringsdrivende»,
skatteetaten.no, lest 2026-11-28).

- **Hvem leverer.** Den som har mottatt krav på vederlag for tjenester av
  teknisk, håndverksmessig, juridisk, regnskapsmessig eller annen art
  (forskriften § 7-10-23 (1)). Unntatt er oppdragsgiver uten fradragsrett
  (§ 7-10-23 (2)).
- **Hvem rapporteres.** Selvstendig næringsdrivende som **ikke** driver fra
  fast forretningssted i Norge (§ 7-10-24 (2)). Aksjeselskap og ansvarlig
  selskap rapporteres aldri. Om mottakeren har fast forretningssted, avgjør
  oppdragsgiveren selv, og rettledningen sier at **ved tvil skal det
  rapporteres**. Registrering i Enhetsregisteret eller
  Merverdiavgiftsregisteret avgjør ikke spørsmålet.
- **Beløpet.** «Samlet fakturert beløp eksklusive merverdiavgift» i året
  (§ 7-10-24 (1)). Kreditnotaer trekker fra. Varer levert sammen med
  tjenesten er med, rene varekjøp ikke. Det er ingen nedre grense. Er netto
  0, rapporteres ingenting. Beløpet oppgis i hele kroner, vanlig avrundet.
  API-feltet heter `betaltBeloep`, men forskriften sier fakturert, og
  forskriften gjelder.
- **Identifikator.** Mottakerens organisasjonsnummer når den har ett.
  Ellers fødselsnummer eller D-nummer (§ 7-14 (1)).
- **Korrigering.** Skatteetaten erstatter en oppgave per (inntektsår,
  oppgavegiver, mottaker). En oppgave slettes ved å sende den på nytt med
  beløp 0.
- **Kopi til mottakeren.** Mottakeren skal ha en kopi innen 15. februar
  som sier at opplysningene også er sendt Skatteetaten (§ 7-14 (3),
  § 7-13-1). Ingen form er foreskrevet. Se
  [Kopien til mottakeren](#kopien-til-mottakeren).
- **Nulloppgave.** Ingen plikt funnet. API-et tar `ingenoppgaver`, men
  regnmed sender aldri en.

## Avgjort 2026-11-28

Bekreftet av brukeren før designet ble skrevet:

1. **Beløpet er fakturert eks. mva**, netto etter kreditnotaer, avrundet
   til hele kroner. Netto 0 eller lavere gir ingen oppgave.
2. **Ikke vurderte leverandører gir advarsel, ikke stopp.** De listes på
   oppgavesiden og navngis i bekreftelsen før innsending, men hindrer ikke
   levering.
3. **Identifikator:** organisasjonsnummer, ellers fødsels- eller D-nummer
   lagret på vurderingen og vist maskert. En «ja»-vurdering uten noen av
   dem hindrer levering.
4. **Vurderingen gjelder hele leverandøren.** Det finnes ingen unntak per
   faktura i v1 (husleie, persontransport, rene varekjøp). Det er kundens
   ansvar å vurdere slik at bare tjenestekjøp blir med.
5. **Kopien til mottakeren** er en egen sak (#364), som skal være på plass
   før 15. februar 2027.

## Hva regnmed vet, og hva kunden må si

**Leverandørreskontroen** har det meste: hver leverandør er en part med
navn og eventuelt organisasjonsnummer, og hver faktura og kreditnota er
bokført med parten på leverandørgjeldskontoen (docs/reskontro.md).

**Kunden må si hvem som er selvstendig næringsdrivende uten fast
forretningssted.** Det er en skjønnsvurdering lovgiveren legger på
oppdragsgiveren, og regnmed gjetter den aldri. Den registreres per
leverandør i `contractor_assessment` (migrasjon 0112) som ja eller nei,
med hvem som sa det og når. Tabellen er bare innsetting, og nyeste rad
gjelder. Fødselsnummeret lagres bare for en leverandør uten
organisasjonsnummer, og vises aldri i portalen eller i API-ets
forhåndsvisning (bare fødselsdatoen, og om det er et D-nummer, så
portalen kan kalle det riktig). Det står bare i filen som leveres.

Tre utfall per leverandør med fakturaer i året:

| Vurdering | I oppgaven |
| --- | --- |
| Ja | Ja, med beløpet. Mangler identifikator: oppgaven kan ikke leveres |
| Nei | Nei |
| Ikke vurdert | Nei, men oppført som **ikke vurdert** på siden og i bekreftelsen |

## Tallene

`regnmed-db::contractor_payments::report` leser leverandørreskontroen for
året (bilagsdato i året):

- En postering som **krediterer** leverandøren på en leverandørkonto
  (`reskontro_kind = 'leverandor'`) er en **faktura** når samme bilag
  belaster noe utenfor klasse 2 (en kostnad, en eiendel, mva 2700–2719)
  og ingen penger kom inn (konto 19xx: da er den en tilbakebetaling).
  Migreringen av åpne poster (`migration::import_open_items`, mot 2050) og
  en flytting mellom leverandører belaster ingenting og er ikke årets
  fakturaer. Åpningsbalansen fra SAF-T-importen bærer ingen parter og når
  aldri reskontroen; den importerte historikken (journal IMP) er ekte
  fakturaer og telles.
- En postering som **debiterer** leverandøren er en **kreditnota** bare
  når samme bilag krediterer en kostnads- eller inntektskonto (klasse
  3–8, agio 8060/8160 unntatt) eller mva, og ingen penger gikk ut. Alt
  annet er en **betaling** og telles ikke, også betaling med
  firmakredittkort, via en mellomregningskonto eller ved motregning. En
  faktura som bokføres og betales i samme bilag, telles riktig.
- **Mva** er bilagets egen på 2700–2719. Den deles forholdsmessig hvis
  bilaget har flere leverandører (`regnmed-core::contractor_payments::invoiced_excl_vat`).
  Omvendt avgiftsplikt går i null og trekker ingenting fra.
- Det avrundes til hele kroner per mottaker (50 øre opp), og summen i
  oppsummeringen er summen av de avrundede beløpene.

**Grensene, ærlig sagt:**

- Det som er bokført **uten leverandør**, for eksempel en kostnad ført
  rett fra banken eller et utlegg, ser ikke regnmed. Kunden må føre slike
  kjøp mot leverandørreskontroen for at de skal komme med.
- Vurderingen gjelder hele leverandøren. Kjøper kunden både tjenester og
  rene varer (eller husleie) fra samme selvstendige, kommer alt med.
- Åpne poster migrert mot en motkonto utenfor klasse 2 (standard er
  2050) ville telles som fakturaer.
- Mva leses fra kontoene 2700–2719. Mva bokført på en annen konto blir
  stående i beløpet.
- En reversering av en faktura som var ført mot en balansekonto (for
  eksempel et aktivert arbeid på 1100) trekker ikke fra, siden den ikke
  krediterer en kostnad. Beløpet blir da for høyt, som er den trygge
  retningen: ved tvil skal det rapporteres.
- En levering Skatteetaten avviser, regnes som ikke levert: den kan
  sendes igjen uendret, og den teller ikke når en korrigering avgjør hva
  som skal trekkes tilbake.
- En fil kunden har lastet ned, lagres (se under), men regnmed vet ikke
  om den ble levert. En korrigering trekker derfor bare tilbake det
  **regnmed** har levert.

## Filen

`regnmed-core::contractor_payments::render` lager `Melding`-dokumentet
(JSON) i Skatteetatens OpenAPI 1.0.0, som ligger vendored i
[selvstendig/](selvstendig/). Enhetstestene validerer dokumentet mot
skjemaet med en ekte JSON Schema-validator (`boon`, bare i tester), og
viser at validatoren avviser det Skatteetaten ville avvist: ukjent
leveransetype, negativt beløp, både fødselsnummer og orgnr på samme
mottaker, manglende inntektsår.

- `kildesystem` er `regnmed`. `kontaktinformasjon` er selskapets navn og
  e-post, ikke personens, slik at et nytt forsøk av en annen person gir
  samme bytes.
- `oppgavegiversLeveranseReferanse` er innsendingens id. En nedlastet fil
  får en ny referanse hver gang.

**Last ned** (`GET …/reports/selvstendig?year=&format=fil`, i portalen
under Leverandører → Betalinger til selvstendig næringsdrivende) gir
filen, slik at kunden kan levere uten noen tilgang fra oss. Filen lagres
som en innsending med hendelsen `downloaded` (migrasjon 0113) og står i
listen som «Lastet ned for innsending for hånd», slik at kopiene til
mottakerne lages av nøyaktig de bytene som ble gitt ut. En nedlasting er
ikke et kall til myndighetene og står ikke i registeret over dem, og den
hindrer ikke at samme oppgave sendes inn etterpå.

## Innsending

`POST https://innrapporteringbetalingernaeringsdrivende.api.skatteetaten.no/v1/{inntektsaar}`
med Maskinporten-token for kundens **Altinn-systembruker** (scope
`skatteetaten:innrapporteringbetalingerselvstendignaeringsdrivende`,
Altinn-ressurs `ske-innrapportering-betalinger-selvstendig-naeringsdrivende`)
og en `idempotencyKey`. Svaret er en `Leveransebekreftelse` (`dialogId`,
`forsendelseId`). Det er bevis på levering, ikke på godkjenning.
Testmiljøet er standard (`CONTRACTOR_PAYMENTS_URL` velger et annet), som
for RF-1086.

Samme skinne som a-meldingen og RF-1086:

- **Kundevilkårene først.** Både API-et (`terms::require_accepted`) og
  databasefunksjonen (`terms::may_file`) nekter før selskapet har godtatt
  vilkårene i kraft.
- **Lagret før sendt** (migrasjon 0112, regelen fra 0076). Dokumentet og
  nøkkelen skrives før kallet. Et forsøk uten kvittering sendes på nytt med
  samme bytes og samme nøkkel så lenge tallene er de samme, og leveres
  aldri to ganger. Endres tallene, blir det en ny innsending.
- **Korrigering.** En levert oppgave som er lik dagens, sendes ikke igjen.
  Er noe endret, sendes hele settet på nytt. En mottaker den forrige
  leveransen hadde, men som ikke er med nå, sendes med 0 kr, som er
  Skatteetatens måte å slette en oppgave på. Den står med 0 kr i hver
  senere leveranse også, slik at en levert oppgave kan sammenlignes med
  dagens, men siden lister bare de som trekkes tilbake for første gang.
- **Svaret** hentes fra Dialogporten med «Hent svar» (samme kode som
  RF-1086). Det kommer ikke av seg selv ennå, fordi det ikke finnes noe
  Altinn-abonnement for denne ressursen.
- **Avvikene** står der innsendingen står. Er den avvist, leser
  `GET …/submissions/{sid}/deviations` tilbakemeldingens XML
  (`regnmed-core::contractor_payments::parse_feedback`), og portalen viser
  hvilke oppgaver som ble avvist, med Skatteetatens tekst, veiledning og
  kode, og avvikene for leveransen som helhet. Det er bare den nyeste
  avviste innsendingen som ber om å sende på nytt. Et fødselsnummer i
  tilbakemeldingen går ut som fødselsdato, og `verdiavvik` leses ikke,
  fordi det kan gjenta nummeret. En identifikator som ikke er nøyaktig ni
  sifre, regnes som et personnummer og sendes aldri ut, heller ikke når
  kontrollsifferet er feil. Avvikene lagres ikke; hver visning er et kall
  til Skatteetaten. Derfor hentes de av seg selv bare for den nyeste
  avviste innsendingen, og for eldre med «Vis hvorfor». Testet mot
  tilbakemeldingen for `BENA27118`, vendored som
  [avvist-tilbakemelding-eksempel.xml](selvstendig/avvist-tilbakemelding-eksempel.xml).
- **Registeret.** Hver innsending står i registeret over kall til
  myndighetene (`terms::authority_calls`, skjema `betalinger-selvstendig`).

## Kopien til mottakeren

Skatteforvaltningsloven § 7-14 (3): mottakeren skal ha en kopi av det som
er rapportert om dem, med opplysning om at det samme er sendt
Skatteetaten, innen 15. februar (§ 7-13-1). Issue #364.

**Hva kopien er.** En PDF per mottaker (årsoppgave), laget med samme
håndrullede, deterministiske PDF-skriver som lønnsslippen
(`regnmed-core::contractor_payments::render_copy`): oppdragsgiver,
mottaker (navn og identifikatoren som ble rapportert), inntektsåret, det
rapporterte beløpet i hele kroner og setningen om at det samme er sendt
Skatteetaten. Oppdragsgiverens organisasjonsnummer og navn er de som står
i oppgaven; adressen står ikke der, så den er selskapets adresse i dag.
Som lønnsslippen lagres kopien ikke: innsendingen den lages av er
uforanderlig, så samme innsending gir samme tall for alltid.

**Beløpet leses fra den lagrede innsendingen, aldri fra reskontroen.**
Kopien lages av én bestemt innsending (`…/submissions/{sid}/copies`), og
beløpet er `betaltBeloep` i det lagrede dokumentet. Er bilagene endret
etterpå, står kopien fortsatt på det som ble rapportert (testfestet:
`each_recipient_gets_a_copy_of_what_was_reported_about_them`, sett feile
med en kopi som regnet oppgaven på nytt). Kopier lages bare av en
innsending som er **levert** (og ikke avvist) eller **lastet ned**; en
innsending uten kvittering eller en avvist levering gir ingen kopi.

**Fødselsnummeret** står bare i den personens egen kopi, der det er det
mottakeren skal kontrollere. Listen over kopier viser fødselsdatoen,
e-posten bærer bare PDF-en (ikke nummeret i emne eller tekst), og ingen
andres kopi har det.

**Trukket tilbake (0 kr).** En mottaker som en korrigering sender med
0 kr, får også en kopi, med beløpet 0 kr og en setning om at det trekker
tilbake en tidligere rapportert oppgave. Valgt fordi den som har fått en
kopi med et beløp, ellers ville stått igjen med en kopi som ikke lenger
gjelder. Den er ikke påtvunget: kunden velger selv om den sendes.

**Hvem kopien gjelder.** En post i oppgaven knyttes til leverandøren med
samme organisasjonsnummer, eller (fødselsnummer) til leverandøren
vurderingen med det nummeret står på. Det gir e-postadressen. Deler flere
leverandører organisasjonsnummeret, velges den som er vurdert som
selvstendig; er det ikke nøyaktig én, gjettes det ikke, og kopien må
lastes ned og sendes for hånd. Kopien
adresseres med postens nummer i dokumentet (`{nr}`, fra 0), som aldri
flytter seg fordi dokumentet er uforanderlig.

**Utsendelse** er en uttrykkelig handling, én kopi om gangen, aldri
automatisk: `POST …/copies/{nr}/send` legger e-posten på den felles
e-postskinnen (`regnid.mail.send`, som faktura og purring) til
leverandørens lagrede adresse, med svar-til selskapets egen adresse, og
logger den i `utsendelse` mot innsendingen og postens nummer (migrasjon
0113). Uten adresse nektes det med beskjed om å legge den inn eller laste
ned kopien. Uten NATS_URL er utsendelse av, og portalen sier det. Listen
over kopier viser hver sendt kopi (til, av hvem, når).

**Endepunktene:**

| Endepunkt | Hva |
| --- | --- |
| `GET …/reports/selvstendig/submissions/{sid}/copies` | Postene i innsendingen: navn, orgnr eller fødselsdato, rapportert beløp, e-post, utsendelser |
| `GET …/copies/{nr}` | Kopien som PDF |
| `GET …/documents/{nr}` | Skatteetatens tilbakemelding (PDF/XML), hentet gjennom API-et |
| `POST …/copies/{nr}/send` | Send kopien på e-post |

I portalen: Leverandører → Betalinger til selvstendig næringsdrivende →
Innsendinger → «Kopi til mottakerne». En innsending som en nyere levert
oppgave har erstattet, merkes «erstattet av en nyere», så ingen sender en
kopi med beløp som ikke lenger gjelder uten å se det. En nedlasting er
ikke kjent levert, så den erstatter bare en eldre nedlasting, aldri en
levering.

## Rettigheter

| Hva | Rettighet |
| --- | --- |
| Se vurderingen, oppgaven og innsendingene, laste ned filen og kopiene | `RESKONTRO_LES` |
| Vurdere en leverandør, sende inn, sende kopi til mottakeren | `RESKONTRO_SKRIV` |

Filen bærer fødselsnumre, akkurat som RF-1086-filen bak aksjebokens
lesere. Eksport sperres ikke av et sperret abonnement.

## Bevist i testmiljøet

**Første levering 2026-12-01, godkjent.** Fra test.regnmed.no for
Tenor-selskapet AKADEMISK AKTUELL TIGER AS (311777378, systembruker med
alle sju rettighetene), inntektsår 2026: én mottaker, det syntetiske
enkeltpersonforetaket 311765213, 12 500 kr fra én leverandørfaktura
(bilag 2026-1). Kallet ble tatt imot med systembrukertoken og ga
`Leveransebekreftelse` på ett sekund (innsending
`01a23230-a362-7692-b99d-21b07f6a6d71`, dialog
`01a23230-a7e7-7220-97cc-b045969ae663`, forsendelse
`01a23230-a83e-738e-9c8d-361cef3d34b0`). Svaret lå i Dialogporten knapt
tre minutter etter, hentet med «Hent svar»: «Leveransen er godkjent»,
med tilbakemeldingen som PDF og XML (`tilbakemelding_311777378_BENA27103`),
slik det kommer for RF-1086.

Klienten er også testet mot et axum-mock som svarer med dokumentasjonens
egen `Leveransebekreftelse`
([leveransebekreftelse-eksempel.json](selvstendig/leveransebekreftelse-eksempel.json)).

Scopet ble bestilt 2026-11-27 (SSV-6691) og tildelt (DM-14): Maskinporten
avviste det 2026-11-30, og Skatteetaten rettet det 2026-12-01.

**Korrigering med 0 kr, samme dag, godkjent.** Leverandøren ble vurdert
om til «nei», og «Send korrigering» sendte den samme mottakeren med
`betaltBeloep: 0` (`leveransetype: ordinaer`, innsending
`01a2326b-8939-7a53-be52-e9afa2bd4646`). Skatteetaten la svaret i
**samme dialog** som den første leveransen og godkjente den
(`BENA27106`). Tilbakemeldingens XML viser at oppgaven ble **erstattet,
ikke lagt til**: `antallNyeOppgaver` er 0 (1 i den første). Summen
«Betalt beløp» er 0 på begge sider, men den gjelder bare denne
leveransen, ikke det Skatteetaten nå har registrert. At 0 kr betyr
slettet, er Skatteetatens egen regel; tilbakemeldingen sier ikke ordet.

**D-nummer, samme dag, godkjent.** En leverandør uten
organisasjonsnummer, den syntetiske Tenor-personen HANDLENDE FIOLIN med
D-nummer (dag + 40, og syntetisk måned + 80), ble vurdert som selvstendig
med nummeret lagt inn i portalen, og fakturerte 8 000 kr (bilag 2026-2).
Den tredje leveransen bar to oppgaver: FIOLIN med D-nummeret i `foedselsnummer`
og 8 000 kr, og 311765213 igjen med 0 kr (innsending
`01a2331f-09f1-77e2-a1e5-1fb8db6c2b3f`). Godkjent i samme dialog
(`BENA27111`): `antallOppgaver` 2, `antallNyeOppgaver` 1, ingen avviste
og ingen varsler. Feltet `foedselsnummer` tar altså imot et D-nummer.

**Et avvist svar, samme kveld.** En leverandør med et organisasjonsnummer
som har gyldig kontrollsiffer, men ikke finnes i Enhetsregisteret
(319999906, sjekket 404 i både test- og produksjonsregisteret), ble
vurdert som selvstendig og fakturerte 1 000 kr (bilag 2026-3). regnmed
sjekker bare kontrollsifferet, så oppgaven var leverbar, og kallet ble
tatt imot (`levert`, innsending `01a233b3-6201-7450-8bc5-2d802addaab0`,
sha-b1e8edf0). Under to minutter senere svarte Skatteetaten i samme
dialog **«Leveransen er avvist»** (`BENA27118`), og regnmed satte status
`avvist` fra Dialogporten-svarets `Rejection`. Svaret hadde ett dokument
mer enn et godkjent svar: en `feilliste_…csv` ved siden av PDF og XML,
alle tre hentet gjennom `…/documents/{nr}`. Avvikene:

| Kode | Tekst | Gjelder |
| --- | --- | --- |
| `MAGNET-000018` | Oppgaveeier kan ikke identifiseres | oppgaven for 319999906 |
| `MAGNET-000043` | Leveransen inneholder så mange oppgaver med uidentifiserte oppgaveeiere at vi ikke kan akseptere den | leveransen |
| `MAGNET-000022` | Leveransen inneholder så mange feil at vi ikke kan akseptere den | leveransen |

Én uidentifisert oppgave av tre var nok til å avvise **hele**
leveransen, også de to riktige (`antallAvvisteOppgaver` 1,
`leveransestatus` avvist). `antallNyeOppgaver` 1 i samme svar teller hva
leveransen ville lagt til; siden hele leveransen ble avvist, ble
ingenting registrert. Veiledningen sier «send inn hele leveransen
på nytt». Det stemmer med regnmeds regel om at en avvist levering regnes
som ikke levert, og det ble sett: portalen viser «Avvist av
Skatteetaten» uten kopier til mottakerne, `BENA27111` står fortsatt som
gjeldende, og da leverandøren ble rettet til «nei» (den og bilaget står
igjen i testselskapet som historikk, leverandør 50002), var oppgaven lik
`BENA27111` igjen. Ingenting skulle trekkes tilbake, og «Send» ble
nektet med «allerede levert» før noe kall ble gjort. En ukjent
identifikator avvises altså etter kallet, ikke i det: regnmed kan ikke vite om et
organisasjons- eller fødselsnummer finnes, bare om det er gyldig.

**Tilbakemeldingsdokumentene** hentes gjennom regnmed:
`GET …/reports/selvstendig/submissions/{sid}/documents/{nr}` (`{nr}` er
dokumentets plass i det lagrede svaret, fra 0; `RESKONTRO_LES`, ingen
tilgang gir 404) kaller API-ets eget endepunkt,
`GET /v1/{inntektsaar}/forsendelser/{forsendelseId}/dokumenter/{dokumentId}`,
med innsendingens egen systembruker (samme vei som «Hent svar»), og gir
PDF-en eller XML-en som nedlasting. Adressene Dialogporten oppgir, på
`skatt-test.sits.no/web/…`, er en nettleserflate: et API-kall dit med
samme token får en nettlesersjekk, ikke dokumentet. regnmed bruker dem
bare for de to id-ene på slutten, som må være UUID-er; noe annet nektes
før et kall gjøres. Dokumentet vises aldri på regnmeds egen adresse,
det lastes ned — det er Skatteetatens bytes, ikke våre. Endepunktet ble
lest for hånd 2026-12-01, og samme dag bevist gjennom regnmed i
testmiljøet (sha-0495ae13): et klikk i portalen for 311777378 ga alle
fire dokumentene for `BENA27103` og `BENA27106`, PDF-ene (~118 KB) og
XML-ene (`<tilbakemelding …>`), med 200 fra `…/documents/{nr}`.

**Et feilsvar på selve kallet, 2026-12-02.** En oppgave med ukjent
identifikator gir ikke feil på kallet; den avvises i svaret (over). For å
se Skatteetatens `Feil` sendte vi ett kall utenom regnmed, med
systembrukeren for 311777378 og innholdet i `BENA27111` (leveransen som
gjelder, så et uventet ja hadde ikke endret noe), til `/v1/2025` med
`inntektsaar` 2026 i innholdet. regnmed kan ikke lage den feilen selv:
året i adressen og i dokumentet kommer fra samme sted. Svaret kom med en
gang, HTTP 400 `application/json`, lagret som
[feil-eksempel.json](selvstendig/feil-eksempel.json):

| Felt | Verdi |
| --- | --- |
| `kode` | `GLD_011` «Feil i metadata» |
| `spesifisering[0]` | `GLD_1052` «Inntektsår i path og i innsending er ulike» |
| `korrelasjonsid` | med, til Skatteetatens brukerstøtte |

Det skiller seg fra eksempelet vi hadde laget etter skjemaet: den
overordnede koden er `GLD_011`, ikke `GLD_006` «Feil i request», og
spesifiseringen har verken `sti` eller `angittVerdi`.

**Slik vises feilen** (`regnmed-gov::contractor_payments::CallRefused`).
`Feil` leses til én setning: `melding`, så hver spesifisering med kode
(og `sti` når den finnes), så korrelasjons-id-en til Skatteetatens
brukerstøtte. `angittVerdi` tas aldri med, fordi den kan gjenta et
fødselsnummer. Er svaret ikke en `Feil` (mangler `melding`, er tomt,
eller er en HTML-side fra en gateway), vises «svaret hadde ingen
forklaring» og aldri selve svaret. Svaret slik det kom lagres ved siden
av, som bevis, på innsendingens `failed`-hendelse. Hva brukeren får beskjed om, avhenger av
statusen:

| Status | Beskjed |
| --- | --- |
| 400, 422 | «Skatteetaten avviste oppgaven, og den er ikke levert: …» — feilen ligger i innholdet, rett den og send på nytt |
| andre 4xx (401, 403, 404, 415 …), 5xx | «Skatteetaten tok ikke imot oppgaven (HTTP …): …» — den lagrede oppgaven sendes uendret neste gang |
| ingen svar | det samme, med nettverksfeilen |

En innsending som ikke er levert, viser siste feil som tekst i listen,
ikke bare som verktøytips. Feil lagret før denne endringen står som
rå JSON.

**Systembrukeren må bære ressursen.** Ressursen står i systemets `rights`
(`scripts/altinn-system.py`) og, siden 2026-11-30, i forespørselen kundene
godkjenner (`regnmed-gov::altinn_system_user::RESOURCES`). Kunder som
godkjente regnmed før det, mangler den og må godkjenne en
endringsforespørsel før innsending virker (docs/gov.md); portalen sender
ikke slike ennå.

**Versjon 1.1.0** av OpenAPI-en (upublisert, endret 2026-11-25) legger til
`POST /v2/{inntektsaar}` med `innsenderKontaktinformasjon` (navn og e-post
påkrevd) rundt samme `Melding`. Vi bygger mot den publiserte 1.0.0 og
følger med.
