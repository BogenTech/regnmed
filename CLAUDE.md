# regnmed — project context

Accounting system (regnskapssystem) for the Norwegian market, written in Rust.
AGPL-3.0, with an optional commercial license by agreement (see LICENSE,
COMMERCIAL-LICENSE.md).

**License decision reaffirmed 2026-08-11 — do not silently revisit.** Moving to
a source-available anti-reseller license (FSL/BUSL/Elastic-2.0) was evaluated
and declined. AGPL does *not* forbid a competitor reselling regnmed — §13 only
obliges them to publish their modifications — but the barrier to reselling this
product is Maskinporten, Altinn, ID-porten and the yearly regelverksrevisjon,
not the code. The revenue lever is operating the service, never the license.
The CLA keeps relicensing possible, so this stays reversible if a real reseller
ever appears; revisit on evidence, not on speculation. Corollary fixed the same
day: "commercial" was doing two jobs — the proprietary license and the
49/99 kr subscription — and COMMERCIAL-LICENSE.md read as if customers had to
negotiate a contract to use regnmed.no. Customers need no license from us; the
contributor benefit is a free/discounted **subscription** (a free commercial
license is worth nothing when AGPL already grants self-hosting).

## Product vision

A portal/marketplace where **regnskapsførere** and **revisorer** offer services
to businesses: accountants bring their client portfolios, businesses find
verified-authorized accountants, and both collaborate on the same live ledger.
Primary market is SMB; large corporations are not ruled out but not the target.
Regnskapsførere are the distribution channel — win one firm, win its clients.

The trust story is the moat: the ledger is tamper-evident and independently
verifiable ("don't trust us — verify"), which is also the pitch to revisorer.

## Architecture decisions (do not silently revisit)

- **PostgreSQL 18+** (never below 18) + **sqlx**. Queries use sqlx's runtime
  API for now so builds don't need a live DB; move hot paths to `sqlx::query!`
  + `cargo sqlx prepare` once CI has a database fixture.
- **Money is integer øre (`Ore(i64)`), never floats.** Positive = debit,
  negative = credit. Balances are always `SUM(amount_ore)` — never stored
  mutable state. The one cache over it is `account_month_total`
  (migration 0072, docs/hovedbok.md "Lesemodellen"): monthly debit/credit
  per account, written ONLY by a trigger inside the posting transaction
  (so it is exact, never "catching up"), read by the reports through
  `regnmed-db::ledger_totals`, and checked against the entries by
  `verify-ledger` and the audit report.
- **The ledger is append-only**, enforced in three layers:
  1. Domain: corrections are reversing vouchers (`reverses_voucher_id`), never edits.
  2. Database: append-only triggers reject UPDATE/DELETE/TRUNCATE on
     voucher/entry; the app role (`regnmed_app`) is only granted INSERT/SELECT
     on ledger tables.
  3. Crypto: every voucher stores `hash = SHA-256(prev_hash || canonical content)`
     (canonical netstring serialization in `regnmed-core::hash`; timestamps
     truncated to microseconds so they round-trip through Postgres).
     `regnmed verify-ledger` re-walks chains from genesis. External
     anchoring (docs/anchoring.md): nightly Merkle snapshots of all chain
     heads, root published on the public `/anchors` endpoint and optionally
     witnessed via RFC 3161 (`ANCHOR_TSA_URL`) — DBA-level rewrites become
     provable, not just suspectable.
- **Gap-free voucher numbering** per journal + fiscal year via a counter row
  locked in the posting transaction (sequences can leave gaps).
- **Migrations are append-only in git.** sqlx checksums applied migrations and
  refuses to run if an applied file changed. Never edit an applied migration.
- **Identity: OIDC relying party only.** The IdP is **regnid** (sibling
  repo `../regnid`) — our Rust port of
  [networco-id](https://github.com/networco/networco-id) (C#, sibling
  `../networco-id`, stays the behavioral reference and keeps serving until
  regnid passes the OIDC conformance suite; see regnid's CLAUDE.md for
  parity/hardening checklists). Keep IdPs in their own repos — never vendor
  into this one. regnmed validates tokens against a configured issuer/JWKS
  and must never bake in IdP specifics; the token proves identity only.
  Cross-service SSO verified 2026-07-16: regnid-issued token → regnmed
  `/me`.
- **Authorization lives in regnmed's DB, not in tokens.** Model:
  person → firm membership → **engagement (oppdrag)** → company. Engagements
  (regnskapsfører/revisor ↔ client company, with scope and validity) are
  first-class domain objects — an accountant with 60 clients can't carry that
  in a JWT. Revisor engagements are read-only + chain verification.
- Registries: onboard companies from Brønnøysund (Enhetsregisteret, orgnr
  lookup); verify professional autorisasjon against Finanstilsynet's register
  before anyone can offer services in the marketplace.
