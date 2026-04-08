#!/usr/bin/env bash
set -euo pipefail

compose_file="docker-compose.yaml"
gateway_url="${GILMORE_E2E_BASE_URL:-http://127.0.0.1:8080}"

cleanup() {
  docker compose -f "$compose_file" --profile full down --volumes --remove-orphans
}

trap cleanup EXIT

docker compose -f "$compose_file" --profile full up --build -d

for _ in $(seq 1 60); do
  if curl --silent --show-error --fail "$gateway_url/health" >/dev/null; then
    cargo test --test e2e_tests -- --ignored --test-threads=1
    exit 0
  fi

  sleep 2
done

docker compose -f "$compose_file" --profile full logs gilmore
printf 'gateway did not become healthy at %s\n' "$gateway_url" >&2
exit 1
