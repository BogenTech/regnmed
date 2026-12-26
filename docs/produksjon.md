# Produksjonssetting av integrasjonene

Sjekklisten for å slå på integrasjonene mot myndighetene og Peppol i
produksjon. Én liste i stedet for én per skjema, fordi de fleste skrittene
er felles: samme Maskinporten-klient, samme ID-porten-klient, samme
Altinn-system.

Hver skinne slår seg på når hemmelighetene den leser, finnes i navnerommet
`regnmed`, og ikke før. Hva som er prøvd i testmiljøene, og unntakene, står
i #186.

*Operatøren* er den som representerer selskapet som driver tjenesten:
avtaler, bestillinger og klienter i Samarbeidsportalen.

Ingen hemmelighet skrives i repoet (docs/secrets.md).

## 1. Før noe annet

1. Kundevilkårene må gjelde. Altinns bruksvilkår §1.2 krever at hver kunde
   har en avtale som viderefører dem (#185, docs/vilkar-teknisk.md).
2. Operatøren signerer Altinns bruksvilkår for
   sluttbrukersystemleverandører.
3. Operatøren signerer Digdirs «Bruksvilkår for private virksomheter», som
   dekker Maskinporten og ID-porten.

## 2. Bestillinger

Bestill test og produksjon hver for seg, og oppgi alltid
organisasjonsnummer, miljø og klient-id (docs/gov.md). Én sak per
**kategori** hos Skatteetaten, ikke per tilgang. Før en bestilling:
Samarbeidsportalen → klient → Scopes → «Tildelt meg» viser hva som alt er
gitt.

### 2.1 Maskinporten-klient (prod)

Opprettes i Samarbeidsportalen for produksjon, med en egen nøkkel generert
i klyngen (avsnitt 4).

`private_key_jwt`, tokenlevetid 120 sekunder. Klyngen har sin nøkkel
(`maskinporten-credentials`, avsnitt 4), og operatørens Mac har sin egen
(`maskinporten-key.sh --env prod`), begge på samme klient. Kontroller hvert
scope med `scripts/maskinporten-scope-test.py --env prod <scope>`.

Scopene:

| Scope | Til | Tildeles av |
| --- | --- | --- |
| `skatteetaten:innrapporteringamelding` | a-melding | Skatteetaten, Innrapportering |
| `skatteetaten:skattekorttilarbeidsgiver` | skattekort | Skatteetaten, Innrapportering |
| `skatteetaten:innrapporteringaksjonaerregisteroppgave` | RF-1086 | Skatteetaten, Innrapportering |
| `skatteetaten:innrapporteringbetalingerselvstendignaeringsdrivende` | betalinger til selvstendig næringsdrivende, frist 15. februar | Skatteetaten, Innrapportering |
| `skatteetaten:innleveringkontroll` | SAF-T ved kontroll (#183; leveringen er bygget i #480, men bare prøvd mot et etterlignet API) | Skatteetaten, Innrapportering |
| `skatteetaten:frister` | frister på Oversikt | Skatteetaten, Hente data |
| `skatteetaten:trekkpaalegg` | trekkpålegg | Skatteetaten, Hente data |
| `nav:helseytelser/sykepenger` | inntektsmelding for sykepenger (Nav krever at tokenet har dette scopet alene) | Selvbetjent i Samarbeidsportalen («Tilgjengelig for alle»), når Navs bruksvilkår er oppfylt (docs/inntektsmelding.md §5) |
| `altinn:authentication/systemregister.write`, `altinn:authentication/systemuser.request.read` og `.write` | registrere systemet, og be kundene om systembruker | Digdir, registreringsskjemaet (2.3) |
| `altinn:accessmanagement/authorizedparties` | klientdelegering for byråer | Selvbetjent i Samarbeidsportalen («Tilgjengelig for alle») |
| `altinn:events.subscribe`, `digdir:dialogporten` | svar fra Skatteetaten som hendelser og dialoger | Digdir |

`skatteetaten:kravogbetalinger` er gitt i test, men ikke bygget, og
bestilles ikke før noe leser det.

Skatteetaten gir tilgangen til organisasjonen, ikke til en klient, så
scopene legges på Maskinporten-klienten når de er innvilget.

### 2.2 ID-porten-klient (prod)

For skjemaene en person godkjenner: mva-melding, skattemelding og
årsregnskap.

Type web, `client_secret_post`, bare `authorization_code`, PKCE S256,
standard levetider. Klienthemmeligheten lages av operatøren og skrives rett
inn i `idporten-filing` (avsnitt 3), aldri noe annet sted:
`scripts/idporten-cluster-secrets.sh` spør etter den uten å vise den, lager
forseglingsnøkkelen og oppretter begge hemmelighetene i avsnitt 3.

- Scopes:
  - `openid`;
  - `skatteetaten:mvameldingvalidering`;
  - `skatteetaten:formueinntekt/skattemelding`;
  - `altinn:instances.read` og `altinn:instances.write`.
- Redirect-URI: `https://regnmed.no/mva-godkjenning`. I test er den
  `https://test.regnmed.no/mva-godkjenning`, og den samme adressen brukes
  av alle tre skjemaene.

Tildelingene hos Skatteetaten (mva-validering og skattemelding) bestilles
i Innrapportering-saken over. Årsregnskap trenger ikke noe eget scope
(docs/aarsregnskap.md).

### 2.3 Altinn: system og systemregister (prod)

1. Digdirs registreringsskjema «Sluttbrukersystem i Altinn 3» for
   **produksjon**, med samme funksjonsområder som i test:
   - innsending av skjema/data;
   - overvåke/hente fra innboks;
   - systembruker;
   - klientdelegering.
2. Systemet registreres med `scripts/altinn-system.py --env prod register`,
   samme definisjon som i TT02, med `isVisible: false`. Les det tilbake med
   `show`. Ressurser hvis scope ikke er gitt ennå, kan likevel stå på
   systemet: en systembruker får dem, men tokenet virker først når scopet er
   på klienten.
3. Etter registreringen: kontroller at godkjenningssiden viser
   leverandørens navn. TT02 viste «levert av N/A» (docs/gov.md).

### 2.4 Peppol-leverandør (prod)

Recommand er valgt (docs/efaktura.md §2.3). Leverandøren drives av BRBX BV
i Belgia, med drift og sikkerhetskopier i EU/EØS. Databehandleravtalen er
en del av vilkårene deres.

1. Operatøren leser og godtar vilkårene og databehandleravtalen, og
   oppretter produksjonskontoen.
2. En representant med signaturrett i Enhetsregisteret fullfører
   identitetssjekken.
3. Recommand står som underdatabehandler i kundevilkårenes bilag 1 punkt 8.

## 3. Hemmeligheter i produksjon

Opprettes for hånd i navnerommet `regnmed`, som i test. Alle er valgfrie i
manifestene: mangler hemmeligheten, er skinnen av og sier fra.

| Hemmelighet | Nøkler | Brukes av | Slår på |
| --- | --- | --- | --- |
| `maskinporten-credentials` (lages av `scripts/maskinporten-cluster-key.sh`, avsnitt 4) | `key.pem`, `client-id`, `kid` | API, arbeideren | a-melding, skattekort, RF-1086, selvstendige, frister, trekkpålegg, inntektsmelding, systembruker |
| `idporten-filing` (lages sammen med `vat-filing-worker` av `scripts/idporten-cluster-secrets.sh`) | `IDPORTEN_CLIENT_ID`, `IDPORTEN_CLIENT_SECRET`, `IDPORTEN_REDIRECT_URI`, `IDPORTEN_SEALING_KEY`, `SKATTEMELDING_APP_URL`, `AARSREGNSKAP_APP_URL`, `AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING` | API | godkjenning med ID-porten for mva-melding, skattemelding og årsregnskap |
| `vat-filing-worker` | `IDPORTEN_SEALING_KEY` (samme som over), `MVA_INSTANCES_URL`, `SKATTEMELDING_APP_URL`, `AARSREGNSKAP_APP_URL`, `AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING` | arbeideren | innsendingen av de tre skjemaene |
| `peppol-provider` | `RECOMMAND_API_KEY`, `RECOMMAND_API_SECRET`, `RECOMMAND_TEAM_ID` (ikke `PEPPOL_SML_ZONE`, standarden er produksjonsnettet) | arbeideren | EHF ut og inn |
| `peppol-webhook` | `secret` | API | Recommands hendelser |

De øvrige adressene (`IDPORTEN_ISSUER`, `MVA_VALIDATION_URL`,
`ALTINN_PLATFORM_URL` og resten) står i `deploy/prod/gov-addresses.env`,
ikke i hemmelighetene (avsnitt 4).

`stripe-credentials` står bevisst ikke her: kortskinnen er av i produksjon
(CLAUDE.md punkt 56).

## 4. Kode som må på plass før hemmelighetene

**Viktigst: produksjon må ikke falle tilbake til testadresser.** Mangler en
adresse, bruker koden testmiljøets adresse. En produksjonsnøkkel ville da
blitt sendt til TT02 eller `skatteetaten-test.no`, og skinnen hadde sett ut
til å virke.

**På plass (#414):** adressene står i `deploy/prod/gov-addresses.env`, som
blir ConfigMap-en `gov-addresses` på `regnmed-api` og `regnmed-worker`. Den
legges sist i `envFrom`, så en testadresse limt inn i en
produksjonshemmelighet taper. CI rendrer `deploy/prod` og feiler på enhver
testvert (`scripts/check-prod-addresses.sh`). De tre app-adressene merket
«ingen standard» står med vilje **ikke** i fila: hver av dem slår på sitt
skjema, så de hører hjemme i hemmeligheten som slår det på (avsnitt 3).

| Innstilling | Test (standard i koden) | Produksjon |
| --- | --- | --- |
| `MASKINPORTEN_TOKEN_ENDPOINT` | `https://test.maskinporten.no/token` | `https://maskinporten.no/token` |
| `MASKINPORTEN_AUDIENCE` | `https://test.maskinporten.no/` | `https://maskinporten.no/` |
| `IDPORTEN_ISSUER` | `https://test.idporten.no` | `https://idporten.no` |
| `ALTINN_PLATFORM_URL` | `https://platform.tt02.altinn.no` | `https://platform.altinn.no` |
| `DIALOGPORTEN_URL` | `https://platform.tt02.altinn.no/dialogporten/api/v1` | `https://platform.altinn.no/dialogporten/api/v1` |
| `AMELDING_URL` | `https://innrapporteringamelding.api.skatteetaten-test.no` | `https://innrapporteringamelding.api.skatteetaten.no` |
| `CONTRACTOR_PAYMENTS_URL` | `https://innrapporteringbetalingernaeringsdrivende.api.skatteetaten-test.no/v1` | `https://innrapporteringbetalingernaeringsdrivende.api.skatteetaten.no/v1` |
| `CONTROL_SUBMISSION_URL` | `https://innrapporteringkontroll.api.skatteetaten-test.no/api/v1` | `https://innrapporteringkontroll.api.skatteetaten.no/api/v1` |
| `AKSJONAERREGISTER_URL` | `https://api-test.sits.no/api/aksjonaerregister/v1` | `https://api.skatteetaten.no/api/aksjonaerregister/v1` |
| `SKATTEKORT_URL` | `https://api-test.sits.no/api/forskudd` | `https://api.skatteetaten.no/api/forskudd` |
| `TREKKPALEGG_URL` | `https://api-test.sits.no/api/trekkpaalegg/v1` | `https://api.skatteetaten.no/api/trekkpaalegg/v1` |
| `SYKEPENGER_API_URL` | `https://sykepenger-api.ekstern.dev.nav.no` | `https://sykepenger-api.nav.no` |
| `NAV_SETTLEMENT_API_URL` | `https://sokos-oppgjorsrapporter.ekstern.dev.nav.no` | `https://sokos-oppgjorsrapporter.nav.no` — AV til den settes: settes først når scopet og ressursen er på plass (docs/inntektsmelding.md §8.4) |
| `FRISTER_URL` | `https://frister.api.skatteetaten-test.no/v1` | `https://frister.api.skatteetaten.no/v1` |
| `MVA_VALIDATION_URL` | `https://idporten-api-test.sits.no/api/mva/grensesnittstoette/mva-melding/valider` | `https://idporten.api.skatteetaten.no/api/mva/grensesnittstoette/mva-melding/valider` |
| `MVA_INSTANCES_URL` (hemmelighet, ingen standard) | `https://skd.apps.tt02.altinn.no/skd/mva-melding-innsending-test/instances` | `https://skd.apps.altinn.no/skd/mva-melding-innsending-v1/instances`. **Appnavnet er et annet i produksjon** (`-v1`, ikke `-test`) |
| `SKATTEMELDING_API_URL` | `https://idporten-api-test.sits.no` | `https://idporten.api.skatteetaten.no` |
| `SKATTEMELDING_APP_URL` (hemmelighet, ingen standard) | `https://skd.apps.tt02.altinn.no/skd/formueinntekt-skattemelding-v2` | `https://skd.apps.altinn.no/skd/formueinntekt-skattemelding-v2` |
| `AARSREGNSKAP_APP_URL` (hemmelighet, ingen standard) | `https://brg.apps.tt02.altinn.no/brg/aarsregnskap-vanlig-202406` | `https://brg.apps.altinn.no/brg/aarsregnskap-vanlig-202406` |
| `RECOMMAND_API_URL` | `https://app.recommand.eu/api/v1` | samme. Produksjon er et eget team med egen nøkkel |
| `PEPPOL_SML_ZONE` | standarden er produksjonsnettet; test setter testnettet i hemmeligheten | utelates |

Kildene er etatenes egne, lest 2026-12-06:

- Skatteetatens API-spesifikasjoner på SwaggerHub og
  [api-dokumentasjon](https://github.com/Skatteetaten/api-dokumentasjon)
  (mva-innsending i `docs/api/mvameldinginnsending.md`, skattemelding i
  `docs/api/innrapportering-skattemelding-innsending.md`);
- [skattemeldingen](https://github.com/Skatteetaten/skattemeldingen)
  (`docs/api-v2/README.md`);
- Digdirs well-known-dokumentasjon for Maskinporten og ID-porten, og
  docs.altinn.studio for Dialogporten.

De tre Altinn-appene i produksjon svarte på `applicationmetadata` samme
dag. Skatteetatens produksjonsverter er ikke prøvd med kall, siden de
krever tilganger vi ikke har ennå. Kontrollen er avsnitt 5 punkt 2.

I tillegg, også på plass (#414):

- **Maskinporten i `deploy/prod`:** `patches/regnmed-api.yaml` og
  `patches/regnmed-worker.yaml` kobler inn `maskinporten-credentials` med
  `optional: true` på nøklene og volumet. Uten hemmeligheten er
  `MASKINPORTEN_CLIENT_ID` tom, alle Maskinporten-skinnene står av og sier
  fra, og podden starter. Når hemmeligheten opprettes, slås **alle** på
  samtidig (a-melding, skattekort, RF-1086, systembruker, frister,
  trekkpålegg, betalinger til selvstendige, inntektsmelding til Nav).
- **`ALTINN_EVENTS_ENDPOINT`** = `https://api.regnmed.no/webhooks/altinn`,
  i samme fil.
- **`scripts/altinn-system.py --env prod <kommando>`** går mot
  `platform.altinn.no` og leser `~/.config/regnmed/maskinporten-prod.env`
  (laget av `scripts/maskinporten-key.sh --env prod`). Uten `--env` er det
  TT02 som før.
- **`scripts/maskinporten-cluster-key.sh`** kjører fra Mac-en mot Hetzner:
  `KUBECTL=kubectl KUBECONFIG=~/.kube/glugg.yaml
  scripts/maskinporten-cluster-key.sh regnmed <prod-klient-id>`. Den
  private nøkkelen skrives ikke lenger til disk, verken på noden eller på
  Mac-en: den finnes bare i skallets minne og i hemmeligheten.

## 5. Rekkefølgen og første kontroll

1. En release med avsnitt 4 rulles ut. Ingenting endrer seg, siden alle
   skinnene fortsatt er av.
2. Maskinporten-hemmeligheten opprettes med
   `KUBECTL=kubectl KUBECONFIG=~/.kube/glugg.yaml
   scripts/maskinporten-cluster-key.sh regnmed <prod-klient-id>`
   (avsnitt 4). Uten `KUBECTL` bruker skriptet `sudo -n kubectl`, som er
   testklyngens form, og stopper før noe er laget. Kontroller med
   `scripts/maskinporten-scope-test.py --env prod <scope>` at hvert scope
   svarer GRANTED, uten å sende noe. Skriptet bruker en egen nøkkel på Mac-en
   (`scripts/maskinporten-key.sh --env prod`) på samme klient.
3. Systemet registreres (2.3). Selskapet godtar kundevilkårene og godkjenner
   sin egen systembruker fra portalen. Uten vilkårene nekter regnmed
   forespørselen.
4. **Første kontroll er en henting, ikke en innsending:** frister på
   Oversikt. Den bare leser.
5. ID-porten-hemmelighetene opprettes med
   `scripts/idporten-cluster-secrets.sh`. Etter omstart sier `regnmed-api`
   «mva-melding can be filed (ID-porten set)». Første innsending i
   produksjon er en **ekte** innlevering for et ekte selskap og gjøres bare
   etter uttrykkelig godkjenning fra operatøren, skjema for skjema.
6. Peppol til slutt, etter 2.4. Kontroller at det første selskapet er
   opprettet med `isSmpRecipient: false` og **ikke** står i SMP-en, før noen
   kunde kobles på (docs/efaktura.md §3.6).

## 6. Ikke med

- **Skattemelding for inntektsår 2026:** bygget mot Skatteetatens skjemaer
  for 2026, men ikke prøvd i TT02 ennå. Et enkeltpersonforetak med
  skjermingsgrunnlag nektes til skjermingsrenten for 2026 er lagt inn
  (docs/skattemelding.md).
- **Krav og betalinger:** gitt i test, men ikke bygget.
