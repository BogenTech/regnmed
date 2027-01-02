---
title: Fakturering
description: Kreditnota, repeterende faktura, samlefakturering, rabatt, forskudd, tap på krav, logo, engelske fakturaer, tilbud og ordre, PDF og EHF, KID og valuta.
sidebar:
  order: 3
---

Her er alt rundt fakturaen. Fremgangsmåten for selve utstedelsen står i [Første faktura](/brukerveiledning/forste-faktura/).

Faktura-seksjonen har fanene **Fakturaer**, **Tilbud og ordre**, **Repeterende**, **Til en gruppe**, **Timer** og **Purring**.

## Fakturalisten og kundereskontroen

Fakturaer-fanen viser nyeste først, med filtre for blant annet Ubetalt, Forfalt, Betalt, Kreditnota og Tapsført. Du kan søke på fakturanummer eller kundenavn. Å velge en rad åpner fakturaen, der alle handlingene finnes, og knappen som er det naturlige neste steget er fremhevet: send en usendt faktura, purr en forfalt.

Kundereskontroen er det som ligger bak statusen. Hver faktura er en åpen post på kunden i hovedboken. Posten lukkes av innbetalinger, kreditnotaer eller manuell kobling, og det som gjenstår beregnes alltid fra postene, aldri lagres som et tall. Under **Kunder** ser du per kunde hva som står ubetalt og hva som er forfalt, og under **Reskontro** finner du parter, import av kontakter og åpne poster, og hvilke kontoer som er reskontrokontoer.

Fakturaen viser også **Utestående**, **Sendt**, hvem som **laget** den og, når den finnes, hvilken kreditnota som krediterer den.

## Kreditnota

En utstedt faktura kan ikke endres. Er den feil, trykker du «Lag kreditnota» på fakturaen.

- Kreditnotaen er hele fakturaen med omvendt fortegn, og kobles til originalen.
- Kreditnotaen leveringsdateres med originalens leveringsdato, siden den krediterer akkurat den leveringen.
- Er fakturaen ubetalt, kobles de to postene mot hverandre automatisk, og beløpet er ute av reskontroen.
- Er fakturaen helt eller delvis betalt, har kunden penger til gode. Kreditnotaen viser hvor mye.
  - **Betaler du tilbake**, gjør du det i banken og trykker **Registrer tilbakebetaling** på kreditnotaen. regnmed sender ikke betalingen, den bokfører den. Kommer den senere på kontoutskriften, kobler du banklinjen til bilaget.
  - **Skal beløpet trekkes fra en annen faktura**, åpner du kunden under **Kunder** og avstemmer kreditnotaen mot fakturaen i reskontroen på siden.
- En faktura kan bare krediteres én gang.

Skal fakturaen gjøres om, lager du en ny etter at kreditnotaen er på plass. Se også «Gjenta» under. Kom fakturaen fra en ordre, lager du den nye fra ordren: det som ble kreditert, ligger der igjen. Ordren kan ikke endres, så er det prisen eller teksten på den som er feil, lager du en vanlig faktura og lukker ordren.

## Repeterende faktura

Fanen **Repeterende** er for abonnement, husleie og annet som faktureres likt hver gang.

- En mal har kunde, linjer, intervall (månedlig, kvartalsvis eller årlig), neste dato og eventuelt sluttdato. Malen er bare en plan. Ingenting bokføres før en faktura lages.
- I linjetekster kan du skrive `{måned}` og `{år}`. De erstattes med perioden som faktureres, så «Husleie {måned} {år}» blir «Husleie august 2026».
- Fakturaene lages hver natt av en jobb på serveren. «Lag forfalte nå» gjør det samme med en gang, og spør før noe utstedes. En mal som ligger flere perioder etter tar igjen det den har gått glipp av.
- Samme periode kan aldri faktureres to ganger, heller ikke om to kjøringer går samtidig. Feiler en kjøring, logges det, og malen forsøkes på nytt.
- En faktura som lages fra en mal er en vanlig faktura med nummer, KID, bokføring og PDF. Merk at utsendelsen fortsatt er en handling du gjør selv: kjøringen kan bare merke fakturaen for utsending.
- Maler som har kjørt kan stoppes («Stoppet») men ikke slettes.

