---
title: Bank
description: Importer kontoutskrifter, avstem banken mot regnskapet og lag betalingslister som lastes opp i nettbanken.
sidebar:
  order: 8
---

Bank-seksjonen viser at kontoen i regnskapet stemmer med bankens egne tall, og lar deg betale leverandører med en fil fra regnmed.

Seksjonen har fanene **Avstemming**, **Betalinger**, **Valutakurser** og **Firmakort**.

<img src="/screens/bank-light.png" alt="Bankavstemming med foreslåtte koblinger" width="1440" height="900" loading="lazy" />
<img src="/screens/bank-dark.png" alt="Bankavstemming med foreslåtte koblinger" width="1440" height="900" loading="lazy" />

## Slik kommer kontoutskriften inn

regnmed har ikke direkte forbindelse til banken. Du laster ned kontoutskriften fra nettbanken og laster den opp:

- **camt.053** (XML), som alle norske nettbanker kan eksportere. Den har inngående og utgående saldo.
- **CSV** fra nettbanken. regnmed leser overskriftene for å finne kolonnene (dato, beløp eller inn/ut, KID og referanse) og kan lese norsk tallformat. Skjønner den ikke filen, stopper den og sier hvilke overskrifter den så, i stedet for å importere halvparten.

Trykk «Last opp kontoutskrift» eller dra filen inn. Hver kontoutskrift lagres uforanderlig, og samme utskrift importeres bare én gang. Bankkontoen velger du øverst («Bankkonto»), og selskapet må ha en bankkonto (19xx) i kontoplanen. Mangler den, legger du den til under Hovedbok.

Automatisk henting fra banken (PSD2) er bygget, men ikke åpnet for kunder ennå. Den blir et tillegg til abonnementet. Filutveksling direkte med banken er ikke bygget.

## Avstemming

Toppen av siden viser status: «Alt i banken er avstemt», eller «N bankposter å avstemme», med **Banken** (utgående saldo), **Hovedboken samme dato** og **Differanse**. CSV-filer har ingen saldo, så differansen kan ikke regnes fra dem, og den vises som et tankestrek. Saldoen er fraværende, ikke null.

regnmed kobler selv de postene som er entydige: samme beløp og samme dag først, så samme beløp innenfor fem dager. Hver bankpost og hvert bilag brukes bare én gang. **Er det flere like gode kandidater, gjetter regnmed ikke**: posten blir liggende for manuell behandling.

Under «I banken, ikke i regnskapet» står hver ukoblede bankpost, og du har tre veier:

1. **Koble til bilag …** er forslag med akkurat samme beløp. Opptil tre vises, nærmeste dato først. Et annet beløp foreslås aldri, og en manuell kobling av ulike beløp avvises med beløpene navngitt.
2. **Bokfør** for poster som ikke har noe bilag bak seg, som gebyr og renter. Velg konto, justér «Tekst på bilaget» og trykk «Bokfør og koble». Bilaget og koblingen lages i én operasjon. Er selskapet mva-registrert, kan du velge mva-sats, og mvaen skilles ut. Har du kvittering, hører utgiften hjemme i innboksen. Med aktiv attestering over grensen må den også gå der.
3. **Finn bilag** søker på beløp, tekst eller bilagsnummer og lar deg «Koble».

Under «I regnskapet, ikke i banken ennå» ligger bilag som er bokført på bankkontoen men ikke har en bankpost, ofte betalinger som ikke er trukket ennå. Under «Koblet» kan du «Fjern kobling» hvis en kobling var feil. «Ikke avstemt» er alltid fraværet av en kobling, aldri en lagret tilstand.

Kontoutskriften fra et firmakort importeres på samme måte, på kortets egen konto. Kort registrerer du under fanen Firmakort.

### Én innbetaling for flere fakturaer

Betaler en kunde flere fakturaer samlet, fordeler du banklinjen på dem:

1. Trykk **Bokfør** på bankposten, og velg «Innbetaling på faktura».
2. Velg den første fakturaen. Beløpet som er utestående fylles inn, og er det penger igjen, kommer det en ny linje.
3. Velg den neste fakturaen, og fortsett til det står «Går opp med banklinjen».
4. Trykk **Bokfør og koble**. Alle fakturaene får innbetalingen sin med ett bilag.

Står fakturanumrene, KID-en eller kundens navn i bankteksten, og beløpet stemmer på øret, er fakturaene ofte fylt ut når du trykker **Bokfør**. Det er et forslag, så se over før du bokfører. Er det flere fakturaer som kan passe, velger du selv.

Har kunden betalt for lite, retter du beløpet på fakturaen det gjelder. Resten blir stående som utestående. En faktura i utenlandsk valuta registrerer du innbetalingen på fra fakturaen.

### Utbetaling fra Vipps, Stripe eller kortterminal

Betalingsleverandøren trekker ofte gebyret før pengene kommer på konto. Da er beløpet i banken lavere enn salget, og begge deler må bokføres.

**Fra Vipps og Stripe** kan regnmed lese tallene fra rapporten:

1. Last ned rapporten som **CSV** (ikke Excel). Hos Vipps heter den «Oppgjørsrapport» og ligger under Rapporter i bedriftsportalen. Den må dekke alle dagene siden forrige utbetaling. La valget for personopplysninger stå av, for regnmed trenger ikke navnene på kundene dine. Hos Stripe finner du den under Reporting → Reports → **Payout reconciliation**. Velg datoene for utbetalingen, og sett **Timezone** til Europe/Oslo. Ellers kan salg rett etter midnatt havne på dagen før, også ved nyttår. Trykk **Export** ved siden av overskriften «Payout reconciliation», og velg CSV og «Itemized».
2. Trykk **Bokfør** på bankposten, og så **Les oppgjørsrapport**. Velg filen.
3. Salg og gebyr fylles ut. Salget er det du solgte for, minus det du har betalt tilbake til kunder. Velg hva salget var, for mva-satsen står ikke i rapporten. Har du solgt med flere satser, legger du til en linje og deler beløpet.
4. Trykk **Bokfør og koble**. Rapporten legges ved bilaget.

