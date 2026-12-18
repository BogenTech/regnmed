# Enkeltpersonforetak: privatuttak og egenkapital

Innehaveren av et enkeltpersonforetak (ENK) får ikke lønn. Det som tas
ut av og settes inn i virksomheten er **egenkapital, ikke kostnad**
(#97). Dokumentet gjelder bare selskaper der `orgform` er `ENK`;
regnmed nekter føringene og oppstillingen for alle andre.

## Kontoene

| Konto | Navn | Retning |
| --- | --- | --- |
| 2050 | Egenkapital | årets resultat overføres hit ved årsavslutning |
| 2060 | Privatuttak | debet |
| 2065 | Privat innskudd | kredit |

De tre opprettes når selskapsformen blir ENK, enten fra Enhetsregisteret
ved registrering eller under Firmaopplysninger. Et ENK som fantes før,
får 2060 og 2065 ved første føring. 2060 og 2065 er ikke egne koder i
Skatteetatens standard kontoplan. I SAF-T grupperes de under **2050**,
ikke under nærmeste nummer, som er 2055 «Avsatt utbytte - IFRS».

## Føringene

`POST /companies/{id}/owner-equity` (`BILAG_BOKFOR`) bokfører ett
ordinært bilag. `?preview=true` bokfører og ruller tilbake, så alle
regler er prøvd og nummerserien får ikke hull.

| `type` | Debet | Kredit |
| --- | --- | --- |
| `uttak_penger` | 2060 | pengekontoen (19xx) |
| `innskudd` | pengekontoen (19xx) | 2065 |
| `uttak_varer`, `uttak_tjenester` | 2060, verdi + mva | inntekt, verdi (3000, 3100 eller 3200) og 2700, mva |

Beløpet for varer og tjenester er **virkelig verdi uten mva**: alminnelig
omsetningsverdi for tilsvarende varer og tjenester (mval. § 4-9). Uttaket
er inntekt i virksomheten (sktl. § 5-2) og føres derfor på kontoene
Skatteetaten kaller «Salg og uttak».

Bilaget sier hva som er tatt ut, virkelig verdi og mva
(bokføringsforskriften § 5-8). Teksten er påkrevd. Fristen for å
utstede det er 15 virkedager etter utløpet av måneden (§ 5-2-2); regnmed
minner ikke om den.

## Mva på uttak spørres det om

Om et uttak skal ha mva avhenger av noe bare innehaveren vet. Derfor er
`vat_code` **påkrevd** for varer og tjenester når selskapet er
mva-registrert på bilagsdatoen, og et kall uten den avvises med
spørsmålet i feilmeldingen.

| Uttak | Regel | Kode |
| --- | --- | --- |
| Varer, rett til fradrag ved kjøpet | mva (mval. § 3-21 første ledd) | 3, 31 eller 33 |
| Varer som var fritatt for mva ved kjøpet | mva likevel (§ 3-21) | 3, 31 eller 33 |
| Varer uten fradragsrett ved kjøpet | ikke mva | 6 |
| Tjenester til privat bruk | mva, uten vilkår om fradrag (§ 3-22) | 3, 31 eller 33 |
| Vare eller tjeneste som selges med 0 % | fritatt | 5 |
| Tjeneste unntatt fra loven | ikke mva | 6 |

Et uttak med kode 3 kommer med i mva-spesifikasjonen og mva-meldingen som
annen utgående mva. Et selskap som ikke er registrert, får ikke spørsmålet,
og en mva-kode avvises av den vanlige registreringssperren
([mva.md](mva.md)).

## Egenkapitaloppstillingen

`GET /companies/{id}/reports/egenkapital?from=&to=` (`RAPPORT_LES`):

    inngående egenkapital + resultat − uttak + innskudd ± andre endringer
        = utgående egenkapital

Alt er `SUM` over hovedboken, ingenting lagres. Utgående egenkapital
leses for seg, av samme saldo som balansen, og `differanse_ore` er
avstanden mellom den og regnestykket. Den er null i en hel hovedbok;
portalen sier fra hvis den ikke er det.

«Andre endringer» er alt annet som er ført på en 20xx-konto, for eksempel
en åpningsbalanse eller en korreksjon. En årsavslutning flytter resultatet
fra 8800 til 2050 og endrer ingen linje: et avsluttet år leses likt som
før avslutningen.

Svaret har også **spesifikasjonen av uttak** (bokføringsforskriften § 3-1
nr. 5): hvert uttak i rekkefølge med dato, bilagshenvisning og virkelig
verdi. Et ENK har én innehaver, så listen er per innehaver.

## Skatten er innehaverens

Årsavslutningen nekter en skattekostnad for et ENK
([arsavslutning.md](arsavslutning.md)). Skatt betalt fra foretakets konto
er et privatuttak.

Næringsspesifikasjonen med beregnet personinntekt sendes med innehaverens
skattemelding fra Rapporter → Skattemelding, og privatuttak og innskudd i
året blir egenkapitalavstemmingens `privatkonto` og `kontantinnskudd`
([skattemelding.md](skattemelding.md), «Enkeltpersonforetak»).

## Portalen

- **Hovedbok → Privat** (bare for ENK): fire valg, mva-spørsmålet, linjene
  som blir bokført, og så «Bokfør».
- **Bilag**: «Betalt privat av innehaveren» fører kvitteringen mot 2065, så et
  kjøp betalt med egne penger er et innskudd.
- **Rapporter → Egenkapital** (bare for ENK).

## Ikke bygget

- Nullstilling av 2060 og 2065 mot 2050 ved årsskiftet. Saldoene løper
  videre; oppstillingen er per periode og riktig uansett.
- Uttak av anleggsmidler. De går ut gjennom [anlegg.md](anlegg.md).
- Nedtrekk av varelageret når varer tas ut. Det justeres for hånd.
- Uttak av varer der innkjøpet aldri ble kostnadsført. Uttaket er da ikke
  skattepliktig inntekt (sktl. § 5-2), men føringen her tar det med.
- Deltakere i ANS og DA, som trenger egenkapital per deltaker.

## Hvor det er testet

- `crates/regnmed-core/src/owner_equity.rs`: linjene for hvert tilfelle,
  hvilke mva-koder et uttak kan ha, og oppstillingen før og etter
  årsavslutning.
- `crates/regnmed-api/tests/grupper/owner_equity.rs` (ekte Postgres):
  bilagene, forhåndsvisning uten spor, samsvar med balansen og
  mva-spesifikasjonen, alle avvisningene, kontoene ved registrering og
  årsavslutning uten skatt.
- `regnmed-core::saft`: 2060 grupperes under 2050.
- `ui/portal/src/sections/hovedbok/privateMath.test.js`: et ubesvart
  mva-spørsmål er aldri et svar.
