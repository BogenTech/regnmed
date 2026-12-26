# regnmed — project context

Accounting system (regnskapssystem) for the Norwegian market, written in Rust.
AGPL-3.0, with an optional commercial license by agreement (see LICENSE,
COMMERCIAL-LICENSE.md).

**The license is decided (reaffirmed 2026-08-11) — do not silently revisit.**
Customers of regnmed.no need no license from us; the AGPL covers self-hosting.

## What it is

A portal where **regnskapsførere**, **revisorer** and businesses work on the
same live ledger. Primary users are small and medium businesses. The ledger is
tamper-evident, and a revisor can verify it independently.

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

**The conversion is mostly done.** New code follows the policy. What is
left is a long tail, plus names that stay on purpose:

- The members of `TransactionType` are Skatteetaten's own terms, paired with
  their code list. They are never translated.
- Right slugs (`BILAG_LES`), JSON keys, stored status values and MCP tool
  property names are the wire. They stay Norwegian, pinned with
  `#[serde(rename = "...")]`.

What earlier renames broke, and what now guards it:

- **A clap enum variant is a CLI command name, and a field is a flag.**
  CronJobs in `deploy/` call them. The test `the_ops_interface_has_not_moved`
  pins every command and flag. If it fails, pin the old name or change
  `deploy/` and `docs/` in the same commit.
- **String literals must come out byte-identical.** An early rename (#134)
  rewrote Norwegian words inside shipped prompts. A test in
  `regnmed-mcp::role` scans the prompts for stray English words.
- **`{selskap}` and similar in `regnmed-mcp`'s tool table are not Rust
  captures.** They are filled at runtime from the tool schema's own Norwegian
  property names.
- `#[serde(default = "name")]` names a function inside a literal, and
  `#[path = "..."]` names a file. A rename has to follow both by hand.

Tools: `scripts/pin-wire.py` (run before a rename),
`scripts/rename-identifiers.py` (does it, and reports shadowing),
`scripts/wire-names.py` (proves the JSON did not move),
`scripts/stale-docs.py` (finds names in `docs/` that no longer exist) and
`scripts/norwegian-left.py` (counts what is left).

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
product principle, see docs/frugality.md): Postgres 18, NATS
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

## Lessons other files point to

The numbers are fixed: code comments and `docs/` refer to them.

### Point 56: a test payload written from the code proves nothing

Real Stripe traffic in test found three bugs that every test had passed:

- `invoice.subscription` had moved in a new API version. The webhook answered
  200 and no invoice was made.
- A cancellation on the day of signing could not close the coverage row
  (`valid_to > valid_from`), so the company kept access for free.
- A checkout session without a card for us answered 400, which Stripe retries
  for three days before it disables the endpoint.

The integration tests could not catch them, because their payloads were
written from what the code reads. **Test payloads are captured from real
deliveries, and the check looks in the ledger, not at the status code.**

Two related traps from the first production release:

- Production must point at a tag the test environment has actually run. The
  overlay once pointed at an image 18 commits behind, with migrations missing.
- An OIDC client registered in regnid without `--audience regnmed` can sign
  in, but every API call answers 401 with no trace anywhere.

### Point 68: an uncaught error in a Svelte template kills the component

If a template throws, the component's reactivity freezes and every click is
dead until reload. When a click changes both the view and the data behind it,
reset the data in the click handler. An effect runs after the render, which is
too late.

## What does not belong in this repository

This repository is public. Strategy, roadmap, competitors, pricing reasoning,
supplier negotiations, case numbers and correspondence with agencies go in the
private repository `BogenTech/regnmed-internal`. Never name a competitor here:
not in code, docs, the website, commits, branches, issues or PRs. Naming a
system the import can read from is fine.
