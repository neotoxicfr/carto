# Contributing

Thanks! Issues and pull requests are welcome.

## Before opening a pull request

- Run `./scripts/ci.sh`: format, clippy, tests (`cargo nextest`), `cargo deny`, `cargo machete`. The GitHub CI
  runs the same script.
- A change to link resolution (`src/resolve.rs`) or to reading (`src/scan.rs`, `src/lang.rs`) comes with a test
  that pins it: a few lines of code in `src/scan.rs` or a case in `tests/fixtures/`.
- Say which real repository you tried it on and what it changes (links, `dead` leads, copies), with numbers.
- A change to what is stored or how links are made bumps `VERSION` in `src/db.rs`, so older maps are read again.

## Adding a language

1. The tree-sitter grammar as a dependency (`Cargo.toml`).
2. In `src/lang.rs`: the extension, the grammar, the query (its `tags.scm` if it has one, completed as needed).
3. A test in `src/scan.rs`: the definitions and calls expected from a few lines.

## Style

`cargo fmt`; commits in English, conventional commits, with a body that explains the scenario.