«Gjenta» på en faktura lager en mal fra den, med samme kunde og linjer.

## Samme faktura til mange kunder

Fanen **Til en gruppe** er for kontingent, årsavgift og annet der mange kunder skal ha den samme fakturaen.

1. Velg kundene. Søk på navn eller nummer, og bruk «Velg alle viste» for å ta med alle som passer søket. En kjøring kan ha opptil 500 kunder.
2. Sett fakturadato og forfall, og skriv linjene. De er like for alle.
3. Trykk **Forhåndsvis**. Du ser hvem som får hva, og hvem som mangler adresse. Ingenting er utstedt ennå.
4. Trykk **Utsted**. Hver kunde får sin egen faktura med eget nummer.
5. Send fakturaene fra fakturalisten, én for én. De sendes ikke av seg selv.

En kunde uten adresse får ingen faktura. Fyll ut adressen, åpne kjøringen igjen under «Tidligere kjøringer», og utsted på nytt. Da faktureres bare de som mangler, og ingen får to fakturaer fra samme kjøring.

Kundegrupper kan ikke lagres, og skjemaet har ikke rabatt eller produktvalg.

## Rabatt

Hver linje på en faktura eller et tilbud har feltet **Rabatt %**. Skriv for eksempel 10 eller 12,5. Mva regnes av beløpet etter rabatt, og kunden ser både pris og rabatt på fakturaen.

Får en kunde alltid rabatt, skriver du den i **Standardrabatt (%)** i kundens kontaktinfo. Da fylles den inn på nye linjer når du velger kunden, og du kan endre den på hver linje. Fakturaer som er utstedt, endres ikke.

Rabatten er alltid i prosent. En rabatt i kroner kan du føre som en egen linje med negativt beløp.

## Forskudd fra kunden

Et forskudd er penger kunden betaler før du har levert. Det er ikke inntekt ennå, og det skal ikke ha mva før leveringen.

1. Åpne kunden under **Kunder**, og trykk **Registrer forskudd**. Skriv dato, beløp og hvilken konto pengene kom inn på.
2. Når du har levert, lager du en faktura på hele leveransen.
3. Kryss av for **Trekk fra innbetalt forskudd** nederst i fakturaskjemaet.

Fakturaen viser summen, forskuddet og det kunden har igjen å betale. Mva regnes av hele leveransen. Krediterer du fakturaen, blir forskuddet stående på kunden og kan brukes på en ny faktura.

:::caution
A-konto for arbeid du allerede har utført, er ikke forskudd. Da sender du en vanlig faktura med mva. Er du i tvil, spør regnskapsføreren.
:::

Forskudd kan ikke trekkes fra på en faktura i utenlandsk valuta. Skal kunden ha forskuddet tilbake, føres det som et manuelt bilag.

## Når kunden ikke betaler: tap på krav

Er det klart at du aldri får pengene, kan du føre kravet som tap og få tilbake mva-en du har betalt.

1. Åpne fakturaen, og trykk **Tapsfør**.
2. Velg datoen da tapet var endelig, og hvorfor det er endelig.
3. Skriv hva som dokumenterer det, for eksempel et brev fra inkassobyrået eller bostyreren.

Du må velge ett av disse grunnlagene:

- Inkasso eller tvangsinndrivelse har ikke ført fram.
- Kravet er ikke betalt seks måneder etter forfall, tross minst tre purringer. regnmed kontrollerer datoen og antallet purringer.
- Konkurs, gjeldsmegling eller avvikling gir ikke dekning.
- Det er ellers helt klart at kravet ikke kan bli betalt.

