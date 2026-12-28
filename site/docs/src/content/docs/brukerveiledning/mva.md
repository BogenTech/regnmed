---
title: MVA
description: Mva-koder, terminer, terminordning, mva-spesifikasjonen og mva-meldingen, med hva som kan sendes fra regnmed i dag.
sidebar:
  order: 7
---

Mva-seksjonen viser avgiften slik den står i hovedboken, per termin og per kode, og lager mva-meldingen. Du leverer meldingen selv. Se «Mva-meldingen» lenger ned for hva som er og ikke er bygget.

## Mva-koder

regnmed bruker Skatteetatens standard mva-koder direkte. Det er de samme kodene som står i SAF-T og i mva-meldingen, så det finnes ingen oversettelse som kan gå galt. Du velger kode på hver linje i fakturaskjemaet, i bokføringsskjemaet og i Nytt bilag. Satsen hentes fra en datert tabell, så et bilag får alltid satsen som gjaldt på bilagsdatoen. Skifter satsen, ser et gammelt bilag likevel ut som da det ble bokført.

Registreringen avgjør om en kode kan brukes i det hele tatt:

- Utgående mva kan bare kreves inn av en mva-registrert selger, og inngående mva bare fradragsføres av en registrert kjøper. Statusen ligger i Firmaopplysninger under Administrasjon, med dato.
- Uregistrerte selskaper kan bare bruke kodene 0, 6 og 7, som sier at transaksjonen ligger utenfor mva-systemet. Kode 5 (fritatt omsetning) krever registrering.
- Vakten sitter i bokføringsveien, ikke bare i skjemaene. Den gjelder faktura, utlegg, innboks, manuelle bilag og kassaoppgjør. Importert historikk er unntatt.

Gjelder koden kjøp fra utlandet med omvendt avgiftsplikt, bokfører regnmed den beregnede avgiften selv (kontoene 2701 og 2711), slik at den står i regnskapet og ikke bare i rapporten.

## Terminer og terminordning

En termin er normalt to måneder: 1 er januar–februar, og 6 er november–desember. Fristen for å levere er en måned og 10 dager etter terminen, med særregelen 31. august for 3. termin.

Noen selskaper har en annen ordning, etter vedtak fra Skatteetaten:

- **Årstermin** (frist 10. mars) for virksomhet under omsetningsgrensen, etter søknad.
- **Primærnæring** (frist 10. april).

Under «Terminordning» på Mva-siden registrerer du **Ny ordning** med **Gjelder fra** og en **Vedtaksreferanse** (for eksempel Skatteetatens brev). Ordningen som Skatteetaten har gitt deg registreres, den gjettes aldri ut fra tall. Historikken ligger igjen, og spesifikasjonen, meldingen og terminvelgeren følger ordningen. Terminer utenfor ordningen avvises. Kortere terminer som pålegges ved restanse er ikke bygget.

## Mva-spesifikasjonen

Velg år og termin på Mva-siden. Du får en tabell per kode med **Grunnlag**, **Mva**, **Utgående mva** og **Fradrag**, og summen å betale eller til gode. Åpne en kode for å se posteringene bak: bilag, dato, konto, tekst, part og grunnlag.

Avgiften er **beregnet** fra grunnlaget per sats, ikke summen av det som er bokført. Det er med vilje: forskjellen mellom spesifikasjonen og saldoen på mva-kontoene (2700 og 2710) er nettopp kontrollen regnskapsføreren skal gjøre før meldingen sendes. En termin som går over et satsskifte har en linje per sats.

## Mva-meldingen

Mva-meldingen lages av de samme linjene som spesifikasjonen, i hele kroner og med fortegn slik Skatteetaten leser dem. Kode 0 rapporteres ikke. Filen kontrolleres mot Skatteetatens offisielle skjema.

### Send fra regnmed

Når terminen er over, kan du sende meldingen rett til Skatteetaten:

1. Trykk **«Godkjenn og send»** under «Mva-meldingen», og se over terminen og beløpet.
2. Logg inn med ID-porten. Innloggingen din er godkjenningen av meldingen.
3. Skatteetaten kontrollerer meldingen før den leveres. Finner de feil, blir ingenting levert, og siden viser hva som må rettes.
4. Når Skatteetaten har svart, ser du beløp, frist og KID, og du kan laste ned kvitteringen.

Du trenger tre ting:

- rollen **Bokføring** eller **Administrator** i regnmed
- at selskapet har godtatt kundevilkårene (Administrasjon → Firmaopplysninger)
- rett til å levere mva-melding for selskapet i Altinn. Er du regnskapsfører, må byrået ditt ha gitt deg klienten der.

Kommer svaret sent, viser siden knappen **«Logg inn og hent svar»**. Er noe feil i en melding som er levert, retter du regnskapet og trykker **«Send korrigert melding»**. Den siste meldingen er den som gjelder.

:::note
Innsendingen er godkjent i Skatteetatens testmiljø, men ingen har brukt den i produksjon ennå. Se etter kvitteringen før du regner meldingen som levert.
:::

### Last ned og lever selv

Du kan også trykke **«Last ned mva-meldingen (XML)»** og levere den gjennom et annet system.

SAF-T for hele året ligger under Rapporter.

## Kontroller før du leverer

1. Åpne spesifikasjonen for terminen og se på hver kode. Åpne posteringene bak en kode du ikke kjenner igjen.
2. Sammenlign netto med saldoen på mva-kontoene.
3. Er alle bilag bokført, og er perioden klar til å låses? Se under Administrasjon → Periode.
4. Send meldingen, eller last den ned og lever selv.

<img src="/screens/mva-light.png" alt="Mva-spesifikasjon per kode" width="1440" height="900" loading="lazy" />
<img src="/screens/mva-dark.png" alt="Mva-spesifikasjon per kode" width="1440" height="900" loading="lazy" />
