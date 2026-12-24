---
title: Rapporter og årsavslutning
description: De lovpålagte spesifikasjonene, nøkkeltall, balansedokumentasjon, periodelåsing og årsavslutning.
sidebar:
  order: 37
---

## Rapportene

Under **Rapporter** er hver rapport en egen fane: Saldobalanse, Resultat, Balanse, Budsjett, Prosjekt, Kontospesifikasjon, Reskontro, Bokføringsspesifikasjon, Balansedokumentasjon, Revisjon og SAF-T. Du velger år, og år, fane og filtre står i adressen, så tilbake-knappen og delte lenker havner der du var.

Alle rapportene er spørringer over hovedboken, aldri lagrede rapporter. En rapport for 2026 tatt ut i dag og en tatt ut om fem år viser de samme tallene, fordi bilagene ikke kan endres.

| Fane | Hva den viser |
| --- | --- |
| Saldobalanse | per konto: inngående, debet, kredit og utgående |
| Resultat | resultatregnskap, gruppert etter NS 4102 (klasse 3–8), med filter på avdeling eller prosjekt |
| Balanse | eiendeler og gjeld/egenkapital (klasse 1–2) pluss udisponert resultat, så balansen går i null |
| Egenkapital | bare for enkeltpersonforetak: resultat, uttak og innskudd fra inngående til utgående egenkapital, med en liste over uttakene |
| Kontospesifikasjon | alle posteringer per konto med løpende saldo og henvisning til bilaget |
| Reskontro | kunde- og leverandørspesifikasjon: inngående saldo, posteringer og utgående saldo per part |
| Bokføringsspesifikasjon | alle bilag i rekkefølgen de ble bokført, med alle linjer |
| SAF-T | eksport av regnskapet i Skatteetatens standardformat |

Henvisningen til bilaget er en lenke, så sporbarheten fra spesifikasjon til bilag er ett klikk. De lange spesifikasjonene er delt i sider, og «Last ned CSV» gir **hele perioden** uansett hvilken side du står på. Filen er semikolonseparert med desimalkomma og åpnes rett i et norsk regneark.

## Nøkkeltall

På **Oversikt** finner du nøkkeltallene: resultat hittil i år mot samme dato i fjor, månedskolonner, et likviditetsbilde og de to neste mva-fristene. Likviditeten er alltid for nå, uavhengig av valgt år.

## Balansedokumentasjon

Bokføringsloven krever at hver balansepost kan dokumenteres ved periodeslutt: kontoutskrift, varetellingsliste, avstemming mot oppgaver. På fanen **Balansedokumentasjon** registrerer du avstemmingen per konto og periode («Registrer avstemmingen»), med en forklaring og eventuelt et vedlegg.

- Saldoen leses av regnmed, ikke oppgitt av deg.
- En ny avstemming er en ny rad, og den nyeste gjelder. En avstemming som kunne skrives om i ettertid er en påstand, ikke dokumentasjon.
- Vedlegget lagres med et fingeravtrykk som kontrolleres hver gang det lastes ned.
- Bokføres kontoen videre etter avstemmingen, viser rapporten forskjellen («bokført X etter avstemming»). Det er ikke det samme som udokumentert.

Revisjonsrapporten tar balansekontoer med saldo som mangler dokumentasjon ved siste låste periode som **avvik**.

## Periodelåsing

Under Administrasjon → **Periode** låser du perioder du er ferdig med (ajourhold). Bilag datert i en låst periode avvises, både av regnmed og av databasen selv. Rettelser føres i en åpen periode som reverserende bilag.

- Det vanlige valget er en knapp: lås til og med slutten av forrige måned. Du kan også velge en annen dato («Lås til og med»), men aldri en dato frem i tid. Begge bekreftes først.
- Låsen har full historikk. Å flytte den bakover er en **gjenåpning**, som bare administrator kan gjøre, og den står i historikken.
- Å legge ved dokumentasjon på et bilag i en låst periode er lov. Å endre bilaget er det ikke.

## Årsavslutning

Under Administrasjon → Periode ligger kortet **Årsavslutning**. Det bokfører resultatdisponering, skattekostnad og foreslått utbytte som ett ordinært bilag:

| Linje | Konto |
| --- | --- |
| Skattekostnad (utelates når den er 0) | 8300 debet |
| Betalbar skatt | 2500 kredit |
| Disponering av årets resultat | 8800 debet (overskudd) |
| Avsatt utbytte (utelates når styret ikke foreslår noe) | 2800 kredit |
| Opptjent egenkapital | 2050 kredit |

Slik bruker du det:

