# Personvern, og hvordan et selskap forlater regnmed

Hvilke personopplysninger regnmed holder, hvorfor, hva som er offentlig, og
hvordan kunden tar med seg alt og avslutter. Skrevet for kundens
personvernansvarlige, for revisor og for oss selv.

Rettsgrunnlagene under er vår lesning av reglene, ikke en juridisk
vurdering. Vilkårene og databehandleravtalen er gjennomgått internt, uten
advokat, og gjelder fra utrullingen av versjonen datert 2026-12-19
(docs/kundevilkar-gjennomgang.md).

## 1. Hvem som har ansvaret

Selskapet er **behandlingsansvarlig** for opplysningene i regnskapet sitt.
Vi er **databehandler** og behandler dem etter databehandleravtalen, som er
bilag 1 i [kundevilkårene](kundevilkar.md). Et regnskapsbyrå som fører
regnskapet på oppdrag, er også databehandler for kunden sin. Byråets avtale
med klienten er byråets egen; vår avtale er med selskapet.

Navn og e-post for innlogging eies av identitetsleverandøren (regnid).
regnmed får dem speilet ved innlogging og endrer dem aldri.

## 2. Hva som lagres, og hvorfor

| Opplysninger | Hvor | Hvorfor |
| --- | --- | --- |
| **Ansatte**: navn, fødselsnummer, stilling, kontonummer, lønn, skattetrekk, feriepenger | `employee`, `payroll_*`, `tax_card*` | Arbeidsgiver må rapportere og trekke skatt (a-opplysningsloven, skattebetalingsloven), og lønnen er regnskap (bokføringsloven § 13). Fødselsnummeret kreves i a-meldingen |
| **Trekkpålegg** | `garnishment*` | Arbeidsgiver har plikt til å gjennomføre pålegget |
| **Aksjonærer**: navn, fødselsnummer, adresse, aksjer, utbytte | `shareholder`, `share_event`, `dividend` | Aksjeeierboken (aksjeloven § 4-5) krever fødselsdato; aksjonærregisteroppgaven krever fødselsnummer |
| **Kunder og leverandører** som er personer: navn, adresse, e-post, kontonummer | `party`, fakturaer, purringer | Salgsdokumentets innhold (bokføringsforskriften § 5-1-1) og oppgjøret |
| **Selvstendig næringsdrivende** | `contractor_*` | Oppgaven over betalinger til dem |
| **Det bilagene viser**: navn på kvitteringer, e-post med bilag | dokumentlageret, `inbox_mail` | Dokumentasjon av bokførte opplysninger (bokføringsloven § 10) |
| **Timer og utlegg** per person | `time_entry`, `expense` | Grunnlag for lønn, faktura og refusjon |
| **Brukere**: navn, e-post, hvem som gjorde hva | `person`, `company_member*`, `created_by` på radene | Sporbarhet og sikring (bokføringsloven § 4 nr. 7 og 9) |
| **Meldinger** mellom to personer | `chat_*` | Samarbeid om regnskapet. Bare de to kan lese dem |
| **Spørsmål og svar** på et bilag, en faktura eller et utlegg | `anchor_message` | Dokumentasjon av det bokførte (bokføringsloven § 10). Alle som kan se bilaget, kan lese dem |

Fødselsnummer vises ikke i portalen eller i listene API-et gir. Det leses
når en innsending bygges, og når en administrator tar ut alle data (§ 4).
Et enkeltpersonforetaks skattemelding er innehaverens egen og adresseres med
innehaverens fødselsnummer fra ID-porten-innloggingen. Det ligger bare
kryptert, og bare til innsendingen er opprettet i Altinn
([skattemelding.md](skattemelding.md), «Enkeltpersonforetak»).

Alt lagres i EØS. Underdatabehandlerne står i databehandleravtalen punkt 8,
blant dem Recommand, aksesspunktet for e-faktura; deres egne
underleverandører kan behandle begrensede opplysninger utenfor EØS
(punkt 11). Sikkerhetskopiene står i [deploy.md](deploy.md).

## 3. Hva som er offentlig

`GET /anchors` er åpent for alle, så hvem som helst kan etterprøve at ingen
hovedbok er skrevet om ([anchoring.md](anchoring.md)). Det inneholder **bare
hasher og tall**: rothashen for hvert øyeblikksbilde, tidspunktet, hvor mange
selskaper som var med, og tidsstemplene fra vitnet. Ingen selskapsnavn,
organisasjonsnumre, beløp eller personer, og ingen av dem kan regnes ut av
hashene. Hvilket blad som er et selskaps, får bare de som har tilgang til
selskapet, se.

