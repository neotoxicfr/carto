---
name: carto
description: The code-analysis skill. Maps a repository (C, C++, Rust, Go, Python, JS/TS, Java, C#, Bash) with the carto tool, offline and without AI — who calls what, what a change touches, blocks, entry points, probable dead code, copies, a text map to paste at the top of an agent prompt. Use whenever code has to be understood before acting on it: exploring an unknown or large repository, before changing a function, reviewing a diff or a branch, auditing, debugging across files, cleaning up, briefing agents; and for "where is X used", "what does this break", "dead code", "duplicated code", "code map".
---

# carto

An executable (`carto`, on the PATH) that reads a repository with tree-sitter and stores definitions and calls in
`.carto/graph.db` (to be ignored by git). A few seconds for a million lines, then only changed files are read
again. Every command takes `-C <root>` (default: the current folder) and the query commands take `--json`.

Rule: ask carto where to look, then read only that code. carto says where; what the code does, and whether
something is a bug, is read in the code itself.

## First, on any repository

1. `carto index` (add `--exclude <path>` for vendored or generated folders). Run it again after changes: only
   changed files are read.
2. Read the end of `carto report` ("How well the code was read"); a vendored or generated folder there: exclude it.
3. Create or complete `carto.conf` at the repository's root (committed) when `dead` or `why` show it is needed:
   - `entry <pattern>` for functions called from outside or by name (`entry stage_*`, `entry handle_*`);
   - `exclude <path>`; `macro <NAME>` for a C/C++ macro to read as blank;
   - `trace <file>` for a real run's names (lcov, a profiler's report, a log), never classed dead.

## Recipes

**Discovering a repository.** `carto report` (languages, blocks, links between them, pivots, folder cycles),
then `carto map --budget 30` for the files and definitions that matter most; `carto html` for a visual page
the user can open. Before reading a file: `carto outline <file>`.

**Before changing a function or a file.** `carto callers <name>`, then `carto impact <name or file>`: what to
read again and which tests to run. A name defined several times: use `path:name`.

**Reviewing a diff, a branch or a pull request.** `carto impact --since main` (or `HEAD~3`, a tag; the working
tree is included): the definitions changed and everything they can reach. Read each changed definition and its
direct callers; a caller left unchanged while a signature or a behavior changed is the first thing to check.

**Auditing (security, correctness, performance).** `carto reach` (from carto.conf's entries, or a file listing
the entry points: `main`, route handlers, message handlers) gives the code an outside input can run; audit that
first. `carto report` names the pivots (definitions many blocks depend on): a flaw there spreads. Per area,
`carto map --focus <folder>`; per finding, `carto callers` to see who can reach it and `carto impact` for what
a fix touches.

**Debugging across files.** From the function where the symptom shows: `carto callers` up to where the data
comes from, `carto callees` down to what it calls; `carto why <name>` for the chain from an entry point.

**Cleaning up.** `carto dead` gives leads, surest first (score 0-100), then dead branches. For each lead:
`carto why <name>`, then grep the name; only then propose a removal, with the evidence. `carto dupes` lists
copied functions and fragments (local names changed too): propose sharing them only where both copies should
evolve together.

**Briefing agents.** Paste the output of `carto map --budget N` VERBATIM at the top of every agent prompt (same
prefix for all, so it is cached). `--focus <area>` ranks the map around a mission's area (the rest stays, cut);
`--scope <area>` keeps only that area. Give each agent its files from the map, never "read the repository".

## Commands

```sh
carto index [--exclude third_party/ ...]   # incremental
carto map [--budget 60] [--focus src/x/] [--scope src/x/] [--tests]   # budget in KB (60 KB ≈ 15-20k tokens)
carto outline <file>                       # definitions, comments, callers, calls
carto callers <target> [--loose]           # target: name, path:name, or a file
carto callees <target> [--loose]
carto impact <target> [--depth 3] [--loose]
carto impact --since <git-rev>
carto reach [entry-points-file] [--depth 12] [--list] [--loose]   # no file: carto.conf's entries
carto dead [--min 70]
carto why <target> [--loose]               # why it is live (chain from an entry point) or dead
carto dupes                                # copied functions and fragments, renamed too
carto report                               # one Markdown page
carto html [--out file]                    # self-contained visual page (.carto/map.html)
```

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
- say "according to the map" for any result not checked in the code.