1. Velg år med pilene. Fjoråret er valgt som standard, og resultatet hentes straks.
2. Oppgi skattekostnaden. Regnmed regner den ikke ut, fordi skattemessig resultat er noe annet enn regnskapsmessig resultat. **0 er et gyldig svar, men må oppgis**: et tomt felt regnes ikke som 0. Et enkeltpersonforetak får ikke spørsmålet, fordi skatten er innehaverens.
3. Oppgi utbyttet styret foreslår for året, eller la feltet stå tomt. Det føres som gjeld per 31.12, og kan ikke være større enn den frie egenkapitalen etter skatt. Når generalforsamlingen har vedtatt det, registrerer du vedtaket under [Aksjonærer](/brukerveiledning/aksjeeierbok/).
4. «Se over avslutningen» viser bilaget uten å bokføre det.
5. «Avslutt {år} og lås året» bokfører det. Bekreftelsen nektes hvis hovedboken har endret seg siden du så oversikten.

Avslutningen låser året i samme transaksjon som bilaget. Et år kan bare avsluttes fra 1. januar året etter, og bare én gang. Har mva-låsen allerede gått forbi 31.12, kreves administrator, fordi bilaget da føres i en låst periode. Er resultatet alt disponert i en importert historikk, skal året ikke avsluttes på nytt; lås det i stedet. Utsatt skatt er ikke bygget.

## Årsregnskap

Under Rapporter → **Årsregnskap** ligger tallene til Regnskapsregisteret, hentet fra hovedboken. Avslutt året først. Fristen er 31. juli.

1. **Oppgi antall årsverk** under tallene.
2. **Skriv notene.** Regnmed lager et utkast fra regnskapet: prinsipper, lønn, driftsmidler, aksjonærer og gjeld. Bytt ut alt som står i `[FYLL UT: …]`. Svar på spørsmålene under notene, og legg til de som gjelder selskapet. Trykk **Lagre notene** før du sender. «Last ned notene (PDF)» viser dem slik de blir sendt. Har du egne noter, legger du ved en PDF i stedet.
3. **Fyll ut innsendingen** med datoen generalforsamlingen fastsatte årsregnskapet, og hvem som bekrefter det. Revideres selskapet, legger du ved revisjonsberetningen.
4. **Trykk «Godkjenn og send»** og logg inn med ID-porten. Innloggingen din er signaturen, og du må ha rett til å sende årsregnskapet for selskapet i Altinn.

Endres regnskapet etter at notene ble lagret, ber regnmed deg se over dem og lagre på nytt før du sender. Du er ansvarlig for at notene er riktige og fullstendige.

Innsendingen er bygget for små aksjeselskap som ikke er morselskap. Andre laster ned underskjemaet og sender i Altinn.

### Er det feil i et årsregnskap som er sendt?

Velg året og trykk **Send korrigert årsregnskap**. Du sender et nytt, fullstendig årsregnskap, og det må være fastsatt av generalforsamlingen. Det kan sendes fra regnmed til og med 31.12 året etter regnskapsåret. Senere må det sendes i Altinn med begrunnelse og ny protokoll.

Er det tallene som er feil, må de rettes i hovedboken først. En administrator åpner året igjen under Administrasjon → Periode. Før rettelsen som et nytt bilag i året, og lås året igjen. Endrer rettelsen resultatet, fører du forskjellen fra 8800 mot 2050 i samme bilag.

## Skattemelding

Under Rapporter → **Skattemelding** ser du næringsspesifikasjonen for året, hentet fra hovedboken. Avslutt året først. Er alt på plass, kan du godkjenne og sende den med ID-porten.

- **Aksjeselskap:** regnmed fyller inn inntekt, formue og gjeld i skattemeldingen Skatteetaten har laget, lar Skatteetaten kontrollere den og leverer den. Fristen er 31. mai.
- **Enkeltpersonforetak:** næringsspesifikasjonen hører til innehaverens egen skattemelding. Siden viser også beregnet personinntekt, skjermingsfradrag og årets privatuttak og innskudd. Bare innehaveren kan godkjenne, innlogget med sin egen eID. Regnmed sender den som et **utkast**: skattemeldingen er ikke levert før du har sjekket og sendt den på skatteetaten.no, innen 31. mai. Har du lagret endringer på skatteetaten.no som ikke er sendt, blir de erstattet. Regnmed regner skjermingsfradraget bare for et foretak som var i drift hele året; er det startet eller avviklet i løpet av året, leverer du på skatteetaten.no. Skjermingsrenten for året fastsettes i januar året etter; før den er lagt inn, sier siden fra og innsendingen venter.

Se også [Teknisk dokumentasjon: Rapporter](/teknisk/rapporter/), [Årsavslutning](/teknisk/arsavslutning/) og [Perioder](/teknisk/perioder/).
