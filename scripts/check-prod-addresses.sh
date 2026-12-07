#!/usr/bin/env bash
# Fails if the rendered production manifests name a test environment
# (docs/produksjon.md §4). Run by CI; needs kubectl.
set -euo pipefail
cd "$(dirname "$0")/.."
test_hosts='tt02\.altinn|skatteetaten-test\.no|test\.maskinporten|api-test\.sits\.no|idporten-api-test|test\.idporten|ekstern\.dev\.nav\.no|ppe\.brreg'
rendered=$(kubectl kustomize deploy/prod)
if grep -nE "$test_hosts" <<<"$rendered"; then
  echo "deploy/prod names a test environment (above). Production addresses: docs/produksjon.md §4." >&2
  exit 1
fi
# The addresses must reach both processes that call the agencies.
for d in regnmed-api regnmed-worker; do
  awk -v d="$d" '/^kind: /{k=$2} /^  name: /{n=$2} k=="Deployment" && n==d && /configMapRef:/{c=1; next} c && /name: gov-addresses/{f=1} {c=0} END{exit !f}' <<<"$rendered" \
    || { echo "$d does not get the gov-addresses ConfigMap" >&2; exit 1; }
done
echo "deploy/prod: production addresses only, on regnmed-api and regnmed-worker"
