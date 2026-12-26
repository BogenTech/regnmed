---
title: Vanlige spørsmål
description: "Korte svar på det folk lurer mest på: retting av bilag, eksport, mva-melding, a-melding, tilgang og pris."
sidebar:
  order: 46
---

## Regnskapet

**Kan jeg slette eller endre et bilag?**
Nei. Hovedboken kan bare utvides, og det er sikret i regelverket, i databasen og med kryptografi. Du retter en feil med et motsatt bilag, og begge blir stående. Det er også slik god bokføringsskikk fungerer. Se [Verifiser regnskapet ditt](/brukerveiledning/verifiser-regnskapet/).

**Hvorfor har noen bilagsnumre ingen hull?**
Bilagsnummer er sammenhengende per journal og regnskapsår. En ikke-bokført forhåndsvisning bruker aldri opp et nummer.

**Kan jeg ta regnskapet med meg ut?**
Ja, når som helst. SAF-T-eksport finnes under Rapporter → SAF-T. Vil du ha alt, også bilag, lønn og aksjeeierbok, finner du én samlet fil under Administrasjon → Data og avslutning. Begge virker også om abonnementet er sperret. Se [Abonnement og priser](/brukerveiledning/abonnement-og-priser/).

**Hva skjer med dataene når jeg slutter?**
De slettes 90 dager etter at selskapet er avsluttet og den betalte perioden er slutt. Du får en e-post minst 30 dager før. Se [Ta med data og avslutte](/brukerveiledning/ta-med-data-og-avslutte/).

**Hvordan kommer jeg fra et annet system?**
Med SAF-T-import, pluss CSV for kontakter og åpne poster. Se [Migrering](/brukerveiledning/migrering/).

**Hvorfor nekter regnmed å bokføre i en periode?**
Perioden er låst. Rettelsen føres i en åpen periode. Se [Rapporter og årsavslutning](/brukerveiledning/rapporter-og-arsavslutning/).

## Det offentlige

**Kan regnmed sende mva-meldingen for meg?**
Regnmed lager mva-meldingen og lar deg laste den ned som fil. Direkte innsending til Skatteetaten er ikke på plass ennå.

**Kan regnmed sende a-meldingen?**
Meldingen lages og valideres, og innsendingen er prøvd mot Skatteetatens testmiljø. I produksjon venter den på Altinn-systembruker, så foreløpig leverer du a-meldingen på annen måte. Se [Lønn og a-melding](/brukerveiledning/lonn/).

**Kan regnmed levere aksjonærregisteroppgaven?**
Delvis. Regnmed leverer bare transaksjonstypene det er sikre koder for, og nekter resten i stedet for å gjette. Se [Aksjeeierbok](/brukerveiledning/aksjeeierbok/).

**Hva med skattemelding og næringsspesifikasjon?**
For aksjeselskap og enkeltpersonforetak, under Rapporter → Skattemelding. Du godkjenner med ID-porten. For et enkeltpersonforetak sender regnmed næringsspesifikasjonen med innehaverens skattemelding som et utkast, og innehaveren leverer selv på skatteetaten.no. Se [Rapporter og årsavslutning](/brukerveiledning/rapporter-og-arsavslutning/).

**Hva med e-faktura?**
Regnmed lager EHF-faktura (PEPPOL BIS Billing 3.0) av hver faktura og leser mottatt EHF inn i innboksen som et bokføringsforslag. Sending og mottak gjennom et aksesspunkt er prøvd på testnettet, men ikke åpnet for kunder ennå.

## Tilgang

**Hvorfor får jeg «ikke funnet» på et selskap jeg vet finnes?**
Du har ikke tilgang. Regnmed svarer som om selskapet ikke fantes, så ingen skal kunne lære hvilke selskaper som finnes. Be en administrator om en invitasjon. Se [Tilgang og roller](/brukerveiledning/tilgang-og-roller/).

**Kan regnmed selv se regnskapet mitt?**
Bare for å hjelpe deg eller rette feil, og aldri uten at du får vite det. BogenTech må skrive en begrunnelse, og tilgangen varer i høyst 24 timer. Den gir lesing uten lønn til dere ber om mer, og en administrator kan avslutte den når som helst. Dette gjelder når selskapet har godtatt kundevilkårene som gjelder fra 15. februar 2027, og for alle fra den datoen. Se [Støttetilgang](/brukerveiledning/tilgang-og-roller/#støttetilgang).

**Hva er forskjellen på en invitasjon og et oppdrag?**
En invitasjon gir en person tilgang til selskapet ditt. Et oppdrag gir et byrå tilgang, følger avtalen og kan avsluttes samme dag.

## Pris og drift

**Hva koster det?**
Det kommer an på pakken, som følger størrelsen på regnskapet. Den gjeldende prislisten står på [regnmed.no/priser](https://www.regnmed.no/priser/). Prisen er per selskap og uten mva, og brukere koster aldri ekstra.

**Hva skjer hvis jeg slutter å betale?**
Etter prøvetid, frist og sperre stopper det som endrer regnskapet. Lesing, eksport og styring virker alltid.

**Hvordan slutter jeg?**
Ta ut alle data og avslutt selskapet under Administrasjon → Data og avslutning. Se [Ta med data og avslutte](/brukerveiledning/ta-med-data-og-avslutte/).

**Kan jeg kjøre regnmed selv?**
Ja. Kildekoden er åpen under AGPL-3.0. Kjører du den selv, gjelder lisensen. Kunder av den hostede tjenesten trenger ingen lisens.

**Kan jeg bruke min egen AI-agent?**
Ja, med rollen du velger og et menneske som godkjenner bokføring hvis du ber om det. Se [Ta med din egen AI-agent](/brukerveiledning/ai-agent/).