## 4. Ta med alt

`GET /companies/{id}/export`, i portalen under **Administrasjon → Data og
avslutning**, gir én zip-fil:

| I filen | Innhold |
| --- | --- |
| `saf-t/` | SAF-T Regnskap, én fil per år, i formatet andre systemer leser inn |
| `dokumenter/` | Bilag i mapper per bilagsnummer, innboksen, e-poster, kvitteringer, betalingsfiler, balansedokumentasjon, trekkpålegg og det som er sendt til og mottatt fra myndighetene |
| `tabeller/` | Alle selskapets rader som CSV: også lønn, aksjeeierbok, timer, reskontro, hvem som har hatt tilgang, og hashkjeden |
| `INNHOLD.csv` | Hver fil med størrelse og SHA-256 |
| `MANGLER.csv` | Bare når noe ikke kunne leses, med grunnen |

- **Den virker alltid.** Sperret abonnement eller avsluttet selskap stopper
  den ikke.
- **Bare en administrator** (`SELSKAP_ADMIN`) får den, aldri en
  integrasjon eller en agent: filen har alle fødselsnumrene i seg.
- **Hvert uttak logges** i `company_export` før første byte sendes, med hvem
  og når. Loggen viser også om filen ble ferdig og hva som manglet.
- **Én fil som ikke kan leses, stopper ikke resten.** Den står i
  `MANGLER.csv`, i loggen og i portalen.
- **Ingen tabell kan glemmes.** `TABLES` og `LEFT_OUT` i
  `regnmed-db::company_export` deler alle tabellene i databasen mellom seg, og
  en test feiler til en ny tabell er plassert.

Dette er ikke med, og hvorfor:

| Utelatt | Grunn |
| --- | --- |
| Beregnede tabeller, tellere og jobbkøen | Regnes ut av det som er med |
| Satser, valutakurser, mva-koder, prisliste | Felles for alle, ikke selskapets |
| Nøkler og innloggingsøkter (bank, ID-porten, LLM-leverandør) | Hemmeligheter som er verdiløse eller farlige utenfor regnmed |
| Regnmeds egen fakturering av kunden | Fakturaene er sendt til kunden |
| Byråets egne tabeller | Tilhører byrået |
| Meldinger mellom to personer | Private også for administratoren |
| Personens e-post og innloggings-id | Tilhører personen; navnet er med |

**Eldre år har ingen SAF-T-fil.** regnmed har Skatteetatens kodeliste fra og
med 2025, så et år med importert historikk fra før det kan ikke lages som
SAF-T (docs/regelverk.md). `LES-MEG.txt` sier hvilke år det gjelder.
Posteringene og bilagene for årene er med som for andre år, så det står ikke
i `MANGLER.csv`.

Filen strømmes mens den lages. Alle uttak i en prosess deler 16 MB til
dokumenter, hvert uttak leser høyst 4 MB i forkant (mer bare for ett større
dokument), og SAF-T bygges for ett uttak om gangen. Slik holder de seg
innenfor API-ets 64 MB: målt 2026-12-13 til 47 MB med tre uttak samtidig, hvert
på 418 MB og med 25 000 bilag over fem år, Linux-bygget i en container med
64 MB. Større hovedbøker er ikke målt. SAF-T for ett år bygges i minnet, så
et selskap med mange titusen bilag i året trenger mer.

## 5. Avslutte selskapet

Samme side i portalen, eller `POST /companies/{id}/closure`. Krever
`SELSKAP_ADMIN` og en begrunnelse. **Ingenting slettes.**

Når selskapet er avsluttet:

- Ingenting nytt kan bokføres eller endres. Tilgangsvakten avviser det, og
  databasen avviser et nytt bilag uansett hvor det kommer fra
  (migrasjon 0134).
- Lesing, eksport og styring av tilgang virker som før. Det gjør også å
  legge ved dokumentasjon til det som alt er bokført (bokføringsloven § 10).
- De nattlige kjøringene går forbi selskapet.
- E-postadressen for bilag slutter å virke, og bankkoblinger kobles fra.
- Månedsfakturering stopper ved neste månedsskifte, også når et byrå betaler.

To ting må stoppes først, fordi de ellers fortsetter utenfor regnmed: et
løpende kortabonnement (kortet ville blitt trukket videre) og EHF-mottak
(fakturaer ville havnet i en innboks ingen følger med på). Portalen sier hva
og hvor.

En administrator kan åpne selskapet igjen, med en begrunnelse. Adressen,
bankkoblingene og abonnementet kommer ikke tilbake av seg selv. Historikken
kan ikke endres.

**Rekkefølgen for en kunde som slutter:**

