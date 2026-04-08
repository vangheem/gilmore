.PHONY: build run test test-e2e performance-tests performance-tests-profile \
        performance-tests-health performance-tests-federated performance-tests-mixed \
        performance-tests-all

build:
	cargo build --release

run:
	cargo run

test:
	cargo test

test-e2e:
	bash scripts/run-e2e.sh

## ── Performance tests ────────────────────────────────────────────────────────
##
## make performance-tests                 Run the mixed workload suite (default)
## make performance-tests-health          Run the health-endpoint suite only
## make performance-tests-federated       Run the federated fan-out suite only
## make performance-tests-mixed           Run the mixed workload suite
## make performance-tests-all             Run all three suites sequentially
## make performance-tests-profile         Run mixed suite + Pyroscope profiler
##                                          (UI → http://localhost:4040)
##
## Options via env vars:
##   PERF_TEST=<suite>        Choose suite without a dedicated target
##   GILMORE_PERF_URL=<url>   Override gateway URL for health polling

performance-tests:
	bash scripts/run-performance-tests.sh

performance-tests-health:
	bash scripts/run-performance-tests.sh --test health

performance-tests-federated:
	bash scripts/run-performance-tests.sh --test federated

performance-tests-mixed:
	bash scripts/run-performance-tests.sh --test mixed

performance-tests-all:
	bash scripts/run-performance-tests.sh --all

performance-tests-profile:
	bash scripts/run-performance-tests.sh --profile --keep-up
