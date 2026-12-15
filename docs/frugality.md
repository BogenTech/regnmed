# The frugality budget

Competing on the least resources is a product principle (ROADMAP.md):
regnmed's pitch includes running a full accounting platform where
others need a rack. Principles that aren't enforced decay, so this one
is a CI gate — **a service that grows fat fails the build** (issue
#28, `scripts/frugality.sh`, the `frugality` job in
`.github/workflows/ci.yml`).

## What is measured, against what budget

| Measure | Budget | Measured in CI (2026-11-12) |
| --- | --- | --- |
| `regnmed-api` release binary | 31 MB (raised from 28 on 2026-12-15, from 24 on 2026-11-29, from 20 on 2026-11-16) | 29 MB (2026-12-15, #93) |
| `regnmed` CLI release binary | 16 MB (raised from 14 on 2026-12-14: the security upgrade in #469) | 15 MB (2026-12-14) |
| `regnmed-agent` release binary | 10 MB (raised from 8 on 2026-11-16) | 8 MB (2026-11-16) |
| `regnmed-api` peak RSS under load | **64 MB** | 13 MB |
| Portal first load, gzip -9 | 80 KB | 62 KB |
| — of which CSS, gzip -9 | 32 KB | 24 KB |

The RSS measurement is real, not synthetic: the release binary runs
against a real Postgres, serves several hundred requests across the
hot unauthenticated paths (portal static, config, the public anchors
feed) plus rejected bearer tokens (the auth path), and its high-water
mark (Linux `VmHWM`) must stay under budget.

The RSS budget **equals the container limit** in
`deploy/local/regnmed-api.yaml` — if the gate passes, the pod cannot be
OOM-killed at that limit. The binary budgets were set ~1.5× above measured reality:
tight enough to catch an accidentally vendored embedding model or a
debug-symbol regression, loose enough for normal growth.

### The job worker (not gated)

`regnmed work` (docs/jobs.md) has a 256 Mi container limit and no gate
yet. Measured 2026-11-09 on a release build: 11 MB idle, **55 MB peak**
while importing a 10 MB SAF-T file (10 429 vouchers). The limit allows
two such imports at once (`JOB_CONCURRENCY=2`) with room to spare. A gate
would need a SAF-T fixture of that size in CI; until then, re-measure
when a new job kind lands.

### The text-recognition sidecar (not gated)

`regnmed-ocr` (docs/bilagstolkning.md) is its own Deployment because its
models need room nothing else has: **250-310 MB peak** while reading one
photo (measured on macOS 2026-11-13, 800-2400 px). Limit 512 Mi, one
picture at a time, `RTEN_NUM_THREADS=2`. Its binary is budgeted (10 MB,
measured 7,4 MB); its 12 MB of model weights are data in the image, not
linked in. Optional: without `OCR_URL` the API works as before.

### The portal: first load, not the total

The portal (`ui/portal/dist`) is measured as **what a browser must
download before the first page can draw**: every `/assets/` file that
`index.html` names (the entry JS and the CSS, plus any `modulepreload`
Vite adds), each compressed with `gzip -9` — roughly what goes over the
wire. The file list is read from `index.html`, not from a glob, so a
renamed entry cannot slip past the gate.

The lazy-loaded section chunks (24 of them, ~109 KB gzipped on
2026-11-12) are deliberately **not** budgeted: a section is fetched when
it is opened, not before, and its size is already inside the
`regnmed-api` binary budget, which embeds the whole dist.

Until 2026-11-12 the gate summed the *uncompressed total* of the dist
(last budget 568 KB). That number grew with every feature — raised three
times in two weeks — and measured nothing a user waits for. The CSS keeps
its own line because it answers the first question when the portal
grows: CSS that grows without a theme change is a dependency nobody
meant to add.

## The gate must be able to fail

The CI step pipes the report into the job summary
(`scripts/frugality.sh | tee -a "$GITHUB_STEP_SUMMARY"`). Without
`pipefail` the step takes `tee`'s exit status and is always green — run
43253844495 printed `FAIL` for the portal and passed. The step therefore
declares `shell: bash`, which GitHub runs as `bash -eo pipefail`. Seen
to fail on 2026-11-12 with the budget lowered, and pass again restored.

## Raising a budget

Budgets may be raised — consciously. The change goes in
`scripts/frugality.sh` (and `deploy/local` for the RSS limit) in its
own commit that says why the growth is worth it. The gate exists to
force that sentence to be written, not to forbid growth.

## Én API-prosess, ikke én per domene (vurdert 2026-11-29)

Da API-binæren passerte 24 MB (#368–#371, budsjettet hevet til 28 MB i
#372), ble det vurdert å dele `regnmed-api` i flere tjenester (hovedbok og
rapporter, lønn, innrapportering, faktura/EHF, portal/identitet).
**Avgjørelse: nei.** Det som skiller ut tungt eller utgående arbeid er
allerede gjort på den billige måten, med jobbarbeideren, OCR-sidecaren,
agentarbeideren og CronJobbene.

Målt med release-bygg på macOS arm64, med samme profil som CI. CI-ens
Linux-binær er omtrent 15 % større.

| | Binær | RSS i tomgang |
| --- | --- | --- |
| `regnmed-api` | 21,7 MB (18,0 strippet) | 8,4 MB |
| Skjelett med samme base (tokio, axum, sqlx, rustls, reqwest, NATS, JWT), én rute | 6,7 MB | 8,1 MB |

- **Veksten er vår egen kode.** Ifølge `cargo bloat --crates` står «axum»
  for 2,8 MiB, men 2,70 MiB av det er håndtererne bak de rundt 340 rutene våre, kompilert inn
  i axums generiske kode. Innebygde data er små: portalen er 1,4 MB og
  migrasjonene 0,6 MB. En oppdeling fordeler veksten på flere binærer, men
  fjerner den ikke.
- **Fem tjenester** ville gitt 9–13 MB per binær og omtrent 60–65 MB
  totalt på Linux, mot 25 MB i dag. Minnet blir omtrent fem ganger så stort,
  fordi nesten hele RSS-en er basen. Tilkoblingene blir 5 × 2 replikaer × 20
  = 200, mot `max_connections` 100 i prod.
- **Domenene deler transaksjonen.** 20 db-moduler bokfører med
  `post_voucher_in` i sin egen transaksjon. `create_invoice_in` kalles fra
  seks moduler, og i én transaksjon trekker den fakturanummeret, bokfører
  bilaget og skriver fakturaen og lagerbevegelsen. Tilgangsvakten har 275
  kallsteder. Med egne databaser må hver bokføring bli en saga. Med felles
  database blir resultatet en distribuert monolitt: ett skjema, én migrator
  og samtidig utrulling.
- `opt-level = "s"` på API-craten alene ble prøvd og ga en *større* binær
  (26,4 MB). Det er ikke en løsning.

Binærbudsjettet måler funksjoner, og må heves bevisst når de kommer.
RSS-porten er den som beskytter produktet.

**Vurderes på nytt bare på bevis:**

1. Ett domene trenger under reell last minne eller CPU som resten ikke
   trenger, og arbeidet kan ikke flyttes til en arbeider.
2. Et andre team eier et domene, og samtidig utrulling har faktisk holdt
   tilbake en release.
3. Et sikkerhets- eller regelverkskrav krever egen prosess. Prøv først å
   flytte arbeidet til en arbeider.
4. Tilkoblinger eller RSS nærmer seg grensen på grunn av ett domene.

Binærstørrelse alene er ikke en grunn.

## Running locally

```sh
scripts/dev-db.sh                       # or docker compose up -d
DATABASE_URL=postgres://… scripts/frugality.sh
```

Works on macOS too (falls back to polling `ps` for RSS, which under-
reports slightly versus `VmHWM` — CI's Linux number is authoritative).
