# Navs Sykepenger API — vendored spesifikasjon

| Fil | Versjon | Kilde | SHA-256 |
| --- | --- | --- | --- |
| `sykepenger-api-1.0.0.yaml` | «Sykepenger API» 1.0.0, OpenAPI 3.1.1 | <https://sykepenger-api.ekstern.dev.nav.no/swagger/documentation.yaml> | `1967bcc843cf4ae91eaeaf6129c57cf9478efd5460ac0e66ed57a2960c4c4f01` |
| `sykepenger-api-1.0.0.json` | samme, konvertert til JSON | `ruby -ryaml -rjson -rdate -e 'puts JSON.pretty_generate(YAML.safe_load(File.read(ARGV[0]), [Date, Time]))' sykepenger-api-1.0.0.yaml` | `de112c66a004904c7f93138d0313b752c3e865e85ea41224a1853796eea9a299` |

Hentet 2026-11-29. Produksjonens kopi
(<https://sykepenger-api.nav.no/swagger/documentation.yaml>) var byte for
byte lik testmiljøets samme dag.

JSON-fila finnes fordi testene leser skjemaet med en JSON
Schema-validator (`boon`); YAML-fila er originalen. Testene i
`crates/regnmed-gov/src/sick_pay.rs` validerer det regnmed sender og
leser mot `components/schemas`, med to innstramminger: formatene
(`date`, `uuid`) håndheves, og hvert objekt lukkes
(`additionalProperties: false`), siden Navs skjema ellers godtar en
feilstavet valgfri nøkkel uten å si fra.

Skjemaet har ingen lengde-, mønster- eller beløpsgrenser. Dem håndhever
Nav i koden, se docs/inntektsmelding.md §1 og §6.
