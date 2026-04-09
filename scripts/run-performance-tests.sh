#!/usr/bin/env bash
# scripts/run-performance-tests.sh
#
# Orchestrates the full performance test run for the gilmore gateway.
#
# Usage:
#   bash scripts/run-performance-tests.sh [OPTIONS]
#
# Options:
#   --test <name>      Test suite to run: health | federated | mixed (default: mixed)
#   --all              Run all three test suites sequentially
#   --profile          Also start the Pyroscope profiler (UI at http://localhost:4040)
#   --no-build         Skip rebuilding the Docker images
#   --keep-up          Do not tear down the stack after tests complete
#   --help             Show this help text
#
# Environment variables:
#   PERF_TEST          Overrides --test (e.g. PERF_TEST=health make performance-tests)
#   GILMORE_PERF_URL   Override gateway URL used for health polling (default: http://127.0.0.1:8080)
#
# Examples:
#   # Default: build everything, run mixed test, show results, tear down
#   bash scripts/run-performance-tests.sh
#
#   # Run health + profiler, keep stack up so you can browse Pyroscope at :4040
#   bash scripts/run-performance-tests.sh --test health --profile --keep-up
#
#   # Run all suites with profiling
#   bash scripts/run-performance-tests.sh --all --profile

set -euo pipefail

# ── Defaults ──────────────────────────────────────────────────────────────────
PERF_TEST="${PERF_TEST:-mixed}"
RUN_ALL=false
WITH_PROFILER=false
BUILD_FLAG="--build"
KEEP_UP=false
GATEWAY_URL="${GILMORE_PERF_URL:-http://127.0.0.1:8080}"
RESULTS_DIR="$(cd "$(dirname "$0")/.." && pwd)/perf/results"
BASE_COMPOSE="-f docker-compose.yaml -f docker-compose.perf.yaml"
HEALTH_RETRIES=60
HEALTH_SLEEP=3

# ── Colour helpers ─────────────────────────────────────────────────────────────
RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[1;33m'
CYAN='\033[0;36m'; BOLD='\033[1m'; RESET='\033[0m'

info()    { printf "${CYAN}[perf]${RESET} %s\n" "$*"; }
success() { printf "${GREEN}[perf]${RESET} %s\n" "$*"; }
warn()    { printf "${YELLOW}[perf]${RESET} %s\n" "$*" >&2; }
error()   { printf "${RED}[perf] ERROR:${RESET} %s\n" "$*" >&2; }
header()  { printf "\n${BOLD}${CYAN}══════════════════════════════════════════${RESET}\n${BOLD}  %s${RESET}\n${BOLD}${CYAN}══════════════════════════════════════════${RESET}\n\n" "$*"; }

# ── Argument parsing ───────────────────────────────────────────────────────────
while [[ $# -gt 0 ]]; do
  case "$1" in
    --test)    PERF_TEST="$2"; shift 2 ;;
    --all)     RUN_ALL=true; shift ;;
    --profile) WITH_PROFILER=true; shift ;;
    --no-build) BUILD_FLAG=""; shift ;;
    --keep-up) KEEP_UP=true; shift ;;
    --help)
      sed -n '3,30p' "$0" | sed 's/^# \?//'
      exit 0
      ;;
    *) error "Unknown option: $1"; exit 1 ;;
  esac
done

# ── Validation ─────────────────────────────────────────────────────────────────
VALID_TESTS=("health" "federated" "mixed")
if [[ "$RUN_ALL" == false ]]; then
  valid=false
  for t in "${VALID_TESTS[@]}"; do [[ "$t" == "$PERF_TEST" ]] && valid=true; done
  if [[ "$valid" == false ]]; then
    error "Unknown test suite: '$PERF_TEST'. Valid: health | federated | mixed"
    exit 1
  fi
fi

# ── Compose profile flags ──────────────────────────────────────────────────────
PROFILES="--profile perf"
if [[ "$WITH_PROFILER" == true ]]; then
  PROFILES="--profile perf --profile profiler"
fi

# ── Cleanup handler ────────────────────────────────────────────────────────────
STACK_STARTED=false

cleanup() {
  if [[ "$STACK_STARTED" == true && "$KEEP_UP" == false ]]; then
    info "Tearing down stack..."
    # shellcheck disable=SC2086
    docker compose $BASE_COMPOSE $PROFILES down --volumes --remove-orphans 2>/dev/null || true
  elif [[ "$KEEP_UP" == true && "$STACK_STARTED" == true ]]; then
    info "Stack left running (--keep-up). To tear down:"
    printf "  docker compose %s %s down --volumes --remove-orphans\n" "$BASE_COMPOSE" "$PROFILES"
    if [[ "$WITH_PROFILER" == true ]]; then
      printf "  Pyroscope UI: http://localhost:4040\n"
    fi
  fi
}

trap cleanup EXIT

# ── Ensure results directory exists ───────────────────────────────────────────
mkdir -p "$RESULTS_DIR"

# ── Start the stack ────────────────────────────────────────────────────────────
header "Starting gilmore performance stack"

info "Profiles: $PROFILES"
[[ -n "$BUILD_FLAG" ]] && info "Building images..."

