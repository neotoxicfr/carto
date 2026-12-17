#!/usr/bin/env bash
# Checks to run before every push; the GitHub CI (.github/workflows/ci.yml) runs this same script.
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n== %s\n' "$*"; }

step "format"
cargo fmt --all --check
step "clippy"
cargo clippy --all-targets --locked -- -D warnings
step "tests"
cargo nextest run --locked
# no `cargo test --doc`: a binary-only crate has no doctests
step "dependencies: known vulnerabilities, licenses, duplicates, sources (deny.toml)"
cargo deny --locked check --hide-inclusion-graph
step "dependencies declared but unused"
cargo machete
printf '\nlocal CI OK\n'
