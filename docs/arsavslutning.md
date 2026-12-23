# Årsavslutning

Resultatdisponering og skattekostnad — **rskl. §6-1, §6-2 og §3-1**,
jf. **asl. §8-1**.

Fram til nå ble et regnskapsår aldri avsluttet i regnmed. Det var et
bevisst valg så langt det rakk: `udisponert_resultat_ore` utledes av
klasse 3–8-summen ved hver lesning, balansen går i null uansett, og
rapportene er reproduserbare for evig. Men det holder bare til noen
spør om **fjorårets** egenkapital:

- Rskl. §6-2 krever at balansen skiller innskutt og opptjent
  egenkapital. En evig «udisponert resultat»-bøtte er ikke det skillet.
- Asl. §8-1 regner utbyttegrunnlaget ut fra nettopp den fordelingen —
  og utbyttevedtaket debiterte 2050 mot en saldo systemet aldri
  krediterte. **Kontoene var riktige hele tiden; det som manglet var
  motposten.** Årsavslutningen leverer den, så utbytteposteringen er
  uendret.

## 1. Kontoen er ikke vårt valg

Skatteetatens næringsspesifikasjons-kodeliste (vendored i
`saft/naeringsspesifikasjon_*.csv`, alt i bruk av SAF-T-eksporten) gir
**8800** sin EGEN grupperingskategori:

```
resultatDisponeringForSAF-T;…;8800;Disponering av årets overskudd/dekning av årets underskudd
```

Kategorien er atskilt fra alle resultatlinjene. Disponering er altså
ikke en resultatlinje, heller ikke etter etatens eget skjema.

## 2. Derfor trengs ingen ny tilstand

8800 ligger i **klasse 8**. Når avslutningen debiterer 8800 og
krediterer 2050:

- `udisponert_resultat_ore` = `-sum(klasse 3–8)` faller med nøyaktig det
  beløpet egenkapitalen vokser — udisponert blir null for det avsluttede
  året, og balansen går fortsatt i null.
- Ingen «dette året er lukket»-flagg må holdes synkronisert med
  hovedboken. **Hovedboken bærer det selv**, som alt annet her.

Det ENESTE `regnmed-core::regnskap` måtte endre er at
resultatregnskapet UTELATER 8800 (`result_for_the_year`, mens `ledger_sum` som
balansen bruker beholder den). Uten det ville fjorårets
resultatregnskap vist null overskudd i det øyeblikket året ble
avsluttet. Testen er sett feile: `left: 0, right: 185000`.

## 3. Rekkefølgen — et avvik fra sakens ordlyd

Saken ba om at årsavslutning **forutsetter** at året er periodelåst. Det
er umulig slik låsen virker: bilaget dateres 31.12, altså inne i
perioden som da ville vært låst, og `forbid_locked_period_posting`
(migrasjon 0011) håndhever det i DATABASEN uavhengig av all
applikasjonskode. Å svekke den triggeren for årsavslutningens skyld
ville vært å pælme den ene garantien for å få den andre.

**Løsningen gir samme vern med omvendt rekkefølge:** avslutningen SETTER
låsen selv, i samme transaksjon som bilaget. Etterpå er året både
disponert og stengt for nye posteringer — som er det saken ville oppnå.
Låsen er insert-only med eget spor, så dette er en registrert handling.

### Når året alt er låst forbi 31.12

Årsoppgjøret gjøres om våren, og da er de første månedene i det nye året
som regel låst for mva. Låsen står da forbi 31.12, og bilaget må føres
inn i en låst periode. Det er en gjenåpning, og krever derfor det samme
som enhver gjenåpning: **administrator**. I SAMME transaksjon som
bilaget:

1. låsen flyttes tilbake til 30.12 (raden heter
   «årsavslutning {år}, gjenåpnet for bilaget (navn)»),
2. bilaget føres,
3. låsen settes tilbake dit den sto.

Alle tre står i det innsettings-bare sporet, og ingen annen postering
ser året åpent: den gjenåpnede låsen finnes bare inne i transaksjonen,
og endringer i låsen tar samme per-selskap-lås (`lock_period_changes`)
som periodelåsingen. Triggeren fra migrasjon 0011 er urørt — bilaget går
gjennom den på vanlig måte. Uten administratorrett nektes avslutningen
med en melding som sier hvorfor.

### Et år som ikke er over

Kan ikke avsluttes: det ville låst desember før desember var ført.
Avslutningen er mulig fra 1. januar året etter.