Hele det utestående beløpet føres som tap, og mva-en kommer med som fradrag på mva-meldingen. Kravet mot kunden faller ikke bort. Betaler kunden likevel, trykker du **Registrer innbetaling** på fakturaen. Da tas tapet og mva-fradraget tilbake for det beløpet du fikk.

Er en faktura feil, bruker du kreditnota i stedet. Fakturaer i utenlandsk valuta kan ikke tapsføres herfra.

## Tilbud, ordre og faktura

Fanen **Tilbud og ordre** følger den kommersielle kjeden før fakturaen. Den ligger utenfor hovedboken: ingenting bokføres.

1. **Nytt tilbud.** Tilbud kan endres fritt så lenge de er utkast eller sendt. Bruk «Merk som sendt» når det er sendt, så «Akseptert» eller «Avslått». Et avslått tilbud kan ikke tas opp igjen, og portalen spør før du avslår.
2. **Lag ordre** fra et akseptert tilbud. Linjene kopieres uendret. Det kan bare finnes én ordre per tilbud, så knappen forsvinner når ordren er laget. Ordren er låst.
3. **Lag faktura** fra ordren. Skjemaet er fylt ut med alt som gjenstår. Sett leveringsdatoen, se over og trykk «Utsted faktura».

**Leverer du i flere omganger**, skriver du hvor mye som er levert på hver linje før du utsteder fakturaen. Skriv 0 på linjer som ikke er levert. Resten blir stående på ordren, som får statusen «Delvis fakturert», og neste gang du trykker «Lag faktura», foreslås det som gjenstår. Fakturanumrene står ved ordren.

**Krediterer du en faktura som kom fra en ordre**, går antallene tilbake på ordren, og du kan fakturere dem på nytt med «Lag faktura». Den krediterte fakturaen står fortsatt ved ordren, merket «kreditert». Skal varene ikke faktureres på nytt, lukker du ordren. En lukket ordre åpnes ikke av en kreditnota.

**Skal resten aldri leveres**, trykker du «Lukk» på ordren. Du kan også lukke en ordre du ikke har fakturert noe av. Fakturaene som er laget, blir stående, men ordren kan ikke faktureres eller åpnes igjen. Trenger du den likevel, lager du et nytt tilbud.

