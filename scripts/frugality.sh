#!/usr/bin/env bash
# Frugality gate (ROADMAP M6, issue #28): "a service that grows fat
# fails the build." Competing on the least resources is a product
# principle, so it is enforced like any other invariant — in CI.
#
# Measures, against hard budgets:
#   1. Release binary sizes (regnmed-api, regnmed CLI, regnmed-agent).
#   2. The portal's first load: the gzipped files index.html names.
#   3. regnmed-api peak RSS: the server runs against a real Postgres,
#      serves a few hundred requests, and its high-water mark
#      (Linux: VmHWM; macOS: polled ps rss) must stay under the same
#      64 MB limit the k8s deployment enforces (deploy/local).
#
# Requires DATABASE_URL. Run locally: scripts/dev-db.sh, then
#   DATABASE_URL=... scripts/frugality.sh
set -euo pipefail
cd "$(dirname "$0")/.."

# Budgets were set ~1.3-1.5x above measured reality: tight enough to catch creep,
# loose enough for normal feature growth. RSS matches the container limit.
#
# Measured in CI 2026-07-29, after the release profile got thin LTO +
# codegen-units=1 (Cargo.toml): api 15 MB, cli 8 MB, dist 322 KB,
# RSS 10 MB. The binaries were 22/11 MB earlier that day on the default
# profile — the budgets were lowered to lock that reduction in, because
# a budget nobody tightens turns a one-time win into headroom for creep.
# (Fat LTO reached 13/7 MB but cost the frugality job ~1.5 minutes per
# run; see the trade-off in Cargo.toml.)
# Raised 20 -> 24 on 2026-11-16, deliberately: the binary crossed 20 MB
# (21 rounded up) on #243 after creeping from 15 MB in July through
# features, not through embedded data (about 1.4 MB, portal included).
# 24 is ~1.2x today's size. Stripping symbols would take ~3.4 MB off and
# was measured and declined the same day: Cargo.toml keeps function names
# for backtraces, and 24 MB is not worth reversing that.
# Raised 24 -> 28 on 2026-11-29, deliberately: main sat at 24 MB and four
# feature PRs at once (#368-#371: inntektsmelding, sammenstilling, client
# systembruker, årsregnskap) each measured 25 MB. Growth is features again;
# peak RSS, the resource that costs money, is still ~10 MB of 64. Splitting
# the API into services was considered and declined: each would carry its
# own tokio/axum/sqlx/rustls base, so total size and RAM would go up.
# 28 is ~1.1x today's size, so a dependency jump still fails.
# Raised 28 -> 31 on 2026-12-15, deliberately: main sat at exactly 28 MB
# and #93 (logo + document settings: a PNG/JPEG reader, image XObjects
# in the PDF writer, three handlers) measured 29 MB. No new dependency;
# peak RSS 17 MB of 64. 31 is ~1.1x again.
API_BIN_BUDGET_MB=31
# The CLI is also the job worker, so every job kind adds to it. Raised
# 12 -> 14 on 2026-11-30, deliberately: main sat at exactly 12 MB and the
# årsregnskap filing worker (#12) measured 13 MB. Growth is the worker's
# own code again, not a dependency. 14 is ~1.1x, so a jump still fails.
# Raised 14 -> 16 on 2026-12-14, deliberately: closing the rsa and
# jsonwebtoken alerts (#469) took it from 13 to 15 MB. On the same build,
# RustCrypto under jsonwebtoken adds 0.9 MB and sqlx 0.9 adds 0.3. Our own
# glue to ring would save the 0.9, but it is code we would own in the
# sign-in path.
CLI_BIN_BUDGET_MB=16
# The hosted agent worker (docs/agent.md §8.3). It runs in the cluster as
# its own CronJob, so it gets a budget like the other two — measured
# 5,4 MB on 2026-10-29, and the gap is for the provider client, not for
# drift. It links regnmed-db and reqwest and little else; if it starts
# approaching the API's size, something has been pulled in that belongs
# behind the API rather than beside it.
# Raised 8 -> 10 on 2026-11-16: it measured exactly 8 MB, so with
# frugality now a required check the next dependency would have blocked
# every PR. Still ~2.5x below the API.
AGENT_BIN_BUDGET_MB=10
# The text-recognition sidecar (docs/bilagstolkning.md): the OCR engine
# and an image decoder, no database. Measured 7,4 MB on 2026-11-13. Its
# 12 MB of model weights are data loaded at start, not linked in -- a
# binary near this budget has started embedding them.
OCR_BIN_BUDGET_MB=10
API_RSS_BUDGET_MB=64 # keep equal to the container limit in deploy/local/regnmed-api.yaml
# The compiled Svelte portal (#76): what a browser must download, gzipped,
# before the first page can draw -- every /assets/ file index.html names
# (the entry JS and the CSS, plus any modulepreload Vite adds). Taken from
# index.html rather than a glob so a renamed entry cannot slip past.
#
# Changed 2026-11-12 from the TOTAL uncompressed dist (568 KB budget, last
# raised 544 -> 552 -> 568 in two weeks; main had reached 582 KB). The
# total summed every lazy section chunk, so it grew with every feature and
# measured nothing a user waits for; the embedded size is already inside
# the regnmed-api binary budget. Measured 2026-11-12: 62 KB gz (entry JS
# + CSS), of which the CSS alone is 24 KB. The 24 lazy chunks (~109 KB gz) are deliberately
# NOT budgeted -- a section loads when it is opened, not before.
#
# The CSS keeps its own line because it answers the old question first:
# CSS growth without a theme change is a dependency nobody meant to add
# (all daisyUI themes are already enabled, `themes: all` in app.css).
PORTAL_FIRST_LOAD_BUDGET_KB=80
PORTAL_CSS_BUDGET_KB=32

