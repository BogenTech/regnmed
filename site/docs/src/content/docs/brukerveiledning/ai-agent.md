---
title: Ta med din egen AI-agent
description: La din egen AI-modell arbeide som ansatt eller regnskapsfører i selskapet, med samme rettigheter og samme sporbarhet som et menneske.
sidebar:
  order: 44
---

Du kan la din egen AI-modell arbeide i selskapet ditt, som ansatt eller som regnskapsfører. **Regnmed har ingen egen modell og selger ikke bruk av modeller.** Du velger leverandør og modell, og betaler dem direkte.

Det er to måter å gjøre det på:

- **Koble til din egen Claude, ChatGPT eller lignende.** Du logger inn i nettleseren, og agenten handler for deg. Det er beskrevet rett under.
- **Gi selskapet en egen agent**, med eget navn og egen rolle. Det er resten av siden.

Teknisk oppsett står i [dokumentasjon for utviklere](/developers/). Her er det du som eier selskapet trenger å vite.

## Koble til din egen agent

1. Kopier adressen: `https://api.regnmed.no/mcp`. Den står også i portalen under Administrasjon → Brukere og roller, i kortet **Personlige agenter**.
2. Legg den til i agenten din som en egen tilkobling. I Claude og ChatGPT heter det «connector». Vi har prøvd det med Claude. ChatGPT bruker samme standard, men er ikke prøvd ennå.
3. Nettleseren åpner innloggingen til regnmed. Logg inn som vanlig, og les siden som spør om du vil gi programmet tilgang. Den sier hvilket program det er. Godkjenn bare hvis det er du som startet dette.
4. Gå tilbake til agenten og spør om noe, for eksempel «Hvilke fakturaer er forfalt?»

**Det agenten henter, sendes til leverandøren av agenten**, for eksempel Anthropic eller OpenAI. Det kan være alt du selv ser i regnmed, også lønn og kundenes navn. Avklar med selskapet før du kobler til, og velg en avtale hos leverandøren som passer for det.

Agenten ser og gjør det samme som deg, med noen unntak:

- Den kan aldri godkjenne noe: ikke betalinger, ikke utlegg, ikke attestering.
- Den kan ikke endre hvem som har tilgang, og ikke sende inn mva-melding, årsregnskap eller skattemelding.
- Du og agenten teller som én person der regnmed krever to. Du kan altså ikke godkjenne noe agenten din har laget.
- Den kan ikke laste opp filer. Kvitteringer, bilag og kontoutdrag legger du inn i portalen selv.

Timer og utlegg agenten fører, er dine. Bilag den bokfører, er merket med både deg og programmet, for eksempel «Kari Eier via claude.ai». Et bokført bilag kan ikke endres, bare føres tilbake med et nytt, så la agenten vise deg hva den vil bokføre først.

**Innbetalinger i banken:** Be for eksempel agenten om å «bokføre innbetalingene fra kunder». Den kan føre én innbetaling på flere fakturaer. Den er bedt om å gjøre det bare når bankteksten nevner fakturaene eller kunden og beløpet stemmer på øret, og ellers spørre deg.

**Utbetaling fra Vipps eller kortterminal:** Er selskapet ikke mva-registrert, kan agenten føre utbetalingen for deg. Fortell den hva du solgte for, hva gebyret var og hvilken dag salget var, for det står ikke i banken. Er salget fra før nyttår, fører den det på salgsdagen. Er selskapet mva-registrert, bokfører du utbetalingen selv i [Bank](/brukerveiledning/bank/), der du velger mva-satsen.

**Koble fra:** åpne Profil i brukermenyen og velg **Tilkoblede programmer**. Agenten mister tilgangen innen en time. Mister du tilgangen til et selskap, mister agenten den samtidig.

**For administratoren:** Kortet **Personlige agenter** viser hvem som har koblet til hva, og når det sist ble brukt. Der kan du også slå av personlige agenter for hele selskapet. Det virker med en gang. Personlige agenter teller ikke med i pakkens grense for integrasjoner og agenter.

## En agent er en bruker

Agenten får ingen spesialregler. Den er en bruker med en rolle, valgt av deg blant de innebygde rollene eller dine egne. Rettigheter, sporing og tilbakekalling fungerer likt som for et menneske:

- Alt agenten gjør er knyttet til agenten i sporet, på samme måte som for en person.
- Du kan trekke tilbake tilgangen når som helst, og den virker med en gang.
- Agenten kan **aldri** få rettigheter som styrer hvem som har tilgang. Den kan gjøre jobben, men ikke utvide sin egen tilgang.

## Forslag eller bokføring

Rollen avgjør om agenten kan bokføre. En agent med en rolle som ikke kan bokføre, kan bare lese og foreslå.

- Selskapet kan kreve at **bilag en agent bokfører fra innboksen, attesteres av et menneske, uansett beløp**. En annen agent kan ikke attestere. Du slår det på i attesteringspolicyen. Beløpsgrensen er feil målestokk for en maskin, for det som gjør et bilag verdt et blikk er at ingen har sett det.

## Oppsett i portalen

Under Administrasjon → Brukere og roller ligger **Agenter og integrasjoner**:

1. Trykk **Ny agent**. Gi agenten et navn og en rolle, og skriv eventuelle egne instrukser.
2. Velg leverandør og modell, og legg inn API-nøkkelen du har fått fra leverandøren. Nøkkelen lagres kryptert og vises aldri igjen.
3. Trykk **Opprett**. Regnmed kjører agenten, og den er klar til å få oppgaver.

**Hvis nøkkelen slutter å virke**, for eksempel fordi den er utløpt eller slettet, svarer agenten at leverandøren ikke godtok den. Legg inn en ny: finn agenten i samme kort, og velg **Mer** → **Bytt modell**. Gi så oppgaven på nytt.

Regnskapsdata agenten trenger, sendes til leverandøren du velger. Kontroller at du har en avtale med leverandøren som dekker det.

Kjører du agenten på din egen maskin, registrerer du den i stedet med klient-ID-en den logger inn med. Da ligger hemmeligheten i agentens egen konfigurasjon, ikke i regnmed.

**Oppgaver til en agent** lar deg gi agenten en oppgave i klartekst («Gi oppgaven»). Oppgaven kan ikke endres etter at den er gitt, så sporet viser hva agenten faktisk ble bedt om. En endret oppgave er en ny oppgave. Agenten svarer med et resultat, eller med et spørsmål når den er usikker. Du kan svare på spørsmålet («Svar til agenten»). Agenten kan ikke gi seg selv oppgaver, og det er det som gjør sporet verdt å lese.

Under **Siste endringer fra agenter og integrasjoner** ser du hva agentene har gjort.

## Hva agenten ikke gjør

- Agenten kan ikke få tilgang til å styre medlemmer, oppdrag, integrasjoner eller selskapsinnstillinger.
- En agent som er usikker, har en konkret handling: den stiller et spørsmål i stedet for å gjette.
- Vil du kjøre MCP-serveren på din egen maskin, for eksempel for å la agenten lese filer der, må du bygge den fra kildekoden. Ferdige programfiler er ikke på plass ennå.

Se også [Teknisk dokumentasjon: Agent](/teknisk/agent/) og [Integrasjoner](/teknisk/integrations/).

<img src="/screens/integrasjoner-light.png" alt="Agenter og integrasjoner" width="1440" height="900" loading="lazy" />
<img src="/screens/integrasjoner-dark.png" alt="Agenter og integrasjoner" width="1440" height="900" loading="lazy" />