# Start all services except k6 (which we invoke per-suite below).
# We list the services explicitly so k6 is not started yet.
INFRA_SERVICES="users-service reviews-service products-service gilmore"
if [[ "$WITH_PROFILER" == true ]]; then
  INFRA_SERVICES="$INFRA_SERVICES pyroscope pprof-agent"
fi

# shellcheck disable=SC2086
docker compose $BASE_COMPOSE $PROFILES up $BUILD_FLAG -d \
  --remove-orphans \
  $INFRA_SERVICES

STACK_STARTED=true

# ── Wait for gateway to be healthy ────────────────────────────────────────────
info "Waiting for gateway at $GATEWAY_URL/health ..."
healthy=false
for i in $(seq 1 "$HEALTH_RETRIES"); do
  if curl --silent --fail "$GATEWAY_URL/health" >/dev/null 2>&1; then
    healthy=true
    break
  fi
  printf "  attempt %d/%d...\r" "$i" "$HEALTH_RETRIES"
  sleep "$HEALTH_SLEEP"
done

if [[ "$healthy" == false ]]; then
  error "Gateway did not become healthy after $((HEALTH_RETRIES * HEALTH_SLEEP))s"
  # shellcheck disable=SC2086
  docker compose $BASE_COMPOSE $PROFILES logs gilmore | tail -40
  exit 1
fi
success "Gateway is healthy"

if [[ "$WITH_PROFILER" == true ]]; then
  info "Profiler active — Pyroscope UI will be available at http://localhost:4040"
  # Give Pyroscope a moment to start scraping
  sleep 5
fi

# ── Run test suites ────────────────────────────────────────────────────────────
run_suite() {
  local suite="$1"
  header "Running test suite: $suite"

  local timestamp
  timestamp=$(date +%Y%m%dT%H%M%S)
  local result_json="$RESULTS_DIR/run-${suite}-${timestamp}.json"
  local summary_json="$RESULTS_DIR/summary-${suite}-${timestamp}.json"

  # Also update the "latest" symlinks
  local latest_json="$RESULTS_DIR/run-${suite}-latest.json"
  local latest_summary="$RESULTS_DIR/summary-${suite}-latest.json"

  info "Test:    $suite"
  info "Results: $result_json"

  # shellcheck disable=SC2086
  PERF_TEST="$suite" docker compose $BASE_COMPOSE $PROFILES \
    run --rm --no-deps \
    -e BASE_URL="http://gilmore:8080" \
    -e PERF_TEST="$suite" \
    -e K6_OUT="json=/results/run-${suite}-${timestamp}.json" \
    k6 \
    run \
    --summary-export "/results/summary-${suite}-${timestamp}.json" \
    --out "json=/results/run-${suite}-${timestamp}.json" \
    "/scripts/${suite}.js"

  local exit_code=$?

  # Update latest symlinks
  ln -sf "run-${suite}-${timestamp}.json"     "$latest_json"
  ln -sf "summary-${suite}-${timestamp}.json" "$latest_summary"

  if [[ $exit_code -eq 0 ]]; then
    success "Suite '$suite' PASSED"
  else
    error "Suite '$suite' FAILED (exit code: $exit_code)"
  fi

  return $exit_code
}

OVERALL_EXIT=0

if [[ "$RUN_ALL" == true ]]; then
  for suite in "health" "federated" "mixed"; do
    run_suite "$suite" || OVERALL_EXIT=$?
  done
else
  run_suite "$PERF_TEST" || OVERALL_EXIT=$?
fi

# ── Print results summary ──────────────────────────────────────────────────────
header "Results Summary"

# Pretty-print summary JSON files written in this run.
# Only match real timestamped files (not symlinks): summary-<suite>-<YYYYMMDDTHHMMSS>.json
shopt -s nullglob
# List real files only (not symlinks), sorted newest first, max 3
latest_summaries=()
while IFS= read -r f; do
  [[ -L "$f" ]] && continue   # skip symlinks
  latest_summaries+=("$f")
  [[ ${#latest_summaries[@]} -ge 3 ]] && break
done < <(ls -t "$RESULTS_DIR"/summary-*-[0-9]*.json 2>/dev/null)

for f in "${latest_summaries[@]}"; do
  suite_name=$(basename "$f" | sed 's/summary-\(.*\)-[0-9T]*\.json/\1/')
  printf "\n${BOLD}Suite: %s${RESET}\n" "$suite_name"
  if command -v python3 >/dev/null 2>&1; then
    python3 "$(dirname "$0")/summarize-perf.py" "$f" 2>/dev/null || cat "$f"
  else
    cat "$f"
  fi
done

printf "\n"
info "All result files saved to: $RESULTS_DIR"

if [[ "$WITH_PROFILER" == true && "$KEEP_UP" == true ]]; then
  printf "\n${BOLD}Profiler UI:${RESET} http://localhost:4040\n"
fi

if [[ $OVERALL_EXIT -eq 0 ]]; then
  success "All performance tests PASSED"
else
  error "One or more performance tests FAILED"
fi

exit $OVERALL_EXIT