Fakturer bare det du har levert. Har kunden betalt på forhånd, registrerer du det som [forskudd](#forskudd-fra-kunden).

Tilbud og ordre har hver sin nummerserie uten hull. Et avslått tilbud er historikk, ikke et hull. PDF-en for tilbud og ordre lages når du trykker «PDF», uten KID og betalingsinformasjon, fordi de ikke kan betales.

## PDF og EHF

- **Last ned PDF** gir selve fakturaen. PDF-en lagres sammen med bilaget i det øyeblikket fakturaen utstedes, og hver nedlasting kontrolleres mot kontrollsummen. Det er nøyaktig denne filen kunden får.
- **EHF-knappen** på fakturaen laster ned fakturaen som PEPPOL BIS Billing 3.0 (UBL 2.1), laget fra de låste fakturalinjene. Mva-satsen er den som gjaldt på fakturadatoen.

### Send fakturaen som EHF

Fra 1. januar 2027 må fakturaer til bedrifter som tar imot EHF, sendes som EHF. En som kan signere for selskapet, må først bekrefte identiteten sin én gang:

1. Åpne **Administrasjon → Firmaopplysninger** og finn kortet **EHF-faktura**. Bare en administrator ser det.
2. Trykk **Aktiver EHF**, og så **Bekreft identiteten (ny fane)**. Følg stegene på siden som åpnes.
3. Gå tilbake til regnmed og trykk **Sjekk status**. Når det står at selskapet er verifisert, er du klar.

Etterpå bruker du «Send til kunde» som før. Regnmed slår opp kunden og viser hvordan fakturaen sendes før du bekrefter: som EHF hvis kunden tar imot det, ellers som PDF på e-post. Status for leveringen står på fakturaen.

**Ta imot EHF** på samme kort er et eget valg. Slår du det på, må leverandørene sende fakturaene sine til deg som EHF, og de havner i innboksen. Plikten til å ta imot gjelder fra 2030.

## Send på e-post

Tar kunden ikke imot EHF, sender «Send til kunde» PDF-en som vedlegg på e-post. Mottaker er kundens lagrede e-post, og du kan overstyre den per utsendelse. Svar går til selskapets egen adresse. Hver utsendelse logges med hvem som sendte hva til hvem og når, og loggen kan ikke endres. Er e-post ikke satt opp i miljøet, sier portalen fra i stedet for å late som.

## Logo og faste tekster

Under Administrasjon → Firmaopplysninger ligger kortet **Logo og dokumenttekster**. En administrator kan endre det.

- **Logo.** Last opp en PNG eller JPEG på høyst 2 MB. Den står øverst på fakturaer, tilbud og ordrebekreftelser. Er bildet for stort for PDF-en, får du beskjed med en gang.
- **Forfall på nye fakturaer.** Antall dager som foreslås. Standard er 14.
- **Tekst på faktura og tilbud.** Fylles inn når du lager et nytt dokument, og kan endres der.
- **Tekst i e-posten med fakturaen.** Kommer over hilsenen.

En faktura som er utstedt, beholder logoen og teksten den hadde.

## Faktura på engelsk

Åpne kunden og sett **Dokumentspråk** til Engelsk i kontaktinfoen. Da blir fakturaer, purringer, tilbud og e-poster til kunden på engelsk. Gjelder det bare én faktura, velger du **Språk på fakturaen** i fakturaskjemaet.

En kreditnota følger språket på fakturaen den krediterer. Linjene og de faste tekstene dine oversettes ikke, så dem skriver du på engelsk selv. Den lovpålagte teksten i et inkassovarsel står på norsk.

## KID

KID er en betalingsreferanse som banken kan bruke til å merke innbetalingen. regnmed lager den fra fakturanummeret, med kontrollsiffer.

KID krever en OCR-/KID-avtale med banken din. Nye selskaper har sjelden en fra dag én, og en KID uten avtale er en instruks betaleren ikke kan følge. Derfor er KID **av som standard**: kryss av for avtalen i Firmaopplysninger under Administrasjon, helst før du utsteder den første fakturaen. Uten avtale står det ingen KID på fakturaen, purringen eller EHF-filen. En faktura som allerede er utstedt får aldri KID i ettertid.

## Faktura i valuta

Velg en annen **Valuta** enn NOK i fakturaskjemaet. Prisene skriver du da i valutaen, og hver linje regnes om til kroner med dagens kurs fra Norges Bank. Kursene hentes under Bank → Valutakurser. Fakturaen viser motverdien i NOK, og kundefordringen bokføres i kroner. En kreditnota reverserer til den opprinnelige kursen. Når kunden betaler, trykker du **Registrer innbetaling** på fakturaen og oppgir beløpet både i valutaen og i kroner. Du ser kursforskjellen før den bokføres. Se [Valuta](/brukerveiledning/valuta/#når-kunden-betaler).

## Kontantsalg

En **kontantfaktura** er for salg som er betalt ved levering. Det er et eget dokument uten KID, forfall og betalingsinformasjon, og kravet bokføres og gjøres opp i samme operasjon. Du oppgir selv hvilken konto oppgjøret går på, siden regnmed ikke gjetter hvordan noen betalte.

## Hva som ikke er bygget

- Proratering og abonnement per bruker i repeterende maler. Malene har faste linjer.

:::note[Hva skjer bak kulissene]
Fakturanummeret hentes fra en teller som økes i samme transaksjon som bokføringen. Feiler utstedelsen, rulles begge tilbake, så verken faktura- eller bilagsnummer får hull. Fakturaen kan ikke endres i databasen heller, ikke bare i portalen.
:::
