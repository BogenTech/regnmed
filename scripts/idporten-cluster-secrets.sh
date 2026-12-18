#!/usr/bin/env bash
# Creates idporten-filing (API) and vat-filing-worker (worker) in prod,
# docs/produksjon.md §3. Run from the dev Mac. The client secret is read from
# the terminal and the sealing key is generated here; neither is printed or
# written to disk (printf into a pipe: bash 3.2 spools a heredoc to a temp
# file). To rotate, delete both secrets, run this, and restart regnmed-api
# and regnmed-worker. A new sealing key makes stored tokens unreadable, so
# a person signs in again.
set -euo pipefail
export KUBECONFIG=~/.kube/glugg.yaml
ns=regnmed

for s in idporten-filing vat-filing-worker; do
  if kubectl -n "$ns" get secret "$s" >/dev/null 2>&1; then
    echo "$s already exists in $ns — delete it first to replace it" >&2; exit 1
  fi
done

read -rsp "ID-porten client secret (client 50b257c6…): " client_secret; echo
[ -n "$client_secret" ] || { echo "empty secret" >&2; exit 1; }
sealing_key=$(openssl rand -hex 32)

skattemelding=https://skd.apps.altinn.no/skd/formueinntekt-skattemelding-v2
aarsregnskap=https://brg.apps.altinn.no/brg/aarsregnskap-vanlig-202406

printf '%s\n' \
  "IDPORTEN_CLIENT_ID=50b257c6-bed3-413b-96ef-27f00ef0ac0f" \
  "IDPORTEN_CLIENT_SECRET=$client_secret" \
  "IDPORTEN_REDIRECT_URI=https://regnmed.no/mva-godkjenning" \
  "IDPORTEN_SEALING_KEY=$sealing_key" \
  "SKATTEMELDING_APP_URL=$skattemelding" \
  "AARSREGNSKAP_APP_URL=$aarsregnskap" \
  "AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING=10" \
  | kubectl -n "$ns" create secret generic idporten-filing --from-env-file=/dev/stdin >/dev/null

printf '%s\n' \
  "IDPORTEN_SEALING_KEY=$sealing_key" \
  "MVA_INSTANCES_URL=https://skd.apps.altinn.no/skd/mva-melding-innsending-v1/instances" \
  "SKATTEMELDING_APP_URL=$skattemelding" \
  "AARSREGNSKAP_APP_URL=$aarsregnskap" \
  "AARSREGNSKAP_NOTE_MASKINELL_BEHANDLING=10" \
  | kubectl -n "$ns" create secret generic vat-filing-worker --from-env-file=/dev/stdin >/dev/null \
  || { kubectl -n "$ns" delete secret idporten-filing >/dev/null
       echo "vat-filing-worker failed; removed idporten-filing so a rerun starts clean" >&2; exit 1; }
unset client_secret sealing_key
echo "Created idporten-filing and vat-filing-worker in $ns."
