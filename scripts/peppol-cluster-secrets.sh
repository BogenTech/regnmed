#!/usr/bin/env bash
# Switches EHF on in production (docs/efaktura.md §3.6–3.7). Run from the
# dev Mac with a key made in Recommand's PRODUCTION team. The key and its
# secret are read from the terminal; the webhook secret is generated here.
# None of them is printed, written to disk or put on a command line.
#
# It checks that the key is not a playground's, creates peppol-provider
# (worker) and peppol-webhook (API), registers the webhook at Recommand and
# restarts the two deployments. No company is created and nothing is sent:
# each company still connects itself in the portal.
#
# To rotate: delete both secrets and run this again. The webhook is updated,
# not duplicated.
set -euo pipefail
export KUBECONFIG=~/.kube/glugg.yaml
ns=regnmed
api=${RECOMMAND_API_URL:-https://app.recommand.eu}
hook=https://api.regnmed.no/webhooks/recommand

fail() { echo "$*" >&2; exit 1; }

for s in peppol-provider peppol-webhook; do
  # Assigned first, so a cluster that does not answer stops the script here:
  # read as "no secret", it would let undo() below delete a working one.
  found=$(kubectl -n "$ns" get secret "$s" --ignore-not-found -o name)
  [ -z "$found" ] || fail "$s already exists in $ns — delete it first to replace it"
done

read -rsp "Recommand API key: " key; echo
read -rsp "Recommand API secret: " secret; echo
# Also keeps the values safe inside curl's quoted config below.
for v in "$key" "$secret"; do
  [[ $v =~ ^[A-Za-z0-9._-]+$ ]] || fail "empty value, or characters a Recommand key never has"
done

# recommand METHOD PATH: body on stdin, prints the answer and then the status.
recommand() {
  curl -sS --max-time 30 -K <(printf 'user = "%s:%s"\n' "$key" "$secret") \
    -X "$1" -H 'Content-Type: application/json' --data-binary @- \
    -w '\n%{http_code}' "$api$2"
}

answer=$(recommand GET /api/core/auth/verify </dev/null)
[ "${answer##*$'\n'}" = 200 ] || fail "Recommand refused the key (HTTP ${answer##*$'\n'})"
teams=$(jq -r '.teams // [] | .[] | "\(.id) \(.name)"' <<<"${answer%$'\n'*}")
[ "$(grep -c . <<<"$teams")" = 1 ] || fail "expected a key for exactly one team, got: ${teams:-none}"
team=${teams%% *}

# 404 is Recommand's documented answer for a team that is not a playground.
answer=$(recommand GET /api/v1/playgrounds/current </dev/null)
case ${answer##*$'\n'} in
  404) ;;
  200) fail "this key belongs to a playground (${teams#* }); production needs the production team's key" ;;
  *) fail "could not tell whether the team is a playground (HTTP ${answer##*$'\n'})" ;;
esac

answer=$(recommand GET /api/v1/webhooks </dev/null)
[ "${answer##*$'\n'}" = 200 ] || fail "could not list webhooks (HTTP ${answer##*$'\n'})"
hook_id=$(jq -r --arg u "$hook" 'first(.webhooks[] | select(.url == $u) | .id) // ""' <<<"${answer%$'\n'*}")

read -rp "Team: ${teams#* } ($team). Switch EHF on in production? [y/N] " yes
[ "$yes" = y ] || fail "nothing changed"

hook_secret=$(openssl rand -hex 32)
undo() {
  kubectl -n "$ns" delete secret peppol-provider peppol-webhook --ignore-not-found >/dev/null
  echo "failed; removed both secrets so a rerun starts clean" >&2
}
trap undo ERR

printf '%s\n' "RECOMMAND_API_KEY=$key" "RECOMMAND_API_SECRET=$secret" "RECOMMAND_TEAM_ID=$team" \
  | kubectl -n "$ns" create secret generic peppol-provider --from-env-file=/dev/stdin >/dev/null
printf '%s\n' "secret=$hook_secret" \
  | kubectl -n "$ns" create secret generic peppol-webhook --from-env-file=/dev/stdin >/dev/null

if [ -n "$hook_id" ]; then method=PUT path=/api/v1/webhooks/$hook_id; else method=POST path=/api/v1/webhooks; fi
answer=$(printf '{"url":"%s","secret":"%s"}' "$hook" "$hook_secret" | recommand $method "$path")
case ${answer##*$'\n'} in
  2??) ;;
  *) echo "Recommand did not accept the webhook (HTTP ${answer##*$'\n'})" >&2; false ;;
esac
trap - ERR
unset key secret hook_secret

kubectl -n "$ns" rollout restart deploy/regnmed-api deploy/regnmed-worker >/dev/null
kubectl -n "$ns" rollout status deploy/regnmed-api --timeout=180s
kubectl -n "$ns" rollout status deploy/regnmed-worker --timeout=180s
echo "EHF is on in $ns. Next: connect BogenTech AS in the portal."