## 4. Skattekostnaden oppgis, den utledes ikke

`skattekostnad_ore` er kallerens tall. Skattemessig resultat er ikke
regnskapsmessig resultat — permanente og midlertidige forskjeller
avgjør, og de midlertidige finnes allerede for anleggsmidler i
`balance_report`. Å regne 22 % av regnskapsmessig overskudd her ville
vært å dikte opp en skattemelding. **0 er et gyldig svar som må
oppgis.**

Et **enkeltpersonforetak** har ingen egen skattekostnad, så der nektes alt
annet enn 0, og portalen spør ikke. Skatten er innehaverens, og betales
den fra foretakets konto er den et privatuttak ([enk.md](enk.md)).

Utsatt skatt er bevisst ikke bygget (saken sier det samme).

### Foreslått utbytte

`foreslatt_utbytte_ore` er det styret foreslår for året, og er 0 når
styret ikke foreslår noe. Det er gjeld per 31.12 selv om
generalforsamlingen først vedtar det året etter (NRS 8 punkt 5.3.1). Det
føres derfor i avslutningen, ikke ved vedtaket.

- **Vedtaket føres ikke en gang til.** Når utbyttet registreres under
  Aksjonærer som ordinært utbytte, bokføres bare forskjellen fra det som
  er avsatt ([aksjonaer.md](aksjonaer.md)).
- **Taket er fri egenkapital** etter skatt per 31.12: 201–203, 205–209 og
  udisponert resultat (asl. § 8-1). Aksjekapital og fond (200, 204) er
  bundet. Taket er en øvre grense: § 8-1 trekker også fra andre poster, som
  lån til aksjonærer, og § 3-4 krever forsvarlig egenkapital og likviditet.
  Det må styret vurdere.
- **Tilleggsutbytte og ekstraordinært utbytte** vedtatt etter 31.12, men
  før generalforsamlingen som behandler årsregnskapet, er også gjeld i
  dette året (NRS 8 punkt 5.3.3). regnmed fører dem på vedtaksdatoen, og
  avslutningen svarer med en advarsel i `advarsler` når det finnes slike
  vedtak.
- **Et enkeltpersonforetak** deler ikke ut utbytte, og beløpet nektes.
- **Vedtar generalforsamlingen ikke noe utbytte**, registreres det under
  Aksjonærer som ordinært utbytte med 0 kr per aksje. Hele avsetningen
  tilbakeføres da (2800 debet, 2050 kredit), og er avgjort.
- **Rettes avsetningen etter avslutningen** med et bilag i samme år, er det
  det rettede beløpet som gjelder i årsregnskapet og for vedtaket.

### Et år som alt er disponert

Har året bevegelse på 88xx eller 89xx, er resultatet disponert i en
importert historikk eller et manuelt bilag. Avslutningen nektes da, ellers
ville resultatet blitt trukket ut to ganger. Året låses under Periodelås.

## 5. Bilaget

| Linje | Konto | |
| --- | --- | --- |
| Skattekostnad | 8300 debet | utelates når skatten er 0 |
| Betalbar skatt | 2500 kredit | |
| Disponering | 8800 debet | overskudd; underskudd går motsatt vei |
| Avsatt utbytte | 2800 kredit | utelates når styret ikke foreslår noe |
| Opptjent egenkapital | 2050 kredit | resultatet etter skatt minus utbyttet. Er utbyttet større enn resultatet, går linjen motsatt vei |

`disponert_ore` er hele resultatet etter skatt, utbyttet medregnet.

Migrasjon 0060 `arsavslutning` er innsettings-bar med unik
(selskap, år): et år kan ikke disponeres to ganger, og en korreksjon er
et reverserende bilag som alt annet. Migrasjon 0152 la til
`proposed_dividend_ore`. Raden lagrer tallene slik de var —
samme grunn som balansedokumentasjonens saldo (0059): endres hovedboken
etterpå, skal forskjellen kunne ses. Utbyttet i årsregnskapet leses fra
hovedboken, ikke fra raden.

## 6. Web API

| Endepunkt | Rett |
| --- | --- |
| `GET /companies/{id}/arsavslutning` | `RAPPORT_LES` |
| `GET …/arsavslutning/{ar}/forslag` | `RAPPORT_LES` |
| `POST /companies/{id}/arsavslutning` | `BILAG_BOKFOR` **og** `PERIODE_LAAS` (+ admin når låsen står forbi 31.12) |