1. Kjør det som gjenstår: siste mva-melding, lønn, årsregnskap.
2. Si opp abonnementet og slå av EHF-mottak.
3. Ta ut alle data, og kontroller at `MANGLER.csv` ikke finnes.
4. Avslutt selskapet.
5. Slett systembrukeren for regnmed i Altinn (kundevilkårene § 14.5).
6. Oppbevar filen i hele oppbevaringstiden.

Regnskapsmateriale skal normalt oppbevares i fem år etter regnskapsårets
slutt, noe i tre og et halvt, og noe i ti (bokføringsloven § 13,
bokføringsforskriften kapittel 8). Bokførte opplysninger skal være
elektronisk tilgjengelige i tre og et halvt år (§ 13b). Plikten er
selskapets, også etter at det har forlatt regnmed.

## 6. Sletting

**Ingen vei i regnmed sletter et selskap eller en bokført opplysning**,
verken i portalen, API-et eller CLI-et. Databasen nekter det
([ledger.md](ledger.md)).

To lover trekker hver sin vei. Bokføringsloven krever oppbevaring, og
personvernforordningen krever sletting når grunnlaget faller bort. Så lenge
oppbevaringsplikten løper, går den foran: retten til sletting gjelder ikke
når behandlingen er nødvendig for å oppfylle en rettslig forpliktelse
(art. 17 nr. 3 bokstav b).

**Når vi sletter, er avgjort (2026-12-18).** Kundevilkårene § 14.6 sier
90 dager etter opphør, med varsel minst 30 dager før, og legger
oppbevaringen på kunden, som kan ta ut alt før fristen (spørsmål 4 i
docs/kundevilkar-gjennomgang.md). Slettingen er ennå ikke en funksjon:
den gjøres for hånd i formen under, og ingenting er slettet så langt.
Funksjonen og påminnelsen om fristen er #510.

Det som er bestemt, er formen. Sletting av et helt selskap blir en operasjon
rett på databasen med samme disiplin som nødprosedyren (docs/auth.md § 8):
skriftlig grunnlag med referanse, selskapet avsluttet, eksport tilbudt,
fristen ute, og varsel sendt. Bladene i `anchor_leaf` må bli stående, fordi
rothasher som alt er offentliggjort, ellers ikke kan etterprøves for de andre
selskapene. De inneholder bare en intern id og en hash.

## 7. Innsyn og retting

- **Ansatte** ser sitt eget selv: rollen `ansatt` gir egne lønnsslipper,
  timer og utlegg, og ingenting om andre (docs/auth.md § 4). Det er
  innsynsveien, uten at noen må spørre. Det som ikke vises der, svarer
  arbeidsgiveren på.
- **Andre registrerte** (kunder, leverandører, aksjonærer) henvender seg til
  selskapet. Opplysningene finnes på kundesiden, i aksjeeierboken og i uttaket
  i § 4.
- **Retting**: kontaktopplysninger endres direkte. En bokført opplysning
  rettes med et nytt bilag, aldri ved å endre det gamle (bokføringsloven
  § 9).

## 8. Hvor det er testet

| Test | Fester |
| --- | --- |
| `tests/grupper/offboarding.rs` i regnmed-api | Uttaket har alt og ingenting fra et annet selskap, ingen hemmelighet er med, hver tabell er plassert, en fil som ikke kan leses er navngitt, bare administrator får det, sperret og avsluttet selskap får det, tre store uttak samtidig holder seg innenfor minnet, en treg mottaker holder ikke igjen de andre, og et år uten SAF-T er forklart |
| samme fil | Et avsluttet selskap tar ikke imot noe nytt, heller ikke utenom vakten; det som må stoppes først; det faktureres aldri igjen; avslutning samtidig med en bokføring; gjenåpning og uforanderlig historikk |
| `regnmed-core::zip` | Zip-filen leses av `unzip`, har riktige hasher, og en avkortet fil avvises. Filer over 4 GB prøves for hånd (`cargo test -p regnmed-core zip64 -- --ignored`) |

Prøvd i testmiljøet 2026-12-14, med dokumentene i dokumentlageret i skyen og
gjennom Traefik: tre uttak var hele og alle kontrollsummer stemte, også ett på
114 MB som ble hentet så sakte at det tok nesten fire minutter.

**Kjent svakhet:** to uttak med dokumenter på mer enn 8 MB får ikke plass i
minnet samtidig. I samme prøve, med dokumenter på 9 MB, tok et raskt uttak
185 sekunder ved siden av det trege, mot 11 sekunder alene. Det ble helt, bare
sent, og resten av regnmed svarte som vanlig. Det er godtatt slik.
