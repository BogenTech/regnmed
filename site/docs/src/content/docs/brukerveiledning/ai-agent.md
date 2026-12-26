---
title: Ta med din egen AI-agent
description: La din egen AI-modell arbeide som ansatt eller regnskapsfører i selskapet, med samme rettigheter og samme sporbarhet som et menneske.
sidebar:
  order: 44
---

Du kan la din egen AI-modell arbeide i selskapet ditt, som ansatt eller som regnskapsfører. **Regnmed har ingen egen modell og selger ikke bruk av modeller.** Du velger leverandør og modell, og betaler dem direkte.

Teknisk oppsett står i [dokumentasjon for utviklere](/developers/). Her er det du som eier selskapet trenger å vite.

## En agent er en bruker

Agenten får ingen spesialregler. Den er en bruker med en rolle, valgt av deg blant de innebygde rollene eller dine egne. Rettigheter, sporing og tilbakekalling fungerer likt som for et menneske:

- Alt agenten gjør er knyttet til agenten i sporet, på samme måte som for en person.
- Du kan trekke tilbake tilgangen når som helst, og den virker med en gang.
- Agenten kan **aldri** få rettigheter som styrer hvem som har tilgang. Den kan gjøre jobben, men ikke utvide sin egen tilgang.

## Forslag eller bokføring

Rollen avgjør om agenten kan bokføre. En agent med en rolle som ikke kan bokføre, kan bare lese og foreslå.

- Selskapet kan kreve at **bilag en agent bokfører fra innboksen, attesteres av et menneske, uansett beløp**. En annen agent kan ikke attestere. Du slår det på i attesteringspolicyen. Beløpsgrensen er feil målestokk for en maskin, for det som gjør et bilag verdt et blikk er at ingen har sett det.

## Oppsett i portalen

Under Administrasjon → Oppdrag og integrasjoner ligger **Agenter og integrasjoner**:

1. Trykk **Ny agent**. Gi agenten et navn og en rolle, og skriv eventuelle egne instrukser.
2. Velg leverandør og modell, og legg inn API-nøkkelen du har fått fra leverandøren. Nøkkelen lagres kryptert og vises aldri igjen.
3. Trykk **Opprett**. Regnmed kjører agenten, og den er klar til å få oppgaver.

Regnskapsdata agenten trenger, sendes til leverandøren du velger. Kontroller at du har en avtale med leverandøren som dekker det.

Kjører du agenten på din egen maskin, registrerer du den i stedet med klient-ID-en den logger inn med. Da ligger hemmeligheten i agentens egen konfigurasjon, ikke i regnmed.

**Oppgaver til en agent** lar deg gi agenten en oppgave i klartekst («Gi oppgaven»). Oppgaven kan ikke endres etter at den er gitt, så sporet viser hva agenten faktisk ble bedt om. En endret oppgave er en ny oppgave. Agenten svarer med et resultat, eller med et spørsmål når den er usikker. Du kan svare på spørsmålet («Svar til agenten»). Agenten kan ikke gi seg selv oppgaver, og det er det som gjør sporet verdt å lese.

Under **Siste endringer fra agenter og integrasjoner** ser du hva agentene har gjort.

## Hva agenten ikke gjør

- Agenten kan ikke få tilgang til å styre medlemmer, oppdrag, integrasjoner eller selskapsinnstillinger.
- En agent som er usikker, har en konkret handling: den stiller et spørsmål i stedet for å gjette.
- Vil du bruke en agent på din egen maskin, må du bygge MCP-serveren fra kildekoden. Ferdige programfiler er ikke på plass ennå.

Se også [Teknisk dokumentasjon: Agent](/teknisk/agent/) og [Integrasjoner](/teknisk/integrations/).

<img src="/screens/integrasjoner-light.png" alt="Agenter og integrasjoner" width="1440" height="900" loading="lazy" />
<img src="/screens/integrasjoner-dark.png" alt="Agenter og integrasjoner" width="1440" height="900" loading="lazy" />