Begge rettighetene kreves fordi låsen er halvparten av handlingen: den
som ikke får låse en periode skal ikke kunne avslutte et år heller.

`POST …?preview=true` fører bilaget og ruller tilbake, så nummerserien
ikke får hull, og svarer med bilagslinjene (`linjer`) og eventuell
gjenlåsing (`relast_til`). Bekreftelsen sender med
`forventet_resultat_ore` — resultatet personen så — og nektes hvis
hovedboken har endret seg siden. Foreslått utbytte sendes som
`foreslatt_utbytte_ore`.

Portalen: **Årsavslutning**-kortet under Administrasjon → Periode. Året
velges med pilene (fjoråret som standard), resultatet hentes for det
året straks, og tallene på skjermen hører alltid til året knappen
nevner. Skattekostnaden leses som folk skriver beløp («13 200,00»), og et
tomt felt er ikke 0. «Se over avslutningen» viser bilaget; «Avslutt
{år} og lås året» fører det. Et avsluttet år, et år som ikke er over og
et låst år uten administratorrett sier hvorfor i stedet for å vise
skjemaet. Skjules uten `BILAG_BOKFOR` og `PERIODE_LAAS`.

Testet i `regnmed-db/tests/arsavslutning.rs`: utbytte rettet i hovedboken,
avvist av generalforsamlingen og avsatt i importerte bøker, avslutning bak en senere
lås (forhåndsvisning uten spor, endret resultat nektet, gjenåpning og
gjenlåsing i historikken, kjeden verifisert), låst år uten
administratorrett, et år som ikke er over, neste års inngående saldo
(avsnitt 7, sett feile), et avsatt utbytte gjennom vedtaket,
årsregnskapet og næringsspesifikasjonen, taket på fri egenkapital, og et
år som alt er disponert på 8960. Enkeltpersonforetakets nei er testet i
`regnmed-api/tests/grupper/owner_equity.rs`.

**Bevist i testmiljøet 2026-11-24** gjennom portalen, for et syntetisk
Tenor-AS: to bilag i 2025 (150 000 kr overskudd), oppgitt skattekostnad
33 000 kr, avsluttet som bilag 2025-3. Resultatregnskapet viste
årsresultat 117 000 kr, balansen 2050 117 000 og 2500 33 000 med
udisponert 0, et nytt bilag datert 15.12.2025 ble nektet, og
verifikasjonsrapportens kjede-, balanse- og låskontroller var grønne.

## 7. Neste år starter resultatkontoene på null

Saldobalansen, kontospesifikasjonen og SAF-T-eksporten gir
**balansekontoene** (klasse 1–2) inngående saldo av all tidligere
historikk, men **resultatkontoene** (klasse 3–9) bare av regnskapsåret
så langt: null 1. januar. Regelen står ett sted
(`regnmed_core::statements::carries_over`), og det er den samme som
SAF-T-importen holder en oppfølgingsfil til — verifisert mot en ekte
Conta-eksport ([migration.md](migration.md)). Før dette fikk 2026 med
seg 2025s salg og kostnader som inngående saldo, både på skjermen og i
SAF-T-filen.

Når et tidligere år **ikke** er avsluttet, summerer inngående saldo seg
derfor til det udisponerte resultatet i stedet for null — årets
overskudd har ennå ingen konto på egenkapitalsiden. Saldobalansen sier
det med tallet og peker til årsavslutningen. Etter avslutningen går
summen i null.

To følger av regelen:

- **En SAF-T-fil gjelder ett regnskapsår.** Et utvalg over nyttår ville
  gitt resultatkontoene en utgående saldo fra to år, så API-et og
  CLI-en nekter det.
- **En SAF-T-fil fra et år der fjoråret ikke er avsluttet har
  åpningsbalanser som ikke går i null**, akkurat som Contas. regnmeds
  egen import tar den som oppfølgingsfil etter fjorårets fil, men ikke
  som første fil i en tom hovedbok — der må åpningsbalansen gå i null
  ([migration.md](migration.md)). Avslutt fjoråret før eksporten, eller
  eksporter begge årene.

## 8. Ikke bygget

Utsatt skatt og notene. Oppstillingsplanen etter rskl. §6-1/§6-2 finnes
nå som RR-0002-linjene i [aarsregnskap.md](aarsregnskap.md); notene står
der som en åpen avgjørelse.
