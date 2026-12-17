---
name: carto
description: Map of a code repository (C, C++, Rust, Go, Python, JS/TS, Java, C#, Bash) with the carto tool, offline and without AI — who calls what, impact of a change, blocks, probable dead code, copies, a text map to paste at the top of an agent prompt. Use before exploring an unknown or large repository, before changing a function called elsewhere, to brief agents, or for "where is X used", "what does this break", "dead code", "duplicated code", "code map".
---

# carto

An executable (`carto`, on the PATH) that reads a repository with tree-sitter and stores definitions and calls in
`.carto/graph.db` (to be ignored by git). Fast: a few seconds for a million lines, then only changed files are
read again. Every command takes `-C <root>` (default: the current folder).

## When to use it

- **Unknown or large repository**: `carto index`, then `carto map` (or `carto report`) before opening files.
  The map replaces blind reading; then read only the files it points to.
- **Before changing a function**: `carto callers <name>` and `carto impact <name or file>`, to know what to
  re-read and what to test; `carto outline <file>` before reading a file.
- **Reviewing a branch or a diff**: `carto impact --since main` lists the changed definitions and what they touch.
- **Agents**: paste the output of `carto map --budget N` VERBATIM at the top of every agent prompt (same prefix
  for all, so it is cached); `--focus <folder>` to rank the map around a mission's area (the rest stays, cut), `--scope <folder>` to keep only
  that area. Every query command takes `--json`.
- **Clean-up**: `carto dead` and `carto dupes` give leads, never a list to delete.

## Commands

```sh
carto index [--exclude third_party/ ...]   # run again after changes (incremental)
carto map [--budget 60] [--focus src/x/] [--scope src/x/] [--tests]   # text map, budget in KB (60 KB ≈ 15-20k tokens)
carto outline <file>                       # one file: definitions, comments, callers, calls
carto callers <target> [--loose]           # target: name, path:name, or a file
carto callees <target> [--loose]
carto impact <target> [--depth 3] [--loose]
carto impact --since <git-rev>             # what changed since main / HEAD~3 (working tree included), and what it touches
carto reach [entry-points-file] [--depth 12] [--list] [--loose]   # no file: carto.conf's entries
carto dead [--min 70]                      # dead-code leads, surest first (score 0-100), then dead branches
carto why <target> [--loose]               # why it is live (chain from an entry point) or dead
carto dupes                                # identical, renamed, near-copy functions, copied fragments (renamed too)
carto report                               # one Markdown page: blocks, pivots, folder cycles
carto html [--out file]                    # self-contained visual page (.carto/map.html)
```

`carto.conf` at the repository's root (committed): `exclude <path>` and `entry <pattern>` lines (`entry stage_*`)
for functions called from outside or by name, `macro <NAME>` for a C/C++ macro to read as blank, `trace <file>`
for the names a real run showed (lcov or a profiler's report). Add the entries `why` reports as missing.

`reach` takes a text file, one target per line (functions called from outside: `main`, a game loop, route
handlers...), and lists everything reached from them.

## Reading the results

Links are made **by name**, without compiling; each carries a confidence.
- `file`, `dir`, `type`, `import`, `unique`, `ffi`: sure in practice, shown by default. A function used as a
  value (thread entry, callback, handler table, variable, return value) is linked as a `callback`.
- `ambiguous` (several possible definitions) and `weak` (the name written in a string): only with `--loose`,
  marked `?`; check them in the code.

What carto does not see:
- calls built at run time (`getattr(obj, name)()`, tables filled elsewhere, reflection): kept out of `dead` when
  the name is written somewhere; otherwise give carto a real run's names with `trace <file>` in carto.conf;
- some C/C++ the grammars refuse or that X-macros and `#elif` chains hide (the report lists the badly read
  files);
- standard-library names (`push`, `append`...), linked only within their own file.

So:
- no caller is not proof; before saying "unused", search the name with grep;
- before reporting dead code, run `carto why <name>`: it gives the chain that keeps it alive, or where else
  its name is written;
- `dead` already drops names written elsewhere in the repository (strings, config, docs) and names built at
  run time, but a lead still has to be checked;
- say "according to the map" for any result not checked in the code.
