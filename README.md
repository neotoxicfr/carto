<div align="center">

# carto

**A map of a code repository, for you and your AI agents**: who calls what, what a change can touch, the big
blocks, probable dead code, copies, and a text map sized for a prompt. Offline, no AI involved.

![Rust](https://img.shields.io/badge/Rust-2024-orange?logo=rust)
![Languages](https://img.shields.io/badge/reads-C%20%7C%20C%2B%2B%20%7C%20Rust%20%7C%20Go%20%7C%20Python%20%7C%20JS%2FTS%20%7C%20Java%20%7C%20C%23%20%7C%20Bash-555)
![Platforms](https://img.shields.io/badge/binaries-Windows%20%7C%20Linux%20amd64%20%7C%20arm64-2496ED)
![License](https://img.shields.io/badge/license-MIT-blue)

</div>

carto reads a repository with [tree-sitter](https://tree-sitter.github.io/) grammars, stores its definitions and
the links between them in a SQLite database (`.carto/graph.db`), then answers questions. One executable, no
service, no network call, no language model: it is fast and costs nothing to run. On a 1.2-million-line
repository in nine languages, a full read takes 11 s and an update after one changed file under 5 s.

It builds on what [code-review-graph](https://github.com/tirth8205/code-review-graph) (call graph, change
impact) and [Graphify](https://github.com/Graphify-Labs/graphify) (blocks, visual map) do best, and fixes what
makes them noisy on a large multi-language repository.

## Getting started

Download the executable for your platform from the [releases](https://github.com/neotoxicfr/carto/releases), or:

```sh
cargo install --git https://github.com/neotoxicfr/carto --tag v0.7.1
```

Then, at the root of a repository:

```sh
carto index --exclude third_party/     # reads the repository (afterwards, only what changed)
carto map --budget 60                  # text map for a prompt (60 KB at most)
carto callers my_function              # who calls it
carto impact src/parser.rs --depth 3   # what a change to this file can touch
carto impact --since main              # what the changes since main can touch
carto outline src/parser.rs            # one file: definitions, comments, callers, calls
carto report > map.md                  # the repository on one page
carto html                             # .carto/map.html, the visual map
```

## Commands

| Command | What it gives |
|---|---|
| `index` | Reads the repository (`.gitignore` honoured, `--exclude` on top); generated and minified files are listed, not read. |
| `callers`, `callees` | Incoming or outgoing calls of a name, of `path:name` or of a file, with each link's confidence. |
| `impact` | Everything that depends on the target, up to `--depth` levels; `--since <git revision>` takes what changed since then (working tree included) as the target. |
| `outline` | One file's definitions: line, first line of their comment, how many call them, what they call. |
| `reach` | What is reached from entry points listed in a file (a per-frame function, a `main`...), or from the `entry` lines of `carto.conf`. |
| `dead` | Dead-code leads: nothing links to it **and** its name is written nowhere else in the repository (strings, config and docs included), then what only those leads call. Each lead has a score: 100 when nothing could call it unseen, less for a public API, a method or a misread file (`--min` to filter). Names built at run time (`"stage_$x"`, `x_##f`), functions the language, a framework or a runtime runs (constructors, decorators, cgo exports, a JS file's wrapping function, `render`), implementations of a method an interface or a base class declares, and names a `trace` shows running are left out. Leads to check, never a list to delete. A second section lists dead branches: the body of `if (0)` or `if false`, `#if 0`, statements after a `return`, `break`, `continue` or `throw`. |
| `why` | Why a definition is live (the chain of calls from an entry point) or listed as dead (and where else its name is written). |
| `dupes` | Copies: identical functions, functions identical but for names and values, families of near copies (about 80 % of their code in common, MinHash), fragments of 6 lines or more found in two functions that differ around them, and fragments of 8 lines or more copied with their local names changed. |
| `map` | Text map for an agent: files, definitions with their line and the first line of their comment. Over budget, the most central definitions are kept (a PageRank of the call graph); `--focus <file, folder or name>` ranks around that area first, `--scope` keeps only one area. |
| `report` | One Markdown page: languages, blocks, links between blocks, pivot functions, folder cycles, cross-language calls, how well the code was read. |
| `html` | One self-contained page (no outside resource): blocks as circles, their links, a click for details. |

Every query command takes `--json` for scripts and agents.

## carto.conf

An optional file at the repository's root, committed with the code, read by every command:

```text
exclude third_party/     # paths index leaves out (gitignore syntax)
entry stage_*            # called from outside or by name: never dead, roots for reach and why
macro LS_TEST            # a C/C++ macro to read as blank, with the (...) after it
trace run.lcov           # names seen running (lcov, a profiler's report, a log): never dead
```

C and C++ calling-convention and export macros (`WINAPI`, `VKAPI_CALL`, the repository's own
`#define EXPORT __attribute__((...))`) are read as blank without being listed. The repository's macros with
parameters are expanded before reading, as the compiler would (a file's own definition first), and a file whose
`#ifdef`/`#else` halves do not parse together is also read one half at a time.

## How it works

carto compiles nothing and does not know types: it links a call to a definition **by its name**, and says how
sure it is:

- `file`, `dir`: defined in the same file, in the same folder;
- `type`: a qualified call (`Foo::new`, `Self::f`, `self.f()`, `this.f()`) to that type's method;
- `import`: a name the file imports, or `m.f()` on an imported module, in that module (Python, JS/TS, Go). A
  bare JS/TS import goes through tsconfig `paths`, the repository's packages by their `package.json` name, then
  the one file whose path ends like it; a declared dependency leaves the repository. A Python module found in
  several places is the one nearest the importing file;
- `unique`: the only definition of that name in the language;
- `ffi`: a **declared** cross-language call (`extern "C"` block in Rust, Rust `extern "C"`/`#[no_mangle]` function);
- `ambiguous`: several candidates (6 at most), shown only with `--loose`;
- `weak`: the function's name written in a string (`register("stage_fetch")`), in any language, shown only with
  `--loose`. With `--loose`, what only these uncertain links reach is marked `?`.

A function used as a value (a thread entry, a callback, a handler table, a variable, a return value:
`CreateThread(.., worker, ..)`, `.map(double)`, `{ "read", on_read }`, `op f = on_read;`, `return on_write;`) is
linked too, as a `callback`, unless the file also declares that name as a variable or a parameter.

To keep the graph readable, it leaves out what says almost nothing:
- standard-library names (`unwrap`, `push_back`, `append`...), linked only within their own file;
- a call through a value (`x.f()`) that has several candidates;
- a call to another Rust crate that the file does not name, or that its `Cargo.toml` does not depend on;
- a call into a module from outside the repository (`json.dumps`, `fmt.Println`);
- a call from production code into tests.

Its limits:
- a call whose target is only known at run time (`getattr(obj, name)()`, a table filled from a config,
  reflection) cannot be seen without running the code. Such functions stay out of `dead` when their name is
  written anywhere (a `weak` link) or built from a prefix (`"on_" + x`); for the rest, give carto a `trace`;
- some C/C++ is still misread, and the report lists those files: constructs the grammars refuse (`enum : int {`
  without a name, some templates), X-macros defined differently in several headers, preprocessor lines inside a
  macro's arguments. On a 2,000-file C/C++ repository, 1 file in 7 keeps a few errors;
- of an `#if`/`#elif`/`#else` chain, only the first and the last branches are read apart;
- a copied fragment is found from 6 lines, or 8 with its local names changed (and reusing them);
- a JS/TS import of a module neither declared nor found by two parts of its path, or a Python module found in
  two places equally near, links by name only.

Languages read: C, C++, Rust, Go, Python, JavaScript, TypeScript/TSX, Java, C#, Bash. Adding a language means
adding its grammar and query in `src/lang.rs`.

## With Claude Code

The [`skill/`](skill/SKILL.md) folder holds a skill that makes carto the agent's way into any code: recipes to
discover a repository, change a function, review a diff, audit, debug across files, clean up and brief agents,
and how far to trust each answer. Copy it to `~/.claude/skills/carto/`.

## License

[MIT](LICENSE).
