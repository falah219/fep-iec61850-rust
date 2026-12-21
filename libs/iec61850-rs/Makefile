.PHONY: all build test clippy fmt examples demo studio studio-dev studio-test doc

all: fmt clippy test

build:
	cargo build --workspace

test:
	cargo test --workspace

clippy:
	cargo clippy --workspace --all-targets -- -D warnings

fmt:
	cargo fmt --all --check

doc:
	cargo doc --workspace --no-deps

# Run every loopback example (no hardware or root needed).
examples:
	cargo run -p iec61850-examples --bin scl_load -- --file testdata/example.scd
	cargo run -p iec61850-examples --bin goose_publisher
	cargo run -p iec61850-examples --bin sv_publisher
	cargo run -p iec61850-examples --bin secure_server
	cargo run -p iec61850-examples --bin control_client
	cargo run -p iec61850-examples --bin report_client
	cargo run -p iec61850-examples --bin simulation_demo

# Run the two-IED + SCADA substation scenario in one process.
demo:
	cargo run -p iec61850-examples --bin simulation_demo

# IEC 61850 Studio desktop app.
# Needs the Tauri CLI: cargo install tauri-cli --version "^2"
studio:
	cd studio/src-tauri && cargo tauri build

studio-dev:
	cd studio/src-tauri && cargo tauri dev

# The Studio's whole backend, tested without a window.
studio-test:
	cargo test -p iec61850-studio-core