: "${DATABASE_URL:?DATABASE_URL must point at a Postgres (scripts/dev-db.sh)}"

echo "==> building release binaries"
cargo build --release -p regnmed-api -p regnmed-cli -p regnmed-agent -p regnmed-ocr

fail=0
report() { # name value budget unit
  if [ "$2" -le "$3" ]; then
    echo "OK    $1: $2 $4 (budget $3 $4)"
  else
    echo "FAIL  $1: $2 $4 exceeds the budget of $3 $4"
    fail=1
  fi
}

size_mb() { # path -> MB rounded up
  local bytes
  bytes=$(stat -f%z "$1" 2>/dev/null || stat -c%s "$1")
  echo $(((bytes + 1024 * 1024 - 1) / 1024 / 1024))
}

report "regnmed-api binary" "$(size_mb target/release/regnmed-api)" "$API_BIN_BUDGET_MB" MB
report "regnmed cli binary" "$(size_mb target/release/regnmed)" "$CLI_BIN_BUDGET_MB" MB
report "regnmed-agent binary" "$(size_mb target/release/regnmed-agent)" "$AGENT_BIN_BUDGET_MB" MB
report "regnmed-ocr binary" "$(size_mb target/release/regnmed-ocr)" "$OCR_BIN_BUDGET_MB" MB

DIST=ui/portal/dist
first_load=$(grep -oE '(src|href)="/assets/[^"]+"' "$DIST/index.html" | sed -E 's|.*"/||; s|"$||' || true)
[ -n "$first_load" ] || { echo "FAIL  $DIST/index.html names no /assets/ files"; exit 1; }
gz_total=0
gz_css=0
for f in $first_load; do
  [ -f "$DIST/$f" ] || { echo "FAIL  $DIST/index.html names $f, which is not in the dist"; exit 1; }
  b=$(gzip -9c "$DIST/$f" | wc -c)
  gz_total=$((gz_total + b))
  case $f in *.css) gz_css=$((gz_css + b)) ;; esac
done
report "portal first load, gzip -9 ($(echo $first_load))" $(((gz_total + 1023) / 1024)) "$PORTAL_FIRST_LOAD_BUDGET_KB" KB
report "portal CSS, gzip -9" $(((gz_css + 1023) / 1024)) "$PORTAL_CSS_BUDGET_KB" KB

echo "==> measuring regnmed-api peak RSS under load"
./target/release/regnmed migrate >/dev/null

JWKS_FILE=$(mktemp)
echo '{"keys":[]}' >"$JWKS_FILE"
PORT=8791
BIND_ADDR=127.0.0.1:$PORT \
  OIDC_ISSUER=https://frugality.invalid \
  OIDC_JWKS_FILE="$JWKS_FILE" \
  ./target/release/regnmed-api &
API_PID=$!
disown
trap 'kill $API_PID 2>/dev/null || true; rm -f "$JWKS_FILE"' EXIT

for _ in $(seq 1 50); do
  curl -sf "http://127.0.0.1:$PORT/health" >/dev/null && break
  sleep 0.2
done

# Exercise the hot unauthenticated paths: static portal, config, the
# public anchor feed, and rejected bearer tokens (the auth path).
MAX_RSS_KB=0
poll_rss() {
  local rss
  if [ -r "/proc/$API_PID/status" ]; then
    rss=$(awk '/VmHWM/ {print $2}' "/proc/$API_PID/status")
  else
    rss=$(ps -o rss= -p "$API_PID" | tr -d ' ')
  fi
  [ -n "$rss" ] && [ "$rss" -gt "$MAX_RSS_KB" ] && MAX_RSS_KB=$rss
  return 0
}
for i in $(seq 1 100); do
  curl -sf "http://127.0.0.1:$PORT/health" >/dev/null
  curl -sf "http://127.0.0.1:$PORT/" >/dev/null
  curl -sf "http://127.0.0.1:$PORT/sw.js" >/dev/null
  curl -sf "http://127.0.0.1:$PORT/portal-config" >/dev/null
  curl -sf "http://127.0.0.1:$PORT/anchors" >/dev/null
  curl -s -o /dev/null -H "authorization: Bearer bogus.$i" "http://127.0.0.1:$PORT/me"
  [ $((i % 10)) -eq 0 ] && poll_rss
done
poll_rss

RSS_MB=$(((MAX_RSS_KB + 1023) / 1024))
report "regnmed-api peak RSS" "$RSS_MB" "$API_RSS_BUDGET_MB" MB

if [ "$fail" -ne 0 ]; then
  echo
  echo "The frugality budget is part of the product (ROADMAP.md). Either"
  echo "make the service leaner, or raise the budget consciously in this"
  echo "script AND deploy/local — in its own reviewed commit."
  exit 1
fi
echo "==> frugality budget holds"
