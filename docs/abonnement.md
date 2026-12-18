# Abonnement: regnmeds egen kasse

Fram til #65 var regnmed gratis for alle, for alltid — ikke som
beslutning, men fordi ingen hadde bygget noe annet. Dette dokumentet er
forretningssiden: hva et abonnement er, hva det koster, hvordan det
faktureres, og hva som skjer når det ikke betales.

## 1. Prinsippet som ikke er forhandlingsbart

**Hovedboken tas aldri som gissel.** Bokføringsloven pålegger kunden
oppbevaring, og hele tillitshistorien er at regnskapet kan verifiseres
og tas med ut. Derfor:

- Et utløpt abonnement sperrer **endringer** — som en låst periode.
- **Lesing virker alltid.** Rapporter, spesifikasjoner, nedlastinger.
- **Eksport virker alltid.** SAF-T-eksporten er veien ut, og den er
  åpen nettopp når kunden er misfornøyd nok til å ville dra.
- **Styringen av selskapet virker alltid**: tilgang, oppdrag,
  integrasjoner og firmaopplysninger. Et sperret selskap må kunne
  slippe inn den som skal ordne opp, og avvikle det som skal avvikles.
- **Å dokumentere det som alt er bokført virker alltid** (#85).
  `VEDLEGG_SKRIV` står på den åpne siden: bokføringsloven §10 krever at
  bokførte opplysninger er dokumentert, og dokumentasjon kommer
  legitimt i etterkant. En manglende betaling kan ikke hindre den
  bokføringspliktige i å oppfylle en lovpålagt plikt på poster som
  allerede står — et vedlegg fører ingenting nytt inn i regnskapet.
  docs/perioder.md trekker samme grense for LÅSTE perioder.
  `BILAG_LAST_OPP` (innboksen) er bevisst fortsatt sperret: der kommer
  det inn NYE dokumenter som skal bokføres.

Et selskap som er **avsluttet** (docs/personvern.md §5) sperres langs samme
linje, men uavhengig av abonnementet: betaling åpner det ikke, og et nytt
abonnement kan ikke startes før en administrator har åpnet selskapet igjen.
Avslutningen stopper månedsfaktureringen ved neste månedsskifte, og
månedskjøringen hopper over avsluttede selskaper uansett hvilke dekningsrader
de har. Pakkebytte avvises, og en innbetaling gjenoppretter ikke et abonnement
som var sperret før avslutningen (§5.3), heller ikke etter at selskapet er
åpnet igjen. Et kortabonnement må kunden si opp først.

Sperren håndheves i tilgangsvakten (docs/auth.md §3) — én søm, ingen
endepunkter kan glemme den. Skillet mellom «endrer» og «leser» er en
uttømmende match i koden ([`Right::mutates`]), så en ny rettighet tvinges
til å velge side.

## 2. Statusene

Beregnet, aldri lagret (`regnmed-core::abonnement`, ren logikk med
enhetstester):

| Status | Når | Virkning |
| --- | --- | --- |
| `prove` | nytt selskap, ingen dekning, under 30 dager gammelt | alt virker; banner sier når prøvetiden løper ut |
| `aktiv` | en abonnementsrad dekker dagens dato | alt virker |
| `frist` | dekningen (eller prøvetiden) er ute, mindre enn 14 dager siden | alt virker; banner varsler sperredatoen |
| `sperret` | fristen er ute | endringer avvises med forklaring; lesing/eksport/styring virker |

Grensene er eksklusive som overalt ellers (`valid_to` er dagen
dekningen *ikke lenger* gjelder). Fristen regnes fra det seneste av
prøvetidens slutt og siste deknings slutt — et selskap som sier opp
etter to år får 14 dagers frist fra oppsigelsen, ikke fra en prøvetid
som løp ut for lengst.

## 3. Dataene

Migrasjon 0041, tre tabeller med kjente mønstre:

- **`abonnement`** — daterte dekningsrader per selskap
  (mva_terminordning-mønsteret). Hver rad bærer `note` med avtale-/
  vedtaksreferansen. Applikasjonsrollen kan tegne (insert) og avslutte
  (update av `valid_to` alene); ingenting slettes. Selskaper som fantes
  ved innføringen fikk en åpen dekning — pilotkunder sperres ikke av en
  migrasjon.
- **`abonnement_pris`** — prislisten som data, datert, insert-only, med
  kilde per rad (satsregister-mønsteret). Fakturaen bruker prisen som
  gjaldt på faktureringsdagen.
- **`abonnement_faktura_run`** — insert-only kjøringslogg, unik per
  (selskap, år, måned), skrevet i samme transaksjon som fakturaen: en
  måned kan ikke faktureres to ganger, og en feilet fakturering
  etterlater ingen rad og prøves igjen.

## 4. Prisen (pakkevedtak 2026-11-18, i kraft 2026-11-19)

Markedet priser **modulene**: konkurrentene annonserer ~200 kr/mnd og
tar 400–700 når kunden trenger bank, KID, lønn og timer (verifisert
mot prissidene 2026-07-28 — Tripletex «fra 199», men lønn krever Pro
479 + 65/lønnsbruker; Fiken 219 + 69 per modul per bruker; Conta
209/339 årlig fakturert, lønn som tillegg; PowerOffice 425 + 9 kr per
bilag). regnmed angriper strukturen: **alt er inkludert og brukere
koster aldri**. Pakkene skiller på størrelse, ikke på funksjoner:

| Pakke (`slug`) | Pris (eks. mva, per selskap) | Bilag/år | Ansatte i lønn | Integrasjoner | Support |
| --- | --- | --- | --- | --- | --- |
| Liten (`liten`) | **49 kr/mnd** | 150 | 1 | 0 | dokumentasjonen |
| Standard (`middels`) | **129 kr/mnd** | 1 500 | 5 | 3 | e-post |
| Stor (`stor`) | **299 kr/mnd** | 10 000 | 25 | ubegrenset | prioritert |

Bilaggrensen er myk og stopper aldri bokføringen; ansatte og
integrasjoner har en fast grense (§7 «Pakker, tillegg og priser i
konsollen»). Grensene er satt før det finnes kunder å måle mot, og
skal måles på nytt når det er rundt 20 selskaper (#279).

**Hvorfor pakkene byttet akse.** Det første prisvedtaket (2026-07-28,
migrasjon 0042) hadde `basis` 49 kr og `standard` 99 kr, funksjonelt
identiske og bare skilt av e-postsupport. Support er en dårlig
pakkegrense: en rasjonell kunde velger den billigste, så i praksis
betaler alle 49 kr. En pakkegrense må være noe som vokser med kundens
størrelse. Et anslag fra sammenligningssider (Smartbyrå, april 2026,
oppsummert i #279; **ikke verifisert mot leverandørenes egne
prissider**) setter markedets gulv for et betalt regnskapsabonnement
til 150–250 kr, og 450–850 kr med lønn og bank. Standard til 129 kr
er satt under det med alt inkludert, mens Liten til 49 kr beholder
inngangen for holdingselskap, enkeltpersonforetak og sovende AS.

**Eksisterende kunder beholder sin pakke.** `basis` og `standard` er
ikke lenger til salgs, men prisradene står, så et selskap på dem
betaler 49/99 kr videre, uten grenser, også etter et opphold
(grandfathering ved ny `slug`, §7 «Pakker, tillegg og priser i konsollen»).

**Bevisst ikke vedtatt** (#279, brukerbeslutning 2026-12-18):
pionerpris (de første ~100 selskapene på 49/99 for alltid), årspris
(10 måneder for 12 — `interval` finnes på `abonnement_pris`, men ingen
årsrad er lagt inn) og byrårabatt (alternativ H, se under). Hver av dem
er en ny beslutning med egen sak, ikke en rest av denne.

**Mva legges på etter driftsselskapets EGEN registrering**, aldri som
en konstant (`abonnement::utgaende_mva`). Prisene over er eks. mva; er
driftsselskapet registrert i Merverdiavgiftsregisteret på fakturadatoen,
får linjen kode 3 og alminnelig sats fra satsregisteret. Er det ikke
registrert, får linjen kode 7 «Ingen mva-behandling (inntekter)» og
ingen avgift — mval. §11-4 forbyr å oppgi merverdiavgift i
salgsdokumentet når selgeren ikke er registrert, og et beløp som likevel
oppgis skal innbetales til staten. Koden var hardkodet `3` fram til
2026-08-07, skrevet den gangen driftsselskapet tilfeldigvis var
registrert; registreringsstatusen er datert stamdata (#81), og det er
nettopp det som gjør den lesbar per fakturadato. Kode 7 og ikke 6:
«omsetning utenfor merverdiavgiftsloven» er en påstand om VIRKSOMHETEN,
og å selge regnskapsprogram ligger godt innenfor loven — selgeren er
bare under grensen. Det samme oppslaget bestemmer bruttoen Stripe-Prisen
opprettes med, ellers ville kortet blitt trukket 25 % mer enn fakturaen
viser og beløpskontrollen i `bokfor_stripe_betaling` slått ut ved hvert
trekk.

Funksjonelt er pakkene identiske, og skal forbli slik: en
funksjonssperre ville gjeninnført modulmazen vi konkurrerer mot.
Supportnivået håndheves av supportkanalen (et menneske som ser på
pakken), ikke av koden. En prisendring er en ny rad i `abonnement_pris`
med kilde.

Byrået kan nå **betale for klientene** (§8, #423). Bevisst utsatt, med
retning: **byrårabatt** (#279 alternativ H — regnskapsførerne er
distribusjonskanalen, og prisen må formes med de første pilotbyråene,
ikke gjettes); gratisplan
for sovende selskaper (en rad med pris 0 fakturerer ingenting —
mekanismen finnes alt).

## 5. Faktureringen: egen motor, ingen betalingsleverandør

Abonnementsfakturaene utstedes av **regnmeds egen fakturamotor** i
driftsselskapets hovedbok: gap-frie nummer, KID, reskontro, purring —
alt som gjelder kundene gjelder oss. `regnmed abonnement-faktura`
(månedlig CronJob i prod-overlayet; driftsselskapet pekes ut med
`REGNMED_DRIFT_ORGNR`) fakturerer alle selskaper med dekning den 1. i
måneden; kundeparten opprettes fra selskapets orgnr ved første kjøring.
Innbetalingen kommer inn som alle andre — OCR/bank på KID — og lukker
reskontroposten. Purremaskineriet (#29) håndterer resten.

### 5.1 To bruk av Stripe som ikke må forveksles

Setningen «aldri Stripe Billing» over gjelder **vår fakturamotor** —
fakturaene kundene våre sender til *sine* kunder. Den er produktet, og
den skal aldri outsources.

**Abonnementet kundene betaler OSS er en annen sak.** Der er Stripe
leverandøren, og fra 2026-07-30 brukes deres **Subscriptions**: trekket
gjentar seg til noen sier opp, Stripe eier gjentakelsen og
purre-/nyforsøksklokka, og kortdata når oss aldri — vi har ingen ønske
om å være PCI-compliant, og da skal kortet ligge hos en som er det.

Det som fortsatt er VÅRT, og hvorfor:

| Ting | Hvor | Hvorfor ikke hos Stripe |
| --- | --- | --- |
| Dekningsradene (`abonnement`) | Postgres | Sperreregelen i §1 er regnmed-oppførsel; ingen betalingsleverandør vet at lesing og eksport alltid skal virke |
| Prøvetid/frist/sperret | `regnmed-core::abonnement` | Ren, enhetstestet logikk — beregnet, aldri lagret |
| Prislisten (`abonnement_pris`) | Postgres | Datert data med kilde, som satsregisteret. Stripe-prisene OPPRETTES fra den |
| Bokføringen | Driftsselskapets hovedbok | Bokføringsloven bryr seg ikke om hvem som krevde inn pengene |

**To skinner går side om side med vilje.** Selskaper som alt hadde
dekning (migrasjon 0041 ga alle en) fortsetter på månedsjobben med
faktura og KID; bare NYE tegninger går via Stripe. Ingen pilotkunde
tvinges til å taste kort på nytt for at vi skal bytte mekanikk.
Månedsjobben hopper over selskaper med et løpende Stripe-abonnement —
og det er en eksplisitt utelukkelse i spørringen, ikke bare
kjøringsloggen: jobben går den 1., Stripe trekker på abonnementets egen
dato, så loggen ville oppdaget dobbeltfaktureringen først etterpå.

Flyten (migrasjon 0045, alle ledd idempotente):

1. Admin velger plan og intervall i portalen → Stripe Checkout i
   **abonnementsmodus**. Kortet lagres og gjentakelsen starter i ett
   steg.
2. `customer.subscription.created` åpner dekningen. Det er
   betalingsleverandørens bekreftelse som gjør tegningen ekte, ikke vårt
   eget klikk.
3. `invoice.paid` bokfører **vår vei**: faktura gjennom den ordinære
   motoren (gap-frie nummer, KID, reskontro), betalingsbilag mot den, og
   reskontroposten lukket — alt i ÉN transaksjon. Fakturaen er «betalt»
   ved konstruksjon, ikke ved et flagg: fordringen er fullt matchet i det
   øyeblikket den finnes. Beløpet fra Stripe er BRUTTO og splittes med
   `split_gross` på satsen som gjaldt betalingsdagen — mva beregnes ett
   sted, hos oss (og satsen er driftsselskapets egen, se kapittel 4: et
   uregistrert driftsselskap splitter på 0, altså er hele trekket
   grunnlaget).
4. `invoice.payment_failed` **logges bare**. Stripe forsøker igjen, og
   dekningen står åpen imens: å sperre på ett feilet trekk ville tatt
   hovedboken som gissel over et kort som kanskje går i morgen.
5. `customer.subscription.deleted` lukker dekningen.

**Oppsigelsen er selvbetjent** (`POST …/subscription/cancel`,
`SELSKAP_ADMIN`) og skjer **ved periodeslutt** — kunden beholder det som
er betalt for. Umiddelbar oppsigelse ville tatt bort tilgang som alt er
kjøpt, som er det motsatte av §1.

Stripe Tax er bevisst AV: vi kan den norske satsen fra satsregisteret,
og en avgift beregnet to steder er en avgift som før eller siden
spriker. Stripe-prisen er derfor brutto, og kunden ser hos Stripe
nøyaktig det de betaler.

### 5.2 Den opprinnelige kortskinnen

**Kort er standardveien fra dag én** (#74, besluttet 2026-07-28):
faktura+KID krever at noen *ser* innbetalingen — bankfiler importeres
manuelt til det finnes bank-API — mens et korttrekk bekreftes av en
webhook uten et menneske i nærheten. Leverandøren er **Stripe**
(sterkest på gjentagende kort: SCA, kortfornyelse; vurdert mot
Nets/Nexi Easy og norske Dintero, som begge priser ved avtale og er
reelle byttekandidater ved volum). Prinsippet som gjør byttet billig:
**vår fakturamotor er autoritativ** — aldri Stripe
Billing/Subscriptions; Stripe er bare en raskere vei til «betalt» på
samme reskontropost.

Flyten, alle ledd idempotente:

1. Admin legger inn kort i portalen: Stripe Checkout i **setup-modus**
   (hosted — kortdata berører oss aldri; vi lagrer referanser og
   brand/last4). Kortet kommer tilbake via webhook.
2. Selvbetjent tegning: admin velger plan og starter abonnementet —
   kort-først; uten kort avtales faktura med drift.
3. Månedlig kjøring utsteder fakturaen som før, og trekker kortet
   off-session med **fakturaens id som idempotensnøkkel** — samme
   faktura kan aldri trekkes to ganger, uansett omkjøringer.
4. Webhooken (signaturverifisert, HMAC-SHA256 hand-rolled og testet mot
   RFC 4231) bokfører betalingsbilaget (1570 Kortoppgjør mot 1500 med
   part) og lukker reskontroposten i ÉN transaksjon med loggraden i
   `kortbetaling`; unikheten på payment_intent gjør replay til en
   no-op. Feilede trekk logges — purring/sperre tar oppfølgingen (#75).
5. Stripe-utbetalingen til driftskontoen avstemmes i den ordinære
   bankmotoren (1570 → 1920, gebyret kostnadsføres).

Konfig: `STRIPE_SECRET_KEY` + `STRIPE_WEBHOOK_SECRET` (begge eller
ingen; nøkler er hemmeligheter og bor utenfor repoet, docs/secrets.md)
+ `REGNMED_DRIFT_ORGNR` på API-et (webhooken må vite hvilken hovedbok
trekket hører hjemme i). Uten nøklene er kortskinnen AV og portalen
sier det. Vipps MobilePay er en mulig tilleggs-skinne senere;
merchant-of-record (Paddle o.l.) er avvist — de blir selger, og det
kolliderer med at vi fører vårt eget regnskap i vårt eget system.

### 5.3 Automatisk oppfølging (#75): send, purr, sperr — uten mennesker

«Sending er menneskelig handling» gjelder KUNDENES bokføring;
driftsselskapets egen fakturering er nettopp maskinell. Den daglige
CronJobben `regnmed abonnement-oppfolging` lukker livssyklusen:

1. **Send**: abonnementsfakturaer uten utsendelsesrad legges som
   `invoice_dispatch`-jobber. Arbeideren velger EHF eller e-post
   (docs/efaktura.md §3.1); e-post går til kundeselskapets egen adresse
   (Firmaopplysninger) med PDF-en vedlagt. En Peppol-sending som beviselig
   aldri gikk (`ikke_sendt`), får en ny jobb. `uavklart`, `leveringsfeil`
   og `avvist` sendes ikke automatisk på nytt, men rapporteres av jobben. **Også et oppgjort salgsdokument sendes** (#223):
   kjøperen er bokføringspliktig, og fra 1.1.2028 skal salgsdokumentet
   alltid sendes til en bokføringspliktig kjøper
   (bokføringsforskriften § 5-2-1 fjerde ledd). Det gjelder en faktura
   kortet betalte, en faktura som er kreditert, og **kreditnotaen** på
   en abonnementsfaktura — ellers får kunden en kreditert faktura uten
   dokumentet som forklarer den. E-posten sier hva som gjelder:
   «Fakturaen er betalt» eller «Fakturaen er kreditert, se kreditnotaen»
   i stedet for forfall og KID, og «Gjenstår» når noe er delbetalt (det
   gjelder alle fakturaer som sendes, også fra portalen). Purretrappen
   gjelder fortsatt bare åpne fakturaer.

   **Ingen tilbakevirkende utsendelse:** oppgjorte dokumenter utstedt
   før 13.11.2026 sendes ikke (`SEND_SETTLED_FROM` i
   `regnmed-db::subscription_follow_up`). Plikten gjelder fra 2028, så
   ingenting eldre skyldes, og en bunke gamle, betalte fakturaer første
   morgen etter utrullingen ville bare forvirret kundene. Åpne fakturaer
   sendes uansett dato, som før. Et selskap uten e-postadresse
   rapporteres.

   En faktura Stripe har trukket **før** den utstedes (`invoice.paid`,
   §5.1), utstedes som **kontantfaktura** (bokføringsforskriften § 5-3):
   PDF-en har verken KID eller forfall, siden pengene alt er mottatt.
2. **Purr**: kadensen er en REN REGEL (`regnmed-core::purring::
   neste_skritt`): gratis påminnelse 3 dager etter forfall, purring med
   gebyr (standardkompensasjon — kundene er næringsdrivende) 14 dager
   senere, inkassovarsel med rente 14 dager etter det — og så stopper
   maskinen: inkasso hører til bevillingshavere (docs/purring.md).
   Hvert skritt går gjennom samme `create_reminder` som menneskene
   bruker — stegreglene og satsregisteret håndhever lovligheten, kravet
   bokføres i samme transaksjon, dokumentet lagres. **Purretrappen starter
   først når fakturaen har nådd kjøperen:** en e-post er sendt, eller
   Peppol har meldt `levert`. En purring må nå
   noen: selskap uten e-postadresse purres ikke, men rapporteres
   høylytt til noen retter adressen.
3. **Sperr**: står fakturaen ubetalt
   `BLOCK_AFTER_DUE_DAYS` (30) dager etter forfall OG en purring
   er sendt i en TIDLIGERE kjøring, avsluttes dekningen. Det sperrer
   ikke i seg selv — den vanlige fristen på 14 dager løper oppå
   (statusen er fortsatt beregnet, aldri lagret), så selve sperren
   lander ~44 dager etter forfall. Kortabonnenter (Stripe
   Subscriptions) har sin egen vei: Stripe purrer selv, og
   `customer.subscription.deleted` avslutter dekningen som før.
4. **Gjenopprett**: når alle abonnementsfakturaer er betalt (webhook
   eller bankimport/manuell match), tegnes dekningen på nytt med samme
   plan — ØYEBLIKKELIG fra kortwebhooken, ellers ved neste kjøring.

Beslutningene om dekning står i det innsettings-bare sporet
`abonnement_oppfolging` (migrasjon 0048) — som også er maskinens eget
minne: gjenoppretting skjer BARE for dekninger maskinen selv avsluttet
for mislighold. En oppsigelse ser identisk ut i abonnement-tabellen, og
uten sporet ville en betalt sluttfaktura vekket det oppsagte
abonnementet til live igjen. Gebyr- og rentekrav er egne åpne poster på
samme reskontro; gjenopprettingen krever fakturaene betalt, ikke
gebyrene — et gebyr holder aldri hovedboken som gissel.

Utsendingen bruker samme mail-skinne som alt annet; publisisten bor nå
i egen crate (`regnmed-mail`) siden BÅDE API-et og CLI-en sender, og en
wire-kontrakt skal ha nøyaktig én kopi.

## 6. Driften

Det finnes ingen API-vei for å styre abonnementer — det er driftens
jobb, som migrate og anchor; plattformrollene (docs/auth.md §8) når
stamdata, ikke abonnementer:

```sh
regnmed abonnement --orgnr 999888777 --aksjon tegn --note "Avtale 2026-014"
regnmed abonnement --orgnr 999888777 --aksjon avslutt --til 2026-09-01
regnmed abonnement-faktura --orgnr <driftsselskapets orgnr>          # hele måneden
regnmed abonnement-faktura --orgnr <drift> --bare-orgnr 999888777    # etterfakturering
regnmed abonnement-oppfolging --orgnr <drift>                        # daglig: send, purr, sperr (§5.3)
regnmed abonnement-pris                                              # vis prislisten
regnmed abonnement-pris --plan stor --pris-ore 34900 \
    --fra 2027-01-01 --kilde "prisvedtak 2026-12-01"                 # prisendring = én kommando
# Samme regler som konsollen (§7): ingen pris bakover i tid, bare kjente planer,
# og er noen selskaper på planen i dag, nektes raden uten --bekreft-eksisterende.
```

Kunden ser statusen sin i `/me` og som banner i portalen; banneret er
beskjeden, **serveren er sperren**.

## 7. Pakker, tillegg og priser i konsollen

Pakkene og prisene er data, og systemadmin redigerer dem i plattformkonsollen
(fanen «Planer og priser»), ikke i kode eller migrasjoner.

- **Pakke** (`subscription_plan`, migrasjon 0093): navn, målgruppe, grenser
  (bilag per år, ansatte i lønn), punktliste, om den vises på prissiden.
  Innsettings-bare versjoner, nyeste rad per `slug` gjelder, `set_by` navngir
  hvem. `basis` og `standard` er sådd fra prisvedtaket 2026-07-28.
- **Tilleggstjeneste** (`kind = 'addon'`): kjøpes på toppen av en pakke. Første er
  `bank` (direkte bankkobling, #70), som er listet som «kommer»
  (`available = false`) uten pris, og kan ikke bestilles før den virker. Flere
  legges til i konsollen etter hvert.
- **Hvem som har et tillegg** står i `company_addon` (migrasjon 0096): daterte
  dekningsrader per selskap og tillegg, tildelt av systemadmin med referanse inntil
  kjøp i portalen og fakturering av tillegg er bygget (docs/bank.md «Bankkobling»).
- **Pris** er fortsatt `abonnement_pris` (§4): daterte, innsettings-bare rader.
  Konsollen kan bare legge til en rad som gjelder fra i dag eller senere, med en
  kilde, så fakturering som slår opp pris etter dato aldri får en gammel måned
  omskrevet. En pakke er «i kraft» når den har en månedspris som gjelder i dag,
  og «kommer» når første pris er datert fram i tid.
- **En ny pris for en pakke som selskaper er på, endrer hva de betaler**, siden
  fakturering slår opp pris etter dato. Konsollen viser derfor hvor mange selskaper
  som er på pakken, og API-et krever `confirm_existing` når det er noen. Grandfathering
  er gratis bare for en ny `slug`. Typen (pakke eller tillegg) til en `slug` kan ikke
  endres etter første versjon.
- **Grensene håndheves slik (brukerbeslutning 2026-11-18):** bokføringen stoppes
  aldri. Over bilaggrensen (bilag i inneværende regnskapsår, importjournalen IMP
  ikke medregnet) er bare en opplysning: `GET …/subscription` svarer `over_bilag`,
  og portalen foreslår den minste pakken som passer. **Ansatte i lønn og
  integrasjoner/agenter har en hard grense**: en ny ansatt eller et nytt
  integrasjonsgrant over grensen avvises med en melding som navngir pakken
  (`plans::ensure_room`, kjørt i samme transaksjon som innsettingen, etter en lås på
  selskapsraden, så to samtidige forespørsler ikke begge tar siste plass). Grensene
  leses fra pakken selskapet har dekning på i dag. **Prøveperioden og selskaper uten
  dekning har ingen grenser**, og de gamle pakkene `basis` og `standard` har heller
  ingen, så eksisterende kunder merker ingenting (grandfathering).
- **Pakkebytte**: `POST …/subscription/change` (selskapsadmin). En **oppgradering**
  (høyere månedspris) gjelder fra i dag, og er måneden allerede fakturert, faktureres
  prisforskjellen nå. En **nedgradering** gjelder fra den 1. i neste måned. Begge regler
  hindrer at en måned betales til den lille prisen mens den store pakken var i bruk.
  Byttet, forskjellsfakturaen og raden i `subscription_upgrade_run` (migrasjon 0095,
  unik per selskap, måned og ny plan) er én transaksjon, så et nytt forsøk verken
  dobbeltfakturerer eller lar et bytte stå ufakturert. Den gamle dekningsraden beholder
  sin plan. Et kortabonnement (Stripe) byttes foreløpig av oss.
- **Passform**: oppstart og bytte nektes til en pakke selskapet ikke får plass i (flere
  aktive ansatte eller integrasjoner enn grensen), med en melding om hva som må fjernes.
  Bilag avgjør aldri passform.
- **Hva som telles som bilag**: bilag i regnskapsåret fra et menneske eller en
  integrasjon. Importjournalen IMP og bilagene regnmed fører selv (avskrivninger,
  periodiseringer, lønnskjøringer, purregebyr, årsavslutning) telles ikke.
- **Bare det som er til salgs kan velges**: oppstart og bytte godtar bare en listet
  pakke (ikke et tillegg) med en månedspris som gjelder i dag, pluss planen fra selskapets
  siste dekning: en kunde på en gammel pakke kan starte igjen på den etter et opphold.
- **Offentlig**: `GET /pricing` (åpent) gir listede pakker og tillegg med dagens
  pris og neste daterte endring. Svaret mellomlagres 30 sekunder per prosess og nullstilles ved hver endring.
  Nettsiden leser det ved bygg og bygges på nytt hver sjette time (faller tilbake til
  prisvedtaket som gjelder, aldri til et forslag, hvis API-et ikke svarer), så en endring i konsollen vises der innen få timer.

## 8. Byrået betaler for klientene (#423, migrasjon 0126)

Et regnskapsbyrå som flytter porteføljen sin hit, kan betale abonnementet
for klientene og få **én faktura i måneden med én linje per klient**
(navn, orgnr, pakke, periode). Hva byrået tar betalt av klienten, avgjør
byrået i sitt eget system; regnmed kjenner ikke den prisen og viser den
aldri. Fakturaen utstedes av samme motor som alle andre
abonnementsfakturaer, i driftsselskapets hovedbok (KID, reskontro), og
sendes til byråets faktura-e-post.

**Hva som er lagret.** Dekningen (`abonnement`) er uendret: den avgjør
om selskapet er dekket og på hvilken pakke, og statusen beregnes fortsatt
av den. Ny er bare `subscription_payer` — HVEM som faktureres, datert,
innsettings-bar pluss slutt (sluttdatoen skrives én gang, trigger), høyst
én åpen rad per selskap. Månedsfakturaen logges i `firm_subscription_run`
(unik per byrå og måned) og `firm_subscription_line` (unik per klient og
måned), skrevet i fakturaens egen transaksjon. Byrået får
`invoice_email` og `address` som redigerbare stamdata; salgsdokumentet
krever kjøperens adresse (bokføringsforskriften §5-1-2), så overtakelse
nektes til begge er fylt ut.

**Reglene, og hvor de håndheves** (`regnmed-db::firm_billing`):

- **Den som betaler, får ingen rettigheter.** Overtakelse krever et
  aktivt oppdrag som alt finnes, og ingenting i tabellene leses av
  tilgangsvakten. Klienten godtar fortsatt vilkårene selv.
- **Oppdraget er nok** (brukerbeslutning 2026-12-07): byrået velger
  klientene én og én, uten samtykkerunde. Å betale kan ikke skade
  klienten, og klienten ser det under Administrasjon → Abonnement
  («Byrået betaler for abonnementet fra …») og kan ta betalingen tilbake.
- **Pakke per klient.** En klient med abonnement beholder pakken sin; en
  uten (prøvetid, utløpt) får pakken byrået velger, med dekning fra samme
  dag. Pakkebytte nektes så lenge byrået betaler, fordi en
  oppgraderingsdifferanse midt i måneden ellers ville gått til feil
  betaler.
- **Ingen måned faktureres to ganger.** Betaleren for en måned er den som
  gjelder den 1., da kjøringen leser den. Klientens egen kjøring hopper
  over måneder et byrå betaler, byråkjøringen hopper over måneder
  klienten alt er fakturert for, og begge loggene er unike per klient og
  måned.
- **Hovedboken tas aldri som gissel.** Byrået som slipper (eller hvis
  oppdrag avsluttes, i samme transaksjon som avslutningen) betaler ut
  måneden, og klientens dekning slutter ved neste månedsskifte; deretter
  løper den vanlige fristen på 14 dager, og sperren stopper bare
  endringer. Klienten varsles av statusen og banneret. Klienten som
  **selv** tar betalingen tilbake, godtar å betale: dekningen fortsetter
  og klienten faktureres fra neste månedsskifte.
- **Bytte av byrå.** Et nytt byrå kan overta fra dagen det forrige
  slutter å betale, ikke før; ellers ville en betaler som aldri startet
  ligget igjen.
- **Kortkunder** (Stripe) nektes (brukerbeslutning 2026-12-07): Stripe
  eier fornyelsen, så klienten sier opp kortabonnementet først, og byrået
  overtar når den betalte perioden er ute.

**Ikke bygget i v1** (brukerbeslutning 2026-12-07): byråfakturaen
sendes automatisk, men **purring og avslutning ved manglende betaling
gjøres av drift** — den automatiske oppfølgingen (§5.3) gjelder bare
klientenes egne fakturaer. Kortbetaling for byrået, byrårabatt (#279 H)
og e-postvarsel til klienten når byrået slipper er heller ikke bygget.

Endepunkter: `GET/PUT /firms/{id}/billing` (oversikt og fakturaadresse;
medlemmer leser, admin endrer), `POST /firms/{id}/billing/clients/{cid}`
(overta, valgfri `plan`), `POST …/clients/{cid}/end` (slippe),
`POST /companies/{id}/subscription/payer/end` (klienten tar betalingen
tilbake, `SELSKAP_ADMIN`). Portal: kortet «Abonnement for klientene» i
byråvisningen, og linjen om hvem som betaler i klientens abonnementskort.

## 9. Hvor det er testet

- `regnmed-core::abonnement`: statusovergangene, inkludert de
  eksklusive grensedagene og frist-fra-oppsigelse.
- `crates/regnmed-api/tests/grupper/abonnement.rs`: prøvetiden virker; sperret
  selskap nektes endringer med forklaring **og bevises å kunne lese,
  eksportere SAF-T og administrere tilgang**; tegning åpner igjen;
  oppsigelse gir frist, ikke øyeblikkelig sperre; fakturakjøringen
  utsteder gjennom egen motor, med prislistens beløp mot kundens orgnr,
  og samme måned kan ikke faktureres to ganger.
- Oppfølgingen (§5.3): `regnmed-core::purring` fester kadensen
  (påminnelse → purring → inkassovarsel → stopp) som ren regel;
  integrasjonstesten går hele trappen på flyttet klokke — gebyret på
  purringen, dekningen avsluttet på dag 30 og logget, inkassovarselet
  etterpå, stillhet etter det, gjenoppretting nøyaktig én gang når
  betalingen er matchet — og at en OPPSIGELSE aldri gjenopprettes.
- Byrået betaler (§8): `crates/regnmed-api/tests/grupper/firm_billing.rs`
  — overtakelse krever fakturaadresse og aktivt oppdrag; klienten ser
  hvem som betaler og kan ikke bytte pakke så lenge byrået betaler; den
  samme måneden faktureres byrået ÉN gang med én linje per klient og aldri
  klienten selv; fakturaen går til byråets e-post; byrået som slipper
  avslutter dekningen ved månedsskiftet, klienten som tar betalingen
  tilbake beholder den; et avsluttet oppdrag slipper betalingen; et nytt
  byrå kan ikke overta før det forrige har betalt ut; en kortkunde
  nektes til kortabonnementet er sagt opp.
