.PHONY: build run test

build:
	cargo build --release

run:
	cargo run

test:
	cargo test
