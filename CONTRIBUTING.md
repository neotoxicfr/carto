# Contribuer

Merci ! Les issues et les pull requests sont les bienvenues, en français ou en anglais.

## Avant d'ouvrir une PR

- Lance `./scripts/ci.sh` : format, clippy, tests (`cargo nextest`), `cargo deny`, `cargo machete`.
  La CI GitHub lance le même script.
- Un changement de résolution des liens (`src/resolve.rs`) ou de lecture (`src/scan.rs`, `src/lang.rs`) vient avec
  un test qui l'épingle : un petit bout de code dans `src/scan.rs` ou un cas dans `tests/fixtures/`.
- Dis sur quel dépôt réel tu l'as essayé et ce que ça change (liens, pistes de `dead`), chiffres à l'appui.

## Ajouter un langage

1. La grammaire tree-sitter en dépendance (`Cargo.toml`).
2. Dans `src/lang.rs` : l'extension, la grammaire, la requête (son `tags.scm` s'il en a un, complété si besoin).
3. Un test dans `src/scan.rs` : définitions et appels attendus sur quelques lignes.

## Style

`cargo fmt` ; commits en anglais au format conventional commits, avec un corps qui explique le scénario.