Passer ikke rapporten med bankposten, sier regnmed hvorfor. Har du fått flere like store utbetalinger, kan det hende datoen ikke avgjør hvilken det er. Da laster du ned en rapport for bare de dagene som hører til denne.

**Er salget fra før nyttår, eller fra en tidligere mva-termin?** Da skal det føres på salgsdagen, ikke på dagen pengene kom. Leser du rapporten, deler regnmed beløpene og setter datoen for deg. Du ser den under **Føres på dato**. Salget får da sitt eget bilag på den dagen, og står på konto 1570 til pengene kommer. Rapporten legges ved begge bilagene. Er perioden låst, sier regnmed fra, og ingenting blir ført.

**Fra andre leverandører**, for eksempel en kortterminal, skriver du tallene selv:

1. Trykk **Bokfør** på bankposten, og så **Del på flere kontoer**.
2. Skriv hele salget på den første linjen, for eksempel 1 000 kr, og velg hva det var.
3. Den neste linjen fylles ut med resten, her −30 kr. Velg «Bankgebyr og andre kostnader».
4. Trykk **Bokfør og koble** når det står «Går opp med banklinjen».
5. Åpne bilaget og legg ved oppgjørsrapporten fra leverandøren. Den dokumenterer salget.

Ble salget gjort i en tidligere mva-termin eller før nyttår, trykker du **Salget var en annen dag** før du bokfører, og velger salgsdagen på linjene med salg og gebyr.

Er salget alt fakturert i regnmed, skal det ikke føres som salg en gang til. Velg «Innbetaling på faktura» og fakturaen i stedet for salg, og før gebyret på sin egen linje.

Du kan dele andre bankposter på samme måte, både penger inn og ut. Linjene må til sammen bli det banken viser.

## Betalingsliste (pain.001)

Fanen **Betalinger** gjør åpne leverandørposter, godkjente utlegg og lønn om til en fil du laster opp i nettbanken. regnmed sender ikke betalingen selv.

1. Under «Å betale» ser du åpne leverandørposter, godkjente utlegg og lønn med forfall og KID. «Velg forfalte», «Velg lønn» eller «Velg alle» hjelper deg å velge. Velg **Betalingsdato**.
2. Trykk «Lag betalingsliste». Posten må ha gyldig kontonummer. Mangler leverandøren det, står det «mangler konto» med en lenke for å legge det inn under Leverandører. For ansatte legges kontonummeret inn under Lønn.
3. Listen vises under «Betalingslister i arbeid». **«Godkjenn»** fryser listen og lager filen, som lagres med kontrollsum. Å lage og å godkjenne er to separate handlinger. Med aktiv attestering må godkjenneren være en annen enn den som lagde listen.
4. **«Last ned betalingsfil»** og last den opp i nettbanken. Filen er en ISO 20022 pain.001-fil, med KID som referanse der den finnes.
5. Når banken har betalt, trykker du **«Registrer betalt»**. Det bokfører ett utbetalingsbilag og lukker hver leverandørpost i samme operasjon. Når du senere importerer kontoutskriften, kobles bankposten mot det bilaget.

En liste i utkast kan **annulleres**, men en godkjent liste kan ikke det: filen finnes, og hva som skjedde i banken er et oppgjørsspørsmål. Radene er en kopi av mottakerens opplysninger fra den dagen listen ble laget, så filen kan gjenskapes for alltid.

Støtten gjelder innenlandske betalinger i NOK til norske kontonumre. Utland med IBAN og BIC er ikke bygget. Kjøregodtgjørelse er en del av lønnen og står ikke som egen post.

### Betale lønn

Når lønnskjøringen er bokført, står nettolønnen til hver ansatt under «Å betale». «Velg lønn» velger lønnen som skal betales først, og setter betalingsdatoen til utbetalingsdatoen. Resten er som for andre betalinger. Når du registrerer at lønnen er betalt, blir skyldig lønn (konto 2930) gjort opp.

- Hver ansatt må ha et kontonummer. Det legger du inn under Lønn, i kolonnen **Kontonummer**. Får du beskjed om nytt nummer på e-post, sjekk det med den ansatte først.
- Bare de som har tilgang til lønn, ser radene og kan lage, godkjenne og laste ned en liste med lønn.
- Har du alt betalt lønnen i nettbanken og ført den mot 2930, forsvinner den fra «Å betale». Er bare noen av de ansatte betalt slik, tar du dem bort når du lager listen. regnmed betaler aldri ut mer enn 2930 viser.
- Retter du en lønnskjøring som er betalt, står bare forskjellen igjen å betale. Er noen betalt for mye, fører du beløpet på en fordring (for eksempel 1570) før du betaler neste lønn.
- Ligger lønnen i en liste som venter på godkjenning, må du annullere listen før du retter lønnskjøringen.

## Valutakurser

Under **Valutakurser** kan du «Hente fra Norges Bank» eller «Lagre kurs» for hånd. Kursene er daterte og beholdes, og en faktura i valuta bruker kursen på dagen. Se [Fakturering](/brukerveiledning/fakturering/#faktura-i-valuta).
