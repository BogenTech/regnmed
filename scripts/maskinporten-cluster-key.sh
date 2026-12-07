#!/usr/bin/env bash
# Gives a cluster namespace its OWN Maskinporten key (docs/secrets.md).
#
# Test (homelab): run ON a cluster node, where kubectl needs sudo:
#
#   ssh bisand@mando 'bash -s' -- regnmed-test <client-id> < scripts/maskinporten-cluster-key.sh
#
# Production (Hetzner, docs/produksjon.md §3): run from the dev Mac with the
# production kubeconfig, against the PRODUCTION Maskinporten client:
#
#   KUBECTL=kubectl KUBECONFIG=~/.kube/glugg.yaml \
#     scripts/maskinporten-cluster-key.sh regnmed <prod-client-id>
#
# Same rule as scripts/maskinporten-key.sh: one key per environment, never
# copied. The private key exists only in this shell's memory and in the
# `maskinporten-credentials` secret: it is never written to disk, so there
# is nothing to shred. Only the PUBLIC half is printed, as a JWK to
# register on the same client in Samarbeidsportalen; its `kid` (the RFC
# 7638 thumbprint) is stored in the secret so the API selects this key.
#
# Secret keys: key.pem, client-id, kid (read by the regnmed-api and
# regnmed-worker patches in deploy/test and deploy/prod). The client id
# counts as secret per docs/secrets.md.
set -euo pipefail

ns="${1:?usage: maskinporten-cluster-key.sh <namespace> <client-id>}"
client_id="${2:?usage: maskinporten-cluster-key.sh <namespace> <client-id>}"

# shortcut: word-split on purpose, so KUBECTL can carry `sudo -n`.
kubectl_cmd=${KUBECTL:-sudo -n kubectl}

if $kubectl_cmd -n "$ns" get secret maskinporten-credentials >/dev/null 2>&1; then
  echo "maskinporten-credentials already exists in $ns — delete it first to rotate" >&2
  exit 1
fi
# Fail before generating anything if the namespace is wrong or unreachable
# (the homelab's empty `regnmed` namespace answers instead of failing).
$kubectl_cmd -n "$ns" get deploy regnmed-api >/dev/null

key=$(openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 2>/dev/null)
modulus=$(openssl rsa -noout -modulus 2>/dev/null <<<"$key" | cut -d= -f2)

jwk=$(python3 - "$modulus" <<'PY'
import base64, hashlib, json, sys
b64 = lambda b: base64.urlsafe_b64encode(b).rstrip(b"=").decode()
n, e = b64(bytes.fromhex(sys.argv[1])), "AQAB"
kid = b64(hashlib.sha256(json.dumps({"e": e, "kty": "RSA", "n": n}, separators=(",", ":")).encode()).digest())
print(json.dumps({"kty": "RSA", "e": e, "n": n, "kid": kid, "alg": "RS256", "use": "sig"}))
PY
)
kid=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["kid"])' "$jwk")

# Over stdin, not <(...): sudo closes every descriptor above stderr.
$kubectl_cmd -n "$ns" create secret generic maskinporten-credentials \
  --from-file=key.pem=/dev/stdin \
  --from-literal=client-id="$client_id" \
  --from-literal=kid="$kid" >/dev/null <<<"$key"
unset key

echo "Created maskinporten-credentials in $ns (kid $kid)." >&2
echo "Register this PUBLIC key on the client in Samarbeidsportalen:" >&2
echo "$jwk"
# The portal sometimes keeps the JWK's kid and sometimes assigns its own UUID
# (docs/secrets.md, docs/gov.md 2026-08-10). Only the kid it shows works.
echo "If Samarbeidsportalen shows a different kid than $kid, store that one:" >&2
echo "  $kubectl_cmd -n $ns patch secret maskinporten-credentials --type merge -p '{\"stringData\":{\"kid\":\"<kid from the portal>\"}}'" >&2
echo "  $kubectl_cmd -n $ns rollout restart deploy/regnmed-api deploy/regnmed-worker" >&2
