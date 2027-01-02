---
title: Valuta
description: Fakturere i utenlandsk valuta, hente kurser fra Norges Bank og hvordan kursforskjeller bokføres.
sidebar:
  order: 34
---

Hovedboken føres alltid i **norske kroner**. Dokumenter bærer valutaen de lød på, og posteringene lagrer både valutabeløpet og kursen som ble brukt, som bevis. Kursen er en del av den kjedede historikken, så den kan ikke omskrives i ettertid.

## Kurser

Under Bank → **Valutakurser** (kortet «Valutakurser»):

- **Hent fra Norges Bank** henter kurser fra Norges Banks åpne API.
- **Legg inn kurs for hånd** («Lagre kurs») legger inn en kurs selv. Den som legger den inn står som kilde.

Hver kurs har dato og kilde, og kurser slettes ikke. Regnmed bruker siste notering på eller før datoen (Norges Bank noterer bare på bankdager). Er det ingen kurs for datoen eller før, feiler det med en tydelig melding i stedet for å gjette.

## Faktura i valuta

Velg valuta når du lager fakturaen. Linjebeløpene er i valutaen, og kursen på **fakturadatoen** hentes fra registeret. Hver linje regnes om til kroner, og kundefordringen er den nøyaktige summen av delene. PDF-en viser beløpene i valutaen og motverdien i kroner.

En kreditnota reverseres til **opprinnelig kurs**, så kronebeløpet nulles ut.

Regnmed sjekker at kroneverdien stemmer med beløp ganger kurs innenfor 1 kr (litt mer for beløp over to millioner i valutaen, der kursens seks desimaler ikke strekker til). Større avvik er nesten alltid en enhetsfeil (for eksempel kursen forskjøvet ett siffer), og avvises.

## Når kunden betaler

Kursen på betalingsdagen er sjelden den samme som på fakturadatoen. Forskjellen er en kursgevinst eller et kurstap (agio), og regnmed fører den når du registrerer innbetalingen:

1. Åpne fakturaen og trykk **Registrer innbetaling**.
2. Skriv **Beløp kunden betalte** i valutaen. Hele det utestående er foreslått. Et mindre beløp er en delbetaling.
3. Skriv **Beløp inn på konto (kr)**, altså kronebeløpet på kontoutskriften.
4. Trykk **Se kursforskjellen**. Du ser kursen banken brukte, gevinsten eller tapet, og hva som står igjen på fakturaen. Ingenting er bokført ennå. Med «Endre» går du tilbake til beløpene.
5. Trykk **Registrer innbetaling**.

Innbetalingen og kursforskjellen bokføres i samme operasjon, med betalingsdatoen som bilagsdato. Gevinst føres på konto 8060 og tap på 8160. Når hele valutabeløpet er betalt, står fakturaen som betalt, med null utestående i både valuta og kroner.

Kontoutskriften importerer du som vanlig under Bank. Bankposten kobles mot bilaget for innbetalingen, siden kronebeløpet er det samme. Registrer innbetalingen på fakturaen først: Bank foreslår ikke fakturaer i valuta.

Har banken trukket et gebyr av beløpet, blir gebyret en del av kursforskjellen.

Betaler du penger tilbake på en kreditnota i valuta, gjør du det samme med **Registrer tilbakebetaling** på kreditnotaen.

:::caution
Kontroller beløpene før du bokfører. En innbetaling i valuta kan ikke løses opp i reskontroen. Tilbakefører du bilaget i Hovedbok, står fakturaen fortsatt som betalt, og beløpet blir liggende som en åpen post på kunden.
:::

## Urealisert kursregulering

For å regulere åpne poster til dagskurs ved periodeslutt bokfører regnmed et regulerende bilag og et reverseringsbilag i én transaksjon. Kjøringen er ikke idempotent. Kjører du den to ganger, får du to regulerende bilag, så kontroller datoen først.

## Begrensninger

- Egne valutakontoer i bank og sikringsbokføring er ikke bygget. Banken føres i norske kroner.
- Timer faktureres bare i norske kroner.

Se også [Teknisk dokumentasjon: Flervaluta](/teknisk/valuta/).
