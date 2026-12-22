# Kundevilkårene: grunnlag for juridisk gjennomgang

Arbeidsdokument for gjennomgangen av `docs/kundevilkar.md` (#185). Det er
**ikke** en del av vilkårene: vilkårsteksten er hashet, og alt som står i
den må kunden godta (`docs/vilkar-teknisk.md`). Derfor står sporingen og
spørsmålene her.

Vilkårene er skrevet for å oppfylle §1.2 i Digdirs *Bruksvilkår for
sluttbrukersystemleverandører i Altinn* (v1.0, 2025) og Skatteetatens
*Bruksvilkår for tilgang til Skatteetatens tjenester – Leverandør av
sluttbrukersystem*, som begge krever at leverandøren har en avtale med
hver kunde som viderefører vilkårene — og for å gi BogenTech de vernene
en leverandør av en rimelig standardtjeneste trenger. Punktnumrene under
viser til `docs/kundevilkar.md`.

**Gjennomgått internt 2026-12-18, uten advokat (#359).** Operatøren valgte
å sette vilkårene i kraft på en intern gjennomgang i stedet for å vente på
en advokat. Gjennomgangen sjekket sporingstabellen mot Digdirs og
Skatteetatens tekster, bilag 1 mot personvernforordningen art. 28 nr. 3 og
art. 9, og tok stilling til hvert spørsmål under. Svarene er vurderinger,
ikke juridisk rådgivning. Kommer en advokat inn senere, er spørsmålene og
svarene her stedet å begynne, og en rettet tekst blir en ny versjon som
varsles etter §14.1.

**Versjonen som rulles ut, er datert 2026-12-19 og binder fra
utrullingen**, uten 30 dagers varsel. (Versjonen datert 2026-12-18 kom
aldri i produksjon; 2026-12-19 legger bare til Recommand, se under.) Varselet i §14.1 gjelder endringer i vilkår som alt binder,
og ingen tidligere versjon gjorde det: alle sa «gjelder ikke ennå». En
senere dato ville latt det ikke-bindende utkastet telle som godtatt fram
til da, slik at et selskap kunne sende inn uten den avtalen Digdirs §1.2
krever. Et selskap som bare har godtatt et utkast, må godta denne
versjonen før neste innsending.

**Recommand som underdatabehandler (2026-12-19, #417).** E-faktura sendes
og mottas gjennom Recommand (BRBX BV, Belgia; docs/efaktura.md), og
leverandøren står derfor i bilag 1 punkt 8 fra denne versjonen, slik at
den ikke krever en ny aksept senere. Recommands egen liste
(recommand.eu/en/legal/subprocessors, gjeldende fra 2026-10-14) har
plattform og sikkerhetskopier i EU, og databehandleravtalen deres lover
drift i EØS og EUs standardkontrakter for resten. Listen har også
underleverandører utenfor EØS, og operatøren vurderte dem slik
2026-12-18, ut fra listen og Recommands åpne kildekode:

- **Apollo.io (USA)** gjenkjenner besøkende på Recommands nettsted og ser
  ingen fakturaer.
- **Postmark (USA)** sender Recommands e-post. Fakturainnhold går den
  veien bare når avsenderen ber om e-post som reserve for Peppol, eller
  når noen legger inn varslingsadresser på selskapet hos Recommand.
  regnmed gjør ingen av delene (kildekoden: `email-fallback.ts` sender
  bare til adresser avsenderen oppgir, og varslingsadressene opprettes
  bare med et uttrykkelig API-kall).
- **Cloudflare («EU/Global»)** terminerer TLS, så en faktura kan i
  prinsippet dekrypteres på et kantpunkt utenfor EØS. Norsk trafikk går i
  praksis til nærmeste punkt i Norden.
- **GitHub og Slack (USA/EU)** brukes til kildekode og intern
  kommunikasjon, som kan nevne kunder.

Bilag 1 punkt 11 lovet tidligere ingen overføring ut av EØS uten
skriftlig samtykke, og Cloudflare, GitHub og Slack kunne ikke utelukkes.
Operatøren valgte derfor å si det som det er, framfor å love mer enn
leverandøren gjør: punkt 11 gjelder fortsatt regnmeds egne overføringer,
men underdatabehandlernes egne underleverandører kan behandle begrensede
opplysninger utenfor EØS med et gyldig grunnlag etter kapittel V, og
listen deres er lenket. Recommand ble ikke spurt: et svar var ikke
ventet før 1. januar.

**Kildene, lest i sin helhet 2026-12-18:** Digdirs bruksvilkår versjon
1.0 (2025, `samarbeid.digdir.no/media/1944/download`) og Skatteetatens
bruksvilkår på
`skatteetaten.no/samarbeidspartnere/sluttbrukersystemer/bruksvilkar/`
(overskriftene i tabellen er sidens egne).
Skatteetaten har varslet en oppdatert versjon fra 1. februar 2027
(nyhet 16.12.2026): ubrukt tilgang kan slettes etter 18 måneder,
henvendelser går gjennom deres brukerstøtte, nytt telefonnummer for
sikkerhetshendelser. Ingen av endringene er en plikt som må videreføres
til kunden, så vilkårene trenger ingen ny versjon for dem. Sjekkes på nytt
ved den årlige regelverksrevisjonen.

## Sporingstabell: hvilket krav hvert punkt dekker

| Krav | Kilde | Dekket i |
| --- | --- | --- |
| Avtale med kunden som ivaretar bruksvilkårene | Digdir §1.2; Skatteetaten «Tilgang til tjenestene» | §1, hele teksten |
| Kunden fullt ansvarlig for leverandørens handlinger i Altinn | Digdir §1.2 | §3.2 |
| Leverandøren ansvarlig for tilgangsstyring i eget system | Digdir §1.2; Skatteetaten | §4.1 |
| Sikre at sluttbruker ikke handler i strid med Altinns krav | Digdir §1.2 | §3.8, §10.2 |
| Bare offentlig oppgaveløsning, ingen privatrettslig bruk | Digdir §1.2.1 | §3.7 |
| Ikke bruke tilgangen eller opplysningene til egne formål | Skatteetaten «Formål», «Tilgang til tjenestene» | §3.7, §2.2 |
| Databehandleravtale med kundene | Skatteetaten «Formål», «Tilgang til tjenestene» | §5, bilag 1 |
| Revidere tilganger fast | Skatteetaten «Tilgang til tjenestene» | §4.2 |
| Konfidensialitet, integritet, tilgjengelighet; fnr og særlige kategorier | Digdir §5; Skatteetaten «Personvern og informasjonssikkerhet» | §6, bilag 1 pkt. 6 |
| Internkontroll | Skatteetaten «Personvern og informasjonssikkerhet» | §6.1 |
| Brukerstøtte til egne sluttbrukere | Skatteetaten «Brukerstøtte» | §9.3, bilag 1 pkt. 9 |
| Revisjon og tilgang til logger | Digdir §6 | §7 |
| Varsling av hendelser | Digdir §1.2.8; Skatteetaten «Hendelser og sikkerhetsbrudd» | §8 |
| Frakobling ved mislighold | Digdir §1.2.8, §7; Skatteetaten «Mislighold» | §10 |
| Digdir ensidig endring | Digdir §8 | §14.1 |
| Melde eierskifte | Skatteetaten «Tilgang til tjenestene» | §14.2 |
| Digdir fraskriver seg ansvar for feil i Altinn | Digdir §7.3.2 | §12.2 |
| Skatteetaten garanterer ikke opplysningene; kunden kontrollerer før bruk | Skatteetaten «Risiko og erstatningsplikt» | §2.4, §12.2 |
| Ikke forstyrre tjenesteeiernes tjenester; skjermskraping og misbruk er vesentlig mislighold | Digdir §1.2.5, §7.1; Skatteetaten «Vesentlig mislighold» | §3.8, §10.2 |

## Spørsmålene og hva gjennomgangen landet på

Valgene er tatt for å beskytte BogenTech så langt vi tror det holder.
Hvert av dem er en vurdering, ikke en sannhet. Svaret står under hvert
spørsmål.

1. **Ansvarsgrensen (§12.4)** er tolv måneders vederlag, altså noen hundre
   kroner for de fleste kunder. Holder den mot avtaleloven §36 i et
   standardvilkår mellom næringsdrivende, eller bør den ha et
   minstebeløp for å stå seg?

   *Svar:* et tak på noen hundre kroner risikerer å bli satt til side som
   urimelig. **Endret:** taket er det høyeste av 10 000 kroner og tolv
   måneders vederlag, og det sies uttrykkelig at det ikke begrenser de
   registrertes rettigheter etter art. 82, og at kundens regress etter
   art. 82 nr. 5 dekkes innenfor grensen selv om 12.3 utelukker krav fra
   tredjepart. Grensen per kalenderår måles fra den første hendelsen det
   året. Beløpet er et forretningsvalg som kan heves i en senere
   versjon.
2. **Offentlige sanksjoner (§12.3).** Vi utelukker tilleggsskatt,
   forsinkelsesgebyr og liknende også når feilen er vår, så lenge den
   ikke er grovt uaktsom. Er det rimelig nok til å stå seg, når en
   innsendingstjeneste er det kunden kjøper?

   *Svar:* en full utelukkelse av sanksjoner vi selv har forårsaket, er
   den klausulen som lettest settes til side etter avtaleloven §36, fordi
   innsendingen er det kunden betaler for. **Endret:** slike sanksjoner
   dekkes når de er en direkte følge av at vi brøt §12.2 og kunden ikke
   kunne ha oppdaget feilen ved kontrollen (§2.4) eller kvitteringen
   (§3.5–3.6), og bare innenfor ansvarsgrensen.
3. **Reklamasjonsfristen (§12.1)**, tre måneder med rettstap. Er den
   gyldig som avtalt bortfallsfrist mellom næringsdrivende, og forholder
   den seg riktig til foreldelsesloven?

   *Svar:* en relativ reklamasjonsfrist med rettstap er vanlig og gyldig
   mellom næringsdrivende, og tre måneder fra kunden oppdaget eller burde
   ha oppdaget mangelen er ikke kort. **Endret:** teksten sier nå tydelig
   hvilket tidspunkt fristen regnes fra, og at den gjelder i tillegg til
   foreldelsesreglene.
4. **Sletting etter opphør (§14.6).** Vi legger oppbevaringsplikten etter
   bokføringsloven §13 fullt på kunden og sletter etter 90 dager. Er det
   forsvarlig, og er varselet tilstrekkelig? Kunden kan i dag ta ut alt i
   én fil og avslutte selskapet, men ingenting slettes før dette er
   avgjort (docs/personvern.md §6). Filen inneholder også fødselsnumrene;
   bilag 1 punkt 6 sier at de brukes bare der innsendingen krever det.
   Bør teksten nevne uttaket?

   *Svar:* forsvarlig. Oppbevaringsplikten er kundens etter loven, uttaket
   finnes, og §14.6 sier både fristen og at sletting varsles 30 dager før.
   Uttaket nevnes allerede («SAF-T, dokumenter, rapporter»). **Uendret.**
   Slettingen er siden bygget (docs/personvern.md §6).
   Bilag 1 punkt 12 sier nå at registreringene etter §7.1 blir liggende
   til fristen der.
5. **Byråets fullmakt (§1.2).** Er det nok at byrået står inne for
   fullmakten, eller må klienten selv akseptere?

   *Svar:* klienten blir bundet når byrået har fullmakt, og mangler den,
   svarer byrået etter avtaleloven §25 og etter §1.2s egen
   skadesløsholdelse. Det er det byråmodellen trenger. **Uendret.**
6. **Skadesløsholdelsen (§12.6)** — rekkevidde og om den bør speile
   ansvarsgrensen.

   *Svar:* rekkevidden var for vid: den kunne leses som at kunden holder
   oss skadesløse også for krav vi selv har forårsaket. **Endret:** den
   gjelder ikke i den grad kravet skyldes vårt eget brudd. Den speiler ikke
   ansvarsgrensen, fordi den bare gjelder kundens egne forhold.
7. **Tailscale.** Trafikken mellom regnmed og e-postreléet går gjennom et
   kryptert nettverk fra Tailscale Inc. Tailscale ser ikke innholdet, og
   vi har derfor ikke ført det som underdatabehandler. Er det riktig?

   *Svar:* ja. Tailscale formidler kryptert trafikk og ser bare tekniske
   metadata om nodene, ikke kundens personopplysninger, og behandler
   derfor ingen opplysninger på kundens vegne. **Uendret.**
8. **Verneting (§15.2)** og om voldgift er bedre for oss.

   *Svar:* avtalt verneting er gyldig mellom næringsdrivende
   (tvisteloven §4-6). Voldgift er dyrt for begge og passer dårlig for
   små krav. **Uendret.**
9. **Aksept av varslede vilkår (§14.1).** En ny versjon varsles før den
   gjelder. Et selskap som bare har godtatt den nye versjonen, får sende
   inn også i varslingsperioden, mens den gamle teksten gjelder — uten å
   ha godtatt den gamle (`docs/vilkar-teknisk.md`). Binder aksepten av
   den nye teksten kunden også for perioden før den trer i kraft, eller
   må kunden godta den gjeldende i tillegg?

   *Svar:* uklart i den gamle teksten. **Endret:** §14.1 sier nå at en
   varslet versjon kunden godtar før den trer i kraft, gjelder for kunden
   fra aksepten. Det er det koden allerede gjør.

## Bilag 1 mot personvernforordningen

| Art. 28 nr. 3 | Bilag 1 |
| --- | --- |
| Gjenstand, varighet, art, formål, opplysningstyper, registrerte | punkt 2–4 |
| a) bare etter dokumentert instruks, også for overføring; varsel ved lovpålagt behandling | punkt 5 og 11 (varselet lagt til 2026-12-18; underleverandørenes overføringer 2026-12-19) |
| b) taushetsplikt | punkt 7 |
| c) tiltak etter art. 32 | punkt 6 |
| d) underdatabehandlere etter nr. 2 og 4: forhåndsgodkjenning, varsel, innsigelse, samme plikter, fullt ansvar | punkt 8 (samme plikter og fullt ansvar lagt til 2026-12-18; underleverandørenes egne lister og varslene deres 2026-12-19) |
| e) bistand med de registrertes rettigheter | punkt 9 |
| f) bistand med art. 32–36 | punkt 9 og 10 |
| g) sletting eller tilbakelevering ved opphør | punkt 12 og vilkårene §14.6 |
| h) informasjon og revisjon; si fra om ulovlig instruks | punkt 13 og 5 |

**Art. 9.** Inntektsmelding for sykepenger er bygget (#184), så
opplysningene om sykefravær behandles nå, ikke «når bygget». Kunden er
behandlingsansvarlig med grunnlag i art. 9 nr. 2 bokstav b (arbeidsgivers
plikter etter folketrygdloven). Vi trenger ikke eget grunnlag som
databehandler, men tiltakene skal stå i avtalen: punkt 6 nevner nå at
fraværsopplysningene står bak en egen rettighet, og at registeret over
kall aldri viser hvem en inntektsmelding gjelder.