- **One API process, not one per domain (decided 2026-11-29, measured in
  docs/frugality.md).** Splitting `regnmed-api` into ledger, payroll, filings,
  invoicing and portal services was evaluated and declined. The binary
  growth (15 MB in July, 25 MB on 2026-11-29) is our own handlers, and a
  split divides that growth without removing it. The shared base
  (tokio/axum/sqlx/rustls/reqwest/NATS) is 6.7 MB and 8.1 MB RSS on its own,
  against 21.7 MB and 8.4 MB for the whole API (macOS), so five services cost
  about 2.5× the bytes, 5× the memory and 5× the connection pools (200 against
  Postgres's 100 in prod). The domains also share one posting transaction:
  20 db modules call `post_voucher_in` in their own tx, and
  `create_invoice_in` is called from six modules. They also share one access
  guard with 275 call sites. A split is therefore either sagas instead of
  transactions, or a distributed monolith with one schema, one migrator and
  lockstep deploys. Isolation is done the cheaper way: heavy or outbound
  work runs in workers and sidecars (job worker, OCR, agent, CronJobs).
  **Revisit on evidence:** one domain under real load needs memory or CPU
  the rest does not, and it cannot move into a worker; a second team owns a
  domain and lockstep releases have actually blocked a release; a security
  or regulatory requirement needs a separate process (try a worker first);
  or connections or RSS approach their limits because of one domain.
  Binary size alone is not a trigger.

## Workspace layout

- `crates/regnmed-core` — pure domain: money, vouchers, double-entry
  validation, canonical chain hashing. **No I/O or DB dependencies, ever** —
  the hash must stay deterministic forever.
- `crates/regnmed-db` — Postgres persistence: migrations
  (`crates/regnmed-db/migrations/`), posting transaction, chain verification.
- `crates/regnmed-api` — HTTP API (axum). Library + thin binary. OIDC RP
  layer in `src/auth.rs` (`Verifier` + `AuthPerson` extractor — add
  `AuthPerson` as a handler argument to protect a route); `/me` resolves
  token → companies + access. Report endpoints in `src/reports.rs`,
  guarded per company via `regnmed_db::company_access` (no access → 404,
  never 403 — don't leak existence). Config: `OIDC_ISSUER`, optional
  `OIDC_AUDIENCE`, `OIDC_JWKS_FILE` (dev/tests: static JWKS, signatures
  still validated), `BIND_ADDR`.
  **API-first principle: the web is the product.** Every user-facing
  capability (reports, exports, later posting and workflows) must be an
  authenticated API endpoint; the CLI wraps the same crate functions for
  ops/admin only and is never the only trigger.
- `crates/regnmed-cli` — `regnmed` binary: `migrate`, `verify-ledger`, `demo`.

## Development

```sh
docker compose up -d      # dev Postgres 18 on port 5433, or:
scripts/dev-db.sh         # same without Docker (brew install postgresql@18)
cp .env.example .env
cargo run -p regnmed-cli -- migrate
cargo run -p regnmed-cli -- demo           # posts vouchers, attempts tampering, verifies chain
cargo run -p regnmed-cli -- verify-ledger
cargo test                                 # unit tests, no DB needed
cargo nextest run --workspace              # hele suiten, ~3,6x raskere enn cargo test
git config core.hooksPath .githooks        # once per checkout: pre-push refuses a stale API reference
```

A new or changed route needs `python3 site/docs/scripts/gen-api-reference.py`
and the regenerated pages committed with it; the `site` workflow fails
otherwise, and that one step was 25 of 55 failed CI runs in November 2026.
The pre-push hook catches it before the push.

Hele suiten kjøres med **cargo-nextest** (også i CI): 48 testbinærer,
de fleste med én test, og `cargo test` kjører binærer etter hverandre —
testene venter på Postgres, ikke CPU. Installer: `cargo install
cargo-nextest --locked` eller `curl -sSLf https://get.nexte.st/latest/mac
| tar zxf - -C ~/.cargo/bin`.

### Language policy (REVISED 2026-10-30 — supersedes 2026-07-29)

**Everything internal is English. Norwegian only where a user reads it.**

| Where | Language | Why |
| --- | --- | --- |
| Identifiers: functions, types, variables, constants | **English** | |
| Database tables and columns | **English** | |
| Log and error messages an operator reads | **English** | These are what someone reads at three in the morning. |
| CLI commands and subcommands | **English** | |
| Comments, doc-comments, test names, commit messages, branch names | **English** | |
| `docs/` | **Norwegian** | Audit-facing: revisorer and certification processes. |
| Strings a user reads | **Norwegian** | The portal, error messages shown in the UI, `Rett::beskrivelse()`, the note an agent writes back into a task. The users are Norwegian. |
| Prompts given to a model | **Norwegian** | The model writes to Norwegian users. |

**What changed and why.** The 2026-07-29 rule kept domain nouns
Norwegian as identifiers — `bilag`, `hovedbok`, `reskontro`, `oppdrag` —
on the argument that they are statutory terms and translating them opens
a gap between the code and the law it encodes.

That argument is not wrong, but it was outweighed: **the project will
onboard people who do not read Norwegian**, and a codebase whose
identifiers they cannot parse leaves them guessing at exactly the
moments precision matters. Norwegian identifiers are an anti-pattern
here (André, 2026-10-30).

The statutory precision does not disappear — it moves to where it is
actually load-bearing: the user-facing strings, `docs/`, and the XSDs
and code lists themselves, which are vendored verbatim and never
translated.

**The hard limit: applied migrations are append-only.** A table or
column already applied in test or prod keeps its name forever. Map it to
an English field instead:

```rust
system_prompt: r.get("systemprompt"),   // column predates the policy
```

New tables and columns get English names from the start.

**Renaming existing code is a mechanical operation that must be
verified.** A blanket regex renamed a SQL column inside a query string
(`i.systemprompt` -> `i.system_prompt`), which 500'd every role endpoint,
and renamed MCP tool names inside test fixtures. Collect every string
literal before and after and assert they are byte-identical before
writing. Also beware `matrise.rs`'s `START`/`SLUTT` marker strings, which
must keep matching docs/auth.md verbatim.

**The conversion is not done.** New code follows this now. Converted so
far (all 2026-10-30): `regnmed-agent` and the task queue,
`regnmed-mcp`, `regnmed-gov`, and these `regnmed-core` modules:
`hemmelig`->`secret`, `epost`->`email`, `orgnr`->`orgnumber`,
`fnr`->`nin`, `regnskapsar`->`fiscal_year`, `pdftekst`->`pdftext`,
`anlegg`->`assets`, `lager`->`inventory`, `utlegg`->`expenses`,
`periodisering`->`accrual`, `budsjett`->`budget`,
`kontoplan`->`chart_of_accounts`, `kassa`->`cash_register`,
`sats`->`rates`, `migreringcsv`->`migration_csv`,
`bilagstolk`->`voucher_hints`, plus `pain001`'s Norwegian fields.
`bank`, `camt053`, `ocr`, `pdf`, `anchor`, `money`, `error`, `xml`,
`csvutil` and `kid` were already English.

**Module and file names** in `regnmed-db` and `regnmed-api` are English
for 20 and 16 modules respectively (`betaling`->`payments`,
`innboks`->`inbox`, `medlemmer`->`members`, `roller`->`roles`,
`plattform`->`platform`, `attestering`->`approval`,
`balansedok`->`balance_documentation`, `arsavslutning`->`year_end`,
`agentoppgave`->`agent_task`, and the counterparts of the core modules
above). Both crates re-export their modules with `pub use <mod>::*`, so
callers were unaffected — only `pub mod`, `pub use` and `crate::<mod>::`
paths moved.

`avdeling`->`department`, `prosjekt`->`project` and
`valuta`->`currency` (module `valuta`->`currency`, `Valuta`->`Currency`
whose ISO field is now `code`) moved across core, db, api, cli, gov and
mcp in one change. **The wire did not move**: the JSON keys stay
Norwegian, pinned by `#[serde(rename = "avdeling")]` and friends on the
17 request/query fields that carry them, so the portal, docs/api.md,
the MCP tools and every customer integration (#45) see exactly what
they saw before. Renaming the public API would be a breaking change for
live machine clients, which is a versioning decision and not a refactor.

`belop_ore`->`amount_ore`, `dato`->`date`, `konto`->`account` and the
~65 compounds built on them (`forfallsdato`->`due_date`,
`kontonummer`->`account_number`, `motkonto`->`contra_account`,
`restbelop_ore`->`remaining_amount_ore`, ...) moved across all crates
in one change, the wire again pinned with `#[serde(rename)]` -- 64 of
them this time. That batch earned a stronger guard than the tool's own
report: `scripts/wire-names.py` computes every serde struct's EFFECTIVE
field names (the `rename` attribute where present, the field name
otherwise) and the two sides were proven identical, so no reasoning
about which attributes were needed had to be trusted. Two collisions
the compiler caught, both worth knowing: `belop_a`/`belop_b` in
`reskontro::match_valuta` are the CURRENCY cent amounts while
`amount_a`/`amount_b` were already the NOK ore, so the Norwegian pair
became `currency_amount_*`; and `let dato = date(...)` in
`regnmed-db::mva`'s tests would have shadowed the test's own `date()`
helper.

`abonnement`->`subscription` and `utsendelse`->`dispatch` moved next
(modules in core, db and api, plus `Prove`/`Frist`/`Sperret` ->
`Trial`/`Grace`/`Blocked` and the Stripe/card functions). Done in TWO
passes, which is the pattern for any batch whose words are not unique:
the unambiguous tokens over the whole workspace, then the generic ones
(`pris`, `kort`, `tegn`, `avslutt`) over the subscription modules and
their callers ONLY. `regnmed-api::lib` was deliberately left out of the
second pass because it holds `year_end::avslutt`, a different function
of the same name -- the `rate_on` trap again. Two things the string
guard protects but a human must still fix: `#[path =
"grupper/abonnement.rs"]` in the test group binary is a PATH in a
literal, so a moved file breaks it, and the wire check caught
`merk_utsendelse` and `frist_date` leaving two request structs (now
pinned).

`mva`->`vat` and `mvamelding`->`vat_return` moved next (modules in
core, db and gov; `Termin`->`vat::Period`,
`Terminordning`->`PeriodScheme`, `SpesLine`->`SpecLine`,
`avgift`->`tax`, `frist`->`deadline`). Two passes again, because
`termin` also appears in `accrual`, `avgift` is
`arbeidsgiveravgift` in `lonn`, and `frist` is a deadline in
`purring`, `agent_task` and `subscription`.

**A clap enum variant IS a CLI command name.** Renaming `MvaReport`
and `MvaMelding` silently turned `regnmed mva-report` and
`regnmed mva-melding` into `vat-report`/`vat-return`, and the field
`termin` turned `--termin` into `--period`. Nothing in `deploy/`,
`scripts/` or CI calls them, but `docs/` documents them and an
operator types them. The surface is therefore PINNED the same way the
JSON is -- `#[command(name = "mva-report")]`, `#[arg(long = "termin")]`
-- so the ops interface did not move; translating it is a separate,
user-facing decision. Verify with `regnmed mva-melding --help`, not by
reading the enum.

**AND IT HAPPENED AGAIN, FIVE BATCHES LATER, AND SHIPPED TO TEST.**
The rule above was written and then not applied to the commands added
after it. `AbonnementFaktura`/`AbonnementOppfolging`/`Periodiser`
became `SubscriptionInvoice`/`SubscriptionFollowUp`/`Accrue`, and
`orgnr`->`orgnumber`, `til`->`to`, `notat`->`note`, `kilde`->`source`,
`fra`->`from` moved `--orgnr`, `--til`, `--notat`, `--kilde` and
`--fra` with them. Consequences, all live in the test cluster:

- **THREE DEPLOYED CRONJOBS CALLED COMMANDS THE BINARY NO LONGER
  HAD** -- `deploy/shared` runs `/app/regnmed abonnement-faktura`,
  `abonnement-oppfolging` and `periodiser`, so subscription
  invoicing, the dunning ladder and accrual posting would all have
  failed on their next run. prod was saved only by pinning an older
  release (v0.6.12 still has the Norwegian variants); the next
  release from main would have broken it.
- Every example in docs/abonnement.md, docs/deploy.md and
  docs/saft/README.md was wrong.
- The code CONTRADICTED ITSELF: doc comments still said
  "(or use --orgnr)" and "--til is required", and
  `abonnement-pris`'s own error text still demanded `--kilde` and
  `--pris-ore`, while the flags had become `--source` and
  `--pris-ore`/`--from`. A lying `--help` is worse than a renamed one.

Fixed by PINNING, not by rewriting the manifests: the rule above
already decided that translating the ops interface is a separate
user-facing decision, and a pin is one file instead of edits across
`deploy/shared`, the prod patches and four documents -- and it cannot
break prod.

**THE REAL LESSON IS ABOUT THE GUARD, NOT THE RENAME.** The
per-batch check was `git diff crates/regnmed-cli/src/main.rs | grep
'command(name\|arg(long'`, and it CANNOT catch this: it only sees
changes to pins that already exist, never a rename that silently
creates a new UNPINNED name. It reported "no clap changes" on every
batch that did this. So the surface is now pinned as DATA in
`the_ops_interface_has_not_moved` (crates/regnmed-cli, `SURFACE`):
every command with its full flag list, compared against
`Cli::command()`. A rename that moves either fails the test and the
message says to pin it or to change `deploy/` and `docs/` in the same
commit. Its FIRST RUN found a flag the hand-written list had missed
(`verify-ledger --company`), and it was SEEN TO FAIL on a removed
pin -- the report showed `subscription-follow-up` standing where
`abonnement-oppfolging` belongs.

**And none of it was found by CI.** It was found by running
`regnmed --help` inside the test cluster, which is what
"Verify with `--help`, not by reading the enum" meant and nobody had
automated. Eleven rename PRs went green through `cargo nextest`,
`cargo fmt`, the string guard, the wire guard and the shadow guard
with the ops interface broken the whole time.

`revisjon`->`audit` moved next (modules in core and db, plus
`Kontroll`->`Check`, `kontroller`->`checks`, `ankere`->`anchors`,
`kjede_*`->`chain_*`, `hovedbok_ore`->`general_ledger_ore`). NOTHING
needed a serde pin: the report is serialized with `json!` and string
keys, so `"kontroller"` and `"ankere"` sit next to `report.checks` and
`report.anchors` -- the wire check proved it unchanged with no
attributes added. The deterministic TEXT rendering a revisor downloads
and re-verifies is pinned by its own test, which passes unchanged.

Two words were NOT taken, and the reason generalizes: `avvik` is an
audit FINDING here and a budget VARIANCE in `budget`, and `satser` is
the rate register; both were done in the narrow pass only.
`'revisjon'` and `'regnskap'` ALSO name engagement kinds stored as DB
values -- those comments were left alone deliberately while the
module-path mentions in the same files moved.

`regnskap`->`statements` moved next, and the care it needed was in
the SPLIT, not the rename. `regnskap` names two things: the financial
statements (`core::regnskap`, `db::regnskap`) and the ACCOUNTANT ROLE
in tenancy, marketplace and engagement. The role is a STORED DB VALUE
and a `?kind=` query value, so it only ever appears as a string
literal -- which means the module rename was safe workspace-wide and
the guard protected the role for free. The comments are where the two
meet: the tool reported module-path mentions and stored-value mentions
in one list, and only the first kind moved.

The statements vocabulary came too: `SaldoLine`->`BalanceLine`,
`Resultat`->`IncomeStatement`, `Balanse`->`BalanceSheet`,
`Seksjon`->`Section`, `saldobalanse`->`trial_balance`,
`presentasjon_ore`->`presentation_ore`,
`Lonnsomhet`->`Profitability`, `inngaende_ore`/`utgaende_ore`->
`opening_ore`/`closing_ore`. Bare `saldo`, `resultat`, `balanse` and
`differanse` went WIDE after checking they carry one meaning in every
file they appear in -- unlike `pris`/`kort`/`avvik`, which did not.
`utgaende_ore` is the exception that proves the string guard: in
`tests/grupper/terminordning.rs` it means OUTPUT VAT, but only as a
`report["utgaende_ore"]` JSON key, so it was never eligible.

`purring`->`reminders` followed, and the naming problem was real:
the DB table is `invoice_reminder` and the route is `/reminders`, so
"reminder" was already the English word for the WHOLE ladder -- which
left the middle STEP needing its own word. `Steg`->`Step` with
`Paminnelse`/`Purring`/`Inkassovarsel`->`Reminder`/`Demand`/
`CollectionNotice`: the standard dunning-ladder names, and the step
strings stored in the DB stay Norwegian as always. `reminders::Step::
Reminder` reads redundantly; inventing a word for påminnelse would
have been worse. With it: `PurringError`->`ReminderError`,
`forsinkelsesrente`->`late_payment_interest`,
`RentePeriode`->`InterestPeriod`, `neste_skritt`->`next_step`,
`valider_steg`->`validate_step`, `build_krav_voucher`->
`build_claim_voucher`, `rente`->`interest`, `gebyr`->`fee`.

`Rett::PurringLes`/`PurringSkriv` were LEFT ALONE: they belong to the
72-right vocabulary in `regnmed-api::tilgang`, and renaming two of 72
is worse than renaming none. `tilgang.rs` was excluded from the pass
by hand.

`lonn`->`payroll` moved next, the biggest coherent batch left
(~880 Norwegian identifier occurrences in five files). Modules
`lonn`->`payroll` and `lonnsslipp`->`payslip` in core, db and api;
`Sone`->`Zone`, `Trekk`->`Withholding`, `Lonnsgrunnlag`->
`PayrollBasis`, `Lonnsberegning`->`PayrollCalculation`,
`forskuddstrekk_ore`->`withholding_ore`, `feriepenger`->`holiday_pay`,
`arbeidsgiveravgift`/`aga`->`employer_contribution`,
`brutto_ore`/`netto_ore`->`gross_ore`/`net_ore`.

Three findings worth keeping. (a) `Sone::fra_slug`->`from_slug` ALSO
hit `Rett::fra_slug`, whose file was excluded on purpose -- the
`rate_on` trap, caught by the compiler, reverted at the one call site
in `roles.rs`. (It also moved `Transaksjonstype::fra_slug` in
`aksjebok`, definition and call sites together, which is consistent
and was kept.) (b) `minutter`->`minutes` in the narrow pass reached
`TimeEntryDraft.minutter`, which belongs to the timesheet batch:
reverted at the one site. (c) Ten serde fields needed pins
(`trekk_type`, `trekk_prosent_bp`, `feriepenger_bp`, `feriepenger_ore`,
`brutto_ore`, `fra_timer`, `maned`, `sone`, `linjer`, plus
`brutto_ore` on `cash_register`), and `wire-names.py` proved the rest
unchanged.

The COMMENTS needed almost nothing, and the reason generalizes: 86
comment lines mention a Norwegian payroll word, but all except two
were English prose carrying a STATUTORY noun -- `arbeidsgiveravgift`,
`feriepenger`, `forskuddstrekk`, `skattekort`, `fribeløp`,
`tabelltrekk`, `ferieloven` -- which is the same treatment
`inkassoforskriften` got. A statutory name in a comment is a
citation, not untranslated prose. Measured with a Norwegian-stopword
ratio per comment line rather than by eye.

`aksjebok`->`share_register` and `aksjonaeroppgave`->
`shareholder_return` moved next: `Aksjonaer`->`Shareholder`,
`Utbyttevedtak`->`DividendResolution`, `Hovedskjema`/`Underskjema`->
`MainForm`/`SubForm`, `Aarsbevegelse`->`YearMovement`,
`beholdning`->`holding`, `vederlag_ore`->`consideration_ore`.

**The 31 `TransactionType` VARIANTS were deliberately NOT translated**
(`Kjop`, `ArvUtenKontinuitet`, `Stiftelse`, `Nyemisjon`, `Spleis`,
`SlettingEgneAksjer`, ...), and the reason is different in kind from
`Rett`'s 72. `Rett`'s variants are OUR vocabulary, so translating them
is scheduling. These are Skatteetatens: each one names an exact
statutory concept, each is paired with its verbatim Norwegian string
in `name()`, and each maps to a code list Skatteetaten does NOT
publish (#43's honest gap -- `code()` returns `Some` only for `N`).
Inventing an English name for "arv uten skattemessig kontinuitet"
would put a translation of mine between the code and the law it
encodes, at exactly the point where a wrong transaksjonstype flows
into the shareholder's RF-1088 and changes inngangsverdi. The enum's
NAME is English; its members stay the registry's.

Collisions this batch, all caught by the compiler: `tilgang` means
ACQUISITION of shares here and ACCESS everywhere else, so the narrow
pass rewrote `use crate::tilgang::{Rett, krev}` inside the aksjebok
file (reverted by hand); `oppgave` is this RF-1086 RETURN here and an
agent TASK in `agent_task`, so `OppgaveQuery` exists twice with two
meanings and only this one moved (`agent_task.rs` excluded like
`tilgang.rs`); `Bevegelse`->`ShareMovement` because `Movement` is
already `inventory`'s. A `use X as Y` alias has no `::` and so was
missed by the module-path sweep -- worth remembering.

`regnmed-api::tilgang`->`access` moved next -- the single biggest
file, 806 occurrences, deferred by three earlier batches. `Rett`->
`Right` with ALL 72 VARIANTS translated (`BilagLes`->`VoucherRead`,
`FakturaSkriv`->`InvoiceWrite`, `LonnKjor`->`PayrollRun`, ...),
`Rolle`->`Role` (`Ansatt`/`Les`/`Revisor`/`Bokforing`->`Employee`/
`Read`/`Auditor`/`Bookkeeping`), `Tilgang`->`Access`, `krev`->
`require`, `slaa_opp`->`lookup`, `har`->`has`, `endrer`->`mutates`,
`kan_delegeres`->`can_be_delegated`, `medforer`->`implies`,
`beskrivelse`->`description`, `gruppe`->`group`. The 72-entry map was
GENERATED from a noun table x a verb table and checked for duplicate
sources and targets before running -- hand-writing 72 pairs is how one
of them comes out wrong.

**THE SLUGS DID NOT MOVE, and that is the whole contract.** Every
`"BILAG_LES"` is a string literal, so the guard held them byte-
identical; `/me` ships them, the portal reads them, and
`Rett::fra_db`/`fra_slug` resolve DB rows through them. The payoff was
visible immediately: **docs/auth.md's generated matrix needed NO
regeneration**, because `matrise()` builds the table purely from
`slug()` and `beskrivelse()` return values. The doc-check test passed
before any doc edit.

What DID need editing was the PROSE: 24 code references across
docs/auth.md, docs/agent.md, docs/integrations.md and
docs/abonnement.md named `tilgang::krev`, `Rett::kan_delegeres`,
`tests/grupper/tilgang.rs` and so on, and a stale reference in
audit-facing documentation is worse than none. The one PAIRED change
is the `START` marker: it contains its own generator's path, so
`matrise.rs`->`matrix.rs` had to move in the Rust const AND in
docs/auth.md in the same commit, exactly as this file warned. The
guard was SEEN TO FAIL (a sabotaged slug in the doc) and pass again.

From here the work stopped being concept batches and became
DICTIONARY SWEEPS: the remainder is a long tail of generic words
spread thin, not modules. First sweep: `navn`->`name` (330 occurrences
plus 17 compounds -- `filnavn`->`filename`, `selger_navn`->
`seller_name`, `RESERVERTE_NAVN`->`RESERVED_NAMES`), `kode`->`code`,
`feil`->`error`, `aktiv`->`active`, `kilde`->`source`,
`melding`->`message`, `notat`->`note`, `nummer`->`number`. 104 files,
and the compiler found NOTHING -- which is what a sweep over words
that carry one meaning everywhere should look like.

**NEW GUARD: `scripts/pin-wire.py`**, and it exists because hand-adding
`#[serde(rename)]` went wrong in FOUR batches in a row -- always the
same way, an attribute landing on a `name: value` line inside a
function body ("cannot find attribute `serde` in this scope"). Run it
with the same map BEFORE the rename: it walks only the bodies of
structs that derive Serialize/Deserialize, pins each affected field to
the name it has NOW, merges into an existing `#[serde(default)]`
rather than stacking a second attribute, and SKIPS a field that
already carries a `rename` (BRREG's `kode`, Finanstilsynet's `aktiv`,
the two `navn` pinned in the share-register batch -- four of the 25
affected fields). The rename then moves the Rust name out from under a
pin that is correct by construction. 21 fields pinned, zero by hand.
`wire-names.py` still has the last word, and was SEEN TO FAIL: with
one pin deleted it reported `budget.rs:CreateBudgetRequest` carrying
`name` where the baseline said `navn`.

Second sweep, with `svar` SPLIT BY MEANING: it is a RESPONSE body
throughout the tests and MCP client and an ANSWER in the agent task
queue, so `svar`->`response` ran everywhere except `agent_task.rs`,
where `Svar`->`Answer` and `svar`->`answer`. The boundary cost exactly
three compile errors -- call sites in `regnmed-agent` and the api
route table that landed on the `response` side of a function now
called `answer`. That is what the split looks like when it works: the
compiler names every crossing. With it went `idag`->`today`,
`tekst`->`text`, `beskrivelse`->`description`, `rolle`->`role`,
`kunde`->`customer`, `leverandor`->`supplier`, `sti`->`path`,
`kropp`->`body`, `enhet`->`unit` and the `gjor_fakturaklar` test
helper. 103 files; `pin-wire.py` pinned 14 serde fields and the wire
diff shows only `Svar`->`Answer`, a struct NAME, whose fields are
identical.

Third sweep, 48 words over 141 files, ZERO compile errors -- and then
THREE FAILING TESTS, which is the finding. `selskap`->`company` reached
`regnmed-mcp`'s tool table, where `"/companies/{selskap}/invoices"` is
NOT a Rust format string: the placeholder is substituted at runtime
against the tool schema's own property name, a Norwegian WIRE name
that must not move. The tool's `captures()` feature, which exists so
`format!("{navn}")` moves with its identifier, rewrote 32 of them to
`{company}` while the schemas kept saying `"selskap"`. Every affected
tool would have failed for an agent, the compiler saw nothing, and the
literal guard saw nothing because a capture rewrite is what it is
there to allow. `tool::tests::every_path_placeholder_is_a_declared_property`
caught it. Recorded in the script's own docstring: a crate that builds
strings with its own placeholder syntax needs a test of that shape
BEFORE a rename runs through it.

`ny`->`new` was in this sweep deliberately -- it is the word that
corrupted the prompts in #134 -- and the prompt test stayed green.

Fourth sweep closed the last unconverted modules:
`reskontro`->`subledger` (the word already chosen for `Right`'s
`SubledgerRead`, so the vocabulary did not fork) and
`salgsdokument`->`sales_document` in db and api, plus `bilag`->
`voucher` and the short words `ar`->`year`, `fra`->`from`, `til`->`to`.

**A correction to what the previous entry warned about.** `ar`, `fra`
and `til` were called out as too short to sweep, because they appear
inside English words. That was wrong about the TOOL and right only
about the MEASURING script: `rename-identifiers.py` substitutes
`\b%s\b`, so `\bar\b` never matched `chars` or `as_array` -- it was
the segment-matching heuristic in the progress count that produced
those false positives. All three went wide, 63 files, no collision.
Worth keeping because the two risks look identical in a summary and
are not: a word-boundary rename of a short word is safe, while a
SUBSTRING scan of one is noise.

The five two-meaning words were split next, and all three splits came
out where `svar` did -- the ambiguity was real but narrow, and naming
the files was enough. `antall` -> `count` went WIDE because every bare
`antall` left in code is a count: the SHARE sense survives only as SQL
columns and `json!` keys (which the literal guard protects) and the
QUANTITY sense only in `fakturapdf`, done as its own pass. `avvik` ->
`variance` likewise went wide -- the audit sense is spelled `avvik_ore`
(-> `discrepancy_ore`), a different token, and `avvikling` (BRREG
liquidation) a third. `Inngaende`/`Utgaende` -> `Input`/`Output`
covered the `vat::Direction` variants wide, while the lowercase locals
needed two narrow passes with OPPOSITE answers: `input`/`output` in the
mva report, `opening` in `asset`'s saldogruppe table. `tilgang` split
the same way -- `access` in the guard and the task/timesheet handlers,
`addition` in `asset`, where tilgang means an acquisition during the
year. Also taken: `tall` -> `figures`, `vederlag` -> `consideration`,
`har_tilgang` -> `has_access`, `OMVENDT_UTGAENDE/FRADRAG` ->
`REVERSE_CHARGE_OUTPUT/DEDUCTION`.

Fifth sweep took the long tail the old instrument had never named:
`epost`->`email`, `adresse`->`address`, `dokumenttype`->`document_type`,
`dokument`->`document`, `detalj`->`detail`, `advarsler`->`warnings`,
`forslag`->`suggestion`, `ordning`->`scheme`, `orgnr`->`orgnumber`
(finishing what core did long ago), the nine `krev_*` guards->`require_*`,
`rolle`/`rettighet(er)`->`role`/`right(s)` in db and the request structs,
the `ansatt_*` family->`employee_*`, and `av`->`by` (a function parameter
meaning "by whom" in roles, members, firm_members, subscription and
agent_task -- one meaning, so it went wide). 93 files, zero compile
errors. The wire did not move: the only five diffs are struct NAMES
(`RolleRequest`->`RoleRequest`, `SetOrdningRequest`->`SetSchemeRequest`),
whose fields are byte-identical, and `pin-wire.py` pinned the nine serde
fields (`epost`, `adresse`, `ordning`, `uten_vedlegg`, `krev_for_maskin`)
before the rename.

**THE MCP PLACEHOLDER TRAP FIRED AGAIN, on `dokument` this time**, and
the test caught it inside a minute: `innboks_forslag: stien krever
«document», men skjemaet nevner den ikke`. Four `{dokument}` placeholders
in `regnmed-mcp`'s tool table are runtime substitutions against the tool
schema's own Norwegian property name, so they must not move with the
Rust identifier. Reverted; the schema property stays `dokument` exactly
as `selskap` stays `selskap`. Second time that guard has paid for itself,
which settles it: it is not a one-off.

**BARE `nr` WAS DEFERRED on a measurement that turned out to be WRONG,
and the correction is the lesson.** The claim was that nine files bind
both `nr` and a `number` in overlapping scopes, so `nr`->`number` would
SHADOW rather than clash -- the first collision in this conversion that
would compile and be wrong, since every earlier one (`rate_on`,
`OppgaveQuery`, `Bevegelse`/`Movement`, the `svar` boundary) was a build
error. That came from `grep -rlE '\bnr\b'` over RAW files, which counted
`bokføringsforskriften §3-1 nr. 8` in COMMENTS. Code-only, it is five
files, not nine, and all five are disjoint `for (nr, name)` /
`for (number, name)` loops in different test functions -- the same idiom
named inconsistently. `nr`->`number` was safe all along and was taken in
the next batch.

**This is the SECOND time a deferral was justified from a dirtier
instrument than the tool's own** (the first was `ar`/`fra`/`til`, called
too short to sweep because a SUBSTRING scan matched `chars`). So the
check stopped being advice and became code: `shadows()` in
`scripts/rename-identifiers.py` blanks literals and comments, then
reports every pair whose TARGET already appears in that file's code,
with line numbers. Reported, never refused -- a target that is a module
path (`crate::email::`) or in another function is usually fine, and only
a human can tell which. Its first run disproved the finding it was built
for, which is the best thing a guard can do. The hazard CLASS is still
real and still invisible to the compiler; this repo just has no instance
of it. 13 reports in the next batch, all benign on inspection:
`Ingen`->`None` next to `Option::None` (the variants are always
qualified), `update_tilbud`->`update_quote` where the api handler was
ALREADY `update_quote` and calls it, and `utfall`->`outcome` in a cli
match arm whose siblings were already `outcome`.

Sixth sweep took everything the fifth left above 30, `nr` included:
`timesats`->`hourly_rate`, `poststed`->`postal_city`,
`Ingen`->`None` (`Body`, `vat::Direction`, `Withholding` -- all
qualified, so `Option::None` is untouched), `bokforing`->`bookkeeping`,
`nokkel`->`key`, `gruppe`->`group`, `utfall`->`outcome`,
`periodisering`->`accrual` (the module was already `accrual`),
`siste_*`->`last_*`, `tilbud`->`quote`, `kunde`->`customer`,
`Plattform*`->`Platform*`, `feriepenger`->`holiday_pay` with its four
`KONTO_*` constants, `uten`->`without`, and the `faktura` types
(`FakturaPdfInput`->`InvoicePdfInput`,
`render_faktura_pdf`->`render_invoice_pdf`). 71 files, zero compile
errors, one wire diff that is a struct NAME
(`PeriodiseringRequest`->`AccrualRequest`, 13 fields identical).

Bare `plattform` was LEFT: `mod plattform;` in the test group binary
carries `#[path = "grupper/plattform.rs"]`, and the test tree is
deferred, so the group binary was excluded from the pass. The two in
`api::lib` are a local in the `/me` handler that would sit next to the
`platform` module path.

**6 920 -> 5 024 of 187 895 segments (3,7 % -> 2,7 %), 875 -> 830
distinct** over the two sweeps.

Seventh sweep took the whole band from 32 down to 19 in one map:
`vedlegg`->`attachment`, `intervall`->`interval`,
`fodselsnummer`->`nin` (the core module was already `nin`),
`endring`->`change`, `postnummer`->`postal_code`,
`invitasjon`->`invitation`, `oppsett`->`config`,
`fradrag`->`deduction`, `fakturanr`->`invoice_number`,
`motpart`->`counterparty`, `omvendt`->`reverse_charge`,
`modell`->`model`, `opprettet`->`created`, `feilet`->`failed`,
`logg`->`log`, `kall`->`call`, `kostpris`->`cost_price`,
`landkode`->`country_code`, `sperres`->`blocked_from`,
`grunnlag`->`basis`, `kontakt`->`contact`, `utstedt`->`issued`,
`ordre`->`order`, `avdeling_id`/`prosjekt_id`->`department_id`/
`project_id`, `sett_aktiv`->`set_active`, the eight `KONTO_*`/`*_KONTO`
constants in `payroll` and `year_end`,
`betalingsmiddel`->`payment_method`, `kontant`->`cash`,
`salg`->`sale`, `egne`->`own`. 88 files, zero compile errors, five
wire diffs that are all struct NAMES with identical fields.

**CASE DID THE SPLITTING FOR FREE, twice.** `Salg` is a
`TransactionType` variant -- Skatteetatens vocabulary, deliberately
never translated -- while `salg` is an ordinary sale; `Egne` lives in
`SlettingEgneAksjer` while `egne` is "own". The map is
case-sensitive and `\b` does not break inside `SlettingEgneAksjer`,
so a WIDE pass on the lowercase word left both statutory names
untouched with no file list at all. Worth reaching for before writing
a narrow pass.

`oppgave` needed a real split -- the agent TASK
(`agent_task`, `regnmed-agent`) against RF-1086's RETURN
(`share_register`, `shareholder_return`) -- and **the MCP placeholder
trap would have fired a THIRD time**: `{oppgave}` is one of the
runtime-substituted path placeholders in `regnmed-mcp`'s tool table.
This time it was caught BEFORE the run, by listing
`grep -noE '\{[a-z_]+\}'` over `tool.rs` and `lib.rs` and checking
it against the map. That listing is cheap and belongs in the recipe:
`regnmed-mcp` is excluded from any pass whose map touches one of
`{dokument} {felt} {kind} {kode} {mal} {oppgave} {prosjekt} {selskap} {status} {timeforing} {utlegg} {utvidet}`.

**NEW GUARD: `scripts/stale-docs.py`** -- every `code span` in `docs/`
that looks like a Rust name and is nowhere in `crates/`. It exists
because the previous batch found `settings::krev_mva_registrert` only
by accident, and `docs/` is the AUDIT-FACING tree: a name that no
longer exists is worse there than in a comment. Its first run found
83 spans, of which **13 were genuinely stale** and are now fixed:
`Server::utfor_verktoy`->`execute_tool`, `MAKS_TURER`->`MAX_TURNS`,
`kjor_sloyfe`/`kjor_oppgave`->`run_loop`/`run_task`,
`resultat_sum`->`result_for_the_year`,
`saldo_rapport`->`balance_report`, `rettighet_slugs`->`right_slugs`,
`regnskap::presentasjon_ore`->`statements::presentation_ore`,
`Dokumenttype::`->`DocumentType::`,
`reskontro_kontroll`->`subledger_check`,
`create_salgsdokument`->`create_sales_document`,
`render_dokument`->`render_document`,
`saldo_lines`/`prosjekt_saldo_lines`->`balance_lines`/
`project_balance_lines`, `regnskap::lonnsomhet`->
`statements::profitability`, `sats_on`->`value_on`. It is NOT a CI
gate and deliberately so: the other 60 are k8s fields, XML elements,
satsregister keys, portal symbols (`ui/` is not scanned) and one name
the prose quotes as history on purpose (`AGENT_NOKKEL`, explicitly
"it was called that until 2026-10-29"). Gating would mean an
allowlist that churns on every doc edit; running it each batch costs
nothing.

With them went the last three small clusters: `prosjekt`->`project`
(the register's rate functions, `ProsjektSum`, `resolve_prosjekt`),
`fjoraret`->`last_year` and `dagsoppgjor`->`daily_settlement`.
88 + 13 files in all, zero compile errors, six wire diffs that are
all struct NAMES with identical fields.

Eighth sweep took the 24-to-15 band: `aksjekapital`->`share_capital`,
`annen`->`other`, `apne`->`open`, `ukjent`->`unknown`,
`fastsatt_at`/`_by`->`adopted_*` (budget) while `fastsatt_kr`->
`assessed_kr` (the vat return's `fastsattMerverdiavgift` -- one word,
two meanings, separated for free because the compounds differ),
`farge`/`ikon`->`color`/`icon`, `leveringssted`->`delivery_place`,
`Utenlandsk`->`Foreign`, `totalt`->`total`,
`palydende_ore`->`nominal_value_ore`, `fnr`->`nin`,
`avstem`/`avstemt`->`reconcile`/`reconciled`,
`hemmelighet`->`secret`, `klient`->`client`,
`manedslonn_ore`/`timelonn_ore`->`monthly_salary_ore`/
`hourly_wage_ore`, `referanse`->`reference`,
`grunnlegger`->`founder`, `postnr`->`postal_code`, `slutt`->`end`,
`levetid`->`lifetime`, `kjoring`->`run`, `lagerfort`->`stocked`,
`brutto_*`->`gross_*`, `forste`->`first`, `hittil`->`year_to_date`,
`periodiser`->`accrue`, `orgform`->`org_form`,
`foretaksregistrert`->`business_registered`. 75 files, 17 serde
fields pinned, two wire diffs that are struct NAMES.

**THE SHADOW HAZARD FINALLY MATERIALIZED, and the guard had already
named the file.** `shadows()` was written for a `nr` finding that
turned out to be wrong, and its first two runs reported nothing but
benign targets -- module paths, handlers that were already renamed.
This sweep produced a real one. `tests/grupper/migrering.rs` held
`let apne = "Kundenr;Navn;Fakturanr;..."` (the CSV body, used three
times) and, between the second and third use, `let open: Vec<_>` (the
open items read back from the API). `apne`->`open` made the CSV
variable shadow-collide with the list, and the THIRD call site then
passed the `Vec` where the CSV `&str` belonged.

The compiler caught it -- but ONLY because the two types differ. Had
both been `&str`, it would have compiled, posted the wrong body, and
the assertion that follows (`400`, account has a balance) might well
still have held. That is exactly the failure mode the guard exists
for, and the guard reported the file BEFORE the run. Fixed by naming
the CSV `open_items_csv`: the collision was a bad name on both sides,
not a bad rename.

Two of the other 13 reports were worth tidying rather than reverting:
`postal_code: postal_code` (clippy's redundant field name, now
shorthand) and `let run = run.id` in access.rs, which compiles and is
correct but reads as a mistake (now `payroll_run.id`). The rest were
module paths (`regnmed_core::secret`, `regnmed_core::nin`), format
captures the tool moved with their identifier, and struct-field inits
whose left side merely spells the same word.

**ALSO a real collision the compiler caught**, the `rate_on` trap
again: `create_kjoring`->`create_run` landed on `payments::create_run`,
which already existed, and the glob re-export made
`regnmed_db::create_run` ambiguous. The expense payout run is now
`create_expense_run` -- and its route-table entry had to move with it,
which the compiler named too.

Nothing above 23 remains, and the top of the list is statutory:
`nyemisjon` 23, `kontinuitet` 20, `skattefri` 19, `stiftelse` 15,
`likvidasjon` 15 -- all `TransactionType` variants that stay. Then
`argang` 20, `verdi` 14, `skattekostnad` 14, `beregning` 14,
`fusjon`/`fisjon` 14.

Ninth sweep took the 23-down-to-10 band in one 85-entry map, 79
files: `argang`->`vintage` (`KodelisteArgang`->`CodeListVintage`),
`beregning`->`calculation`, `dekket`->`covered`, `etter`->`after`
(`SPERR_ETTER_FORFALL_DAGER`->`BLOCK_AFTER_DUE_DAYS`),
`noteringer`->`quotes`, `verdi`->`value`,
`skattekostnad_ore`->`tax_expense_ore`,
`salgspris_ore`->`sales_price_ore`,
`hovedskjema`/`underskjema`->`main_form`/`sub_form`,
`bevegelser`->`movements`, `gebyr`->`fee`,
`enhetspris_ore`->`unit_price_ore`, `forklaring`->`explanation`,
`kurs`->`exchange_rate` (`KursRow`->`ExchangeRateRow`),
`kreditnota`->`credit_note`, `prosent`->`percent`,
`tidspunkt`->`timestamp`, `lytter`->`listener`, `medlem`->`member`,
`restverdi_ore`->`residual_value_ore`, `fakturerbar`->`billable`,
`kontantfaktura`->`cash_invoice`, `disponert`->`allocated`,
`nyutstedelser`->`new_issues`, `trekkpliktig`->`taxable`,
`nokkeltall`->`key_figures`, `avslutt`->`close`,
`innsyn`->`access_log`, `bok`->`book`, `inntektsaar`->`income_year`
and the generic words down to 10.

**A NEW TRAP, and the compiler caught it: a function name can live
inside a string literal.** `#[serde(default = "prosent")]` names the
default-value function, so the string guard held it byte-identical
while `fn prosent` became `fn percent`, and the build failed with
`cannot find function `prosent``. Five attributes in the workspace
are of this shape (`serde(default = ...)`, `with`,
`serialize_with`, `deserialize_with`), and the trap needs no test
because E0425 is the cheapest guard there is -- what it needs is for
the error to be READ correctly: it means a name moved out from under
a literal that still points at it, not that the rename was wrong.
Unlike the MCP placeholder, which compiles and fails at runtime.

Ten SHADOWS reports, all benign on inspection, and the pattern of
the benign ones is now clear: a struct FIELD of the target name in a
different struct (`unit_price_ore`, `value_ore`, `customers`), a
target bound in a different function of the same file (`limit` in
`chart_of_accounts`, `member_id` and `open` in two test fns), and
`Iterator::next` next to a local `next`. One produced a redundant
`value: value` field init, which clippy would have flagged.
`fn groups` beside `let mut groups` in `timesheet.rs` is legal and
PRE-EXISTED in Norwegian (`fn grupper` / `let mut grupper`) -- the
rename carried the shape over, it did not create it.

**docs/ had a stale reference the stale-docs guard could not see.**
docs/auth.md said the manual-coverage rule came from `avslutt`,
while the only `avslutt` in the tree was the FISCAL YEAR close; the
real function is `platform::end_coverage`. `stale-docs.py` matches a
span's parts as plain text ANYWHERE in `crates/`, so a reference to
the WRONG function reads as valid as long as the name exists
somewhere. It surfaced only because this rename removed `avslutt`
from the tree entirely. Recorded in the script's own docstring;
narrowing it would mean resolving paths properly, a different tool.

**3 308 -> 2 771 of 188 562 segments (1,8 % -> 1,5 %), 728 -> 688
distinct** -- measured on ONE instrument both sides, because 267 of
the segments the previous reading counted were never Norwegian at
all (`org` in `org_form`, `inline`, `endpoint`, `pkcs1`, `prev`,
`nonempty`, `dotenvy`, `database`, `jsonwebtoken`, `marketplace`,
`concat`, `stderr`, `merkle`, `formatter`, and the abbreviations
`fy`, `eid`, `ack`), now in the STOP set. Reporting the raw
3 575 -> 2 771 would have credited the rename with the instrument's
own correction.

STATUTORY, and deliberately not taken: the `TransactionType`
variants keep growing the list of words that stay -- `fusjon`,
`fisjon`, `partiell` (`PartiellLikvidasjonLikedelt`/`Skjevdelt`),
`arv`, `overforing` (`KonserninternOverforing`,
`OverforingMedKontinuitet`), `Kjop` and `Salg`. Case-sensitivity
split the last two for free: lowercase `kjop` went wide to
`purchase` while `Kjop` the variant stayed put.

Tenth sweep took the 11-down-to-7 band, 94 entries over 100 files,
and it is the one that reached the FLOOR: `fakturerbar_default`->
`billable_default`, `list_medlemmer`/`laas_medlemmer`->`list_members`/
`lock_members`, `los_inn_invitasjoner`->`redeem_invitations`,
`Kontantfaktura`->`CashInvoice`, `disponert_ore`->`allocated_ore`,
`StripeAboEier`->`StripeSubscriptionOwner`, `Lonnskjoring`->
`PayrollRun`, `kid_avtale`->`kid_agreement`, `Valg`->`Choice`,
`kilde_voucher`->`source_voucher`, `kjor`->`run`, `opprett`->`create`,
`gevinst`->`gain`, `create_utlegg`->`create_expense`,
`Timegrunnlag`->`HourBasis`, `talt_milli`->`counted_milli`,
`create_utbytte`->`create_dividend`, `grossist`->`wholesaler`,
`kjoper`->`buyer`, `overkurs`->`share_premium`, `Arlig`->`Yearly`,
`Primaernaering`->`PrimaryIndustry`, `Fil`/`FilBinaer`->`File`/
`FileBinary`, `Raa`->`Raw`, `maskin`->`machine`,
`BokfortOppgjor`->`PostedSettlement`, `posteringer`->`postings`,
`organisasjonsnummer`->`organization_number`, `fordeling`->
`distribution`, `minutter`->`minutes`, `fakturert`/`ufakturert`->
`billed`/`unbilled`, `regulering`->`revaluation`,
`Kostnadsmarkor`->`CostMarker`, `SalgsLineDraft`->`SalesLineDraft`.
ZERO compile errors, 8 serde fields pinned, wire diff two struct
NAMES (`Valg`->`Choice`, `RaaFunksjon`->`RawFunction`, both LLM
response types whose fields are the providers' and did not move).

**A `use X as Y` ALIAS was finally caught, the one this file warned
about two batches ago.** `use tool::{Body as KroppMeny, Tool}` in
`regnmed-mcp` survived the `kropp`->`body` sweep because an alias has
no `::` for the module-path pass to see. It exists because the file
holds TWO `Body` types, so it is now `ToolBody` -- named for what it
is rather than for the collision.

**14 SHADOWS reports, and ONE was created by the rename itself.**
`lonn`->`payroll` put a `payroll: i64` PARAMETER next to the
`payroll::create_employee` call it makes -- which compiles, because a
module path and a value binding are different namespaces in Rust, but
it is exactly the shape that reads as a bug. Before the rename there
was no collision at all (`lonn: i64` beside `payroll::`), so this is
the first time a rename MANUFACTURED a report rather than finding an
existing one. Both sites renamed to `monthly_ore`. The other 13 were
the benign patterns already catalogued: an api handler calling the db
function of the same name through a qualified path
(`list_invitations`, `list_dividends`, `list_members`), module paths
in a route table (`dimension::create`, `asset::create`),
`axum::serve` beside a local `serve`, `MIGRATOR.run` beside a local
`run`, and struct fields spelling the target.

**THE SWEEP HAS HIT ITS FLOOR.** Nothing above 9 is convertible any
more: `nyemisjon` 23, `kontinuitet` 20, `skattefri` 19, `stiftelse`
15, `likvidasjon` 15, `fusjon`/`fisjon` 14, `arv` 12, `overforing`
12, `partiell` 10, `salg` 10 and `aksjer` 9 are `TransactionType`
variants that stay by the decision recorded above; `ia` 12 is
`Zone::Ia`; `maskinporten` 11 and `finanstilsynet` 10 are
institutions; `selskap` 10 is the MCP wire placeholder. What is left
below that is a 600-name tail at 1-7 occurrences each, which is
per-file work and not a dictionary sweep.

**2 698 -> 2 267 of 188 643 segments (1,4 % -> 1,2 %), 678 -> 630
distinct**, measured on one instrument both sides; `x02`, `coord`,
`br`, `dep`, `timeline`, `last4`, `dict`, `newline`, `pkcs8` and the
test-persona name `bjorn` joined the STOP set.

**`stale-docs.py` WIDENED, and it paid immediately.** Its path regex
rejected any span containing a hyphen, so EVERY
`regnmed-core::module` reference in docs/ was skipped unexamined --
the most common way docs/ names our code. Allowing a hyphenated first
segment (and dropping that segment from the plain-text check, since a
crate name is a directory and not an identifier) cost two extra
reports and found two genuinely stale spans at once:
`regnmed-core::pain001::gyldig_kontonummer` (now
`is_valid_account_number`) and `regnmed-db::asset::saldo_rapport`
(now `balance_report`). Four more stale `regnmed-core::lonn*` spans
in docs/lonn.md and docs/regelverk.md were fixed in the same pass,
plus `DocumentType::Kontantfaktura`, `timegrunnlag`, `maskin` and a
CLI command: **docs/agent.md documented `regnmed-agent kjor` when the
clap variant has been `Run` for several batches** -- the
clap-variant-is-a-command-name warning, found in the docs rather than
by typing it.

**Blanking literals in that guard was TRIED AND REJECTED**, and the
reason is worth keeping because it looks like an obvious improvement.
`lonnsslipp` survives in the tree only inside a download filename and
`avslutt` survived only in prose, so each made a stale doc reference
look live -- the same blind spot twice. But docs/ legitimately cites
SQL columns, JSON keys, stored status values and right slugs, and
every one of those lives ONLY in a literal: blanking took the report
from 62 spans to 471, which no human reads. The blind spot is the
price of a report anyone will actually look at, and it is now written
in the script rather than rediscovered.

**THE PROGRESS NUMBER WAS MEASURING THE WRONG THING, and it read 1,1 %
while 875 distinct Norwegian segments were still in the tree.** Every
figure above counted occurrences of a HAND-KEPT LIST of Norwegian
words -- so it only ever measured the words already identified, and
fell towards zero as that list was worked through no matter what was
left outside it. The instrument and the thing measured were the same
object. The honest version counts the other way round -- every
identifier segment that is not English -- and lives in
`scripts/norwegian-left.py` so the series is reproducible instead of
depending on a file in someone's scratchpad:

**2 267 of 188 643 identifier segments (1,2 %), 630 distinct**
(2026-10-31, after the tenth sweep; the first reading of this
instrument was 6 920 / 187 624 / 3,7 %). Per crate: core 766,
api 717, db 535, gov 130, agent 45, cli 39, mcp 35, mail 0.
`counterparty` and `subledger` joined the STOP set -- English names
this conversion INTRODUCED that `/usr/share/dict/words` does not
carry, so the instrument counted its own output as Norwegian -- and
`html`, `addr`, `ct` and the ninth sweep's 23 followed, which were
never Norwegian at all. Per crate: db 2 371, api 2 289, core 1 708, gov 235,
mcp 113, cli 111, agent 92, mail 1. It OVERCOUNTS by a few percent
(residual abbreviations like `rfind`, `hexdigit`, `x86`), which is the
right direction for a gate: it can only claim done when it is near
zero. The leaders are a long tail nobody had enumerated -- `epost` 131,
`adresse` 120, `dokumenttype` 96, `ansatt` 80, `nr` 78, `av` 77,
`ordning` 68, `forslag` 67, `detalj` 67, `orgnr` 54, `uten` 48,
`rolle` 48 (api renamed `Rolle` -> `Role`; db's half did not move),
`advarsler` 45, `krev` 44 (same: the api guard is `require`, db's
copies are not).

SUPERSEDED, kept for the delta: **~2 100
Norwegian identifier occurrences, 482 distinct names -- 1,3 % of all
identifiers**, down from 7 494 / 667 / 4,8 % eight batches ago. Per
crate: db 886, api 843, core 281, cli 37, gov 20, mcp 13, agent 4,
mail 0. What is left is almost entirely the DELIBERATE remainder:
`ar`/`fra`/`til` (short words needing a narrow pass),
`set_account_reskontro` and `reskontro` 21, `tilgang` 18 (a local
variable name, the module is `access`), `avvik` 18 (two meanings),
`bilag` 17, and the unconverted modules `salgsdokument` and
`saft_import`.

SUPERSEDED, kept for the delta: **~3 500
Norwegian identifier occurrences, 530 distinct names -- 2,3 % of all
identifiers**, down from 7 494 / 667 / 4,8 % seven batches ago. Per
crate: api 1 412, db 1 372, core 589, cli 92, gov 26, mcp 20,
agent 5, mail 0. The biggest remaining tokens are `orgnr` 230 (plus
`unique_orgnr` 170, one test helper), then nothing above 80: `ar` 77,
`periode` 54, `faktura` 54, `mottatt` 53, `fra` 53, `til` 49,
`forfall` 42, `ny` 41. `ar`, `fra` and `til` are two and three letters
long and appear inside English words, so they need the narrow pass or
a word-boundary map, not a sweep.

**Still not one batch**: bare `hovedbok` reaches 31 files through
`lonn`, `reskontro`, `aksjebok` and `year_end`, and `bilag` is wider
still.

**Still Norwegian**, deliberately: `saft_import`,
`regnmed-db::agentllm`, `regnmed-api::herding` and the test tree
(`tests/grupper/`, the seven group binaries -- their `#[path]`
entries move with each batch, the binary filenames have not).
The rest of `regnmed-core`, `regnmed-db` and `regnmed-api` still carry
Norwegian identifiers, and converting them is its own work, crate by
crate, not a single sweep. `regnmed-api` has to move in lockstep with
the portal: `dato`, `rolle`, `beskrivelse` and `belop_ore` are JSON
field names the Svelte app reads, not internal names.

**THE CONVERSION CORRUPTED SHIPPED PROMPT TEXT, and it took eight
batches to notice.** #134 (the first batch, before the tokenizer had
the guards below) rewrote Norwegian words INSIDE string literals in
`regnmed-mcp`: `dato`->`date`, `ny`->`new`, `rolle`->`role`,
`navn`->`name`, `kode`->`code` and `kall`->`call` reached into the
agent system prompts and the MCP tool descriptions and left prose like
"en new forsøk", "hvilken role du har", "DOKUMENTETS date" and "call
`bilag_bokfor`" in the text a CUSTOMER'S OWN LLM reads. 20 words
across `role.rs` and `tool.rs`. It compiled, every test passed, and it
shipped in v0.2.x.

Found by diffing every string literal in `crates/` between the commit
BEFORE #134 and HEAD, pairing them positionally per file (git's own
rename detection supplies the file mapping) and ignoring changes that
are only inside `{captures}`. Worth knowing for next time: the
legitimate differences that scan turns up are inline format captures,
the `SELSKAP`->`COMPANY` placeholder pair, error messages deliberately
translated for operators, and serde pins added since -- everything
else is damage. The current tool does NOT reproduce it (verified by
re-running it on the pre-#134 file), so this was #134's method, not a
live bug.

The guard is now a TEST, not a procedure:
`role::tests::the_prompts_and_descriptions_stay_norwegian` scans every
role prompt and every tool description for an English word standing
alone in Norwegian prose, with `code spans` stripped because
`vat_code` and `bilag_bokfor` are wire names that belong in a prompt.
It was seen to fail on a reintroduced `DOKUMENTETS date`. It also
caught one bare `vat_code`, now backticked like every other field name
in those strings.

`scripts/rename-identifiers.py` does the mechanical part with the
guards each past breakage earned: string literals must come out
byte-identical, serde fields are reported rather than renamed, inline
format captures (`{name}`) move with the identifier they name, raw
strings are matched before plain ones, and **comments are skipped like
literals** — a map entry `to -> two` once rewrote a module's prose into
"fails two open". Lines where a comment still mentions an old name are
reported for a human to fix.

### Secrets policy (agreed 2026-07-26, docs/secrets.md)

**No secrets in this repo, in any form — not even encrypted.** The rule
in docs/gov.md is absolute, test as well as prod, with no carve-out.
That is affordable because there is almost nothing to protect: `.env` is
localhost config (committed as `.env.example`), and a new machine is set
up with `cp .env.example .env` + `docker compose up -d`.

The real secrets are the Maskinporten test key and the
`regnmed-agent` client secret (maskinaktør mot prod-API-et, lagt til
2026-10-28), both in `~/.config/regnmed/` (paths listed in
docs/secrets.md — the location is recorded, the secret is not). It is deliberately **not** backed up: a
second machine runs `scripts/maskinporten-key.sh` to generate its **own**
keypair and registers that public key on the same client
(`MASKINPORTEN_KID` selects between them), and a lost machine is handled
by deleting its key in Samarbeidsportalen. Note that Maskinporten keys
**expire** — the date is on the December regelverksrevisjon checklist.

### Documentation policy (agreed 2026-07-22)

`docs/` is the audit-facing documentation — what the system guarantees,
where each guarantee is enforced, where it is tested — written for
revisorer, certification processes and new developers (index:
docs/README.md). Every milestone updates the relevant document **in the
same change**, like tests. Vendored authority artifacts (XSDs, code
lists) live under docs/ next to the document that explains them.

**REVISED 2026-12-17: every feature and every behavior change ships with
its documentation in the same PR — not only milestones.** A PR is not
done, and is not merged, until each layer it touches is current:

| The change touches | Update |
| --- | --- |
| What the system guarantees, enforces or stores | `docs/` (audit-facing, Norwegian) |
| Anything a user sees or does in the portal | `site/docs/src/content/docs/brukerveiledning/` |
| A route, request/response shape or required right | `python3 site/docs/scripts/gen-api-reference.py` + the developer pages (nb and `en/`) |
| A CLI command, flag or deploy step | the doc that documents it (`docs/deploy.md` etc.) |

Run `python3 scripts/stale-docs.py` before pushing and fix any span that
names code which no longer exists. The review (below) checks the docs as
part of the diff; "docs later" is a deferred finding and must be named in
the PR description with a reason. The PR template carries the checklist.

### Review policy (agreed 2026-11-12)

**Every change that goes into `main` is reviewed before it merges** —
`/code-review` or `/ponytail-review` over the branch's diff, run before
the PR is merged (and before "merge when green" is acted on). Each
finding is fixed in the same PR or named in the PR description as
deliberately deferred, with the reason. A green CI is not a review: CI
proves the tests pass, not that the tests ask the right questions.

The review covers the documentation too: a change whose docs are missing
or stale under the Documentation policy above is a finding like any other.

### Testing policy (agreed 2026-07-22)

Every important change ships with tests in the same commit — not tests
for everything, tests for what must not break: domain invariants (money,
hashing, double-entry), ledger immutability, auth boundaries, and export
formats. Patterns in use:

- Pure logic: unit tests next to the code (regnmed-core).
- **The golden hash test in `regnmed-core::hash` pins the exact digest of
  the canonical serialization. If it fails, the change breaks chain
  verification of every deployed ledger — the format can only be
  versioned, never edited.**
- DB behavior (posting transaction, append-only triggers, deferred
  balance check, tamper detection, SAF-T loader): integration tests in
  `crates/regnmed-db/tests/` and `crates/regnmed-api/tests/` that skip
  politely when DATABASE_URL is unset, and run for real in CI against a
  postgres:18 service (locally: `scripts/dev-db.sh` + `regnmed migrate`).
- SAF-T output is validated against Skatteetaten's official XSD
  (vendored in `docs/saft/`) with xmllint, in unit tests and CI.
- **An assertion on a fire-and-forget write must POLL, never assume.**
  `integrasjonslogg` is written from a detached `tokio::spawn` in
  `auth.rs` so logging never sits on the request path, which makes the
  read eventually consistent. `a_machine_token_gets_only_what_an_admin_granted`
  asserted on it immediately and went green 15 runs in a row before CI's
  loaded postgres lost the race -- the same test passing locally in 3 s
  took 17,8 s there. It now polls for 5 s; seen to fail (sabotaged
  predicate) and pass again.
- **API-integrasjonstestene er GRUPPERT** (2026-07-29): filene ligger i
  `crates/regnmed-api/tests/grupper/` og samles av sju binærer i
  `tests/` — salg, regnskap, penger, drift, personal,
  tilgang_og_marked, portal_og_drift. Grunnen er byggetid: hver
  `tests/*.rs` er en egen crate som lenkes for seg, og 33 av dem hadde
  én eneste test. Nye tester legges i en eksisterende gruppe (`#[path]`
  i gruppefila), ikke som ny fil i `tests/` — en ny fil der er en ny
  binær. Modulene bruker `use crate::common::…`; `mod common;` står
  bare i gruppefila. `seed_browser.rs` er med vilje alene, siden den
  kjøres for hånd.

### Local production-like cluster (on demand, 8 GB-friendly)

`scripts/dev-cluster.sh up` gives the full topology in a local k3s
cluster (k3d inside a 2 cpu/2 GB colima VM — the tight budget is a
product principle, see ROADMAP.md): Postgres 18, NATS
JetStream, regnid + mail worker, regnmed-api, Traefik ingress. One
issuer URL everywhere — `http://id.regnmed.localhost` works from the
browser (\*.localhost → 127.0.0.1) and inside pods (CoreDNS rewrite to
Traefik), so the whole SSO flow runs exactly as deployed. Rust is
cross-compiled **on the host** (aarch64-musl, `scripts/build-images.sh`)
and only static binaries enter the ~tiny distroless images — the VM
never compiles. `stop` frees all RAM (state survives), `deploy` rebuilds
+ rolls out after code changes, `status` shows pods and URLs. This is
the integration proving ground; daily coding stays on dev-db.sh +
cargo. Manifests: `deploy/base/` + overlays `deploy/local/` and
`deploy/prod/` (kustomize; prod adds TLS, secrets, verified backups —
docs/deploy.md). Not yet: multi-node, operators — add when a concept
needs them.

## Roadmap (agreed order)

The full phased plan (M1 lovpålagt kjerne → M6 tillit og skala, with the
Norwegian-ecosystem integration strategy: Altinn/Maskinporten,
Skatteetaten, BRREG, EHF/Peppol, bank, and migration from
Tripletex/Fiken/Visma/Conta via SAF-T) lives in **ROADMAP.md**; each item
is a GitHub issue under milestones M1–M6. Summary of agreed order:

1. ✅ Ledger core: append-only hash-chained vouchers, verified end-to-end.
2. ✅ Auth + tenancy: engagement schema (migration 0005: person, firm,
   firm_member, company_member, engagement) + OIDC RP middleware; `/me`
   resolves token → "companies I may act for, and as what". Integration
   tests sign real RS256 tokens against a generated JWKS.
3. ✅ SAF-T Financial v1.30 export: pure renderer in
   `regnmed-core::saft` (official grouping code list embedded; no XML
   library — hand-rolled deterministic writer), loader in
   `regnmed-db::saft`, `regnmed saft-export` CLI. Output validated
   against Skatteetaten's XSD (vendored in `docs/saft/`) in unit tests
   and CI (`.github/workflows/ci.yml` installs xmllint).
4. ✅ MVA codes end-to-end: complete standard code list + dated rates
   (`vat_rate`, basis points, history incl. the covid lav-sats cut) in
   migration 0006; pure termin/beregning logic in `regnmed-core::mva`
   (integer øre only); `regnmed mva-report` prints the mva-spesifikasjon
   per termin with utgående/inngående/netto. SAF-T lines carry the rate
   valid on each voucher's date, not the current rate.
5. ✅ Maskinporten foundation + mva-melding: `crates/regnmed-gov`
   (JWT-grant token provider with cache; validation-API client);
   `regnmed-core::mvamelding` builds schema-valid `mvaMeldingDto` XML
   (whole kroner, payable-positive signs, code 0 excluded; XSD vendored
   in `docs/mva-melding/`); `regnmed mva-melding --validate` runs the
   whole chain. Live validation/submission awaits Maskinporten client
   registration (docs/gov.md, issue #8).
6. ✅ Bank reconciliation (file tier): camt.053 parser
   (`regnmed-core::camt053`, quick-xml — parsing only, our XML output
   stays hand-rolled) + deterministic matching engine
   (`regnmed-core::bank`, ties go to manual, never guessed) + migration
   0007 (statements insert-only; "unmatched" computed, never stored) +
   web endpoints under `/companies/{id}/bank/…` (revisor reads,
   bokforing matches). PSD2/aggregator and CSV tiers documented in
   docs/bank.md as later steps.
7. ✅ OCR-giro: fixed-width record parser (`regnmed-core::ocr`, offsets
   verified against the official spec + netsgiro; control records
   enforced, invalid KIDs flagged not rejected) + MOD10/MOD11 in
   `regnmed-core::kid` (reused by faktura later) + migration 0008
   (idempotent per oppdrag) + `/companies/{id}/ocr/…` endpoints.
8. ✅ Reskontro: party master data + party binding on entries via **hash
   format v2** (version per voucher; v1 history verifies forever; golden
   tests pin both formats — docs/reskontro.md). Reskontro-flagged
   accounts require a party of matching kind, others reject parties
   (enforced in post_voucher). Åpne poster matching with computed
   remainders; SAF-T exports Customers/Suppliers + line party ids;
   `/companies/{id}/parties…` + `/reskontro/matches` endpoints.
9. ✅ Faktura: gap-free invoice numbers atomic with the ledger posting
   (`post_voucher_in` takes the caller's transaction), KID from invoice
   number (MOD10), automatic posting (receivable w/ party, revenue lines
   w/ VAT codes, dated-rate VAT), kreditnota with auto reskontro-match,
   OCR payments resolve their invoice by KID at import. Invoices
   immutable once issued. `/companies/{id}/invoices…` endpoints.
   PDF/EHF rendering arrives with portal + access point (docs/faktura.md).
10. ✅ Periodelåsing + bilagsvedlegg — **M1 (lovpålagt kjerne) complete.**
   Insert-only lock history (reopening = admin-only, audited); posting
   check + DB trigger both enforce; attachments append-only with content
   SHA-256 verified on download and by `verify-ledger` (attachment-set
   chain binding deferred to M6 anchoring — docs/perioder.md).
11. ✅ Portal UI (docs/portal.md): no-framework SPA embedded in
   regnmed-api (include_str!, same origin, no CORS), OIDC code+PKCE
   against regnid with the token exchange proxied via `/auth/token`.
   Theme contract honored: themes.css is a copy of regnid's canonical
   file (update together). Sections: oversikt, faktura, reskontro,
   mva (+ eksport), bank, bilag, periode. Browser-verified end to end.
   **HISTORIKK — erstattet 2026-07-29 av Svelte-portalen (#76, punkt
   under): app.js/theme.js/app.css og scripts/build-css.sh finnes ikke
   lenger; temakontrakten består, filen ligger nå i ui/portal/.**
12. ✅ Marketplace onboarding (docs/marketplace.md): orgnr MOD11 in
   core; BRREG client + fail-closed Finanstilsynet adapter in
   regnmed-gov (both URL-configurable; FT endpoint pinned during pilot);
   `POST /companies` onboards from Enhetsregisteret (registry name,
   creator becomes admin, starter kontoplan seeded, slettet/konkurs
   refused), `POST /firms` gated on verified autorisasjon (moment +
   source recorded). Portal onboarding card, verified against live BRREG.
13. ✅ Directory + engagement flow (docs/marketplace.md): verified-only
   directory, request→decide→engagement in one tx (access live via /me,
   no re-login), end sets valid_to (EXCLUSIVE in access resolution —
   revocation is immediate; changed in tenancy.rs). Portal: Oppdrag
   section per company + Byrå view (requests, clients) for firm members.
14. ✅ SAF-T migration import (docs/migration.md): tolerant parser in
   core (round-trip tested against our own exporter), all-or-nothing
   import into an EMPTY ledger only — history chain-posted through
   post_voucher_in into an IMP journal, opening balances must sum to
   zero, conservative reskontro flagging, warnings surfaced. Portal
   offers it on empty companies. `POST /companies/{id}/import/saft`.
15. ✅ External anchoring (docs/anchoring.md): Merkle snapshot format v1
   in `regnmed-core::anchor` (golden root pinned; leaves sorted by
   company id, CT-style odd promotion), append-only anchor tables
   (migration 0014), RFC 3161 witness client with hand-rolled DER in
   `regnmed-gov::tsa`, public `GET /anchors` feed + per-company
   inclusion proofs + `/anchors/verify`, `regnmed anchor` CLI + nightly
   CronJob in deploy/local, portal Forankring card. `verify-ledger`
   fails on anchor mismatches. Attachment-set binding deferred (leaf v2,
   sketched in docs/anchoring.md).
16. ✅ Lovpålagte spesifikasjoner (docs/rapporter.md, closed the last M1
   issue #4): saldobalanse, kontospesifikasjon (running saldo +
   bilagshenvisning), bokføringsspesifikasjon in chain order —
   `regnmed-db::regnskap`, pure SUM queries; resultat/balanse grouped
   per NS 4102 in `regnmed-core::regnskap` (presentation signs,
   udisponert resultat keeps balansen at zero differanse). Five
   `/reports/*` endpoints + portal Rapporter section.
17. ✅ Revisorens verifikasjonsrapport (docs/revisjon.md, closed #24):
   `GET /companies/{id}/reports/revisjon` runs six kontroller (chain
   re-walk, attachment hashes, anchor consistency, reskontro tie-out,
   balance, period-lock status) — failures become AVVIK lines, never
   hidden errors; `?format=tekst` downloads the deterministic rendering
   (`regnmed-core::revisjon`) ending with the independent
   re-verification procedure. Portal: Rapporter → Revisjon tab.
18. ✅ Bilagsinnboks (docs/bilagsinnboks.md, closed #21 — **M5
   complete**): migration 0015 (content immutable via column grants +
   trigger, decisions one-way ny→bokfort/avvist, nothing deletable);
   `bokfor_inbox_document` posts voucher + copies document into
   `attachment` + marks status in ONE transaction (failed posting
   leaves the document undecided); avvis requires a note. Endpoints
   under `/companies/{id}/inbox…`; portal Bilag section opens with the
   inbox (upload, inline bokfør form, avvis).
19. ✅ Kontoplan wizard + manuell åpningsbalanse (docs/migration.md,
   closed #18): `regnmed-core::chart_of_accounts` suggests NS 4102 mappings
   (identity/truncate/pad/name-match against the vendored standard
   names — heuristics only, the admin decides);
   `POST …/import/saft/analyze` previews, import accepts a JSON
   envelope `{file, mapping}` (apply_mapping rewrites + merges, 4-digit
   targets enforced). `POST …/opening-balance` posts a manual
   Åpningsbalanse (zero-sum, empty ledger only, reskontro flags
   deferred w/ warning). Portal: mapping table + åpningsbalanse card on
   empty companies.
20. ✅ Frugality gate in CI (docs/frugality.md, closed #28):
   `scripts/frugality.sh` builds release, checks binary budgets
   (api 24 MB, cli 20 MB) and regnmed-api **peak RSS under real load**
   (VmHWM, budget 64 MB = the k8s container limit; measured 11/8/11 MB
   2026-07-23). Separate `frugality` CI job; budget raises must be
   conscious commits touching script + deploy limit together.
21. ✅ Bank CSV tier (docs/bank.md, closed #15): `regnmed-core::bankcsv`
   detects layout from headers (delimiter; dato — never rentedato;
   signed beløp or inn/ut pair; norsk tallformat; KID/referanse);
   unknown layouts fail loudly listing the headers seen. Same endpoint
   (XML vs CSV by content), same engine; statement ref = content hash
   (idempotent re-import), balances absent not zero (fixed a latent
   nullable decode in reconciliation_status).
22. ✅ Production deploy scaffolding (docs/deploy.md, closed #27):
   deploy/ restructured to base + local/prod overlays (local render
   proven byte-identical — dev-cluster.sh untouched); prod overlay:
   cert-manager TLS, `db-credentials` secret out-of-band (no credential
   in any rendered manifest), pinned image tags, ANCHOR_TSA_URL on the
   anchor CronJob, nightly pg_dump + **weekly restore-verification**
   (restore into scratch DB + verify-ledger over the restored copy —
   also runnable anywhere via scripts/backup-verify.sh, exercised both
   ways: clean passes, forged anchors fail). PITR via CloudNativePG
   documented as growth path. Beware: strategic-merge env patches need
   `value: null` to remove the base's plaintext value.
23. ✅ Satsregisteret (docs/regelverk.md, closed #49): migration 0016
   `sats` — dated, append-only, every row carries its legal kilde;
   seeded w/ verified 2025–2026 values (forsinkelsesrente,
   standardkompensasjon, inkassosats, purregebyr 1/20, statens
   km-satser, terskler). Pure `sats_on` + `foreldede_domener` in
   `regnmed-core::rates` (cadence table; thresholds exempt); the
   revisjonsrapport gained kontroll 7 "Regelverkssatser" so the yearly
   regelverksrevisjon is machine-verified. Consumers: #29/#40/#42/#46.
24. ✅ Per-inntektsår kodelister (docs/regelverk.md, closed #50):
   `regnmed-core::saft` ARGANGER registry — the næringsspesifikasjon
   list is selected by the exported year (2025-2026 vendored);
   `render`/`grouping_for` are year-aware and FAIL LOUDLY outside
   coverage (test-pinned); wizard suggests from the newest vintage;
   CLI prints the governing årgang. New year = vendor CSV + registry
   entry.
25. ✅ Purring og betalingsoppfølging (docs/purring.md, closed #29):
   pure regelverk in `regnmed-core::purring` — forsinkelsesrente
   segmented across the halvårlige satser (dagen etter forfall, /365,
   per-period rounding so the spesifikasjon sums exactly), stegregler
   (gebyr tidligst 14 dager etter forfall, tak fra satsregisteret per
   sendedato — purregebyr_maks eller standardkompensasjon for
   næringsdrivende, maks to gebyrbelagte skritt, enveis trapp,
   inkassovarsel minst 14 dagers frist + lovtekst; inkasso selv
   overlates til bevillingshavere). Gebyr/rente bokføres som ordinært
   bilag (debet 1500 m/ kunde — nytt åpent krav på samme reskontro,
   KID uendret) i samme tx som skrittet; migration 0017
   `invoice_reminder` insert-only med **lagret rendret dokument**
   (gjenutstedbart for alltid). "Forfalt" alltid beregnet, buckets
   1-14/15-30/30+. `…/invoices/overdue` + `…/invoices/{iid}/reminders`
   (POST `?preview=true` = forhåndsvisning); portal: Forfalt-stat,
   forfalte-kort m/ purreskjema (foreslått neste steg, forhåndsvis →
   registrer), historikk m/ tekstnedlasting. Browser-verified
   (tests/seed_browser.rs seeds a demo w/ static JWKS for that).
26. ✅ Dimensjoner (docs/dimensjoner.md, closed #37): avdeling/prosjekt
   as first-class, hash-covered line data — **hash format v3** (marker
   + per-line avdeling/prosjekt codes; v1/v2 verify forever, golden
   tests pin all three digests). Migration 0018: `dimension` registry
   (insert + rename + open/close ONLY — the code is permanent because
   it is hashed; trigger + column grants enforce), nullable
   avdeling_id/prosjekt_id on entry (+ codes on invoice_line so
   kreditnota mirrors). Posting resolves and validates dims up front;
   avsluttet rejects new postings like a locked period. Resultat takes
   `avdeling=`/`prosjekt=` filters (balanse deliberately not);
   kontospesifikasjon carries the codes; SAF-T exports
   AnalysisTypeTable ("AVD"/"PRO") + per-line Analysis with amounts,
   XSD-validated. `GET/POST …/dimensions`, `PUT …/dimensions/{kind}/{code}`;
   dims accepted on innboks-bokfør and faktura lines. Portal: registry
   card (Bilag), pickers in bokfør + faktura forms, resultat filter.
27. ✅ Faktura-PDF (docs/faktura.md, first half of #32):
   `regnmed-core::pdf` — hand-rolled deterministic PDF writer (standard
   fonts, WinAnsi/CP1252, width-based right alignment, ~3 KB per
   document, no engine; xref structure test-verified) + `fakturapdf`
   layouts per bokføringsforskriften §5-1-1 (mva spesifisert per sats,
   "MVA"/"Foretaksregisteret", KID/kontonummer; kreditnota variant;
   pagination). **Stored as a voucher attachment in the issuing
   transaction** — serving is a hash-checked DB read, nothing renders
   on the request path. Purringer render stored text → PDF on demand
   (`?format=pdf`, Courier). Migration 0019 kontaktinfo (company
   address/bank_account/orgform, party address/email — editable, never
   hashed) + `GET/PUT …/settings` (PUT admin-only),
   `PUT …/parties/{pid}/contact`, `GET …/invoices/{iid}/pdf`. Portal:
   Firmaopplysninger card (Oversikt), Kontaktinfo (party page), PDF
   buttons (Faktura, purrehistorikk). PDF visually verified.
28. ✅ E-postutsendelse (docs/faktura.md, closed #32): ONE rail for all
   outbound mail — regnid's `OutboundMail` gained serde-defaulted
   `reply_to` + base64 `attachments` (wire format pinned by test in
   regnid; SMTP multipart + Brevo attachment support in its
   transports), and regnmed publishes to the same JetStream stream
   (`REGNID_MAIL`/`regnid.mail.send`, mirrored constants in
   `regnmed-api::mailq` — a documented wire contract, regnid is never
   vendored). Sending is explicit human action:
   `POST …/invoices/{iid}/send`, `POST …/reminders/{rid}/send`
   (recipient = party e-mail, overridable; reply-to = company e-mail);
   migration 0020 `utsendelse` insert-only log whose id doubles as
   Nats-Msg-Id (log row ≡ queue message, dedup for free) + company
   email column. AppState carries Option<jetstream::Context> — no
   NATS_URL → clear error, not pretence. NATS_URL added to
   regnmed-api's base deployment (NATS already in the cluster).
   Integration test spawns a real nats-server (skips without) and
   base64-decodes the stored PDF back off the stream.
29. ✅ Repeterende faktura (docs/faktura.md, closed #30): editable
   templates (party + lines + intervall + neste/slutt, migration
   0021), generation issues ORDINARY invoices via the refactored
   `create_invoice_in` — template lock + invoice + insert-only run row
   + neste_dato advance in ONE tx, partial unique index makes a period
   ungenerable twice; failures log + retry, behind templates catch
   up; `{måned}`/`{år}` periodetekst (pure helpers in core, month
   clamping documented). Daily CronJob `regnmed generate-invoices`
   (deploy/base, anchor pattern); `merk_utsendelse` only MARKS in the
   run log — sending stays human. `…/invoice-templates` CRUD +
   `/generate` + `/runs`; `from_invoice_id` = "gjenta denne". Portal:
   Repeterende card (generer nå, stopp/start), Gjenta on invoice rows.
30. ✅ Tilbud→ordre→faktura (docs/faktura.md, closed #31 — M3
   betalingsoppfølging track complete): salgsdokument outside the
   ledger (migration 0022) — tilbud freely editable until
   akseptert/avslått, ordre frozen; own gap-free series per kind
   (rejected tilbud = history, not a hole); one-way statuses; at most
   one ordre per tilbud (unique index); ordre→faktura runs
   create_invoice_in with status flip + invoice link in ONE tx (one
   ordre → one faktura); chain tilbud→ordre→invoice in listings.
   `fakturapdf` gained a Dokumenttype enum — TILBUD/ORDREBEKREFTELSE
   render on demand, no KID/betalingsinfo. `/quotes` + `/orders`
   endpoints; portal Tilbud og ordre card (statusknapper, → Ordre,
   → Faktura, PDF).
31. ✅ Timeføring (docs/timer.md, closed #38): time_entry with INTEGER
   minutes (1..=1440), prosjekt from the dimension registry (active
   required), fakturerbar + timesats_ore (migration 0023). Editable
   until (a) månedslås — insert-only timesheet_lock exactly like
   period_lock — or (b) fakturert (one-way invoice link); BOTH
   enforced by a DB trigger whose single exception is the pure
   billing-marker update (lock for lønn, then bill).
   Fakturagrunnlag: unbilled billable hours grouped per (prosjekt,
   sats) → milli-hour invoice lines carrying the prosjekt DIMENSION,
   issued via create_invoice_in with entries marked fakturert in the
   same tx. /companies/{id}/timesheet endpoints (own entries; admin
   corrects all; lock admin-only); portal Timer section (min uke,
   per-prosjekt, ufakturert → Lag faktura).
32. ✅ Produktregister + enkelt varelager (docs/produkter.md, closed
   #39): register editable EXCEPT nummer (permanent, trigger) and
   never deletable — document lines COPY the values at issue
   (`resolve_product_line`; one shared DocLineRequest for
   faktura/tilbud/maler, `TemplateLineDraft` unified into
   `InvoiceLineDraft` w/ product_id) so register edits never touch
   issued documents. Migration 0024: insert-only `inventory_movement`
   (kjop m/ kostpris per enhet; salg AUTO-inserted inside
   create_invoice_in — kreditnota returns stock; justering krever
   notat). Beholdning = SUM(antall_milli); verdi =
   gjennomsnittsmetoden as a pure fold in `regnmed-core::inventory`
   (milli-units × øre, half-away rounding; negativ beholdning synlig,
   aldri skjult). Varetelling i én tx: justeringer + verdibilag mot
   bokført lagersaldo (1460/4390 defaults). `/products` +
   `/inventory` endpoints; portal Produkter section + produkt-pickers
   på faktura/tilbud.
33. ✅ Anleggsregister og avskrivninger (docs/anlegg.md, closed #40):
   migration 0025 `asset` — INSERT + the one-way avhending transition
   only (trigger + column grants; bokført verdi ALDRI stored:
   kostpris − SUM(logged avskrivninger)). Lineære avskrivninger as
   ordinary vouchers via the repeterende-faktura pattern: one tx per
   asset-month (voucher dated month-end + run row), partial unique
   index forbids double depreciation, failures logged w/ detail;
   `regnmed depreciate` CLI + monthly CronJob (also fixed the missed
   prod DATABASE_URL patch on the generate-invoices CronJob).
   Skattemessig: saldogruppesatser a–j seeded in satsregisteret
   (sktl. §14-43, kadens-exempt); `saldo_rapport` computes per gruppe
   from scratch (grunnlag/avskrivning/utgående + midlertidige
   forskjeller vs bokført), fails loudly outside rate coverage;
   negativ saldo/§14-45/§14-47 deliberately manual (documented).
   Avhending: gevinst (3880) / tap (7880) + one-way close in one tx;
   aktiveringsgrense warning (never refusal) at registration. Core
   `regnmed-core::assets` (manedsbelop sums EXACTLY, saldo_ar).
   `/companies/{id}/assets…` endpoints; portal Anlegg section.
34. ✅ Utlegg og kjøregodtgjørelse (docs/utlegg.md, closed #42):
   migration 0026 `expense` — the innboks discipline on refusjonskrav:
   content immutable from submission (receipt bytea + SHA-256, trigger
   + column grants), one-way innsendt→godkjent/avvist→utbetalt
   (avvisning krever begrunnelse; transitions enforced by trigger).
   Godkjenning in ONE tx: kostnad + inngående mva (split_gross,
   dato-riktig sats) mot mellomregning (2910 default), **kvitteringen
   kopiert inn som vedlegg på bilaget** (oppbevaringsplikt).
   Kjøregodtgjørelse: km × statens sats PÅ KJØREDATOEN fra
   satsregisteret, satser LAGRET på kravet ved innsending (evidence);
   trekkfri/trekkpliktig split i `regnmed-core::expenses`; trekkpliktig
   del = tydelig varsel (a-melding #46 ikke bygget) — aldri skjult.
   Utbetaling: mellomregning→bank (1920) one-way; remittering (#33)
   overtar steget senere. Selvgodkjenning tillatt i v1 (#47
   attestering legger seg oppå). `/companies/{id}/expenses…`
   endpoints; portal Utlegg section.
35. ✅ Flervaluta (docs/valuta.md, closed #44): **hash format v4** —
   per-entry valutainformasjon (ISO code, valutabeløp i cent, kurs i
   mikro-NOK) as ONE `Option<Valuta>` field on EntryDraft, covered by
   the canonical serialization ("v4" marker; v1–v3 verify forever,
   golden tests pin all four digests). NOK is authoritative; posting
   sanity-checks cent × kurs within 1 kr (catches unit mistakes).
   Migration 0027: global dated `valutakurs` (append-only, kilde per
   row; lookup = newest notering ≤ dato), entry columns,
   reskontro_match.valuta_cent, invoice.valuta.
   `regnmed-gov::norgesbank`: SDMX-JSON client for Norges Banks åpne
   API (UNIT_MULT per-100 quotes handled; decimal-string parsing, no
   floats; vendored sample in docs/valuta/); `regnmed fetch-rates`
   CLI + portal fetch button (live-verified). Faktura i valuta:
   line amounts in cent, per-line NOK conversion at dagskurs
   (receivable = exact sum of parts), PDF motverdi note, kreditnota
   reverses at ORIGINAL kurs. `match_valuta`: agio (8060/8160) +
   party-carrying transfer entry posted in the SAME tx as the match
   rows — both NOK remainders reach exactly zero (proportional to
   each entry's own booked relation, no external kurs). Urealisert
   kursregulering: voucher + reversal (reverses-linked) in one tx,
   NOT idempotent (documented). SAF-T CurrencyCode/CurrencyAmount/
   ExchangeRate, XSD-validated. Valutakontoer i bank + sikring
   deliberately out (NOK bank first).
36. ✅ Mva-terminordninger (docs/mva.md, closed #51 — M2 tail):
   `Terminordning` in core (to-maneder/arlig/primaernaering) owns
   ordning-aware perioder + LEVERINGSFRISTER (sktfvf. §8-3 incl.
   særregelen 31. aug for 3. termin; årstermin 10. mars; primærnæring
   10. april). Migration 0028 `mva_terminordning`: dated per company,
   append-only, note = vedtaksreferanse — the ordning Skatteetaten
   GRANTED is recorded, never inferred. Spesifikasjon, mva-melding
   (skattleggingsperiodeAar for yearly — XSD's own distinction, both
   yearly ordninger render identically) and portal picker follow the
   ordning; periode numbers outside it refused everywhere (API + CLI).
   `GET/POST /companies/{id}/mva/terminordning` (POST admin).
37. ✅ Betalingsliste og remittering (docs/betaling.md, closed #33):
   `regnmed-core::pain001` — hand-rolled deterministic
   pain.001.001.03 (official XSD vendored in docs/pain001/,
   validated in tests/CI; KID as SCOR structured reference,
   EndToEndId = run-item id, integer-øre CtrlSum) + norsk
   kontonummer MOD11 (same cyclic weights as KID mod11;
   normalisering av punktum/mellomrom). Migration 0029:
   party.bank_account (validated before storage via
   update_party_contact); `payment_run`/`payment_run_item` — one-way
   utkast→godkjent→utbetalt (+utkast→annullert), trigger-enforced;
   items SNAPSHOT creditor data; create and approve are SEPARATE
   audited actions (four-eyes friendly, enforcement = #47); approval
   renders + stores the file w/ SHA-256 (download hash-checked);
   settle posts ONE utbetalingsbilag + reskontro match per item in
   one tx — bank import then matches that voucher via the ordinary
   engine. v1 = domestic NOK/BBAN; IBAN/BIC + filutveksling/PSD2
   later. `/companies/{id}/payments…` endpoints; portal
   Betalingsliste card under Bank + kontonummer on party page.
38. ✅ Nøkkeltall og likviditet (docs/rapporter.md, closed #36): one
   endpoint `GET …/reports/nokkeltall?year=` — pure SUM queries only:
   resultat hittil i år vs SAMME DATO i fjor (3xxx–8xxx,
   presentasjonsfortegn), månedskolonner, likviditetsbilde (19xx +
   kundereskontro − leverandørreskontro − beregnet mva-netto for
   inneværende periode = disponibelt), and the next two mva-frister
   from the company's Terminordning. Year steers hittil/månedene;
   likviditet + frister are always NOW. Portal: Nøkkeltall card on
   Oversikt with CSS-only month bars (no chart library — frugality).
   Prognoser/budsjettavvik deliberately left to #41.
39. ✅ Attestering (docs/attestering.md, closed #47): intern kontroll
   som flyt, OPT-IN — uten policy er alt som før. Migration 0030:
   `attestation_policy` append-only (nyeste rad gjelder; aktiv,
   beløpsgrense, utpekt attestant), `attestation` insert-only
   beslutningsspor (nyeste beslutning gjelder, avvisning krever notat
   — DB-sjekk), `payment_run.created_by_person` (identitet, ikke
   visningsnavn; 0029-vakten utvidet). Håndhevingen ligger INNE i
   transaksjonene, aldri i portalen: `bokfor_inbox_document` krever
   godkjent attestering når debetsummen ≥ grensen og nekter samme
   person å både attestere og bokføre; `approve_run` krever annen
   godkjenner enn oppretter (fire øyne på penger ut); `approve_expense`
   nekter selvgodkjenning (#42 v1-oppførselen bevart uten policy).
   `/companies/{id}/attestering/policy` (POST admin), `…/members`,
   `…/inbox/{doc}/attester`, `…/inbox/{doc}/attestering` (revisor
   leser sporet); innboks-listingen bærer attesteringsstatus. Portal:
   Til attestering-kort øverst i Bilag (kø + policyskjema) + kolonne i
   innboksen. Flertrinns kjeder/beløpsmatriser bevisst utenfor v1;
   `target_kind` gjør utvidelse til en migrasjon.
40. ✅ Budsjett og avviksrapport (docs/budsjett.md, closed #41): the
   only number in the system that is an OPINION, treated as such.
   Migration 0031: `budget` (per company/år, versjonert; utkast fritt
   redigerbart, fastsett = enveis frys av rad OG linjer via trigger;
   utkast kan forkastes, fastsatte aldri) + `budget_line` (konto ×
   måned, unik). En revisjon er en NY VERSJON — derfor kan
   avviksrapporten alltid navngi planen den måler mot (nyeste
   fastsatte som standard, ellers nyeste utkast, status alltid i
   svaret). Linjer lagres i PRESENTASJONSFORTEGN (inntekt positiv,
   kostnad positiv — budsjettet skrives slik det leses); faktiske tall
   konverteres med `regnskap::presentasjon_ore` (regelen ett sted) før
   sammenligning. Bare resultatkontoer (klasse 3–8);
   likviditetsbudsjett bevisst utenfor. `regnmed-core::budget`:
   ren avvik-fold (NS 4102-seksjoner, hittil t.o.m. valgt måned,
   konto som bare finnes på én side blir MED) + `juster_ore` for «fra
   fjoråret ±X %» (basispunkter, half-away, ingen flyttall).
   `/companies/{id}/budgets…` + `GET …/reports/avvik`; portal:
   Budsjett-fane under Rapporter m/ redigerbart konto×måned-rutenett.
41. ✅ Migrering: kontakter og åpne poster, filtier (docs/migration.md,
   closed #19): SAF-T flytter hovedboken, dette flytter resten. CSV
   fra ethvert norsk system, layout lest av OVERSKRIFTENE (ingen
   profil per leverandør) — bankcsv-mønsteret, med de delte
   primitivene løftet ut i `regnmed-core::csvutil` (bankcsv bruker nå
   samme kode; testene beviste at oppførselen står). Nytt:
   `regnmed-core::migration_csv` (kontakter + åpne poster;
   `find_column_ranked` = prioritert kolonnevalg, så **restbeløp
   vinner over fakturabeløp** — bruttoimport ville blåst opp
   reskontroen i stillhet). Retningen bestemmes av parts-typen (kunde
   debet / leverandør kredit), aldri av filens fortegn; kreditnota
   beholder sitt eget. `regnmed-db::migration`: kontakter idempotent
   (orgnr → numerisk nummer → navn; kundenr 10001 forblir
   partsnummer), åpne poster som ETT bilag med partslinjer mot
   motkonto (2050) i én tx — krever NULL saldo på reskontrokontoen og
   sier fra med tallet ellers (postene ERSTATTER samlelinjen), og
   setter reskontro-flagget tilbake som åpningsbalansen utsatte.
   `POST …/import/contacts` + `…/import/open-items?preview=true`
   (admin); portal: «Importer fra et annet system» i Reskontro med
   forhåndsvisning før bokføring. API-tieren per leverandør krever
   nøkler og er dokumentert som neste steg, ikke lovet.
42. ✅ EHF/PEPPOL — dokumenttieren (docs/ehf.md, closed #14): de to
   endene vi kan stå inne for uten aksesspunkt. UT:
   `regnmed-core::ehf` rendrer PEPPOL BIS Billing 3.0 (UBL 2.1)
   hand-rolled og deterministisk fra fakturaens LÅSTE rader —
   `GET …/invoices/{iid}/ehf`, ikke lagret som vedlegg (PDF-en ER
   salgsdokumentet; EHF-en er en transportkonvolutt av samme tall).
   ICD 0192 som deltakerid, mva-sats fra fakturadatoen (samme daterte
   oppslag som posteringen), ett TaxSubtotal per sats, linje uten
   mva-kode blir Z (ikke utelatt), kreditnota m/ 381 +
   BillingReference. Offisiell UBL 2.1 XSD vendored i docs/ehf/ og
   kjørt med xmllint i tester OG CI. INN: `regnmed-core::ehf_import`
   (tolerant, camt053-stil) leser mottatt EHF i innboksen til et
   BOKFØRINGSFORSLAG — `GET …/inbox/{doc}/ehf`, utledet av originalen
   hver gang, aldri lagret (bedre forslag gjelder også gamle
   dokumenter); leverandør matchet på orgnr, advarsler følger med i
   stedet for å stoppe. Portal: EHF-knapp på fakturalinjer + EHF-knapp
   på XML i innboksen som fyller bokføringsskjemaet.
   ÆRLIG BEGRENSNING dokumentert: XSD ≠ PEPPOL Schematron
   (forretningsreglene kjøres av aksesspunktet); E/AE-kategorier
   utledes ikke. Transporten (SMP-oppslag + AS4) er egen tier som
   krever leverandøravtale.
43. ✅ Bilagstolkning (docs/bilagstolkning.md, closed #34): forslag,
   aldri bokføring — det finnes INGEN automatisk bokføringsvei, heller
   ikke «over beløpsgrense X». `GET …/inbox/{doc}/forslag` svarer for
   ethvert dokument og sier `kilde`: ehf (eksakt) → pdf-tekst /
   tekst (heuristikk) → ingen (skann uten tekstlag foreslår
   INGENTING og sier fra). Nytt: `regnmed-core::pdftekst` (PDF-ens
   egne innholdsstrømmer, rå + Flate via ny dep flate2/rust_backend,
   Tj/TJ-strenger, WinAnsi; returnerer None på mojibake — testet med
   søppel-PDF) og `regnmed-core::voucher_hints` (heuristikk avgjort av
   KONTROLLSIFRENE vi allerede validerer: orgnr-MOD11, KID-MOD10/11,
   kontonummer-MOD11; «å betale» slår «sum»; en linje MED tall holder
   seg til sin egen linje — ellers leses totalen under «mva» som
   mva). Hvert felt bærer sin begrunnelse, vist i UI-et.
   Kontoforslaget = kontoen samme leverandør sist ble bokført på (ren
   spørring over egen historikk). Portal: Forslag-knapp på alle
   innboksdokumenter + tydelig «Forslag»-banner m/ kilde og
   begrunnelser over skjemaet. OCR = valgfri sidecar senere, samme
   endepunkt.
44. ✅ E-post-inn (docs/epost-inn.md, closed #35 — **M5-sporet tomt**):
   plattformen har ÉN mail-rail — utgående `regnid.mail.send`,
   innkommende `regnid.mail.received` (wire-kontrakt speilet i
   `regnmed-api::mailq_in`; MX-en bor i regnid, aldri vendored). Uten
   NATS_URL finnes ingen konsument og e-post-inn er av; portalen sier
   det. Migration 0032: `company_mail_inbox` (adressen er en
   KAPABILITET — `bilag-<navn>-<tilfeldig>`, lesbar men ikke gjettbar,
   roterbar, og en tilbakekalt adresse kan ikke gjenoppstå),
   `mail_sender_allow` (full adresse eller helt domene — ingen
   jokertegn), `inbox_mail` insert-only logg m/ brødtekst + rå melding,
   `inbox_mail_attachment` (dekodet én gang, SHA-256 — derfor kan
   karantene slippes gjennom uten at avsender sender på nytt),
   `inbox_document.inbox_mail_id` (0015-vakten utvidet: grants OG
   trigger). UKJENT AVSENDER → KARANTENE, aldri stille import (hvem som
   helst kunne fylt innboksen) og aldri stille forkasting (et bilag
   noen sendte forsvinner). Dedup på Message-Id; `uploaded_by` =
   avsenderadressen. `/companies/{id}/inbox/settings…` + `…/inbox/mail`
   + release/reject (admin); portal: E-post-inn-kort i Bilag.
   Integrasjonstesten kjører mot ekte nats-server.
45. ✅ Maskin-tilgang til API-et (docs/integrations.md + docs/api.md,
   closed #45): «tokenet beviser identitet, regnmed avgjør hva den får
   gjøre» — samme setning som for mennesker, og derfor INGEN ny
   autorisasjonsvei. En integrasjon er en `person` med
   kind='integrasjon' (migration 0033), så tilgangsoppslag,
   attribusjon og revisjonsspor er identiske for robot og menneske.
   Identiteten kommer som client_credentials fra IdP-en; regnmed
   utsteder aldri egne API-nøkler. **client_credentials finnes nå i
   regnid** (dens migrasjon 0007): grantet er av som standard per klient
   og gis uttrykkelig med `add-client --grant-type client_credentials
   --confidential`, slik at en vanlig konfidensiell webklient ikke
   stilltiende blir en maskinaktør. Verifisert på tvers 2026-07-27 —
   ekte regnid-token → regnmed `/me` svarer 200 med sub = client_id og
   companies: []. regnids 0007 er applyert i prod (verifisert
   2026-10-28), så client_credentials virker der nå.
   regnmed-siden virker med et hvilket som helst token fra issueren der
   sub = client_id. `integration_grant` er
   modellert som oppdrag (valid_to EKSKLUSIV → tilbakekalling virker
   straks); admin var bevisst ikke grantbart til en maskin — **OPPHEVET
   OG GJENNOMFØRT 2026-10-28 (#101, punkt 72)**: `integration_grant.access`
   bærer nå et ROLLENAVN, og taket er `Rett::kan_delegeres` håndhevet i
   tilgangsoppslaget. En
   klient-id som tilhører et menneske MED tilgang kan ikke kapres
   (tomt person-skall kan konverteres). created_by = integrasjonens
   navn, satt ved registrering — tokenet kan ikke døpe om roboten.
   Rate limit: token-bucket per prosess i AuthPerson-ekstraktoren (ett
   seam, ingen endepunkter kan glemme det), 429 m/ tydelig melding;
   per replika, dokumentert som bevisst avveining. Logg: endrende kall
   i sin helhet + dagsteller for alle kall.
   `/companies/{id}/integrations…`; portal: Integrasjoner-kort under
   Oppdrag. NYTT: docs/api.md er den offentlige endepunktreferansen
   (generert fra rutetabellen).
46. ✅ Mobil-PWA (docs/portal.md, closed #48): samme portal, ingen
   app-butikk. `/manifest.webmanifest` + `/sw.js` + genererte ikoner
   (scripts/build-icons.py — hand-rolled PNG m/ zlib, sjekkes inn som
   app.css) servert fra binæren. REGELEN i service workeren:
   **hovedboken caches ALDRI** — bare app-skallet, nett-først, og
   endrende forespørsler går aldri gjennom cachen (testet ved at sw.js
   ikke nevner /companies/). Kvitteringsfoto = `capture="environment"`
   rett til det uendrede innboks-endepunktet. Offline-kø BARE for
   opplastinger (IndexedDB): bildet hashes i telefonen, sendes med
   `?sha256=`, og serveren avviser (a) innhold den allerede har — så
   en kø-retry ikke gjør ett bilag til to — og (b) hash som ikke
   stemmer med bytene (skadet underveis). Køen dropper et bilde
   serveren avviste, beholder det når nettet svikter. Responsivt:
   menyen vannrett under sm, kortkropper ruller egne tabeller;
   temakontrakten urørt. Verifisert i 375×812-viewport (og på nytt
   etter Svelte-flippen 2026-07-29; sw.js lister nå adresser i stedet
   for filnavn, siden Vite hasher dem).
47. 📌 Avvikende regnskapsår (#52) — BEVISST IKKE BYGGET. Saken sier
   det selv: målgruppen er kalenderår, dette er et sporet
   omfangsvalg, og leveransen er at antakelsen skal være eksplisitt.
   Gjort: `regnmed-core::regnskapsar` navngir antakelsen
   (`regnskapsar(dato)` = kalenderår i dag, `regnskapsar_periode`) med
   enhetstest som fester den, og posteringens `fiscal_year`
   (bilagsnummerserien) + SAF-T-ens `year=` går gjennom sømmen — et
   spredt `.year()` er en antakelse ingen finner igjen.
   docs/regelverk.md har hjemmelen (rskl. §1-7) og et VERIFISERT
   kostnadskart m/ fil og linje for det som gjenstår (budsjett- og
   nokkeltall-SQL bruker `extract(year …)`, asset saldo_rapport,
   årvelgerne i portalen) + kravet om en datert regnskapsårsdefinisjon
   per selskap (mva_terminordning-mønsteret). MÅ IKKE følge etter:
   mva-terminer (mval. §15-1) og skattemessig saldo (sktl. §14-40 flg.)
   er kalender-/inntektsårsforankret uansett.
48. ✅ Aksjeeierbok og aksjonærregisteroppgaven (docs/aksjonaer.md,
   closed #43): to ting som ofte blandes, holdt fra hverandre.
   AKSJEEIERBOKEN er lovpålagt i seg selv (aksjeloven §4-5) og
   modellert som hovedboken: migration 0034 gir `shareholder`
   (identiteten PERMANENT — trigger + kolonnerettigheter; kontaktinfo
   redigerbar; ingen slettes), `share_event` (insert-only; `antall`
   alltid POSITIVT, retningen ligger i typen, så en rad kan ikke motsi
   seg selv; en overdragelse = to rader i én tx m/ motpart begge veier)
   og `dividend` (ETT vedtak, ikke ett beløp per eier — den enkeltes
   utbytte er beholdning på beslutningsdatoen × per aksje, så delene
   kan ikke avvike fra helheten; bokføres 2050→2800 i samme tx).
   Eierandelen LAGRES ALDRI. PERSONVERN som designvalg: §4-5 krever
   FØDSELSDATO, RF-1086 krever FØDSELSNUMMER — `Aksjonaer` (portal +
   API) bærer bare datoen, utledet av nye `regnmed-core::fnr` (MOD11 ×2,
   D-nummer dag+40, H-nummer mnd+40 og **syntetisk mnd+80** som er
   Skatteetatens Tenor-konvensjon og står i deres eget RF-1086-eksempel;
   århundret fra individnummeret). Nummeret leses ÉTT sted — når
   oppgaven bygges — og integrasjonstesten fester begge sider.
   OPPGAVEN: `regnmed-core::aksjonaeroppgave` rendrer hovedskjema
   (RF-1086) + ett underskjema per aksjonær (RF-1086-U) hand-rolled i
   Altinns Skjema-dialekt (gruppeid/orid, XSD-ens sekvens), validert mot
   Skatteetatens offisielle XSD-er (vendored docs/aksjonaer/) i
   enhetstester, integrasjonstest OG CI. HASTER: **fra juni 2026 er
   sluttbrukersystem eneste leveringsvei** — Altinn.no og papir er
   avviklet. ÆRLIG BEGRENSNING: transaksjonstypekodene er IKKE publisert
   (begge felt er ubundet Tekst35, rettledningen navngir uten koder,
   listen går til SBS-kanalen). Vi leverer bare `N` (stiftelse/
   nyemisjon, fra etatens eget eksempel) og NEKTER HØYLYTT for resten —
   en feil transaksjonstype flyter inn i aksjonærens RF-1088 og endrer
   inngangsverdi/skjermingsgrunnlag. Forhåndsvisningen dør ikke av det:
   den viser tallene + `leverbar:false` + hindringene. Innsending
   venter på scope `skatteetaten:innrapporteringaksjonaerregisteroppgave`
   OG Altinn systembruker (docs/gov.md). Portal: Aksjonærer-seksjon.
49. 🔨 Lønn, FØRSTE DEL (docs/lonn.md, #46 — resten står åpen):
   fastlønn, prosenttrekk fra skattekortet, arbeidsgiveravgift per sone
   og feriepengeavsetning, bokført som ETT bilag i én transaksjon
   (5000/2600/2930 + 5090/2940 + 5400/2770; netto til 2930, ikke bank —
   utbetaling er betalingslistens jobb). Migration 0035: `employee`
   (identitet permanent), `payroll_run`/`payroll_line` innsettings-bare,
   én kjøring per måned. Satsene er DATA i satsregisteret m/ kilde
   (aga I 14,1 → V 0 %, ferieloven §10 10,2/12,5 %); den ekstra
   aga-en over 750 000 finnes ikke fordi den ble fjernet i 2025.
   Utbetalte feriepenger trekker ned GJELDEN, de er ingen ny kostnad
   (egen test — ellers kostnadsføres de to ganger). Trekkreglene:
   feriepenger trekkfrie, halv skatt i desember — begge er tidfesting,
   ikke gaver, fordi skattekortprosenten er beregnet over 10,5 måneder.
   NEKTER HØYLYTT: tabelltrekk (trekktabellene er Skatteetatens
   datafiler, en tilnærming blir den ansattes restskatt) og sone Ia
   (fribeløpet på 850 000 er bagatellmessig støtte som også forbrukes
   utenfor regnmed — avvises FØR satsoppslaget, ellers ville
   feilmeldingen bedt om å legge inn satsen, som er selve feilen).
   Ansattlisten viser fødselsdato, ikke fødselsnummer.
   Siden bygget: portal-seksjon, lønnsslipp som PDF, timelønn fra
   låste timer, og **aga-avsetning på ikke-utbetalte feriepenger**
   (5405/2780) — modellert som et MÅL, ikke en strøm av tillegg: etter
   hver kjøring er påløpt aga satsen av det som faktisk skyldes, og
   kjøringen bokfører differansen, så utbetaling, satsendring og gjeld
   uten avsetning retter seg selv. Skyldig og allerede avsatt utledes
   per ansatt av de innsettings-bare lønnslinjene; negativ gjeld gir
   null avsetning, aldri negativ avgift; feriepengegjeld
   lønnshistorikken ikke forklarer (åpningsbalanse, import) gir en
   ADVARSEL med beløpet framfor en oppdiktet fordeling. Fant og fikset
   underveis: `lonnskostnad_ore` telte utbetalte feriepenger som
   kostnad og utelot avgiftene, og en måned med bare ferieavvikling
   kunne ikke kjøres i det hele tatt (nullinjer avvises av
   bilagsvalideringen — linjene utelates nå når de er null).
   **IKKE bygget, i prioritert rekkefølge: a-meldingen (selskapet må
   fortsatt levere den selv), skattekort-API, tabelltrekk.**
   **Siden bygget (2026-11): a-meldingen, skattekort-API-et (#199) og
   tabelltrekk** — en port av Skatteetatens egen trekkrutine
   (`regnmed-core::withholding_table`, flyttall MED VILJE for å treffe
   rutinen bit for bit), sjekket mot alle 1 063 799 radene i Skatteetatens
   publiserte 2026-fil; nytt år = nye konstanter + nytt utvalg i
   docs/lonn/ (regelverksrevisjonen). Kort over 12 måneder og frikort med
   beløpsgrense regnes også (migration 0080).
50. 📌 Skattemelding og næringsspesifikasjon (#11) — KARTLAGT, IKKE
   BYGGET (docs/skattemelding.md). To funn endrer saken. (a) Innsending
   går ikke på maskinporten-skinnen: Skatteetaten sier selv
   «Validering og innsending må fortsatt gjøres med ID-porten», og
   Maskinporten gir bare lesetilgang for inntektsår 2025 — altså er
   **#11 nedstrøms #26** (ID-porten-føderering), noe ROADMAP-en ikke
   fanget. (b) XSD-er, kodelister og eksempler ligger åpent i
   Skatteetaten/skattemeldingen (aktivt vedlikeholdt), og strukturen
   passer uvanlig godt — `resultatregnskap` og `balanseregnskap` er
   VALGFRIE elementer vi kan fylle helt ut fra
   `regnmed-core::regnskap` i dag, og grupperingskodelisten er den
   samme vi alt bruker i SAF-T. MEN: versjon-per-inntektsår er
   verifisert bare til og med 2024 (2021→v2, 2022→v3, 2024→v5 fra
   etatens egne eksempelfiler). v6/v7 finnes, regelen
   `versjon = år − 2019` treffer alle punktene, men det er en
   slutning og ikke en kilde — å skrive årgangsregisteret på den ville
   brutt #50. Ett spørsmål til brukerstøtte lukker det.
51. ✅ Tilgangssporet (docs/auth.md, closed #56 #59 #53 #54 #55 #60 #61
   #58): ÉN vakt i stedet for 22 kopier (`regnmed-api::tilgang::krev` —
   eneste sted `company_roles` slås opp; ingen tilgang = 404, aldri
   403); 72-rettighets vokabular som Rust-enum m/ norske slugger
   (`FAKTURA_SKRIV`, `LONN_KJOR`), `_EGNE`/`_ALLE`-par der `_ALLE`
   medfører `_EGNE`; roller = SETT av rettigheter, ikke stige —
   `ansatt` (selvbetjening: egne timer/utlegg/lønnsslipp, ikke
   hovedbok), `les` (IKKE lønn), `revisor` (les + lønn, følger
   revisjonsoppdrag), `bokforing`, `admin`; rettigheter UNIONERES over
   alle veier inn; ukjent rollenavn gir INGENTING (fail-closed).
   Medlemsadministrasjon (migration 0037): invitasjon til
   E-POSTADRESSE (person finnes ikke før første innlogging), løses inn
   i `/me`, svaret røper aldri om adressen er bruker; siste admin kan
   ikke fjerne seg selv (`for update` inne i tx); insert-only
   `company_member_change`. Egendefinerte roller (migration 0039):
   selskapet komponerer av vokabularet, innebygde navn reservert,
   tilgangsstyrende rettigheter (`MEDLEM_ADMIN` m.fl.) kan IKKE
   delegeres, roller deaktiveres — slettes aldri. Portal: Roller-kort
   m/ beskrivelser servert fra koden (`Rett::beskrivelse()`/`gruppe()`
   — ingen andre kopi). Matrisen i docs/auth.md er MASKINSJEKKET
   (`tests/grupper/matrise.rs` genererer og krever likhet). Lærdom, festet i
   docs: en autorisasjonstest som ikke er sett feile er ikke
   verifisert (axum kjører `Json`/`Query`-uttrekk FØR vakten — ugyldig
   kropp gir 422/400 og måler ingenting).
   ETTERSLEP (closed #62): `regnmed-db::roles` skrev flerstegs rett mot
   poolen — nå ÉN transaksjon per endring, med `for update` på rollen
   før rettighetslisten skrives om. Uten det kunne (a) en rolle bli til
   uten rettigheter og uten rad i `company_role_change`, og (b)
   tilgangsvakten lese MELLOM `delete` og `insert` og se en TOM liste,
   så den som har rollen mistet tilgangen et øyeblikk i en helt annen
   forespørsel. Unik-bruddet gjenkjennes nå på SQLSTATE 23505, ikke på
   constraint-navnet. Begge testene er sett feile uten rettingen.
   Dokumentert samtidig (docs/auth.md §7): en invitasjon til en
   egendefinert rolle som deaktiveres FØR innløsning gir medlemskap
   uten tilgang — valgt fail-closed, ikke oppdaget.
52. ✅ Ingen plattformadministrator (docs/auth.md §8, closed #57 —
   **REVIDERT 2026-08-03, se punkt 63**: en AVGRENSET plattformrolle
   finnes nå, bygget etter #57s egen kravliste; grensen «ingen
   leverandørvei inn i noen hovedbok» står urørt og er testfestet begge
   veier):
   avgjørelsen tatt UTTRYKKELIG — ingen tilgangsvei krysser
   selskapsgrenser, ingen leverandørbakvei; festet i test
   (`an_admin_crosses_no_company_boundary`: admin i A er fremmed i B,
   404 på alt, `/me` tier). Støttevei = kunden inviterer selv
   (minste rolle) eller gir oppdrag — synlig, logget, trekkbart samme
   dag. Selskapet uten admin: dokumentert NØDPROSEDYRE via databasen
   m/ skriftlig samtykke; migration 0040 gir sporet et eget navn
   (`kilde='nodprosedyre'`) og check-constraint som NEKTER innslaget
   uten samtykkereferanse i `notat` — loggen kan ikke lyve om akkurat
   det innslaget den finnes for å fange. Driftsoppgavene
   (anchor/generate-invoices/depreciate/…) går bevisst utenom vakten —
   maskinelle, ingen menneskeavgjørelser. Bygges en plattformrolle
   likevel en gang, står kravlisten i #57 (logget, varslet,
   tidsbegrenset).
53. ✅ Abonnement (docs/abonnement.md, closed #65): regnmeds egen kasse.
   PRINSIPP håndhevet i tilgangsvakten: sperret abonnement stopper
   ENDRINGER (`Rett::endrer()` — uttømmende match, ny rettighet må
   velge side), ALDRI lesing, eksport eller styring av selskapet
   (tilgang/oppdrag/integrasjoner åpne så noen kan rydde opp) —
   hovedboken tas aldri som gissel. Status BEREGNES aldri lagres
   (`regnmed-core::abonnement`): prove (30 d fra opprettelse) → aktiv
   (dekkende rad) → frist (14 d) → sperret; frist regnes fra seneste av
   prøvetid/oppsigelse. Migration 0041: `abonnement` daterte
   dekningsrader m/ note (tegn=insert, avslutt=update valid_to alene),
   `abonnement_pris` datert insert-only prisliste m/ kilde
   (satsregister-mønsteret; PRISVEDTAK 2026-07-28 i migration 0042:
   basis 49 kr/mnd selvbetjent, standard 99 kr/mnd m/ e-postsupport —
   alt inkludert i begge, brukere koster aldri, skillet er
   supportkanalen og ALDRI en funksjonssperre; konkurrentene verifisert
   199–425 + moduler), `abonnement_faktura_run` unik per
   (selskap,år,måned) i SAMME tx som fakturaen; eksisterende selskaper
   sådd med åpen dekning. Fakturering = DOGFOOD: egen motor i
   driftsselskapets hovedbok (KID, reskontro, purring), `regnmed
   abonnement`/`abonnement-faktura` CLI + prod-only CronJob
   (REGNMED_DRIFT_ORGNR). INGEN betalingsleverandør i v1 (faktura+KID);
   tier 2 = KORT via Stripe (bekreftet 2026-07-28 — firmakort er
   normen for SaaS), Vipps ev. tilleggs-skinne senere.
   `/me` bærer status; portalbanner i skallet varsler — serveren
   sperrer. Byråavtaler/moduler bevisst utsatt (dokumentert retning).
54. ✅ Kortskinnen (docs/abonnement.md §5, closed #74): kort er
   STANDARDVEIEN fra dag én — faktura krever at noen SER innbetalingen
   (bankfiler manuelle til bank-API finnes), webhook gjør ikke.
   Stripe, men ALDRI Stripe Billing: vår fakturamotor er autoritativ,
   PSP-en er bare en raskere vei til «betalt» på samme reskontropost —
   derfor utskiftbar (Nets Easy/Dintero er byttekandidater ved volum).
   `regnmed-gov::stripe` hand-rolled (kunde, Checkout setup-modus,
   off-session PaymentIntent m/ FAKTURA-ID SOM IDEMPOTENSNØKKEL,
   webhook-verifisering m/ egen HMAC-SHA256 testet mot RFC 4231 + begge
   retninger så testene kan signere). Migration 0043: `betalingskort`
   (referanser + brand/last4 — kortnummer finnes aldri hos oss),
   `kortbetaling` insert-only m/ UNIK payment_intent = webhook-replay
   er no-op. Webhooken bokfører 1570 Kortoppgjør mot 1500 m/ part +
   reskontro-match i ÉN tx m/ loggraden; feilede trekk logges (#75 tar
   oppfølgingen). Selvbetjent i portalen: Legg til kort (hosted
   checkout) + Start abonnement (kort-først, SELSKAP_ADMIN — virker
   også sperret). Config STRIPE_SECRET_KEY+STRIPE_WEBHOOK_SECRET
   (begge eller ingen) + REGNMED_DRIFT_ORGNR på API-et; uten = skinnen
   AV og portalen sier det. Live-verifisert 2026-07-31 (punkt 56).
55. ✅ Ekte Stripe-abonnement (docs/abonnement.md §5.1): abonnementet
   fornyes til noen sier opp. Stripe eier GJENTAKELSEN, purreklokka og
   kortet (derfor er PCI utenfor vårt omfang); alt annet blir hos oss —
   dekningsradene tilgangsvakten leser, `prove/aktiv/frist/sperret`
   (ren, beregnet, aldri lagret) og bokføringen. «ALDRI Stripe Billing»
   står fortsatt, men gjelder VÅR fakturamotor, ikke abonnementet vi
   selv selger: to produkter hadde blitt slått sammen under ett ord.
   Migration 0045: `interval` på `abonnement_pris` (unik blir
   plan+interval+valid_from), `abonnement_stripe` (unik delindeks
   `where canceled_at is null`), `abonnement_stripe_price` insert-only,
   `kortbetaling.stripe_invoice_id`. Prislisten er autoritativ:
   Stripe-Prisen opprettes FRA den og er uforanderlig, så en
   prisendring lager en NY Price mens løpende abonnementer beholder
   sin — grandfathering gratis, samme egenskap som daterte rader gir
   overalt ellers. `invoice.paid` utsteder fakturaen, bokfører
   betalingen og lukker reskontroposten i ÉN tx: fakturaen er betalt
   ved konstruksjon. Mislykket trekk SPERRER IKKE — Stripe prøver
   igjen, og å ta hovedboken som gissel over ett forsøk er feil vei.
   Oppsigelse gjelder ut perioden. Selskaper fra før blir på
   månedskjøringen, uttrykkelig ekskludert i `fakturer_maned`: den går
   den 1., Stripe på abonnementets egen dato, så kjøreloggen ville
   først oppdaget dobbeltfaktureringen etterpå.
56. ✅ **Produksjon i drift — v0.1.0 rullet ut 2026-07-31**
   (docs/deploy.md): sha-a815ad6 på regnmed.no + api.regnmed.no +
   id.regnmed.no. Flux følger semver-tagger (`>=0.1.0`) og HENTER;
   GitHub dytter aldri, siden repoet er offentlig og clusteret står bak
   NAT. Hjemmelab: k3s på fem noder (joda/mando/obiwan/luke/andor) med
   Longhorn, MetalLB og Traefik bak nginx-proxy-manager, som fortsatt
   eier 80/443 — cert-manager ligger staged i
   `deploy/prod/cert-issuer.yaml` til Swarm-stackene er migrert.
   Kortskinnen er BEVISST AV i prod. Driftsselskapet er BOGENTECH AS
   (935115086) på BÅDE API-et og abonnement-CronJobben; spriker de,
   utstedes fakturaene i én hovedbok mens betalingene bokføres i en
   annen, og ingenting går opp.
   LÆRDOMMEN: tre ekte feil ble funnet av EKTE Stripe-trafikk mot
   testmiljøet, og alle tre svarte «vellykket» til noe.
   (a) `invoice.subscription` er FJERNET i API 2026-05-27.dahlia
   (ligger nå under `parent.subscription_details`) — webhooken svarte
   200, Stripe førte leveransen som vellykket, og fakturaen ble aldri
   til. (b) En oppsigelse på tegningsdagen kunne ikke lukke
   dekningsraden (`valid_to > valid_from`), så selskapet beholdt
   tilgangen gratis for alltid — og det kunne ikke selvhele, siden
   `canceled_at` alt var satt og neste leveranse regnes som replay.
   (c) En checkout-sesjon uten kort for oss ga 400, som Stripe prøver
   på nytt i tre døgn før endepunktet deaktiveres.
   Ingen av dem kunne fanges av integrasjonstestene: payloadene var
   skrevet ut fra hva koden LESER, så de bekreftet kodens egen
   antakelse. Testene bærer nå payload fanget fra EKTE leveranser, og
   verifiseringen ser i hovedboken, ikke på svarkoden.
   Nesten-tabben: prod-overlayet pekte på et image 18 commits bak, med
   migrasjoner som stoppet FØR `abonnement_stripe` fantes — Flux ville
   rullet det ut uten å klage. Prod skal peke på taggen testmiljøet
   FAKTISK har kjørt.
   IKKE i git, og derfor lett å glemme: OIDC-klienten
   (`regnmed-portal`) registreres i regnids database med
   `add-client --audience regnmed`. Uten `--audience` fungerer
   innloggingen — og hvert API-kall svarer 401 uten spor noe sted.
   **Next:** migrering av Swarm-stackene til k3s (så Traefik tar
   80/443 og cert-manager erstatter NPM), Maskinporten (bestilling
   sendt 2026-08-06, **sak SSV-5760** — venter på tildeling,
   docs/gov.md),
   RF-1086 transaksjonstypekoder + innsending (#43-oppfølger),
   EHF-transport via aksesspunkt, API-tier per leverandør
   (#19-oppfølger), OCR-sidecar (#34-oppfølger).
   NOTE: run `cargo fmt --all` before every commit — CI gates on
   `cargo fmt --all --check` (learned 2026-07-25 after three red
   runs).
57. ✅ Registreringsflyt (docs/marketplace.md, closed #77): guidet
   førstegangsflyt med rutevalg-badges i portalen — «Egen virksomhet»
   (30 dager prøvetid), «Regnskapsfører eller revisor» (`POST /firms`
   fikk endelig UI; gratis for byrået — all fakturering er per selskap,
   byråer har ingen billingtabeller) og «Jeg er invitert» (forklarer at
   `/me` løser inn invitasjoner ved innlogging, viser adressen og
   tilbyr ny sjekk; `nye_tilganger` vises nå i portalen). Felles
   orgnr-oppslag; previewens autorisasjonsflagg RUTER SOM FORSLAG,
   aldri avgjørelse (et autorisert byrå kan lovlig også føre eget
   regnskap som selskap — hint begge veier). `create_firm` avviser nå
   slettet/konkurs enhet som `onboard_company` (manglet;
   integrasjonstesten fester det). Eksisterende brukere når flyten via
   sammenleggbart «Registrer nytt»-kort. seed_browser skriver også
   token for en HELT NY bruker (velkomstvisningen kan bare ses av en
   som eier ingenting). Browser-verifisert alle stier mot mockede
   registre. Oppfølgere filet: #78 byråmedlemmer, #79 guidet
   invitasjon av brukere til selskapet, #80 prosjekt↔kunde for
   timeføringen. MERK fra verifiseringen: `ensure_firm` er idempotent
   på orgnr — andreperson som registrerer samme byrå blir med-admin i
   det eksisterende (autorisasjonsgaten er bestått, men #78 bør eie
   avgjørelsen uttrykkelig).
58. ✅ Byråmedlemmer (docs/marketplace.md, closed #78): byrået kan
   endelig slippe inn sine egne folk. Migration 0046 speiler 0037
   (`firm_invitation` til E-POSTADRESSE, innsettings-bart
   `firm_member_change`; utsendelse-loggen utvidet — company_id kan
   være NULL bare når raden peker på en byråinvitasjon). Innløsning i
   `/me` ved siden av selskapsinvitasjonene; klientporteføljen står i
   SAMME svar (tilgangen løses live gjennom oppdragene — derfor er
   medlemskap porteføljetilgang, og alt her er admin-territorium).
   SIKKERHETSAVGJØRELSEN fra #77-verifiseringen tatt (bekreftet av
   bruker): først til mølla, så stenges porten — `create_verified_firm`
   NEKTER eksisterende orgnr (var idempotent: andremann ble stille
   med-admin), én transaksjon, 23505-løperen får samme svar. Roller:
   admin styrer (medlemmer + oppdragsavgjørelser — decide_request er nå
   admin-only, GRFS-begrunnelsen står i koden), ansatt ser men avgjør
   ikke; siste aktive admin kan verken degraderes eller deaktiveres
   (lås + sjekk i tx); medlemskap deaktiveres, slettes aldri.
   `/firms/{fid}/access…` + `…/invitations…`; /firms/mine bærer egen
   rolle. Portal: Medlemmer-kort i Byrå-visningen (admin), Foresporsler
   skjuler avgjørelsesknappene for ansatte («avgjøres av admin»).
   Testen fester 400-vs-404-proben på bogus id (vakt vs handler,
   docs/auth.md-lærdommen). Per-klient-tildeling bevisst utenfor —
   retningen står i docs/marketplace.md.
59. ✅ Guidet invitasjon av selskapets folk (docs/auth.md §10, closed
   #79): registreringen endte med et opprettet selskap og så ingenting
   — maskineriet fantes (#51/0037) men bodde under Oppdrag → Tilgang.
   Nytt: `Rolle::beskrivelse()` i tilgang.rs — klartekstforklaring per
   innebygd rolle, ÉN kopi rett ved buntene som gjør den sann, servert
   på `/roles` (test: ingen innebygd rolle uten forklaring); vises i
   Roller-kortet OG i nytt InviterKort på Oversikt. Kortet viser seg
   så lenge selskapet har nøyaktig ett direkte medlem: typiske
   profiler som snarveier (lønnsmottaker → ansatt, økonomiansvarlig →
   bokforing, medeier → admin), rollens forklaring der valget tas, og
   EKSTERN REGNSKAPSFØRER er med vilje ikke en invitasjon — kortet
   peker til oppdragskatalogen (tilgang følger avtalen, avsluttes
   samme dag). Åpne invitasjoner m/ sendt-status i samme kort; kortet
   forsvinner ved medlem nummer to. Bare visning — alle kall går til
   de samme MEDLEM_ADMIN-vaktede endepunktene.
60. ✅ Prosjekt knyttet til kunde (docs/dimensjoner.md, closed #80 —
   registreringssporet fra #77 komplett): dimension fikk `party_id`
   (migration 0047) — REDIGERBAR metadata på linje med navnet, aldri
   del av kjeden (hashen dekker koden); sammensatt FK (company_id,
   party_id) tvinger samme selskap, kunde-kind sjekkes i oppslaget
   (delvis unik indeks kan ikke være FK-mål), avdeling med kunde
   nektes (check + kode). ÉN kunde per prosjekt — et prosjekt for
   flere kunder er to prosjekter. Fakturagrunnlaget bærer prosjektets
   kunde som FORSLAG (aldri automatikk — fakturering tar fortsatt
   eksplisitt party_no); portal: kundevelger i dimensjonsregisteret
   (opprett + rader), Kunde-kolonne i ufakturerte og én
   forslagsknapp per kundekoblet prosjekt («Fakturer P1 → Kunden
   AS»). #71 (prosjektlønnsomhet) leser samme kobling per kunde.
61. ✅ Prosjektlønnsomhet (docs/rapporter.md, closed #71): «tjener vi
   penger på dette prosjektet?» som REN SAMMENSTILLING — ingen lagret
   tilstand, ingen ny SQL-vei. `regnskap::lonnsomhet` (ren fold,
   presentasjonsfortegn ett sted) over de dimensjonsfiltrerte
   SUM-spørringene (+ ny `prosjekt_saldo_lines`: hele oversikten i ÉN
   spørring, gruppert per prosjektkode — motpost uten dimensjon er
   ikke prosjektøkonomi og telles ikke); timesummeringene utvidet med
   fakturert-splitten (fakturerte_minutter/fakturert_ore); kunden fra
   #80-koblingen. `GET …/reports/prosjekt?year=&prosjekt=` — uten
   kode: én rad per registrert prosjekt (også avsluttede); med: NS
   4102-seksjonene for akkurat det; ukjent kode = høylytt 400, aldri
   tom rapport; året via regnskapsar-sømmen (#52). Portal: Prosjekt-
   fane under Rapporter (rad-klikk åpner seksjonene + «på bordet»),
   lenket fra dimensjonsregisteret. Testen håndregner oversikt og
   detalj fra faktura + kostnadsbilag + delvis fakturerte timer.
62. ✅ Automatisk abonnementsoppfølging (docs/abonnement.md §5.3,
   closed #75): livssyklusen rundt kortskinnen er menneskefri. Daglig
   CronJob `regnmed abonnement-oppfolging` (deploy/shared, prod/test-
   patcher m/ driftsorgnr + NATS_URL): (1) SEND — usendte
   abonnementsfakturaer e-postes m/ PDF til kundeselskapets adresse;
   utsendelses-id = Nats-Msg-Id, så omsending aldri dobbeltleverer; en
   kortbetalt faktura har ingenting utestående og sendes ikke. (2)
   PURR — kadensen som REN REGEL (`purring::neste_skritt`: påminnelse
   forfall+3, purring m/ standardkompensasjon +14, inkassovarsel m/
   rente +14, så STOPP — inkasso hører bevillingshavere til); hvert
   skritt gjennom samme create_reminder som menneskene, uten
   e-postadresse purres det ikke men ropes. (3) SPERR — dekningen
   avsluttes 30 dager etter forfall NÅR en purring fra en TIDLIGERE
   kjøring foreligger (øyeblikksbildet tas før dagens purringer);
   vanlig frist løper oppå → reell sperre ~dag 44; Stripe-abonnenter
   uendret (subscription.deleted). (4) GJENOPPRETT — alle fakturaer
   betalt → samme plan tegnes på nytt, ØYEBLIKKELIG fra kortwebhooken,
   ellers ved neste kjøring. Migration 0048: innsettings-bart
   `abonnement_oppfolging`-spor = maskinens minne — gjenoppretting
   BARE for dekninger maskinen selv avsluttet; en OPPSIGELSE
   gjenopprettes aldri (testfestet). NY CRATE `regnmed-mail`:
   publisisten flyttet ut av regnmed-api siden både API og CLI sender
   — én kopi av wire-kontrakten; api::mailq er re-eksport.
   Integrasjonstesten går hele trappen på flyttet klokke.
63. ✅ Plattformroller + Kunder/Brukere-seksjoner (docs/auth.md §8,
   revisjon av #57 ETTER DENS EGEN KRAVLISTE — brukerbeslutning
   2026-08-03): `systemadmin`/`support` når administrative STAMDATA på
   tvers (personer, medlemskap, kunderegistre m/ eierselskap navngitt)
   og ALDRI noen hovedbok — egen sub-router `/platform/*`
   (`regnmed-api::platform`), `tilgang::krev`/tenancy URØRT,
   `an_admin_crosses_no_company_boundary` uendret + ny test fester
   motsatt retning (plattformrolle = 404 på alt selskapsskopet).
   Migration 0049: `platform_member` (valid_to NOT NULL =
   TIDSBEGRENSET, eksklusiv; notat obligatorisk; insert + end-only),
   `platform_access_log` innsettings-bar; kilde 'plattform' i begge
   medlemsendringsloggene. #57-kravene håndhevet STRUKTURELT:
   vakt-middleware rundt hele sub-routeren logger FØR handleren
   (avviste kall er også synlige) og synkront (feilet logg = feilet
   kall); loggen er SYNLIG for den det gjaldt via
   `GET /companies/{id}/platform-access` + byråtvillingen. support:
   se selskaper/byråer/brukere + tildele NYE medlemskap; systemadmin:
   + kunderegistre, endre eksisterende medlemskap/roller,
   plattformmedlemsadmin. Bootstrap i CLI (`regnmed platform-grant`/
   `-list`/`-end`) — første systemadmin kan ikke komme via et API bare
   systemadminer får kalle. Kunde↔selskap-koblingen er FAST (part-id i
   hasjkjeden) — ingen flyttefunksjon finnes, med vilje. Integrasjoner
   avvises både ved tildeling og i vakten; `/me` bærer
   `plattform`-feltet. Portal: nye seksjoner Kunder (søk/sortering/
   CRUD på kunderegisteret) og Brukere (medlemmer/invitasjoner/roller
   samlet + Leverandørtilgang-kortet), Plattform-visning
   (`#/plattform`) for plattformbrukere.
64. ✅ Ansatt↔portalbruker-kobling (docs/lonn.md, oppfølger til 0036 som
   ga kolonnen uten noen vei inn): koblingen avgjør hvem som leser en
   lønnsslipp, så veiene er få og sporet innsettings-bart. Migration
   0050: `company_invitation.employee_id` + `employee_link_change`.
   HOVEDVEIEN er idiotsikker per konstruksjon: invitasjonen bærer den
   ansatte, og innløsningen i `/me` setter koblingen i SAMME tx som
   medlemskapet — den ansatte kobler seg selv ved å logge inn med egen
   adresse, admin velger aldri fra en liste (0036-lærdommen: aldri
   navnegjetting). Konfliktkobling knekker ALDRI innloggingen:
   medlemskapet består, den ansatte forblir SYNLIG ukoblet. Én åpen
   invitasjon per ansatt. UNNTAKSVEIEN `POST …/employees/{eid}/link`
   (LONN_SKRIV; invitasjon m/ employee_id krever MEDLEM_ADMIN +
   LONN_SKRIV): bare ukoblede (omkobling = koble fra først, to-stegs),
   bare mennesker, én ansatt per person (0036-indeksen). Historikk på
   `…/link/history`. Portal: Portalbruker-kolonne i Ansatte-kortet
   (koblet/invitert/ikke koblet, medlemsvelger begrenset til direkte
   aktive medlemmer), e-postfelt i ny ansatt-skjemaet.
65. ✅ Ukegrid for timeføring + Prosjekter-seksjon + timer-rettighetene
   håndhevet (docs/timer.md, docs/dimensjoner.md, brukerbeslutning
   2026-08-04): Timeregistrering er et REGNEARK — rader er prosjekter,
   kolonner dager, cellene lagrer seg selv på blur (7,5/7.5/7:30;
   Enter/piltaster flytter; rader arver forrige ukes prosjekter;
   «Kopier forrige uke»; detaljfelt for beskrivelse/sats per linje;
   låste dager disabled, fakturerte celler viser fakturaen; mobil =
   dagvisning). Migration 0051: beskrivelsen VALGFRI (tom tekst, aldri
   NULL) — regnearkfølelsen dør om hver celle krever tekst.
   RETTIGHETSFIKS (sett feile først): GET /timesheet ga ALLE personers
   timer til enhver med TIMER_LES_EGNE — nå egne med mindre
   TIMER_LES_ALLE (flyttet til bokforing-bunten + revisor; admin
   arver); require_write bruker TIMER_SKRIV_ALLE (ikke er_admin), bill
   krever TIMER_FAKTURER (var definert men aldri sjekket); `_ALLE`
   medfører `_EGNE` også for egendefinerte roller (Tilgang::har).
   UTVALGSFAKTURERING: unbilled-gruppene bærer per-person-splitt,
   `entry_ids` på invoice-kallet fakturerer akkurat utvalget — hver id
   må være fakturerbar og ufakturert (gammelt utvalg feiler HELT), og
   merkingen skjer i fakturatransaksjonen: utvalg og lås er ETT steg.
   /me bærer nå `rettigheter` per selskap (BARE visning — vakten
   avgjør); ny Prosjekter-seksjon i menyen (også for ansatte, lesbart)
   m/ kundekobling, navneendring (fantes i API-et, aldri i UI),
   avdelinger, timer/ufakturert per prosjekt; registeret ute av Bilag.
   Vite-proxyen ble konfigurerbar (REGNMED_API_PROXY). Browser-verifisert
   hele veien. IKKE bygget: per-prosjekt-tilgang (dokumentert i
   docs/timer.md), rettighetsstyrt meny utover Prosjekter.
66. ✅ Prosjektet eier faktureringsreglene + alt fakturerbart under
   Faktura (docs/timer.md, docs/faktura.md, brukerbeslutning
   2026-08-04): migration 0052 — `fakturerbar_default` på prosjektet
   (redigerbar metadata, 0047-mønsteret) og `prosjekt_sats` i
   satsregister-doktrinen: daterte, innsettings-bare rader per
   prosjekt, person_id for personens egen sats, null for standarden.
   En føring prises PÅ SIN DATO (eierens sats foran standarden), og
   uten ny rett `TIMER_SATS_SKRIV` (bokforing-bunten) gjelder
   registerets sats uansett hva klienten sender — overstyring krever
   retten, fakturerbare timer uten sats nekter HØYLYTT (en stille 0
   ville fløtet inn i en faktura), førte timer beholder satsen sin
   (bevis, reprises aldri). Vaktene er SETT FEILE (sabotert og
   gjenopprettet). `/dimensions` bærer fakturerbar_default + KALLERENS
   sats; `…/prosjekt/{code}/satser` (GET/POST, TIMER_SATS_SKRIV).
   FAKTURA: grunnlagskortet flyttet fra Timer til Faktura-seksjonen,
   og `POST /invoices` tar `timer_entry_ids` — ÉN faktura bærer
   varelinjer OG valgte timer (timelinjer per (prosjekt, sats),
   merket fakturert i SAMME transaksjon; krever TIMER_FAKTURER oppå
   FAKTURA_SKRIV, NOK only). Portal: Prosjekter fikk
   fakturerbar-avhuking + satseditor (historikk + ny datert sats,
   person fra /access når MEDLEM_ADMIN); ny prosjekt-skjemaet setter
   alt i ett trykk; gridet henter radstandard fra prosjektet og
   skjuler satsfeltet uten retten; NyFaktura har «Ta med ufakturerte
   timer». Browser-verifisert: prosjekt m/ sats → 6 t i grid uten
   sats sendt (7 200 kr fra registeret) → kombinert faktura 500 kr
   vare + timene = 9 625 kr brutto, grunnlaget tømt.
67. ✅ Menyikoner + Administrasjon-konsollen + plattformdashbord
   (docs/portal.md, docs/auth.md §8, brukerbeslutning 2026-08-06):
   håndrullede 24×24 outline-SVG-ikoner per seksjon i
   `ui/portal/src/lib/ikoner.js` — vendored som themes.css, INTET
   ikonbibliotek/CDN; markup lagres én gang, den valgbare IKONSTILEN
   (linje/kraftig/emoji/ingen) endrer bare gjengivelsen i
   `Ikon.svelte`. Tilordning seksjon→ikon er fast (gjenkjenning);
   stilen er brukerpreferanse etter temadoktrinen (localStorage
   `regnmed-ikonstil`, aldri IdP/token), valgt i konsollen. NY seksjon
   **Administrasjon** (`#/c/{id}/admin/{fane}`): dashbord m/
   statusfliser + faner som GJENBRUKER kortene — Firmaopplysninger og
   Abonnement (flyttet fra Oversikt), Brukere og roller, Oppdrag og
   integrasjoner, Periode, Utseende; menyen krympet (Brukere/Oppdrag/
   Periode ut av toppnivået, gamle adresser rutes til riktig fane via
   FLYTTET_TIL_ADMIN, aktiv-markering følger med). Ingen ny
   autorisasjonsvei — flis hvis endepunkt nektet sier «krever mer
   tilgang». Plattformkonsollen (#/plattform) fikk dashbord:
   `GET /platform/overview` (tellinger + abonnementsfordeling, begge
   roller) og `GET /platform/subscriptions` (status per selskap —
   systemadmin-territorium som kunderegistrene; regelen i core kjøres
   over mengdevis hentede fakta, lagres aldri); begge gjennom samme
   vakt/logg, guarden SETT FEILE (sabotert og gjenopprettet).
   Vite-proxyen manglet /platform og /directory — lagt til. Browser-
   verifisert: ikonstilbytte live, gamle bokmerker, dashbordene,
   Abonnementer-tabellen, mobil 375px. Rullet ut som v0.2.1.
68. ✅ Back-office i plattformkonsollen (docs/auth.md §8, docs/portal.md,
   brukerbeslutning 2026-08-06 — «systemadmin skal kunne administrere
   ALLE brukere og selskaper»): #/plattform er leverandørens
   arbeidsflate, selskapene styrer fortsatt seg selv i sin egen
   Administrasjon-seksjon. Nytt: drill-down per selskap
   (`GET /platform/companies/{id}` — firmaopplysninger, medlemmer,
   invitasjoner, dekningsrader på én side; support ser, systemadmin
   endrer), `PUT …/settings` (retter stamdata på kundens vegne),
   medlemsdeaktivering/gjenoppretting via SAMME `sett_aktiv` som
   selskapets admin (fikk kilde-parameter; **kilde='plattform'** i
   selskapets egen logg; siste-admin-vakten gjelder plattformen også),
   manuell dekning (`POST …/subscription` m/ obligatorisk referanse på
   raden + `/end` — «korteste sanne dekning er én dag»). IKONSTILEN ble
   PLATTFORMINNSTILLING per brukerbeslutning (låst globalt, ingen
   brukeroverstyring): migrasjon 0053 `platform_setting`
   (innsettings-bar, nyeste per nøkkel, set_by), `GET/PUT
   /platform/settings` (validert mot stilene portalen kan), servert
   alle via åpne /portal-config; Utseende-fanen FLYTTET fra
   selskapskonsollen til plattformkonsollens Innstillinger-fane.
   VIKTIG GRENSE bekreftet av testene: identitetsdata (navn/e-post)
   eies av regnid og speiles ved innlogging — regnmed redigerer aldri
   (ville blitt overskrevet), konsollen lenker til utstederen
   (BogenTech/regnid#1 filet). Hovedbok-grensen urørt. Guardene SETT
   FEILE; lærdom fra testen: dekning avsluttet samme dag den ble åpnet
   holder statusen aktiv til i morgen (eksklusiv valid_to) — asserter
   på raden, ikke statusen. Browser-verifisert hele veien.
   PROD-FEIL funnet og fikset samme dag («knappene i konsollen
   reagerer ikke, inkonsistent»): Plattform-fanene deler ÉN
   `rader`-tilstand med ulik fasong (objekt for oversikt/innstillinger,
   liste ellers), og malen re-rendres i det `fane` endres — FØR
   `$effect` rekker å nullstille. Feil fane leste feil fasong
   (`Object.entries(undefined)` etter et feilet kall som satte
   `rader = []`), og et ukastet unntak i en Svelte-mal FRYSER
   komponentens reaktivitet — deretter er alle klikk døde til reload.
   Fiks: `rader = null` synkront i klikkhandleren før fanebyttet +
   defensive `?? "–"`/`|| {}` i dashbord-malen. Regelen å huske: bytter
   et klikk både visning og datatilstand, må tilstanden nullstilles i
   HANDLEREN — effekter kjører etter render.
69. ✅ Brukermeny + steelzombie som mørk standard (docs/portal.md,
   brukerbeslutning 2026-08-06): UserMenu.svelte — avatar-dropdown
   (initialer) i alle innloggede navbarer m/ navn/e-post, Profil (→
   IdP-ens /account, identitet redigeres aldri i regnmed),
   kontekstens Innstillinger (skallet → Administrasjon),
   fargetemavelger (theme-controller-maskineriet flyttet inn;
   ThemeControls består bare på innloggingssiden), Logg ut og
   VERSJONSNUMMER: /portal-config fikk `versjon` fra
   option_env!(REGNMED_VERSION) — images.yml eksporterer taggen eller
   sha-<kort> før cargo build (cargo sporer env-avhengigheten), lokalt
   «dev». TEMA: `steelzombie` lagt i BEGGE themes.css (temakontrakten;
   regnid 589322c bygde app.css + allowlist) med `prefersdark: true` —
   brukerens blokk sa false, men bestillingen var «erstatt standard
   mørkt tema», og flokken lastes etter plugin-en så den VINNER
   prefers-dark-plassen fra innebygde `dark` (verifisert i bygget CSS:
   siste prefers-dark-regel bærer steelzombies base-100, og i
   nettleser: system+mørkt OS → oklch(21% 0.006 56.043)). CYCLE er
   system → light → steelzombie; innebygde dark kan velges ved navn.
   Browser-verifisert: dropdown-innhold, temabytte via menyen,
   steelzombie i selskaps- og plattformvisningen.
   OPPFØLGING samme dag: (a) portal-CI-jobben avviste to dist-er på
   rad, og den VIRKELIGE årsaken var at BYGGET SPISTE SITT EGET AVTRYKK:
   dist/ sjekkes inn og er ikke gitignorert, så Tailwind v4s
   kildedeteksjon skannet forrige byggs output for klassenavn — utdata
   avhang av forrige utdata og konvergerte bare ved flaks (bevist:
   rent bygg 133 KB, gjenbygg oppå dist 186 KB). Fiks: `@source not
   "../dist"` i app.css; bygget er nå deterministisk (bygg × 2 = samme
   hash), build-portal.sh kjører npm ci ubetinget uansett, og
   dist-budsjettet står på 512 KB (576-hevingen var basert på feil
   diagnose og ble rullet tilbake samme dag).
   (b) Boksflatene byttet fra shadow-sm til TEMASTYRTE
   kanter (card-border/border-base-200) så steelzombies flate, kantede
   formspråk (--border 1.5px, --depth 0) faktisk kommer gjennom —
   daisyui-generatorens utseende er fasiten; navbarer og flytende
   menyer beholder skygge. (c) SLIPPFLYT (docs/deploy.md,
   brukerbeslutning): prod pinner RELEASE-taggen (vX.Y.Z, ikke sha-)
   siden Flux applyer overlayet fra den taggede commiten og tag-bygget
   baker REGNMED_VERSION=vX.Y.Z — brukermenyen viser da releasen;
   pin-commiten rører bare deploy/, så sha==tag i kode. Hver release
   får GITHUB-RELEASE m/ notater om hva som slippes siden forrige
   (gh release create); v0.2.1–v0.2.4 etterfylt. Main-bygg
   identifiserer seg som `git describe` (v0.2.5-2-g…), så test-menyen
   er lesbar. (d) CI-PORTEN (brukerbeslutning etter diskusjon): test
   ruller fortsatt på HVER push til main (integrasjonsprøvebenken skal
   møte virkeligheten tidligst mulig; prerelease-portet test ble
   vurdert og avvist som friksjon uten QA-team), men rullesteget i
   images.yml VENTER nå på grønn `ci` på samme commit — to ganger
   2026-08-06 fikk test et bygg hvis CI var rød, fordi workflowene
   kjørte parallelt. Image-pushen er ikke portet (et image i
   registeret deployer ingenting); rc-tagger er fluktluken for
   risikofylte endringer.
70. ✅ Hovedbok: kontoplan + manuell bilagsføring (docs/hovedbok.md,
   brukerbeslutning 2026-08-06): den frie veien inn i hovedboken, med
   de samme vaktene. `GET/POST /companies/{id}/accounts` +
   `PUT …/accounts/{nr}`: selskapets kontoer m/ BEREGNET saldo (SUM,
   aldri lagret) + STANDARDKATALOGEN (Skatteetatens 254-kontoliste,
   alt vendored i core for SAF-T-veiviseren) — «catalog + picker»:
   katalogen sås ALDRI inn, en konto blir selskapets første gang den
   legges til/brukes; uten navn slås standardnavnet opp, egendefinerte
   nummer krever eget navn; nummer permanent, navn/aktiv redigerbart,
   deaktivert konto nekter nye posteringer. `POST …/vouchers`
   (BilagBokfor): manuelt bilag gjennom post_voucher — og AKTIV
   attesteringspolicy over grensen NEKTER manuell føring (peker til
   innboksen; sidedøren ville opphevet #47; guard SETT FEILE).
   Portal: ny Hovedbok-seksjon (KontoVelger-komponent m/ søk i egne +
   katalog, Nytt bilag m/ differanse-sperre, kontoplankort,
   drill-down per konto via kontospesifikasjonens `account=`-filter
   som fantes ubrukt siden #4). VERIFISERT MOT VIRKELIGHETEN:
   BogenTechs ekte Conta-SAF-T (2025) importert — saldobalansen
   stemte PÅ ØRET mot det godkjente årsregnskapet (RR-0002), kjeden
   verifisert fra genesis. Funn: Conta eksporterer én SAF-T per ÅR og
   importen krever tom hovedbok — flerårsimport filet som oppfølger.
71. ✅ Flerårig SAF-T-import (docs/migration.md, oppfølgeren fra punkt
   70): historikken kommer som ÉN FIL PER REGNSKAPSÅR (Conta), så
   importdøren står åpen så lenge hovedboken BARE inneholder
   IMP-bilag — første ordinære bilag stenger for godt. Oppfølgingsfilen
   må fortsette NØYAKTIG der historikken slapp, konto for konto:
   balansekontoer (klasse 1–2) åpner på bokført totalsaldo,
   resultatkontoer (3–9) på bokført saldo i FILENS EGET regnskapsår
   (regnskapsar-sømmen, #52) — null ved årsskifte, hittil-i-år når ett
   år kommer i flere filer. Avvik nekter med konto og øredifferanse
   navngitt; ingen ny åpningsbalanse bokføres (opening_reconciled i
   svaret). REGELEN KOM FRA DE EKTE FILENE: Conta nuller
   resultatkontoene i neste års åpning UTEN motpost (åpningen summerer
   IKKE til null — nullsumsregelen gjelder bare første fil), og regnmed
   bokfører aldri årsavslutning (udisponert resultat utledes i
   rapportene) — derfor passer bokført akkumulert saldo. Migration
   0054: innsettings-bar `saft_import_log` m/ innholds-SHA-256 (av
   kilde-XML-en, FØR mapping) — samme bytes kan aldri importeres to
   ganger; tetter reconcilieringens blindsone (en periode i nullnett
   ville reconciliert rent andre gang og DOBBELTPOSTERT), og
   unik-constrainten er andre lag (guard SETT FEILE: med sjekken
   deaktivert svarte constrainten). Bilagslisten bærer journalkode;
   portalkortet består som «Importer neste årsfil» så lenge hovedboken
   er IMP-only (manuell åpningsbalanse fortsatt bare tom hovedbok).
   VERIFISERT MOT VIRKELIGHETEN: BogenTechs ekte 2025+2026-filer
   importert sekvensielt — saldobalansen stemmer PÅ ØRET mot
   2026-filens closing, kjeden verifisert fra genesis (2026-filen
   viste seg å ha NULL transaksjoner, bare åpningsbalanser — håndtert:
   reconciliert, ingenting bokført). Ærlig begrensning dokumentert:
   en RE-EKSPORT av samme periode (andre bytes, samme nullnett) fanges
   ikke. Loggen er LESBAR: `GET …/import/saft/log` (BILAG_LES — hvor
   historikken kom fra er del av historikken), portalkortet lister
   filene, og revisjonsrapporten fikk kontroll 8 «Importert historikk»
   m/ FULLE hasher + nytt steg 4 i etterprøvingsprosedyren (hash
   kildefilene, sammenlign) — historikk importert FØR loggen fantes
   sies fra om, aldri skjult (informasjonskontroll, ikke AVVIK).
72. ✅ Ta med din egen agent (docs/agent.md, closed #101 #102 #103):
   kundens eget LLM som ansatt eller regnskapsfører. Vi hoster ingen
   modell og selger ingen tokens — kunden bringer agenten og nøklene,
   vi stiller skinnen.
   **#101 — en agent ER en bruker.** Migrasjon 0062 fjerner den
   to-verdis `integration_grant.access`; grantet bærer nå et ROLLENAVN,
   innebygd eller selskapets eget (#60), tildelt som til et medlem
   (`revisor` er ikke tildelbart, som for mennesker). Begrunnelsen for
   #45s gamle regel holdt, UTFALLET ikke: `import_saft` krever
   `MIGRERING_ADMIN`, så sperren var strengest der en ny kunde er mest
   hjelpeløs — og en SAF-T-import er alt-eller-ingenting inn i en tom
   hovedbok, hashlogget og tidsavgrenset, altså fullt attribuerbar.
   TAKET er flyttet fra tildelingen til OPPSLAGET: `Tilgang::har`
   returnerer false for `!rett.kan_delegeres()` når prinsipalen er en
   maskin (`via='integrasjon'` fra samme spørring — ingen ekstra
   kostnad), og `rettighet_slugs` filtrerer det samme så `/me` ikke
   lover knapper som vil feile. Ett sted, så regelen gjelder også
   roller som kommer til senere OG rader skrevet før den fantes.
   MEDLEM/OPPDRAG/INTEGRASJON/SELSKAP_ADMIN er uendret nektet, så
   matrisen i docs/auth.md står urørt — dette er et tak oppå
   vokabularet, ikke en ny rettighet. Migrasjon 0063 gir
   `attestation_policy.krev_for_maskin`: alt en integrasjon bokfører
   krever attestering av et MENNESKE uansett beløp (beløpsgrensen er
   den gale aksen for en maskin — det som gjør bilaget verdt et blikk
   er at ingen så det), og to agenter er ikke fire øyne. Begge vaktene
   SETT FEILE.
   **#102 — MCP-serveren er TRANSPORT, ikke autorisasjon.** Ny crate
   `regnmed-mcp`: JSON-RPC 2.0 over stdio, håndrullet (samme valg som
   PDF/pain001/EHF/SAF-T), NULL nye avhengigheter, og bevisst UTEN
   `regnmed-db` — en MCP-server med databasetilgang ville vært en ny vei
   inn i hovedboken. Agenten bærer kundens egen
   `client_credentials`-klient; serveren henter token og glemmer det.
   Verktøytabellen er KURATERT (~30), ikke generert fra rutetabellen
   som #102 foreslo: en verktøyliste ER en prompt, og to hundre verktøy
   er den sikreste måten å få en liten modell til å velge galt. Den
   ærlige kostnaden er drift, og vakten er
   `tests/grupper/agent.rs` — serverer den ekte ruteren på en ekte
   socket, peker en ekte MCP-klient mot den og kaller HVERT verktøy med
   et ekte maskintoken (fant én med én gang: `/settings/registrering`
   er POST-only). Filer går som STI, ikke base64 (serveren kjører der
   agenten kjører; en base64-PDF gjennom en modellkontekst er dyrt og
   formålsløst), og binære opplastinger bærer `?sha256=` så en retry
   etter tapt svar blir no-op i stedet for et andre bilag. En feilet
   VERKTØYKALL er `isError`-innhold med regnmeds egen prosa + statusen,
   ikke en JSON-RPC-kode: API-ets meldinger sier hva man skal gjøre, og
   koden kaster bort den eneste delen en agent kan bruke.
   **#103 — rollene og jobben.** Fire prompter over `prompts/get`
   (`regnskapsforer`, `bokforer`, `ansatt`, `migrering`) = felles
   grunnregler + rollen. Skrevet for en LITEN modell, og det avgjør
   formen: imperativt, NEVER-ene først og uten forbehold, fast
   arbeidsrekkefølge, verktøy navngitt presist, enheter gjentatt ved
   hvert bruk (øre og kroner er ett sifferskift fra hverandre), og
   «jeg vet ikke» har en KONKRET handling (`oppgave_svar` status
   `sporsmal`) — en modell uten et sted å legge usikkerhet dikter opp
   sikkerhet. Innholdet er de to doktrinene vi alt har bygget to
   ganger: bilagstolkning foreslår og bokfører aldri (#34), attestering
   betyr at et menneske godkjenner (#47). Standarden er derfor
   FORSLAGSRETT, ikke bokføringsrett. Migrasjon 0064 `agent_oppgave` +
   `agent_oppgave_hendelse`: bestillingen uforanderlig (en endret
   oppgave er en ny — ellers kan ingen se hva agenten BLE BEDT OM),
   sporet innsettings-bart, statusen BEREGNET; `utfort`/`avvist`
   endelige (trigger), `sporsmal` med vilje IKKE endelig fordi
   alternativet er at agenten gjetter. Å GI en oppgave krever
   `INTEGRASJON_ADMIN` som `kan_delegeres` nekter en maskin — en agent
   kan ikke skrive sine egne ordrer, og det er det som gjør sporet
   verdt å lese; å SVARE krever å VÆRE agenten oppgaven er stilt til.
   Portal: rollevelger på Integrasjoner-kortet,
   «Oppgaver til en agent»-kort, maskin-avhuking i attesteringspolicyen.
   IKKE bygget: lagret agentbegrunnelse som egen forslagsflate i
   innboksen, hevet ratebegrensning for bulk, paginering, ferdigbygde
   `regnmed-mcp`-binærer i releasene.
4. Portal UI, then marketplace features (BRREG onboarding, Finanstilsynet
   autorisasjon checks, accountant directory). Payroll (a-melding)
   deliberately deferred for years.
   **UI stack decision (2026-07-22): Tailwind v4 + daisyUI 5 across both
   sites.** **REVIDERT 2026-07-28 (#76): portalen migreres til Svelte 5
   (runes), Vite-bygget ren SPA — ingen SvelteKit-server/SSR. Alt annet
   består: Tailwind/daisyUI + temakontrakten, kompilert dist/ embeddes i
   binæren (app.css-presedensen: dist sjekkes inn, Rust-bygget trenger
   aldri node), én origin, PWA. Inkrementelt: ny app på /ny til
   seksjonsparitet, så flippes / — planen sto i #76. **FERDIG
   2026-07-29: Svelte-appen ER portalen.** ui/portal/ (Vite + Svelte 5
   runes + Tailwind/daisyUI), alle seksjonene + byråvisningen portert,
   dist sjekkes inn (scripts/build-portal.sh) og embeddes med
   include_dir — cargo trenger aldri node. Den rammeverksfrie portalen
   er slettet (app.js/theme.js/app.css/build-css.sh/input.css);
   themes.css flyttet til ui/portal/ fordi daisyUI slås opp mot
   nærmeste node_modules. /assets/* er immutable, ukjent asset gir 404
   (ikke appen), /ny redirecter til /. sw.js uttrykker skall-regelen
   som ADRESSER (/assets/* + PWA-filene) siden filnavnene er hashet —
   hovedboken caches fortsatt aldri. Vakter: dist-budsjett i
   frugality.sh + CI-jobb «portal» som feiler hvis innsjekket dist
   avviker fra kilden.** Themes are daisyUI themes (user-selectable, third-party
   authorable as single CSS blocks); the theme contract and canonical
   theme definitions live in `../regnid/ui/themes.css` — the portal UI
   must reuse the same theme names/blocks so a user's theme feels
   identical on both sites, but store its own per-user preference (never
   sync UI preferences through the IdP or tokens).
