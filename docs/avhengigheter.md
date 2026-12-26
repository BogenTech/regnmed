# Avhengigheter og sårbarheter

Hvordan regnmed holder programvaren den bygger på oppdatert, og hvordan vi
får vite om en sårbarhet i den.

## Rust

Versjonen er ikke låst noe sted. CI (`ci.yml`) og bygget av images
(`images.yml`) installerer nyeste stabile Rust i hver kjøring, så en ny
versjon er i bruk fra første bygg etter at den kom. Et image som alt er
rullet ut, endres ikke før neste slipp.

## Biblioteker

| Hva | Hvordan |
| --- | --- |
| Nøyaktige versjoner | `Cargo.lock` og `package-lock.json`. Images bygges med `--locked` |
| Nye versjoner | Dependabot åpner én samlet pull request i uken for Rust, npm og GitHub Actions (`.github/dependabot.yml`). En ny hovedversjon av et bibliotek får sin egen. CI tester den, og en person ser på den før den flettes |
| Ferske versjoner | Holdes tilbake i en uke. Det gjelder ikke sikkerhetsrettelser |
| Sårbarheter | Dependabot alerts varsler når en sårbarhet i noe vi bruker blir kjent, og åpner en pull request med rettelsen når det finnes en. Slått på 2026-12-14 |
| Kontroll for hånd | `cargo deny check advisories` og `npm audit` |

Når et bibliotek under et annet har en rettelse som biblioteket over ikke
har tatt inn ennå, tvinges den rettede versjonen inn med `overrides` i
`package.json`. Det gjelder `css-what` 8 og `css-select` 7 i begge nettsidene
(Astro → `svgo` krever fortsatt 7 og 6). `css-select` 7 er det som henter inn
rettet `domutils`. Fjern linjene når `svgo` selv krever disse versjonene.

Holdt tilbake med vilje: `reqwest` 0.13. Den bytter krypto til `aws-lc-rs`
(C og assembler i musl-bygget) og leser rotsertifikatene fra systemet, og
imagene våre har ingen. Da ville hvert kall ut over HTTPS feilet. Oppgraderes
sammen med et valg av hvor rotsertifikatene skal komme fra.

Dekkes ikke: PostgreSQL og NATS i clusterne. De følger egne images og må
følges opp i driften.

## Signaturer og tokens

`jsonwebtoken` signerer og kontrollerer alle tokens, med RustCrypto
(`rsa` 0.10) under. Den eldre `rsa` 0.9 kunne lekke nøkkelen gjennom
tidsbruken (RUSTSEC-2023-0071) og skal ikke tilbake i `Cargo.lock`. regnmed
krever uttrykkelig de feltene i et token som skal kontrolleres (`auth.rs` og
`idporten.rs`, testet begge steder), selv om biblioteket nå også avviser feil
type (GHSA-h395-gr6q-cpjc).

## SQL som settes sammen

`sqlx` tar bare imot fast tekst. En spørring som settes sammen i koden, må
merkes med `AssertSqlSafe`. Merket betyr at noen har sett at delene er faste
tekster eller navn fra vårt eget skjema. Det en bruker har skrevet, sendes
alltid som parameter.

## Kjente funn vi lever med

Gjennomgått 2026-12-19. Alt med en rettelse vi kan ta i bruk, er oppgradert.

| Funn | Hvorfor det står |
| --- | --- |
| `chrono` (RUSTSEC-2026-0543) | Ingen kjent feil, men biblioteket vedlikeholdes ikke lenger. Det brukes overalt, så et bytte er en egen jobb |

## XML utenfra

Bankfiler, EHF, SAF-T og svar fra myndighetene leses gjennom
`regnmed-core::xml_read`. Biblioteket under deler teksten `A &amp; B` i tre
biter, og leseren setter dem sammen igjen, så et navn med `&` ikke blir
avkortet. Det samme gjelder tekst i CDATA og tekst delt av en kommentar. Det er
testet samme sted.
