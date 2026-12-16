#!/usr/bin/env bash
# Vérifications à lancer avant chaque push ; la CI GitHub (.github/workflows/ci.yml) lance ce même script.
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n== %s\n' "$*"; }

step "format"
cargo fmt --all --check
step "clippy"
cargo clippy --all-targets --locked -- -D warnings
step "tests"
cargo nextest run --locked
# pas de `cargo test --doc` : un exécutable seul, sans bibliothèque, n'a pas de doctests
step "dépendances : failles connues, licences, doublons, provenance (deny.toml)"
cargo deny --locked check --hide-inclusion-graph
step "dépendances déclarées mais inutilisées"
cargo machete
printf '\nCI locale OK\n'
