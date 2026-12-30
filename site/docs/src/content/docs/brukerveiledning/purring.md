---
title: Purring og betalingsoppfølging
description: Forfalte fakturaer, purretrappen, gebyr og forsinkelsesrente, og hvor regnmed stopper.
sidebar:
  order: 4
---

regnmed regner ut hva som er forfalt, foreslår neste steg og beregner gebyr og rente etter satsene som gjelder. Du bestemmer og sender selv, med mindre du slår på [automatisk purring](#automatisk-purring).

## Se hva som er forfalt

«Forfalt» er alltid beregnet fra forfallsdato og det som står igjen på kundens åpne post, aldri et lagret flagg. Kreditnotaer teller ikke.

- Under Faktura → Forfalt vises aldersfordelingen: forfalt 1–14 dager, 15–30 dager og over 30 dager, med siste purresteg per faktura.
- På Oversikt viser «Til oppfølging» antall forfalte fakturaer og beløpet.
- På selve fakturaen står neste steg fremhevet. Er fakturaen forfalt men aldri sendt, ber portalen deg sende den først, siden en purring til noen som aldri fikk fakturaen ikke hjelper.

## Purretrappen

Åpne den forfalte fakturaen og trykk «Purring». Trappen har tre steg, og den går bare én vei:

| Steg | Gebyr | Krav |
| --- | --- | --- |
| Betalingspåminnelse (gebyrfri) | Aldri | Ingen |
| Purring | Purregebyr tidligst 14 dager etter forfall | Maks to gebyrbelagte steg per krav |
| Inkassovarsel (14 dagers frist) | Som over | Minst 14 dagers betalingsfrist, og dokumentet bærer lovteksten |

Etter et strengere steg kan du ikke gå tilbake til et mildere.

I skjemaet velger du **Steg** og **Betalingsfrist**, og kan huke av for:

- **Purregebyr (maks-sats)**. Taket er satsen som gjelder på sendedatoen, hentet fra satsregisteret med kilde.
- **Krev forsinkelsesrente**. Renten løper fra dagen etter forfall, faktiske dager delt på 365, og deles opp på tvers av de halvårlige rentesatsene. Hver periode rundes for seg, så spesifikasjonen i dokumentet summerer nøyaktig til totalen. Har et tidligere steg krevd rente, løper den nye renten fra dagen etter det.
- **Næringsdrivende skyldner (standardkompensasjon)**. Mot næringsdrivende gjelder standardkompensasjon i stedet for det vanlige gebyrtaket.

Har kunden betalt en del etter forfall, regnes renten av det som faktisk var ubetalt hver dag, og brevet viser hvilket beløp hver periode gjelder.

Gebyr og rente fra tidligere steg som ikke er betalt, står på en egen linje i brevet og er med i «Å betale».

Trykk **Forhåndsvis** først. Du ser teksten og beløpet som blir registrert. Endrer du et valg etter forhåndsvisningen, forkastes den, og du må forhåndsvise på nytt før «Registrer». Etter registrering tilbys «Send til kunde» (eller «Senere»).

## Krev rente når fakturaen er betalt for sent

Betaler kunden etter forfall uten å betale renten, kan du kreve den etterpå:

1. Gå til Faktura → **Betalt**. Er det rente du ikke har krevd, ser du hvor mye. Trykk på linjen for å se fakturaene, den største renten først.
2. Åpne fakturaen og trykk **Krev forsinkelsesrente**. Knappen vises når noe er betalt etter forfall.
3. Sett betalingsfristen og trykk **Forhåndsvis**. Du ser hvilke dager og beløp renten er regnet av.
4. Trykk **Registrer kravet**, og deretter **Send til kunde**.

Renten løper til dagen kunden betalte. Dager du alt har krevd rente for i en purring, er ikke med. Kravet har ikke gebyr, men ubetalt gebyr og rente fra tidligere purringer står på en egen linje. En kreditnota regnes ikke som sen betaling.

Mange lar små beløp ligge. En faktura blir stående i listen til renten er krevd, og det gjør ingenting.

## Automatisk purring

Under Faktura → Purring kan en administrator la regnmed sende purringer på e-post hver morgen. Det er av til du slår det på.

1. Velg stegene og hvor mange dager etter forfall hvert av dem skal komme. Purring med gebyr kan tidligst komme etter 14 dager.
2. Sett beløpsgrensen. Er mer enn dette utestående på en faktura, må du se over purringen selv.
3. Trykk **Se hva som blir sendt**. Du ser hvilke fakturaer som purres ved første kjøring, og hvilke som venter på deg. Ingenting er slått på ennå.
4. Trykk **Slå på automatisk purring**.

Hvert steg gir kunden 14 dagers frist, og neste steg venter til fristen er ute. Purringen får det høyeste vanlige purregebyret som gjelder den dagen, uten rente.

Noen purringer sender regnmed aldri selv. De står under **Venter på deg** med grunnen:

- Inkassovarsel. Det sender du alltid selv.
- Det er mer utestående enn beløpsgrensen.
- Det utestående er ikke større enn purregebyret, for eksempel en avrunding.
- Fakturaen er i valuta.
- Kunden kan ha betalt: det finnes en innbetaling som ikke er ført mot en faktura. regnmed kjenner den igjen på KID-en eller på beløpet.
- Bankdataene er eldre enn tre dager, eller mangler. Koble til banken eller last opp en ny kontoutskrift, så går purringene ut neste morgen.
- Fakturaen eller forrige purring er ikke sendt fra regnmed, eller kunden mangler e-postadresse.

Bestrider en kunde kravet, åpner du fakturaen og trykker **Unnta fra automatisk purring**. Du kan ta den med igjen når som helst.

## Hva som bokføres

Gebyr og rente bokføres som et vanlig bilag i samme operasjon som steget registreres: debet kundefordring på kunden, kredit inntekt, uten mva. Kravet blir en ny åpen post på samme kunde, med samme KID hvis fakturaen har en, så en innbetaling fortsatt finner riktig faktura. Feiler bokføringen, registreres ikke steget. Den opprinnelige fakturaen er uberørt til den betales.

## Historikken kan ikke endres

Under **Purrehistorikk** på fakturaen ser du hvert steg med dato, frist, gebyr og rente og bilaget. Dokumentet lagres slik det ble registrert, og kan lastes ned som tekst eller PDF og sendes på e-post. Det er byte for byte det samme for alltid, uansett hvordan satsene endres senere.

## Der regnmed stopper

regnmed går ikke lenger enn inkassovarselet. Inkasso krever bevilling, og saken overlates til et inkassoselskap. Det står i selve dokumentet.

:::note
Renten er fastsatt når steget registreres. Rente fra siste steg til betalingsdagen kommer ikke av seg selv. Den krever du fra fakturaen når den er betalt.
:::
