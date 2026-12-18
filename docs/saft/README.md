# SAF-T Financial — Skatteetatens offisielle artefakter

Kopiert inn fra [Skatteetaten/saf-t](https://github.com/Skatteetaten/saf-t)
(første gang 2026-07-22; begge skjemaene fornyet 2026-11-14 fra commit
`b54f1cf`), så bygg og CI aldri avhenger av at GitHub svarer:

- `Norwegian_SAF-T_Financial_Schema_v_1.30.xsd` og
  `Norwegian_SAF-T_Financial_Schema_v_1.40.xsd` — de offisielle skjemaene
  eksporten valideres mot (enhetstesten `validates_against_official_xsd`,
  begge versjonene, og hver ekte eksport via `xmllint`). SHA-256:
  - 1.30: `5362d6778872b4ed2524e09b083e634ae950a4f1d9f1b95076b4c9e4df6a0650`
  - 1.40: `272d5a3eff9df07cdff15a4792e34a31ab4359e27dc3215951dd017b76b89d01`
- `About_SAF-T_Financial_schema_v.1.40.txt` og
  `Bug fix in version 1.30 and version 1.40.txt` — Skatteetatens notater om
  hva 1.40 endret, og om rettelsen 2026-10-16 som gjorde
  `SelectionCriteria` obligatorisk i begge skjemaene (uten nytt
  versjonsnummer). Filnavnene er Skatteetatens egne. Vår 1.30-kopi var fra
  før rettelsen; fornyingen tok den med, og eksporten har alltid skrevet
  `SelectionCriteria`.
- `generated_auditfile_formatted_v_1.40.xml` — Skatteetatens eksempelfil
  for 1.40; importtesten `imports_skatteetatens_1_40_example` leser den.
- `naeringsspesifikasjon_2025-2026.csv` — kodelisten for gruppering
  (standardkonto → GroupingCategory/GroupingCode). En kopi er bygget inn i
  `regnmed-core` (`src/saft/`); når Skatteetaten publiserer listen for et
  nytt inntektsår, oppdateres begge kopiene sammen.
- `Standard_Tax_Codes.csv` — standard mva-koder; regnmeds `vat_code`-tabell
  bruker disse kodene direkte, derfor kan eksporten sette
  `StandardTaxCode` = vår egen kode.
- `About_SAF-T_Financial_v.1.3.txt` — Skatteetatens versjonsnotater for 1.30.

Eksporter en fil med:

```sh
regnmed saft-export --orgnr 999888777 --year 2026 --contact "Kari Nordmann"
```

## Hvilken versjon en fil skrives i

`regnmed-core::saft::schema_version` velger ut fra utvalgets startdato:
**1.40 for en periode som starter 1. januar 2027 eller senere, ellers
1.30**. 1.40 gjelder fra første periode som starter 1. januar 2027 eller
senere og er frivillig før det; 1.30 er gyldig for 2026 og tidligere. Et
utvalg som starter i 2026 og går inn i 2027 skrives derfor som 1.30 —
startdatoen velger allerede årgangen av grupperingskodelisten på samme måte.

Alle endringene i 1.40 er bakoverkompatible, og ingen krever data vi ikke
har:

- `Owners/AccountID` kan gjentas: vi skriver ikke `Owners`.
- `CurrencyAmount` og `ExchangeRate` har fått bredere desimaltyper: våre
  verdier passer i begge versjonene.
- `VirtualCurrencyType` og `Country` i beløpsstrukturen er valgfrie: vi
  bruker dem ikke.
- `DebitNOKTaxAmount`/`CreditNOKTaxAmount` brukes bare når et beløp i
  `TaxInformation` er i en annen valuta enn NOK: våre er alltid i NOK
  (merverdiavgiften bokføres i norske kroner, bokføringsforskriften § 4-2).

Det samme dokumentet validerer altså mot begge skjemaene, og
versjonsstrengen er den eneste forskjellen.

**Et år uten egen kodeliste (#418, 2026-12-08).** Skatteetaten hadde ikke
publisert grupperingslisten for næringsspesifikasjonen for 2027 da 1.40 ble
påbudt, og eksporten nektet et år ingen innkopiert liste dekket. Men filen
skal kunne lages på forespørsel fra årets første bilag
(bokføringsforskriften § 7-8), og en årgang endrer seg lite: fra 2024 til
2025 kom fem koder til og ingen forsvant. Derfor bruker en SAF-T-eksport av
et år ETTER den nyeste innkopierte listen den nyeste listen, og sier det tre
steder: i filens `HeaderComment` («Grupperingskodene er fra
næringsspesifikasjonens kodeliste 2025-2026: Skatteetaten hadde ikke
publisert listen for inntektsår 2027 da filen ble laget.»), i svarets
`X-Saft-Code-List-Fallback`-header (portalen viser en merknad) og i
CLI-ens advarsel. Et år FØR den eldste listen feiler fortsatt — det er en
manglende årgang, ikke en sen. Skattemeldingen (`tax_return`) bruker det
strenge oppslaget og venter på riktig liste. Å kopiere inn den nye listen
når den kommer er fortsatt et punkt i regelverksrevisjonen; en fil lastet
ned før det kan lastes ned på nytt.

Importen leser begge versjonene: den leser elementer etter navn, og
tilleggene i 1.40 er elementer den ikke leser.

Norsk SAF-T krever en kontaktperson i headeren, og det er ikke stamdata
regnmed har — derfor er `--contact` obligatorisk. Kontoer som ikke selv er
standardkontoer, grupperes under nærmeste standardkonto og listes på stderr
så en regnskapsfører kan se over dem. Unntaket er 2056–2079, der et ENK har
privatkontoene sine: de grupperes under 2050 «Positiv egenkapital», fordi
nærmeste nummer er 2055 «Avsatt utbytte - IFRS» ([enk.md](../enk.md)).

## Levering ved kontroll — kontrollopplysninger-API-et (#183)

Kartlagt 2026-11-26. **API-et finnes**, men ikke i `docs/api/` i
Skatteetaten/api-dokumentasjon — det står i `docs/anvendelsesomraader/`,
og SBS-siden lenker dit. Kilder, alle lest 2026-11-26:

- [SBS-siden «Innsending av kontrollopplysninger»](https://www.skatteetaten.no/samarbeidspartnere/sluttbrukersystemer/innsending-av-kontrollopplysninger/)
- [API-dokumentasjonen](https://skatteetaten.github.io/api-dokumentasjon/anvendelsesomraader/innsending-kontrollopplysninger)
  — fanene Om tjenesten, Eksempler, Feilkoder og Test
- [OpenAPI `innrapportering-kontroll-api` 1.0.0](https://app.swaggerhub.com/apis/skatteetaten/innrapportering-kontroll-api/1.0.0)
  (publisert 2026-06-11; en upublisert 1.1.0 fra 2026-11-04 endrer bare
  svartypen på dokumentuthentingen)
- [«Bruk av API-er for innrapportering»](https://skatteetaten.github.io/api-dokumentasjon/om/bruk_innrapportering)

**Tilgang.**

| Hva | Verdi | Kilde |
| --- | --- | --- |
| Scope | `skatteetaten:innleveringkontroll` (merk: «innlevering», mens vertsnavnet sier «innrapportering») | API-dok., Om tjenesten |
| Token | Maskinporten **med systembruker** — et rent Maskinporten-token avvises med `GLD_1063` | API-dok., Feilkoder |
| Egen virksomhet | standard systembruker med ressursen `ske-kontroll` | API-dok., Om tjenesten |
| Regnskapsfører | klient-systembruker med `regnskapsforer-med-signeringsrettighet` eller `-uten-signeringsrettighet` (også godtatt: `ansvarlig-revisor`, `revisormedarbeider`, `skatt-naering`; `ordinaer-post-til-virksomheten` gir bare lesing) | API-dok., Om tjenesten |
| Miljøer | test `https://innrapporteringkontroll.api.skatteetaten-test.no/api/v1`, prod `https://innrapporteringkontroll.api.skatteetaten.no/api/v1` | OpenAPI `servers` |

Systemet vårt (`935115086_regnmed`, docs/gov.md) har allerede de to
REGN-pakkene, så regnskapsførerruten krever ingen ny registrering. Den
har også `ske-kontroll` i `rights` for egen-virksomhet-ruten (lagt til
2026-11-27, `scripts/altinn-system.py`).

**Flyten** (Eksempler + OpenAPI):

1. `POST /innsendinger` med `dialogid` og `metadata`
   (`kontaktinformasjon.navn` og `.epostadresse` påkrevd, `telefonnummer`
   og `kommentarTilFiler` valgfrie) → innsending-id, status
   `UNDER_INNSENDING`.
2. `POST /innsendinger/{id}/opplastinger`, header `filnavn`, kroppen er
   filen. SAF-T går som `application/xml`; PDF, PNG, JPEG og Office-filer
   godtas som andre vedlegg. **Zip er ikke blant typene.**
3. Valideringen er asynkron: poll `GET /innsendinger/{id}` til
   `KLAR_TIL_INNSENDING`. En fil som feiler får `VALIDERING_FEILET` med
   `feilliste` (XSD-meldingen med linje og kolonne, kode `GLD_010`).
4. `PUT /innsending` med innsending-id-en → `dialogId` + `forsendelseId`.
   Krever minst én godkjent opplasting (`GLD_1067`). Kroppen er
   innsending-id-en som en bar JSON-streng: skjemaet `InnsendingId` er
   `type: string, format: uuid`, «Id som representerer en innsending»
   (OpenAPI 1.0.0, lest 2026-12-16). Eksempelets bare UUID passer med det.
5. Kvitteringen hentes med
   `GET /dialoger/{dialogId}/forsendelser/{forsendelseId}/dokumenter/{dokumentId}`;
   dokument-id-en kommer fra Dialogporten. Kvitteringen
   (`KontrollAvRegnskapOgKassasystem`) lister filnavn, orgnr, navn og
   periode per SAF-T-fil — Skatteetaten leser dem ut av filen selv.

**Hvordan innsendingen knyttes til kontrollen:** `dialogid` er påkrevd,
og feilkodene viser at det må være en dialog som alt finnes
(`GLD_1017` «ingen dialog med denne IDen», `GLD_1015` «ikke autorisert
for å levere på denne dialogen»). Dokumentasjonen sier **ikke** hvordan
et sluttbrukersystem får den. Vår slutning, ikke Skatteetatens ord:
kontrollsaken er en dialog i Dialogporten som Skatteetaten oppretter, og
id-en hentes derfra (`digdir:dialogporten`, bestilt i #180) eller limes
inn av brukeren fra Altinn-innboksen. Bekreftes før koden skrives.

**Størrelsesgrense: ikke dokumentert** — verken i API-dokumentasjonen
eller i OpenAPI-en (0.0.1, 1.0.0 og den upubliserte 1.1.0, lest
2026-12-16: opplastingen er `format: binary-stream` uten grense, ingen
413-respons, ingen grense på antall opplastinger). Den eneste grensen Skatteetaten oppgir (15 MB per
fil, 10 filer, ikke zip) gjelder **e-posttestinnsendingen** til
`saft.testinnsending@skatteetaten.no`, ikke API-et.

**Test** krever en kontrollsak på en syntetisk Tenor-organisasjon, som
Skatteetaten oppretter etter henvendelse til brukerstøtte (fanen Test).

**Scopet tildelt i test 2026-11-30** (DM-51, token utstedt), etter
**bestilling 2026-11-27, sak SSV-6691** på desken (eksternjira.sits.no,
kategori Innrapportering, test), sammen med de andre manglende scopene
(docs/gov.md, punkt 3 under «Gjenstår»): `skatteetaten:innleveringkontroll`, en
kontrollsak på en syntetisk Tenor-organisasjon, og spørsmålene om
største filstørrelse, hvordan et sluttbrukersystem får `dialogid`, og
hvilken id `PUT /innsending` skal ha. `ske-kontroll` er lagt til
systemets `rights` i TT02 2026-11-27, og testselskapets systembruker
har fått den (endringsforespørselen godkjent samme dag, docs/gov.md).

SSV-6691 behandlet bare den avkryssede tjenesten; kontrollsaken og
spørsmålene sto i fritekst og ble ikke besvart. **Ny sak 2026-12-16,
SSV-6958** (Innrapportering → Spørsmål til tjenesten, Kontrollopplysninger,
Testdata): kontrollsak på 311032240, hvor `dialogid` finnes, og største
filstørrelse. `PUT /innsending` er avgjort av skjemaet (over) og ikke
spurt om igjen. Levering i test venter på kontrollsaken; saken var
ubesvart 2026-12-18.

**Bygget 2026-12-16 (#183), bevist mot en etterligning av API-et, ikke
mot Skatteetaten ennå.**

- `POST /companies/{id}/saft/submit?year=` med `{dialogid, kontaktnavn?,
  epost?}` lager årets SAF-T fra hovedboken (samme rendring som
  nedlastingen, `reports::render_saft`) og kjører de fire kallene over i
  `regnmed-gov::control_submission`. Kontaktpersonen er den som leverer,
  med navn og e-post fra innloggingen med mindre andre er oppgitt.
  `dialogid` limes inn fra Skatteetatens henvendelse; vi slår den ikke
  opp i Dialogporten.
- **Retten er `SKATTEMELDING_SEND`**: leveringen taler til Skatteetaten
  på selskapets vegne, slik skattemeldingen gjør, og en maskin får den
  aldri (`kan_delegeres`). Nedlastingen av samme fil er fortsatt
  `RAPPORT_LES`, så den som ikke har retten kan levere filen selv. Som de
  andre innsendingene stoppes den av et sperret abonnement; nedlastingen
  gjør ikke det.
- **Lagret før sending** (migrasjon 0140, innsettings-bart):
  `control_submission` har år, dialog, filnavn, størrelse og SHA-256 av
  nøyaktig de bytene som sendes; `control_submission_event` har
  kvitteringen (innsending-id, forsendelse-id) eller feilen med
  Skatteetatens svar som det kom. Selve filen lagres ikke: hovedboken den
  er laget fra er append-only, og hashen viser hvilken rendring som gikk.
- En fil Skatteetaten ikke godtar (`VALIDERING_FEILET`/`TEKNISK_FEIL`)
  sendes aldri inn, og feillisten vises som tekst. Ingen
  idempotensnøkkel finnes i API-et, så et nytt forsøk er en ny innsending;
  en innsending som aldri ble validert blir liggende usendt hos
  Skatteetaten (ingen `DELETE`).
- `GET /companies/{id}/saft/submissions` (`RAPPORT_LES`) lister
  leveransene. Portalen: Rapporter → SAF-T, under nedlastingen.
- Kvitteringsdokumentet (`hentHoveddokument`) hentes ikke ennå:
  dokument-id-en kommer fra Dialogporten.
- **Bevisst utsatt:** valideringen polles inne i forespørselen (opptil
  60 × 2 s), og serveren hindrer ikke to samtidige leveranser (portalen
  sperrer knappen mens den sender). Begge vurderes når vi har ekte
  tider fra testmiljøet.
- Test: `regnmed-gov` (flyten og en feilet validering mot en
  etterligning) og `tests/grupper/control_submission.rs` (vilkår, rett,
  at hashen er de bytene som gikk, og at en avvist fil ikke sendes inn).
  Alle tre vaktene er sett feile.
