# regnmed documentation

Audit-facing documentation: what the system guarantees, where each
guarantee is enforced, and where it is tested. Written for revisorer,
certification processes, and developers joining the project. Every
milestone updates the relevant document in the same change (policy in
CLAUDE.md).

| Document | Covers |
| --- | --- |
| [api.md](api.md) | Den offentlige API-referansen: alle endepunkter, felles regler, stabilitet |
| [integrations.md](integrations.md) | Maskin-tilgang: client_credentials-identitet, rolle per selskap, attribusjon, ratebegrensning |
| [meldinger.md](meldinger.md) | Meldinger: samtaler én-til-én mellom ansatte, byråets kontaktperson og selskapets agenter; hvem når hvem, melding til agent = oppgave, vedlegg i innboksen, NATS leverer |
| [agent.md](agent.md) | Ta med din egen agent: MCP-serveren, verktøytabellen, rollepromptene, oppgaver til en agent |
| [ledger.md](ledger.md) | The append-only, hash-chained ledger: the three immutability layers, verification, and the trust model |
| [blob-store.md](blob-store.md) | Dokumenter i objektlagring: innholdsadressert etter SHA-256, hash sjekket ved hver lesing, flytting av eksisterende dokumenter |
| [jobs.md](jobs.md) | Bakgrunnsjobber: SAF-T-import og revisjonsrapporten i `regnmed work`, køen som dørklokke, grep i databasen, skalering med replikaer |
| [anchoring.md](anchoring.md) | External anchoring: Merkle snapshots of chain heads, the public root feed, RFC 3161 witnesses |
| [mva.md](mva.md) | VAT: standard codes, dated rates, beregning rules, mva-spesifikasjon, mva-melding |
| [rapporter.md](rapporter.md) | Lovpålagte spesifikasjoner: bokførings-/kontospesifikasjon, saldobalanse, resultat og balanse |
| [hovedbok.md](hovedbok.md) | Kontoplan (standardkatalog + egne kontoer), drill-down per konto, manuell bilagsføring, lesemodellen (månedssummene rapportene leser) |
| [saft/README.md](saft/README.md) | SAF-T Financial export and the vendored official artifacts |
| [reskontro.md](reskontro.md) | Kunde-/leverandørspesifikasjon, åpne poster, hash format v2 |
| [dimensjoner.md](dimensjoner.md) | Avdeling/prosjekt på posteringene, hash format v3, resultat per dimensjon |
| [timer.md](timer.md) | Timeføring: heltallsminutter, månedslås, fakturagrunnlag gjennom fakturaflyten |
| [faktura.md](faktura.md) | Utgående faktura: gap-free numbers, KID, kreditnota |
| [produkter.md](produkter.md) | Produktregister (kopiert ved utstedelse) og enkelt varelager: insert-only bevegelser, gjennomsnittskost, varetelling |
| [periodisering.md](periodisering.md) | Periodisering: fordeling av kostnad og inntekt over månedene de hører hjemme i (rskl. §4-1) — aldri av merverdiavgiften |
| [balansedokumentasjon.md](balansedokumentasjon.md) | Balansedokumentasjon: hva hver balansepost består av ved periodeslutt (bokføringsloven §11) — manglende dokumentasjon er et avvik |
| [kontantsalg.md](kontantsalg.md) | Kontantsalg: kontantfaktura (§5-3) og kassaoppgjør fra et kassasystem (§5-4) — kassadifferansen alltid som eget bilag |
| [arsavslutning.md](arsavslutning.md) | Årsavslutning: resultatdisponering til egenkapital og skattekostnad som ett ordinært bilag (rskl. §6-1, §6-2) |
| [enk.md](enk.md) | Enkeltpersonforetak: privatuttak og private innskudd mot egenkapitalen, mva på uttak som et spørsmål, egenkapitaloppstilling og spesifikasjon av uttak (bokføringsforskriften § 3-1 nr. 5) |
| [aarsregnskap.md](aarsregnskap.md) | Årsregnskap til Regnskapsregisteret (RR-0002, #12): tallene fra hovedboken per kontoserie, validert mot skjemaet Brreg-appen serverer og Brønnøysunds XSD-er (dagens og januar 2027), forhåndsvisning og nedlasting, og «Godkjenn og send»: en person signerer i Altinn med sin ID-porten-innlogging. Av til driftsinnstillingene er satt |
| [aarsregnskap-testoppsummering.md](aarsregnskap-testoppsummering.md) | Testoppsummeringen Brønnøysundregistrene krever før produksjon: hva som er prøvd i TT02, status og kjente feil og mangler. Legges fram når Brønnøysund ber om det |
| [anlegg.md](anlegg.md) | Anleggsregister: lineære avskrivninger som ordinære bilag, skattemessig saldo per gruppe, avhending m/ gevinst/tap |
| [utlegg.md](utlegg.md) | Utlegg og kjøregodtgjørelse: uforanderlige krav, enveis beslutninger, statens satser fra satsregisteret |
| [valuta.md](valuta.md) | Flervaluta: hash format v4, daterte kurser fra Norges Bank, realisert agio i samme transaksjon som matchen |
| [purring.md](purring.md) | Betalingsoppfølging: aldersfordeling, purregebyr/forsinkelsesrente som bilag, inkassovarsel |
| [budsjett.md](budsjett.md) | Budsjett og avviksrapport: arbeidsdokument til det fastsettes, versjoner en rapport kan navngi |
| [perioder.md](perioder.md) | Periodelåsing (ajourhold) and bilagsvedlegg (oppbevaringsplikt) |
| [bilagsinnboks.md](bilagsinnboks.md) | The client→accountant inbox: immutable uploads, atomic bokføring |
| [epost-inn.md](epost-inn.md) | E-post-inn til innboksen: adressen som kapabilitet, ukjent avsender i karantene, én mail-rail |
| [bilagstolkning.md](bilagstolkning.md) | Forslag fra dokumentets egen tekst: PDF-tekstlag, kontrollsiffer-heuristikk, kontoforslag fra historikken — aldri automatisk bokføring |
| [attestering.md](attestering.md) | Godkjenningsflyt før bokføring og betaling: valgfri policy, insert-only beslutningsspor, fire øyne håndhevet i transaksjonen |
| [portal.md](portal.md) | The web portal: SPA architecture, OIDC+PKCE, theme contract |
| [marketplace.md](marketplace.md) | Onboarding from BRREG; firm autorisasjon via Finanstilsynet |
| [lonn.md](lonn.md) | Lønn, første del: fastlønn, prosenttrekk, aga per sone og feriepengeavsetning som ett bilag; a-meldingen rendret og XSD-validert, men nektet for hvert felt modellen mangler (vendored skjema i [amelding/](amelding/README.md)) — og den lange listen over hva som ennå IKKE er bygget |
| [aksjonaer.md](aksjonaer.md) | Aksjeeierbok (aksjeloven §4-5) og aksjonærregisteroppgaven RF-1086: eierandelen beregnet fra hendelser, fødselsdato i boken og fødselsnummer bare i innsendingen, og kodene vi ikke gjetter |
| [selvstendig.md](selvstendig.md) | Betalinger til selvstendig næringsdrivende (tidligere RF-1321): kundens egen vurdering per leverandør, fakturert eks. mva fra leverandørreskontroen, JSON validert mot Skatteetatens skjema, nedlasting og innsending med systembruker (første levering, en korrigering med 0 kr og en mottaker med D-nummer godkjent i test 2026-12-01, et avvist svar samme dag, og et feilsvar på selve kallet, tatt opp for hånd utenom regnmed 2026-12-02) |
| [skattemelding.md](skattemelding.md) | Skattemelding og næringsspesifikasjon (#11) — næringsspesifikasjonen for AS fra hovedboken (XSD-validert, forhåndsvisning) og «Godkjenn og send» gjennom Altinn-appen med Skatteetatens kontroll først, prøvd mot etterligninger, ikke mot TT02; 2026-versjonen er ikke bekreftet |
| [revisjon.md](revisjon.md) | Revisorrollen: read-only access and the one-click verification report |
| [migration.md](migration.md) | SAF-T import: the universal migration path |
| [ehf.md](ehf.md) | EHF/PEPPOL ut og inn: dokumentet vi sender og leser, transporten som egen tier |
| [inntektsmelding.md](inntektsmelding.md) | Inntektsmelding til Nav (#184) — forslag, ikke bygget: Navs API-er slik de er dokumentert, hva lønnen mangler, flyten og avgjørelsene som gjenstår |
| [frister.md](frister.md) | Frister fra Skatteetaten: kommende og forfalte frister for mva-melding og skattemelding hentet med systembruker, vist på Oversikt og brukt til å kontrollere mva-fristene vi beregner; kjeden bevist mot testmiljøet 2026-12-03 (tomme lister), et svar med innhold står igjen |
| [trekkpalegg.md](trekkpalegg.md) | Trekkpålegg: pålegg registrert for hånd (#339) trekkes, bokføres, betales og rapporteres; henting fra Skatteetatens API (#334) er bygget og bevist i testmiljøet (trukket, betalt og rapportert) og gitt i produksjon 2026-12-11, ikke tatt i bruk; avløsningen av et registrert pålegg gjenstår |
| [efaktura.md](efaktura.md) | E-faktura ut fra 1.1.2027 — forslag, ikke bygget: lovkravet (ELMA-regelen), leverandør framfor eget aksesspunkt, én utsendelseslogg, faser og operatørens avgjørelser |
| [bank.md](bank.md) | Bank reconciliation: camt.053 import, matching, connectivity tiers |
| [betaling.md](betaling.md) | Betalingsliste og remittering: pain.001, enveis kjøringer, oppgjør som lukker reskontroen |
| [secrets.md](secrets.md) | Ingenting hemmelig i repoet, heller ikke kryptert — hvor Maskinporten-nøkkelen faktisk ligger, og én nøkkel per maskin |
| [auth.md](auth.md) | **Hvem kan gjøre hva, og hvor er det håndhevet** — aktørene, rettighetsvokabularet, de innebygde og egendefinerte rollene, og den maskinsjekkede tilgangsmatrisen |
| [personvern.md](personvern.md) | Personopplysninger: hva som lagres og hvorfor, hva `/anchors` offentliggjør, uttaket av alle data i én fil, avslutning av et selskap, og når et avsluttet selskap slettes |
| [abonnement.md](abonnement.md) | Regnmeds egen kasse: statuser beregnet aldri lagret, prislisten som data, fakturering gjennom egen motor — og sperren som aldri tar hovedboken som gissel |
| [kundevilkar.md](kundevilkar.md) | Kundevilkår og databehandleravtale som viderefører Digdirs og Skatteetatens bruksvilkår for sluttbrukersystemer. Teksten er det kunden godtar, og ingenting annet |
| [kundevilkar-gjennomgang.md](kundevilkar-gjennomgang.md) | Den interne gjennomgangen av kundevilkårene (2026-12-18, uten advokat): sporingstabell krav for krav, spørsmålene med svar, og bilag 1 mot personvernforordningen |
| [vilkar-teknisk.md](vilkar-teknisk.md) | Hvordan koden håndhever kundevilkårene: aksept, arkiverte versjoner, registeret over kall til myndighetene (§7.1) — dokumentasjon, ikke vilkårstekst |
| [gov.md](gov.md) | The government rail: Maskinporten, Skatteetaten APIs, operational setup |
| [produksjon.md](produksjon.md) | Sjekklisten for å slå på integrasjonene i produksjon: bestillinger, hemmeligheter, adresser i `deploy/prod` og rekkefølgen |
| [avhengigheter.md](avhengigheter.md) | Nyeste Rust i hvert bygg, ukentlige oppdateringer av bibliotekene, varsling om sårbarheter og funnene vi lever med |
| [frugality.md](frugality.md) | The resource budget and the CI gate that enforces it |
| [deploy.md](deploy.md) | Base + overlays, production checklist, bootstrap of the first login, verified backups, TLS |
| [regelverk.md](regelverk.md) | Rules as data: dated satser, per-year authority artifacts, the yearly regelverksrevisjon |

Conventions used everywhere:

- **Money is integer øre** (`Ore(i64)`), positive = debit, negative =
  credit. Floats never touch monetary or tax arithmetic.
- **Balances are queries** — always `SUM(amount_ore)`, never stored
  mutable state.
- **Norwegian domain terms** (bilag, termin, grunnlag, oppdrag) are kept
  untranslated in code, reports and documents.
- Formats owned by authorities (SAF-T, mva-melding) are validated against
  the authority's own published XSD, vendored in this repo, on every test
  run and in CI.
