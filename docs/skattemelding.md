# Skattemelding og næringsspesifikasjon (#11)

**Bygget (2026-11-29):** næringsspesifikasjonen for aksjeselskap fra
hovedboken — resultatregnskap og balanse, validert mot Skatteetatens
XSD — som forhåndsvisning i portalen, og klienten som henter gjeldende
skattemelding og validerer hos Skatteetaten.
**Ikke bygget:** innsendingen. Den venter på at test-klienten i
ID-porten får scopet `skatteetaten:formueinntekt/skattemelding` (se
under). Ingen skattemelding er sendt til Skatteetaten fra regnmed, heller
ikke i TT02.

| Del | Status | Hvor |
| --- | --- | --- |
| Næringsspesifikasjon (resultat + balanse) fra hovedboken | bygget, XSD-validert | `regnmed-core::tax_return` |
| Versjonsregister per inntektsår, med kilde | bygget; 2025 dekket, 2026 nektes | `tax_return::VERSIONS` |
| Forhåndsvisning | bygget | `GET /companies/{id}/reports/skattemelding?year=`, Rapporter → Skattemelding |
| Hent gjeldende skattemelding, konvolutt, validering | bygget, ikke kjørt mot Skatteetaten | `regnmed-gov::tax_return` |
| Godkjenning med ID-porten og innsending via Altinn | ikke bygget | — |
| ENK og selskap med deltakerfastsetting (ANS/DA) | ikke bygget, nektes | — |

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
| 2026 | v7? | v6? | **ikke bekreftet** |

Alle stier er i
[Skatteetaten/skattemeldingen](https://github.com/Skatteetaten/skattemeldingen),
lest 2026-11-29 (commit `c2a945e6`). Bare 2025 er i registeret: eldre år er
ikke aktuelle for nye kunder, og hver rad krever at XSD-en vendores og
testes.

**2026 er ikke bekreftet.** `naeringsspesifikasjon_v7_ekstern.xsd` ble
generert 2026-11-18 og `skattemeldingUpersonlig_v6_ekstern.xsd` 2026-11-19,
og mønsteret over peker dit, men det finnes ingen mappe for inntektsår 2026
ennå. Spørsmålet står i SSV-6691. Når svaret kommer: vendor XSD-en under
`docs/skattemelding/`, legg til raden, og XSD-testen kjører renderen mot den.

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

## Valideringen (bygget, ikke kjørt)

`regnmed-gov::tax_return` følger Skatteetatens dokumentasjon
(api-dokumentasjon, «Innrapportering skattemelding», lest 2026-11-29):

1. `GET /api/skattemelding/v2/{år}/{orgnr}` henter skattemeldingen
   Skatteetaten har laget (utkast eller fastsatt). Svaret gir
   dokumentreferansen og partsnummeret, som næringsspesifikasjonen bruker
   som `partsreferanse` (det er ikke organisasjonsnummeret).
2. Konvolutten `skattemeldingognaeringsspesifikasjonrequest_v2` bærer
   skattemeldingen uendret og næringsspesifikasjonen vår, begge base64.
3. `POST /api/skattemelding/v2/valider/{år}/{orgnr}` svarer
   `validertOK` eller `validertMedFeil`, med årsaker, avvik og veiledning.

Vertsnavnet i test er `idporten-api-test.sits.no` (samme som for mva),
overstyrbart med `SKATTEMELDING_API_URL`. Konvolutten valideres mot XSD-en,
og tolkningen av svaret testes mot Skatteetatens eget eksempelsvar
(`docs/skattemelding/eksempel-valideringsrespons-2021.xml`). Kallene er ikke
kjørt: de krever et ID-porten-token med scopet som mangler.

**Valgt strategi:** Skatteetaten beskriver fire. Den regnmed kan stå inne
for nå er «ikke-komplett innsending med valideringstjeneste kun for
næringsspesifikasjon»: skattemeldingen sendes uendret, personen fullfører
den på skatteetaten.no, og næringsspesifikasjonen er låst der fordi den kom
fra et regnskapssystem. Komplett innsending krever at regnmed fører
skattemeldingens egne poster (fremførbart underskudd, permanente og
midlertidige forskjeller, formue), og det er ikke bygget.

## Neste steg

1. Kjør sjekken over på nytt (scopet ligger på test-klienten siden
   2026-11-30), og logg inn med scopet én gang.
2. Innsending etter mva-mønsteret: godkjenningen ber om scopet, arbeideren
   henter gjeldende, validerer, oppretter instans i
   `skd/formueinntekt-skattemelding-v2` med `inntektsaar`, laster opp
   konvolutten (`skattemeldingOgNaeringsspesifikasjon`), og flytter
   prosessen til `Bekreftelse` og videre. **Ingen innsending, heller ikke i
   TT02, uten uttrykkelig godkjenning fra prosjekteieren først.**
3. Bekreftet versjon for 2026 (SSV-6691).

## Ikke i målgruppen

ENK leverer næringsspesifikasjonen med eierens personlige skattemelding, og
ANS/DA leverer selskapsmelding: andre dokumenter, andre personer.
Forhåndsvisningen sier fra for alt annet enn AS. De spesialiserte delene
(kraftverk, petroleum, rederibeskatning, bank og forsikring, IFRS) fylles
ikke ut; kontoer i de kategoriene kan ikke plasseres og blir hindringer.
Skattemessige verdier (`spesifikasjonAvAnleggsmiddel`,
`forskjellMellomRegnskapsmessigOgSkattemessigVerdi`) er valgfrie og ikke
bygget, selv om saldogruppene finnes i `regnmed-db::asset`.

## Årsregnskap til Regnskapsregisteret (#12)

En annen innsending til en annen mottaker (Brønnøysundregistrene), se
docs/aarsregnskap.md.
