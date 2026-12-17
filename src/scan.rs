//! Walking a repository and reading each file: its definitions, the names it calls, its parse errors.

use std::collections::HashMap;
use std::path::Path;

use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Parser, Query, QueryCursor};

use crate::lang::Lang;

/// Files above this size are listed but not parsed (bundles, dumps, generated tables).
pub const MAX_BYTES: usize = 4 << 20;

#[derive(Debug, Clone)]
pub struct Sym {
    pub name: String,
    /// function, method, macro, class, interface, type, module, constant
    pub kind: String,
    pub line: u32,
    pub end_line: u32,
    pub start: usize,
    pub end: usize,
    pub test: bool,
    /// Callable from another language: a Rust `extern "C"` or `#[no_mangle]` function.
    pub ffi: bool,
    /// Called by the language without its name being written: a Rust trait impl's method, an `override`.
    pub implicit: bool,
    /// Part of a public API: Rust `pub`, Go capitalised name, JS/TS `export`, Java/C# `public`.
    pub public: bool,
    /// The type a method belongs to (`impl Foo`, `class Foo`, `Foo::bar`).
    pub owner: Option<String>,
    /// Hash of the body without whitespace and without the name, for functions of 5 lines or more.
    pub body: Option<String>,
    /// Hash of the body's tokens with every name and value set aside: equal for a copy with names changed.
    pub shape: Option<String>,
    /// MinHash of the body's token 5-grams (`SIG` values): close for a copy with a few lines changed.
    pub sig: Option<Vec<u8>>,
    /// Fingerprints of the body's token runs, for a fragment copied into another function: (hash, first line,
    /// last line).
    pub frags: Vec<(i64, u32, u32)>,
}

#[derive(Debug, Clone)]
pub struct Ref {
    pub name: String,
    /// call, method (through a value: `x.f()`), macro, class, type, implementation, send, interface
    pub kind: String,
    pub line: u32,
    /// What a qualified call names before the function: `Foo` in `Foo::new()`, `ns` in `ns::f()`.
    pub qual: Option<String>,
    /// Index in `Parsed::syms` of the innermost definition around it.
    pub src: Option<usize>,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub syms: Vec<Sym>,
    pub refs: Vec<Ref>,
    pub errors: u32,
    /// Rust: the crates its `use` and `extern crate` lines name (first path segment).
    pub imports: Vec<String>,
    /// Python, JS/TS, Go: what it imports.
    pub uses: Vec<Use>,
    /// Code that cannot run: (first line, last line, why).
    pub branches: Vec<(u32, u32, String)>,
    /// Methods an interface, a trait or a base class declares (`virtual`, `abstract`): an implementation of
    /// one is called through it.
    pub abstracts: Vec<String>,
    /// C/C++ `#define name target`: calls to `name` go to `target` when nothing else is named so.
    pub aliases: Vec<(String, String)>,
}

/// Code that cannot run, read from the syntax alone: the body of `if (0)`, `if false`, `#if 0`, and statements
/// after a `return`, `break`, `continue`, `throw` or `raise` in the same block (a label or a lone `break` after it
/// aside: `goto` targets and the `case` idiom).
fn dead_branches(src: &[u8], root: Node) -> Vec<(u32, u32, String)> {
    let text = |n: Node| String::from_utf8_lossy(&src[n.byte_range()]).into_owned();
    let lines = |a: Node, b: Node| {
        (
            a.start_position().row as u32 + 1,
            b.end_position().row as u32 + 1,
        )
    };
    let stops = |n: Node| -> bool {
        match n.kind() {
            "return_statement" | "break_statement" | "continue_statement" | "throw_statement"
            | "raise_statement" => true,
            // Rust: `return x;` is an expression statement
            "expression_statement" => n.named_child(0).is_some_and(|e| {
                matches!(
                    e.kind(),
                    "return_expression" | "break_expression" | "continue_expression"
                )
            }),
            _ => false,
        }
    };
    let mut out = Vec::new();
    let mut c = root.walk();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        let kids: Vec<Node> = n.named_children(&mut c).collect();
        match n.kind() {
            "if_statement" | "if_expression" => {
                let cond = n.child_by_field_name("condition").map(|c| {
                    text(c)
                        .trim_matches(|ch: char| ch == '(' || ch == ')' || ch.is_whitespace())
                        .to_owned()
                });
                let body = n
                    .child_by_field_name("consequence")
                    .or_else(|| n.child_by_field_name("body"));
                if let (Some(cond), Some(body)) = (cond, body)
                    && matches!(cond.as_str(), "0" | "false" | "False")
                {
                    let (a, b) = lines(body, body);
                    out.push((a, b, format!("if {cond}")));
                }
            }
            "preproc_if" => {
                let cond = n.child_by_field_name("condition").map(text);
                if cond.as_deref().map(str::trim) == Some("0") {
                    let (a, b) = lines(n, n);
                    out.push((a, b, "#if 0".into()));
                }
            }
            _ => {}
        }
        let real: Vec<Node> = kids
            .iter()
            .copied()
            .filter(|k| !k.kind().contains("comment"))
            .collect();
        // only in a list of statements read without error (not `if (c) return; else ...`)
        let block = matches!(
            n.kind(),
            "compound_statement"
                | "block"
                | "statement_block"
                | "statement_list"
                | "switch_case"
                | "case_statement"
        ) && !n.has_error();
        if let Some(i) = real.iter().position(|k| stops(*k)).filter(|_| block) {
            // up to the next label or `case`: reachable again from there
            let reachable = |k: &Node| {
                matches!(
                    k.kind(),
                    // Rust: `#[cfg(..)] return a; #[cfg(..)] return b;`
                    "labeled_statement" | "case_statement" | "default_statement" | "attribute_item"
                ) || k.kind().starts_with("preproc")
            };
            let rest = &real[i + 1..];
            let rest = &rest[..rest.iter().position(reachable).unwrap_or(rest.len())];
            let skip = rest.first().is_none_or(|k| k.kind() == "break_statement");
            if !skip {
                let (a, b) = lines(rest[0], *rest.last().unwrap());
                let after = text(real[i]);
                let word = after
                    .split(|ch: char| !ch.is_alphanumeric())
                    .next()
                    .unwrap_or("return");
                out.push((a, b, format!("after {word}")));
            }
        }
        stack.extend(kids);
    }
    out.sort();
    out
}

/// An import: `alias` names `name` of `module` (`None`: the module itself), the module as written (`..pkg.m`,
/// `./x`, `example.com/p/q`).
#[derive(Debug, Clone)]
pub struct Use {
    pub alias: String,
    pub name: Option<String>,
    pub module: String,
}

/// The imports of a Python, JavaScript, TypeScript or Go file.
fn uses(lang: Lang, src: &[u8], root: Node) -> Vec<Use> {
    let js = matches!(lang, Lang::JavaScript | Lang::TypeScript | Lang::Tsx);
    if !(js || matches!(lang, Lang::Python | Lang::Go)) {
        return Vec::new();
    }
    let text = |n: Node| String::from_utf8_lossy(&src[n.byte_range()]).into_owned();
    let unquote = |n: Node| text(n).trim_matches(['"', '\'', '`']).to_owned();
    let mut out = Vec::new();
    let mut push = |alias: String, name: Option<String>, module: &str| {
        out.push(Use {
            alias,
            name,
            module: module.to_owned(),
        })
    };
    let mut c = root.walk();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        let kids: Vec<Node> = n.named_children(&mut c).collect();
        match (lang, n.kind()) {
            // `import a.b as m`, `import a`
            (Lang::Python, "import_statement") => {
                for k in &kids {
                    match k.kind() {
                        "dotted_name" => {
                            let m = text(*k);
                            let first = m.split('.').next().unwrap_or("").to_owned();
                            push(first.clone(), None, &first);
                        }
                        "aliased_import" => {
                            if let (Some(m), Some(a)) = (
                                k.child_by_field_name("name"),
                                k.child_by_field_name("alias"),
                            ) {
                                push(text(a), None, &text(m));
                            }
                        }
                        _ => {}
                    }
                }
            }
            // `from .m import f, g as h`
            (Lang::Python, "import_from_statement") => {
                let Some(m) = n.child_by_field_name("module_name").map(text) else {
                    continue;
                };
                let mut c2 = n.walk();
                for k in n.children_by_field_name("name", &mut c2) {
                    match k.kind() {
                        "dotted_name" => push(text(k), Some(text(k)), &m),
                        "aliased_import" => {
                            if let (Some(x), Some(a)) = (
                                k.child_by_field_name("name"),
                                k.child_by_field_name("alias"),
                            ) {
                                push(text(a), Some(text(x)), &m);
                            }
                        }
                        _ => {}
                    }
                }
            }
            // `import "a/b"`, `import x "a/b"`: the package's name is its folder's (`v2` aside)
            (Lang::Go, "import_spec") => {
                let Some(path) = n.child_by_field_name("path").map(unquote) else {
                    continue;
                };
                let alias = match n.child_by_field_name("name").map(text) {
                    Some(a) if a == "_" || a == "." => continue,
                    Some(a) => a,
                    None => {
                        let mut segs = path.rsplit('/');
                        let last = segs.next().unwrap_or("");
                        let versioned = last.len() > 1
                            && last.starts_with('v')
                            && last[1..].bytes().all(|b| b.is_ascii_digit());
                        let name = if versioned {
                            segs.next().unwrap_or(last)
                        } else {
                            last
                        };
                        name.replace('-', "_")
                    }
                };
                push(alias, None, &path);
            }
            // `import d, { a, b as c } from './x'`, `import * as ns from './x'`
            (_, "import_statement") if js => {
                let Some(from) = n.child_by_field_name("source").map(unquote) else {
                    continue;
                };
                for clause in kids.iter().filter(|k| k.kind() == "import_clause") {
                    let mut c2 = clause.walk();
                    for k in clause.named_children(&mut c2) {
                        match k.kind() {
                            "identifier" => push(text(k), Some(text(k)), &from),
                            "namespace_import" => {
                                let mut c3 = k.walk();
                                if let Some(id) =
                                    k.named_children(&mut c3).find(|i| i.kind() == "identifier")
                                {
                                    push(text(id), None, &from);
                                }
                            }
                            "named_imports" => {
                                let mut c3 = k.walk();
                                for s in k
                                    .named_children(&mut c3)
                                    .filter(|s| s.kind() == "import_specifier")
                                {
                                    let Some(name) = s.child_by_field_name("name").map(text) else {
                                        continue;
                                    };
                                    let alias =
                                        s.child_by_field_name("alias").map_or(name.clone(), text);
                                    push(alias, Some(name), &from);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            // `const m = require('./x')`, `const { a, b: c } = require('./x')`
            (_, "variable_declarator") if js => {
                let from = n
                    .child_by_field_name("value")
                    .filter(|v| v.kind() == "call_expression")
                    .filter(|v| {
                        v.child_by_field_name("function")
                            .is_some_and(|f| text(f) == "require")
                    })
                    .and_then(|v| v.child_by_field_name("arguments"))
                    .and_then(|a| {
                        let mut c2 = a.walk();
                        a.named_children(&mut c2).find(|s| s.kind() == "string")
                    })
                    .map(unquote);
                if let (Some(from), Some(target)) = (from, n.child_by_field_name("name")) {
                    match target.kind() {
                        "identifier" => push(text(target), None, &from),
                        "object_pattern" => {
                            let mut c2 = target.walk();
                            for p in target.named_children(&mut c2) {
                                match p.kind() {
                                    "shorthand_property_identifier_pattern" => {
                                        push(text(p), Some(text(p)), &from)
                                    }
                                    "pair_pattern" => {
                                        if let (Some(k), Some(v)) = (
                                            p.child_by_field_name("key"),
                                            p.child_by_field_name("value"),
                                        ) {
                                            push(text(v), Some(text(k)), &from);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        stack.extend(kids);
    }
    out
}

/// `m` in `m.f()`, when the receiver is a bare name.
fn receiver(src: &[u8], node: Node) -> Option<String> {
    let f = node.child_by_field_name("function")?;
    let r = ["object", "operand"]
        .iter()
        .find_map(|k| f.child_by_field_name(k))?;
    (r.kind() == "identifier").then(|| String::from_utf8_lossy(&src[r.byte_range()]).into_owned())
}

/// The crates a Rust file can name: first segments of its `use` lines and of any `a::b` path, the language's
/// own (`std`, `crate`, `self`...) left out.
fn rust_imports(src: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(src);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let heads = text.match_indices("::").filter_map(|(at, _)| {
        let before = &text[..at];
        let start = before
            .char_indices()
            .rev()
            .find(|&(_, c)| !word(c))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let head = &before[start..];
        let lone = !before[..start].ends_with(':');
        (lone && head.starts_with(|c: char| c.is_ascii_lowercase() || c == '_'))
            .then(|| head.to_owned())
    });
    let mut out: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let l = l.strip_prefix("pub ").unwrap_or(l);
            let rest = l
                .strip_prefix("use ")
                .or_else(|| l.strip_prefix("extern crate "))?;
            let first = rest
                .trim_start_matches("::")
                .split([':', ';', ' ', '{'])
                .next()?;
            (!first.is_empty()).then(|| first.to_owned())
        })
        .chain(heads)
        .filter(|h| {
            !matches!(
                h.as_str(),
                "std" | "core" | "alloc" | "crate" | "self" | "super"
            )
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A library copied into the repository, by a JavaScript file's name: a version in it (`jquery-1.7.2.js`) or
/// `.min.js`.
pub fn vendored(path: &str) -> Option<&'static str> {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.strip_suffix(".js")?;
    let stem = stem.strip_suffix(".min").unwrap_or(stem);
    let version = {
        stem.split(['-', '@']).skip(1).any(|v| {
            let v = v.strip_prefix('v').unwrap_or(v);
            v.split('.').count() >= 2
                && v.split('.')
                    .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    (version || file.ends_with(".min.js")).then_some("a library's copy")
}

/// Why a file is listed without being parsed.
pub fn skip_reason(src: &[u8]) -> Option<&'static str> {
    if src.len() > MAX_BYTES {
        return Some("too large");
    }
    let head = String::from_utf8_lossy(&src[..src.len().min(600)]).to_ascii_lowercase();
    if [
        "@generated",
        "do not edit",
        "code generated",
        "auto-generated",
        "autogenerated",
        "automatically generated",
    ]
    .iter()
    .any(|m| head.contains(m))
    {
        return Some("generated");
    }
    // a Qt translation (`.ts`) or any XML that took a code extension
    let first = head.trim_start_matches('\u{feff}').trim_start();
    if ["<?xml", "<!doctype", "<ts ", "<ts>"]
        .iter()
        .any(|x| first.starts_with(x))
    {
        return Some("not code");
    }
    // a template a build fills in (`@DRAW_ARGS@;` on a line of its own)
    if String::from_utf8_lossy(src).lines().any(|l| {
        let t = l.trim_start();
        t.strip_prefix('@').is_some_and(|r| {
            let n = r
                .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
                .unwrap_or(0);
            n > 0 && r[n..].starts_with('@')
        })
    }) {
        return Some("template");
    }
    // a JavaScript bundle a tool assembled: someone else's code, not minified
    if first.starts_with("(function(){function r(e,n,t){")
        || ["webpackbootstrap", "parcelrequire"]
            .iter()
            .any(|m| head.contains(m))
    {
        return Some("bundled");
    }
    let lines = src.iter().filter(|&&b| b == b'\n').count() + 1;
    if src.len() > 2000 && src.len() / lines > 300 {
        return Some("minified");
    }
    None
}

/// Flow types written as TypeScript reads them, byte for byte (names stay where they are): the variance of
/// `+name: T`, `-name: T` and `+[key: K]: T` goes, `opaque type` is a `type`, `{| ... |}` an object, `?T` (may
/// be null) a `T`; spreads lose their `...` (`{...A, b: T}`, `{a: T, ...}`: Flow's open objects), which leaves
/// JavaScript as it was to a reader of names.
/// Outside strings and comments. `None` when there is none.
pub fn flow_as_ts(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = src.to_vec();
    let mut changed = false;
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    // the last byte before `i` that is not a space
    let prev = |i: usize| src[..i].iter().rposition(|b| !b.is_ascii_whitespace());
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        if src[i..].starts_with(b"//") {
            i = src[i..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(src.len(), |e| i + e);
            continue;
        }
        if src[i..].starts_with(b"/*") {
            i = src[i + 2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(src.len(), |e| i + 4 + e);
            continue;
        }
        if matches!(c, b'"' | b'\'' | b'`') {
            let mut j = i + 1;
            while j < src.len() && src[j] != c && (c == b'`' || src[j] != b'\n') {
                j += if src[j] == b'\\' { 2 } else { 1 };
            }
            i = j + 1;
            continue;
        }
        let at_item = || {
            prev(i).is_none_or(|p| matches!(src[p], b'{' | b',' | b';' | b'\n'))
                || src[..i]
                    .iter()
                    .rev()
                    .take_while(|&&b| b != b'\n')
                    .all(|b| b.is_ascii_whitespace())
        };
        match c {
            // `+name:`, `-name?:`, `+name /* note */:`, `+[key: K]: T`
            b'+' | b'-' if at_item() || prev(i).is_some_and(|p| src[p] == b'<') => {
                let e = (i + 1..src.len())
                    .find(|&k| !word(src[k]))
                    .unwrap_or(src.len());
                let mut rest = src[e..]
                    .strip_prefix(b"?")
                    .unwrap_or(&src[e..])
                    .trim_ascii_start();
                while let Some(r) = rest.strip_prefix(b"/*") {
                    let end = r
                        .windows(2)
                        .position(|w| w == b"*/")
                        .map_or(r.len(), |x| x + 2);
                    rest = r[end..].trim_ascii_start();
                }
                // and in type parameters: `<+T>`, `<-I, +O: Bound = D>`
                let param = prev(i).is_some_and(|p| matches!(src[p], b'<' | b','))
                    && e > i + 1
                    && matches!(src.get(e), Some(b'>' | b',' | b':' | b'=' | b' '));
                if (e > i + 1 && rest.starts_with(b":")) || src.get(i + 1) == Some(&b'[') || param {
                    out[i] = b' ';
                    changed = true;
                }
            }
            // `...` alone, or before a name the item ends with (`...A,`); `{...a.b}` stays
            b'.' if src[i..].starts_with(b"...") => {
                let e = (i + 3..src.len())
                    .find(|&k| !word(src[k]))
                    .unwrap_or(src.len());
                let next = src[e..].trim_ascii_start().first().copied();
                if matches!(next, Some(b'}' | b',' | b'|' | b'\n') | None)
                    || src[e..].first() == Some(&b'\n')
                {
                    out[i..i + 3].fill(b' ');
                    changed = true;
                }
                i += 3;
                continue;
            }
            b'{' if src.get(i + 1) == Some(&b'|') => {
                out[i + 1] = b' ';
                changed = true;
            }
            b'|' if src.get(i + 1) == Some(&b'}') => {
                out[i] = b' ';
                changed = true;
            }
            b'?' if prev(i).is_some_and(|p| matches!(src[p], b':' | b'<' | b'|' | b','))
                && src
                    .get(i + 1)
                    .is_some_and(|&b| word(b) || matches!(b, b'(' | b'{' | b'[')) =>
            {
                out[i] = b' ';
                changed = true;
            }
            b'o' if src[i..].starts_with(b"opaque")
                && (i == 0 || !word(src[i - 1]))
                && src[i + 6..].trim_ascii_start().starts_with(b"type ") =>
            {
                out[i..i + 6].fill(b' ');
                changed = true;
                // `opaque type T: Super = ...`: the supertype goes
                let name = i + 6 + (src[i + 6..].len() - src[i + 6..].trim_ascii_start().len()) + 5;
                let name = name + (src[name..].len() - src[name..].trim_ascii_start().len());
                let e = (name..src.len())
                    .find(|&k| !word(src[k]))
                    .unwrap_or(src.len());
                if src.get(e) == Some(&b':')
                    && let Some(eq) = src[e..].iter().position(|&b| b == b'=' || b == b'\n')
                    && src[e + eq] == b'='
                {
                    out[e..e + eq].fill(b' ');
                }
            }
            _ => {}
        }
        i += 1;
    }
    changed.then_some(out)
}

/// A test file by its path: a `test`/`tests`/`__tests__`/`spec` folder, or a test file name.
pub fn is_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let mut parts = lower.split('/').collect::<Vec<_>>();
    let file = parts.pop().unwrap_or_default();
    let stem = file.split('.').next().unwrap_or_default();
    parts
        .iter()
        .any(|p| matches!(*p, "test" | "tests" | "__tests__" | "spec" | "testdata" | "fixtures" | "__fixtures__"))
        || matches!(stem, "test" | "tests")
        || file.ends_with("_test.go")
        || file.starts_with("test_")
        || file.ends_with("_test.py")
        || [".test.", ".spec."].iter().any(|m| file.contains(m))
        // camelCase: Gradle source sets (`src/dockerTest/`, `src/testFixtures/`), Java and C# test classes
        // (`FooTest.java`, `FooTests.cs`, `FooIT.java`)
        || {
            let parts: Vec<&str> = path.split('/').collect();
            let (file, dirs) = parts.split_last().unwrap_or((&"", &[]));
            let stem = file.split('.').next().unwrap_or_default();
            let camel = |w: &str, end: &str| {
                w.len() > end.len()
                    && w.ends_with(end)
                    && w[..w.len() - end.len()].ends_with(|c: char| c.is_ascii_alphanumeric())
            };
            dirs.iter().any(|d| {
                camel(d, "Test") || camel(d, "Tests") || (d.starts_with("test") && d[4..].starts_with(|c: char| c.is_ascii_uppercase()))
            }) || camel(stem, "Test")
                || camel(stem, "Tests")
                || camel(stem, "IT")
        }
}

/// TypeScript: `a < -0.5, "x"` in a call's arguments is taken for type arguments (a number type, a string type)
/// and fails at the `)`. A comparison with a signed number, spaced as one, keeps its meaning to a reader of names
/// with `~` for the sign. Outside strings and comments; `None` when there is none.
fn signed_after_less(src: &[u8]) -> Option<Vec<u8>> {
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        if src[i..].starts_with(b"//") {
            i = src[i..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(src.len(), |e| i + e);
            continue;
        }
        if src[i..].starts_with(b"/*") {
            i = src[i + 2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(src.len(), |e| i + 4 + e);
            continue;
        }
        if matches!(c, b'"' | b'\'' | b'`') {
            let mut j = i + 1;
            while j < src.len() && src[j] != c && (c == b'`' || src[j] != b'\n') {
                j += if src[j] == b'\\' { 2 } else { 1 };
            }
            i = j + 1;
            continue;
        }
        if c == b'<' && i > 0 && src[i - 1] == b' ' && src.get(i + 1) == Some(&b' ') {
            let j = (i + 1..src.len())
                .find(|&k| src[k] != b' ')
                .unwrap_or(src.len());
            if matches!(src.get(j), Some(b'-' | b'+'))
                && src.get(j + 1).is_some_and(u8::is_ascii_digit)
            {
                out.get_or_insert_with(|| src.to_vec())[j] = b'~';
            }
        }
        i += 1;
    }
    out
}

pub fn parse(lang: Lang, src: &[u8], parser: &mut Parser, query: &Query) -> anyhow::Result<Parsed> {
    // C and C++: preprocessor lines inside a list, which the grammar takes nowhere there
    let listed = matches!(lang, Lang::C | Lang::Cpp)
        .then(|| crate::macros::list_directives(src))
        .flatten();
    let src = listed.as_deref().unwrap_or(src);
    let signed = matches!(lang, Lang::TypeScript | Lang::Tsx)
        .then(|| signed_after_less(src))
        .flatten();
    let src = signed.as_deref().unwrap_or(src);
    parser.set_language(&lang.grammar())?;
    let tree = parser
        .parse(src, None)
        .ok_or_else(|| anyhow::anyhow!("parser gave up"))?;
    let root = tree.root_node();
    let mut out = Parsed {
        errors: count_errors(root),
        ..Default::default()
    };
    out.uses = uses(lang, src, root);
    let aliases: std::collections::HashSet<&str> =
        out.uses.iter().map(|u| u.alias.as_str()).collect();
    let names = query.capture_names();
    let mut seen = HashMap::new();
    let mut locals = std::collections::HashSet::new();
    let mut cursor = QueryCursor::new();
    let mut it = cursor.matches(query, root, src);
    while let Some(m) = it.next() {
        let mut name = None;
        let mut tag = None;
        for c in m.captures() {
            let n = names[c.index as usize];
            if n == "local" {
                locals.insert(src[c.node.byte_range()].to_vec());
            } else if n == "name" {
                name = Some(c.node);
            } else if let Some(rest) = n.strip_prefix("definition.") {
                tag = Some((true, rest, c.node));
            } else if let Some(rest) = n.strip_prefix("reference.") {
                tag = Some((false, rest, c.node));
            }
        }
        let (Some(name), Some((def, kind, node))) = (name, tag) else {
            continue;
        };
        let text = String::from_utf8_lossy(&src[name.byte_range()]).into_owned();
        if text.is_empty() {
            continue;
        }
        if def {
            let Some(node) = definition_node(node) else {
                continue;
            };
            // the same node can match two patterns (Rust: method and function): keep the first
            if seen.insert((node.start_byte(), text.clone()), ()).is_some() {
                continue;
            }
            let lines = node.end_position().row - node.start_position().row + 1;
            let body = (lines >= 5 && matches!(kind, "function" | "method"))
                .then(|| body_hash(src, node, &text));
            let (shape, sig) = match body {
                Some(_) => shape(node),
                None => (None, None),
            };
            // under 10 lines, near copies are mostly the same idiom (a `match` to a name, a getter)
            let sig = sig.filter(|_| lines >= 10);
            let frags = if body.is_some() && lines >= 10 {
                fragments(src, node)
            } else {
                Vec::new()
            };
            let public = is_public(lang, src, node, &text);
            out.syms.push(Sym {
                name: text,
                kind: kind.to_owned(),
                line: node.start_position().row as u32 + 1,
                end_line: node.end_position().row as u32 + 1,
                start: node.start_byte(),
                end: node.end_byte(),
                test: lang == Lang::Rust && {
                    let a = rust_attrs(src, node);
                    a.contains("test]") || a.contains("bench]")
                },
                ffi: lang == Lang::Rust && kind == "function" && is_rust_ffi(src, node),
                implicit: is_implicit(lang, src, node),
                public,
                owner: owner(src, node),
                body,
                shape,
                sig,
                frags,
            });
        } else {
            // JavaScript tags `x.f()` by its arguments: the call is around them
            let call = match node.kind() {
                "arguments" => node.parent().unwrap_or(node),
                _ => node,
            };
            let mut kind = ref_kind(kind, call);
            let mut qual = qualifier(src, call);
            // `m.f()` with `m` an import: a call into that module (or a static call on an imported class)
            if kind == "method"
                && qual.is_none()
                && let Some(r) = receiver(src, call).filter(|r| aliases.contains(r.as_str()))
            {
                (kind, qual) = ("call", Some(r));
            }
            out.refs.push(Ref {
                name: text,
                kind: kind.to_owned(),
                qual,
                line: node.start_position().row as u32 + 1,
                src: None,
            });
            // the reference's byte, kept in `line`'s place until attach() runs
            out.refs.last_mut().unwrap().src = Some(node.start_byte());
        }
    }
    // a callback named like a variable or parameter of this file is most likely that variable, and one in capitals
    // (`SYNC`, `MAX_LEN`) a constant or an enum value
    let constant = |n: &str| !n.bytes().any(|b| b.is_ascii_lowercase());
    out.refs.retain(|r| {
        r.kind != "callback" || !(locals.contains(r.name.as_bytes()) || constant(&r.name))
    });
    string_names(src, root, &mut out.refs);
    attach(&mut out);
    mark_rust_tests(lang, src, &mut out);
    out.branches = dead_branches(src, root);
    out.abstracts = abstract_methods(lang, src, root);
    if lang == Lang::Rust {
        out.imports = rust_imports(src);
    }
    Ok(out)
}

/// C and C++ tag a function by its declarator: the definition is the `function_definition` around it. A
/// declarator without one is a prototype (header, class body) and is dropped: the call goes to the definition.
fn definition_node(node: Node) -> Option<Node> {
    if node.kind() != "function_declarator" {
        return Some(node);
    }
    let mut n = node;
    for _ in 0..4 {
        n = n.parent()?;
        match n.kind() {
            "function_definition" => return Some(n),
            "pointer_declarator" | "reference_declarator" | "parenthesized_declarator" => continue,
            _ => return None,
        }
    }
    None
}

/// A call through a value (`x.f()`, `obj.method()`) is told apart from a plain call: its name says less.
fn ref_kind<'a>(kind: &'a str, node: Node) -> &'a str {
    if node.kind() == "macro_invocation" {
        return "macro";
    }
    if kind != "call" && kind != "send" {
        return kind;
    }
    let callee = node
        .child_by_field_name("function")
        .or_else(|| node.child_by_field_name("object"));
    match callee.map(|c| c.kind()) {
        Some(
            "field_expression"
            | "member_expression"
            | "attribute"
            | "selector_expression"
            | "member_access_expression",
        ) => "method",
        // Java's method_invocation names its receiver `object`
        _ if node.kind() == "method_invocation" && node.child_by_field_name("object").is_some() => {
            "method"
        }
        _ => kind,
    }
}

/// The last segment of a path, generics and references set aside: `&mut a::Foo<T>` -> `Foo`.
fn last_segment(text: &str) -> Option<String> {
    let t = text
        .split('<')
        .next()?
        .trim_start_matches(['&', '*'])
        .trim_start_matches("mut ")
        .trim();
    let s = t.rsplit("::").next()?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

/// The type a definition sits in: Rust `impl`/`trait`, a class or struct body, or a C++ `Foo::bar` definition.
fn owner(src: &[u8], node: Node) -> Option<String> {
    let text = |n: Node| String::from_utf8_lossy(&src[n.byte_range()]).into_owned();
    if node.kind() == "function_definition" {
        let mut d = node.child_by_field_name("declarator");
        while let Some(n) = d {
            if n.kind() == "qualified_identifier" {
                return n
                    .child_by_field_name("scope")
                    .and_then(|s| last_segment(&text(s)));
            }
            d = n.child_by_field_name("declarator");
        }
    }
    let mut n = node.parent();
    for _ in 0..4 {
        let p = n?;
        let field = match p.kind() {
            "impl_item" => "type",
            "trait_item"
            | "class_specifier"
            | "struct_specifier"
            | "class_definition"
            | "class_declaration"
            | "class"
            | "interface_declaration"
            | "struct_declaration" => "name",
            _ => {
                n = p.parent();
                continue;
            }
        };
        return p
            .child_by_field_name(field)
            .and_then(|t| last_segment(&text(t)));
    }
    None
}

/// `Foo` in `Foo::new()` (Rust) or `ns::f()` (C++); `Self` for a call on `self` or `this`.
fn qualifier(src: &[u8], node: Node) -> Option<String> {
    let text = |n: Node| String::from_utf8_lossy(&src[n.byte_range()]).into_owned();
    let receiver = match node.child_by_field_name("function") {
        Some(f) => ["value", "argument", "object", "operand"]
            .iter()
            .find_map(|k| f.child_by_field_name(k)),
        // Java: method_invocation names its receiver `object`
        None => node.child_by_field_name("object"),
    };
    if receiver.is_some_and(|r| matches!(text(r).as_str(), "self" | "this" | "Self")) {
        return Some("Self".into());
    }
    // `.map(Foo::bar)`: a function passed by its path
    let f = match node.kind() {
        "scoped_identifier" => node,
        _ => node.child_by_field_name("function")?,
    };
    let path = match f.kind() {
        "scoped_identifier" => f.child_by_field_name("path")?,
        "qualified_identifier" => f.child_by_field_name("scope")?,
        _ => return None,
    };
    last_segment(&String::from_utf8_lossy(&src[path.byte_range()]))
}

/// The definition's text up to its body.
fn head(src: &[u8], node: Node) -> String {
    let end = src[node.byte_range()]
        .iter()
        .position(|&b| b == b'{')
        .unwrap_or(0);
    String::from_utf8_lossy(&src[node.start_byte()..node.start_byte() + end]).into_owned()
}

/// Up to `n` bytes before the definition: its attributes and annotations.
fn before(src: &[u8], node: Node, n: usize) -> String {
    String::from_utf8_lossy(&src[node.start_byte().saturating_sub(n)..node.start_byte()])
        .into_owned()
}

/// The attributes and comments right above a Rust item (`#[test]`, `#[ignore = "..."]`, `/// doc`), however many.
fn rust_attrs(src: &[u8], node: Node) -> String {
    let mut first = node;
    while let Some(p) = first.prev_sibling().filter(|p| {
        matches!(
            p.kind(),
            "attribute_item" | "line_comment" | "block_comment"
        )
    }) {
        first = p;
    }
    String::from_utf8_lossy(&src[first.start_byte()..node.start_byte()]).into_owned()
}

/// `extern "C" fn` or `#[no_mangle]`: callable by name from C or C++.
fn is_rust_ffi(src: &[u8], node: Node) -> bool {
    head(src, node).contains("extern \"") || rust_attrs(src, node).contains("no_mangle")
}

/// The names of the methods an interface or a base class declares for others to implement.
fn abstract_methods(lang: Lang, src: &[u8], root: Node) -> Vec<String> {
    let text = |n: Node| String::from_utf8_lossy(&src[n.byte_range()]).into_owned();
    let mut out: Vec<String> = Vec::new();
    let mut c = root.walk();
    'walk: loop {
        let n = c.node();
        let has = |kind: &str| {
            let mut w = n.walk();
            n.children(&mut w).any(|k| {
                k.kind() == kind || (k.kind().starts_with("modifier") && text(k).contains(kind))
            })
        };
        let inside = |kind: &str| {
            std::iter::successors(n.parent(), |p| p.parent())
                .take(3)
                .any(|p| p.kind() == kind)
        };
        let name = match (lang, n.kind()) {
            (Lang::Go, "method_elem") => n.child_by_field_name("name"),
            (Lang::TypeScript | Lang::Tsx, "method_signature" | "abstract_method_signature") => {
                n.child_by_field_name("name")
            }
            (Lang::Java, "method_declaration") if inside("interface_body") || has("abstract") => {
                n.child_by_field_name("name")
            }
            (Lang::CSharp, "method_declaration")
                if inside("interface_declaration") || has("abstract") || has("virtual") =>
            {
                n.child_by_field_name("name")
            }
            (Lang::Cpp, "field_declaration" | "function_definition" | "declaration")
                if has("virtual") =>
            {
                // the declarator's innermost name: `virtual void f(int) const = 0;`
                let mut d = n.child_by_field_name("declarator");
                while let Some(x) =
                    d.filter(|x| !x.kind().contains("identifier") && x.kind() != "destructor_name")
                {
                    d = x.child_by_field_name("declarator");
                }
                d
            }
            (Lang::Python, "decorated_definition")
                if text(n).trim_start().starts_with("@abstractmethod")
                    || text(n).contains("@abc.abstractmethod") =>
            {
                n.child_by_field_name("definition")
                    .and_then(|d| d.child_by_field_name("name"))
            }
            _ => None,
        };
        if let Some(m) = name {
            let m = text(m);
            if !out.contains(&m) {
                out.push(m);
            }
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'walk;
            }
        }
    }
    out
}

/// Annotations and attributes that only note something about a method: any other says a framework calls it
/// (`@Override` included: the base class does).
const NOTES: &[&str] = &[
    "AggressiveInlining",
    "AllowNull",
    "Beta",
    "CLSCompliant",
    "CanIgnoreReturnValue",
    "CheckForNull",
    "CheckReturnValue",
    "Conditional",
    "Contract",
    "DebuggerHidden",
    "DebuggerNonUserCode",
    "DebuggerStepThrough",
    "Deprecated",
    "DoesNotReturn",
    "DynamicDependency",
    "DynamicallyAccessedMembers",
    "EditorBrowsable",
    "ExcludeFromCodeCoverage",
    "Experimental",
    "ForOverride",
    "FunctionalInterface",
    "GuardedBy",
    "GwtCompatible",
    "GwtIncompatible",
    "InlineMe",
    "J2ObjCIncompatible",
    "J2ktIncompatible",
    "MaybeNull",
    "MaybeNullWhen",
    "MethodImpl",
    "MustBeClosed",
    "NonNull",
    "Nonnull",
    "NotNull",
    "NotNullIfNotNull",
    "NotNullWhen",
    "Nullable",
    "Obsolete",
    "ParametricNullness",
    "Pure",
    "RequiresUnreferencedCode",
    "SafeVarargs",
    "SkipLocalsInit",
    "SupportedOSPlatform",
    "SuppressMessage",
    "SuppressWarnings",
    "UnsupportedOSPlatform",
    "VisibleForTesting",
];

/// A Java annotation or a C# attribute on the method that is not one of [`NOTES`].
fn annotated(src: &[u8], node: Node) -> bool {
    let mut c = node.walk();
    node.children(&mut c).any(|k| {
        let mut w = k.walk();
        let marks: Vec<Node> = match k.kind() {
            "modifiers" => k
                .children(&mut w)
                .filter(|a| a.kind().ends_with("annotation"))
                .collect(),
            "attribute_list" => k
                .children(&mut w)
                .filter(|a| a.kind() == "attribute")
                .collect(),
            _ => return false,
        };
        marks.into_iter().any(|a| {
            let name = a
                .child_by_field_name("name")
                .map(|n| String::from_utf8_lossy(&src[n.byte_range()]).into_owned())
                .unwrap_or_default();
            let name = name.rsplit('.').next().unwrap_or(&name);
            let name = name.strip_suffix("Attribute").unwrap_or(name);
            !name.is_empty() && !NOTES.contains(&name)
        })
    })
}

/// A function Java calls by its name (JNI): `Java_<class>_<method>`, `JNI_OnLoad`, `JNI_OnUnload`.
fn jni(head: &str) -> bool {
    head.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|w| w.starts_with("Java_") || w == "JNI_OnLoad" || w == "JNI_OnUnload")
}

/// An exported Go method on an unexported type (`func (fs *noOpFs) Chown(...)`): outside its package it can only
/// be called through an interface, often a library's (`afero.Fs`); inside it, by its name, which carto sees.
fn go_hidden_type_method(src: &[u8], node: Node) -> bool {
    node.kind() == "method_declaration"
        && exported(src, node)
        && node
            .child_by_field_name("receiver")
            .and_then(|r| {
                // the receiver's type name: `(fs *noOpFs)`, `(p provider[T])`
                let t = String::from_utf8_lossy(&src[r.byte_range()]).into_owned();
                let t = t.trim_matches(|c| c == '(' || c == ')').trim();
                let t = t.rsplit([' ', '*']).next()?.split('[').next()?.to_owned();
                t.chars().next()
            })
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
}

/// A JS/TS method of a class that extends or implements a type imported from a package
/// (`class W extends WidgetType`, `implements ts.LanguageServiceHost`): that package calls it.
fn from_package_class(src: &[u8], node: Node) -> bool {
    let text = |n: Node| String::from_utf8_lossy(&src[n.byte_range()]).into_owned();
    let Some(class) = node
        .parent()
        .filter(|b| b.kind() == "class_body")
        .and_then(|b| b.parent())
    else {
        return false;
    };
    let mut c = class.walk();
    let Some(heritage) = class
        .children(&mut c)
        .find(|h| h.kind() == "class_heritage")
    else {
        return false;
    };
    // the first name of each type it extends or implements: `ts` in `ts.LanguageServiceHost`
    let named: Vec<String> = text(heritage)
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '.'))
        .filter(|w| !matches!(*w, "extends" | "implements" | ""))
        .filter_map(|w| w.split('.').next().map(str::to_owned))
        .collect();
    // the names this file imports from a package (not `./x`, `../x`, `/x`)
    let mut root = class;
    while let Some(p) = root.parent() {
        root = p;
    }
    let mut c = root.walk();
    root.children(&mut c)
        .filter(|s| s.kind() == "import_statement")
        .filter(|s| {
            s.child_by_field_name("source").is_some_and(|f| {
                let f = text(f);
                let f = f.trim_matches(|c| c == '"' || c == '\'' || c == '`');
                !(f.starts_with('.') || f.starts_with('/'))
            })
        })
        .any(|s| {
            let mut stack = vec![s];
            while let Some(n) = stack.pop() {
                if n.kind() == "identifier" && named.contains(&text(n)) {
                    return true;
                }
                if n.kind() != "string" {
                    let mut c = n.walk();
                    stack.extend(n.named_children(&mut c));
                }
            }
            false
        })
}

/// A Go definition whose name starts with a capital: exported.
fn exported(src: &[u8], node: Node) -> bool {
    node.child_by_field_name("name")
        .is_some_and(|n| src[n.start_byte()].is_ascii_uppercase())
}

/// A module-level Python function the module itself looks up among its names: it reads `globals()` or `vars()`
/// and checks `.startswith('bench_')` with a prefix of the function's name.
fn found_by_prefix(src: &[u8], node: Node) -> bool {
    let top = std::iter::successors(node.parent(), |p| p.parent())
        .find(|p| p.kind() != "decorated_definition")
        .is_some_and(|p| p.kind() == "module");
    let Some(name) = node.child_by_field_name("name") else {
        return false;
    };
    let name = &src[name.byte_range()];
    let has = |w: &[u8]| src.windows(w.len()).any(|x| x == w);
    top && (has(b"globals()") || has(b"vars()"))
        && src
            .windows(11)
            .enumerate()
            .filter(|(_, w)| *w == b"startswith(")
            .any(|(i, _)| {
                let rest = &src[i + 11..];
                let Some(&q) = rest.first().filter(|q| matches!(q, b'\'' | b'"')) else {
                    return false;
                };
                let lit = rest[1..]
                    .split(|&b| b == q || b == b'\n')
                    .next()
                    .unwrap_or(b"");
                !lit.is_empty() && name.starts_with(lit)
            })
}

/// A file mage builds (`//go:build mage`): its exported functions are targets run by name.
fn magefile(src: &[u8]) -> bool {
    String::from_utf8_lossy(&src[..src.len().min(2000)])
        .lines()
        .any(|l| matches!(l.trim(), "//go:build mage" | "// +build mage"))
}

fn is_implicit(lang: Lang, src: &[u8], node: Node) -> bool {
    match lang {
        // fn in `impl Trait for Type { ... }`
        Lang::Rust => node
            .parent()
            .and_then(|b| b.parent())
            .is_some_and(|i| i.kind() == "impl_item" && i.child_by_field_name("trait").is_some()),
        Lang::Cpp | Lang::CSharp => {
            let h = head(src, node);
            // `[HttpGet]`, `[Fact]`: an attribute other than a note says a framework calls it; `Java_...`: Java does
            h.contains("override")
                || (lang == Lang::CSharp && annotated(src, node))
                || jni(&h)
                || h.contains("__attribute__((constructor")
                || h.contains("__attribute__((destructor")
        }
        // run before main by the C runtime
        Lang::C => {
            let h = head(src, node);
            h.contains("__attribute__((constructor")
                || h.contains("__attribute__((destructor")
                || jni(&h)
        }
        // `//export f` (cgo) and `//go:linkname f`: called by name from C or from another package
        Lang::Go => {
            // the directive is the line right above the function
            let b = before(src, node, 200);
            let above = b.trim_end().lines().last().unwrap_or("").trim_start();
            above.starts_with("//export ")
                || above.starts_with("//go:linkname ")
                || go_hidden_type_method(src, node)
                || (node.kind() == "function_declaration" && exported(src, node) && magefile(src))
        }
        // a decorator registers the function with a framework (`@app.route`, `@pytest.fixture`, `@click.command`);
        // or the module finds it by its name (`for n in globals(): if n.startswith('bench_')`)
        Lang::Python => {
            found_by_prefix(src, node)
                || node
                    .parent()
                    .filter(|p| p.kind() == "decorated_definition")
                    .is_some_and(|p| {
                        let mut c = p.walk();
                        p.children(&mut c)
                            .filter(|d| d.kind() == "decorator")
                            .any(|d| {
                                let t = String::from_utf8_lossy(&src[d.byte_range()]);
                                !matches!(t.trim(), "@staticmethod" | "@classmethod" | "@property")
                                    && !t.contains(".setter")
                            })
                    })
        }
        // an annotation other than a note (`@Bean`, `@Test`, `@GetMapping`): a framework calls it
        // and a getter or setter of a class a framework binds (`@ConfigurationProperties`, `@Entity`)
        Lang::Java => {
            annotated(src, node) || {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| String::from_utf8_lossy(&src[n.byte_range()]).into_owned())
                    .unwrap_or_default();
                let accessor = ["get", "set", "is"].iter().any(|p| {
                    name.strip_prefix(p)
                        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_uppercase()))
                });
                accessor
                    && std::iter::successors(node.parent(), |p| p.parent())
                        .filter(|p| {
                            p.kind() == "class_declaration" || p.kind() == "record_declaration"
                        })
                        .any(|c| annotated(src, c))
            }
        }
        // `(function name() { ... })(...)`: called where it is written; `(function name() { ... })` alone at the
        // top of a file: the file's value, called by whoever evaluates it
        // A named function expression (`return function onClick() {...}`): its name is seen only inside it, the
        // function is a value. A function in an object literal that is returned, passed or exported
        // (`return { onCancel: () => ... }`): reached through that object.
        // A function stored on another object (`task.onPassword = (cb) => ...`): its owner calls it; not a
        // `prototype` method nor an export, which are called by name. A method with a decorator that takes
        // arguments (`@command('git.fetch')`, `@HostListener('click')`): registered by it.
        Lang::JavaScript | Lang::TypeScript | Lang::Tsx => {
            node.kind() == "function_expression"
                || (node.kind() == "assignment_expression"
                    && node
                        .child_by_field_name("left")
                        .and_then(|l| l.child_by_field_name("object"))
                        .is_some_and(|o| {
                            let t = String::from_utf8_lossy(&src[o.byte_range()]);
                            !(t.ends_with("prototype") || t == "exports" || t == "module.exports")
                        }))
                || (node.kind() == "method_definition" && from_package_class(src, node))
                || (node.kind() == "method_definition" && {
                    let mut p = node.prev_named_sibling();
                    let mut called = false;
                    while let Some(d) = p.filter(|d| d.kind() == "decorator") {
                        called |= d
                            .named_child(0)
                            .is_some_and(|c| c.kind() == "call_expression");
                        p = d.prev_named_sibling();
                    }
                    called
                })
                || (matches!(node.kind(), "pair" | "method_definition")
                    && node
                        .parent()
                        .filter(|o| o.kind() == "object")
                        .and_then(|o| o.parent())
                        .is_some_and(|p| p.kind() != "variable_declarator"))
        }
        _ => false,
    }
}

fn is_public(lang: Lang, src: &[u8], node: Node, name: &str) -> bool {
    match lang {
        Lang::Rust => {
            let mut c = node.walk();
            node.children(&mut c)
                .any(|k| k.kind() == "visibility_modifier")
        }
        Lang::Go => name.starts_with(|c: char| c.is_uppercase()),
        Lang::JavaScript | Lang::TypeScript | Lang::Tsx => {
            std::iter::successors(node.parent(), |p| p.parent())
                .take(3)
                .any(|p| p.kind() == "export_statement")
        }
        Lang::Java | Lang::CSharp => {
            let h = head(src, node);
            h.contains("public ") || h.contains("protected ")
        }
        _ => false,
    }
}

/// MinHash size: 32 values, read in 8 bands of 4 by `query::dupes`.
pub const SIG: usize = 32;
/// Fewer tokens than this: too small to call two functions copies of each other.
const MIN_TOKENS: usize = 40;

/// A function's tokens with names and values set aside (`$I`, `$L`), comments dropped: its shape hash, and
/// the MinHash of its 5-token shingles.
fn shape(node: Node) -> (Option<String>, Option<Vec<u8>>) {
    let mut toks: Vec<&str> = Vec::new();
    let mut c = node.walk();
    'walk: loop {
        let n = c.node();
        let kind = n.kind();
        let leaf = n.child_count() == 0;
        // a closure or a struct literal (`func_literal`, `composite_literal`) is code to compare, not a value
        let value =
            (kind.contains("literal") && !kind.starts_with("func") && !kind.starts_with("compo"))
                || kind.contains("string")
                || kind.contains("number")
                || kind == "char";
        if kind.contains("comment") {
        } else if value {
            toks.push("$L");
        } else if leaf {
            toks.push(if kind.contains("identifier") {
                "$I"
            } else {
                kind
            });
        }
        if !value && !kind.contains("comment") && c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() || c.node() == node {
                break 'walk;
            }
        }
    }
    if toks.len() < MIN_TOKENS {
        return (None, None);
    }
    let shape = blake3::hash(toks.join(" ").as_bytes()).to_hex()[..16].to_owned();
    // a table written as code (`match self { A => "a", B => "b", ... }`) repeats itself: every such function
    // would look like every other, so it gets no signature
    let grams: std::collections::HashSet<&[&str]> = toks.windows(5).collect();
    if grams.len() * 2 < toks.len() {
        return (Some(shape), None);
    }
    let mut sig = [u32::MAX; SIG];
    for w in toks.windows(5) {
        let h = blake3::hash(w.join(" ").as_bytes());
        let x = u64::from_le_bytes(h.as_bytes()[..8].try_into().unwrap());
        for (i, m) in sig.iter_mut().enumerate() {
            // splitmix64 of x and the function's index: SIG independent hashes from one
            let mut z = x ^ (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            *m = (*m).min((z ^ (z >> 31)) as u32);
        }
    }
    (
        Some(shape),
        Some(sig.iter().flat_map(|v| v.to_le_bytes()).collect()),
    )
}

/// One reading of a file from several (`#if` halves read apart): the one with the fewest errors, plus the
/// definitions and references only the others hold. Lines and bytes are the same in all of them.
pub fn merge(mut readings: Vec<Parsed>) -> Parsed {
    readings.sort_by_key(|p| p.errors);
    let mut it = readings.into_iter();
    let mut base = it.next().unwrap_or_default();
    for other in it {
        let mut at: HashMap<(String, u32), usize> = base
            .syms
            .iter()
            .enumerate()
            .map(|(i, s)| ((s.name.clone(), s.line), i))
            .collect();
        let mut index = Vec::with_capacity(other.syms.len());
        for s in other.syms {
            let key = (s.name.clone(), s.line);
            let i = *at.entry(key).or_insert_with(|| {
                base.syms.push(s);
                base.syms.len() - 1
            });
            index.push(i);
        }
        let seen: std::collections::HashSet<(String, u32, String)> = base
            .refs
            .iter()
            .map(|r| (r.name.clone(), r.line, r.kind.clone()))
            .collect();
        for mut r in other.refs {
            if !seen.contains(&(r.name.clone(), r.line, r.kind.clone())) {
                r.src = r.src.map(|i| index[i]);
                base.refs.push(r);
            }
        }
        for a in other.abstracts {
            if !base.abstracts.contains(&a) {
                base.abstracts.push(a);
            }
        }
        for u in other.uses {
            if !base.uses.iter().any(|b| b.alias == u.alias) {
                base.uses.push(u);
            }
        }
    }
    base
}

/// Tokens in a run that a copied fragment shares at least, and the winnowing window: any shared run of
/// `FRAG_TOKENS + FRAG_WINDOW - 1` tokens leaves a fingerprint in both functions.
const FRAG_TOKENS: usize = 40;
const FRAG_WINDOW: usize = 24;
/// The same with local names set aside, longer: a renamed fragment is told from a common idiom by its length.
const RENAMED_TOKENS: usize = 48;

/// Winnowed fingerprints of a body's runs of tokens, each with the lines it spans: runs of `FRAG_TOKENS` with
/// names kept and values set aside (even hashes), then runs of `RENAMED_TOKENS` where the local names (an
/// identifier not called) only count by where they first appear in the run (odd hashes).
fn fragments(src: &[u8], node: Node) -> Vec<(i64, u32, u32)> {
    // each token: its hash, its line, and whether it is a local name
    let mut toks: Vec<(u64, u32, bool)> = Vec::new();
    // and whether it is a name at all
    let mut named: Vec<bool> = Vec::new();
    let fnv = |b: &[u8]| {
        b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| {
            (h ^ x as u64).wrapping_mul(0x100_0000_01b3)
        })
    };
    let mut c = node.walk();
    'walk: loop {
        let n = c.node();
        let kind = n.kind();
        let value =
            (kind.contains("literal") && !kind.starts_with("func") && !kind.starts_with("compo"))
                || kind.contains("string")
                || kind.contains("number")
                || kind == "char";
        let row = n.start_position().row as u32 + 1;
        if kind.contains("comment") {
        } else if value {
            toks.push((fnv(b"$L"), row, false));
            named.push(false);
        } else if n.child_count() == 0 {
            let t = if kind.contains("identifier") {
                &src[n.byte_range()]
            } else {
                kind.as_bytes()
            };
            // a local name: a plain identifier, not a part of a path (`Rmw::Add`, `ns::f`)
            let path = kind == "identifier"
                && n.parent().is_some_and(|p| {
                    let k = p.kind();
                    k.contains("scoped") || k.contains("qualified") || k.contains("path")
                });
            toks.push((fnv(t), row, kind == "identifier" && !path));
            named.push(kind.contains("identifier"));
        }
        if !value && !kind.contains("comment") && c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() || c.node() == node {
                break 'walk;
            }
        }
    }
    // a name followed by `(` is called: a function, kept
    let open = fnv(b"(");
    for i in 0..toks.len().saturating_sub(1) {
        if toks[i + 1].0 == open {
            toks[i].2 = false;
        }
    }
    let mix = |h: u64, t: u64| h.rotate_left(5) ^ t;
    let exact: Vec<u64> = toks
        .windows(FRAG_TOKENS)
        .map(|w| w.iter().fold(0u64, |h, t| mix(h, t.0)))
        .collect();
    let renamed: Vec<u64> = toks
        .windows(RENAMED_TOKENS)
        .map(|w| {
            let mut seen: Vec<u64> = Vec::new();
            let mut reused = 0;
            let h = w.iter().fold(0u64, |h, t| {
                if !t.2 {
                    return mix(h, t.0);
                }
                let at = match seen.iter().position(|&s| s == t.0) {
                    Some(at) => {
                        reused += 1;
                        at
                    }
                    None => {
                        seen.push(t.0);
                        seen.len() - 1
                    }
                };
                mix(h, 0x5eed ^ at as u64)
            });
            // code uses its names again; a list of distinct names (a `switch` of constants) does not
            if reused >= RENAMED_TOKENS / 12 {
                h
            } else {
                u64::MAX
            }
        })
        .collect();
    // a run with few names is a table of values, not code: set aside
    let count = |flag: &dyn Fn(usize) -> bool| {
        let mut sums = vec![0usize; toks.len() + 1];
        for i in 0..toks.len() {
            sums[i + 1] = sums[i] + flag(i) as usize;
        }
        sums
    };
    let names = count(&|i| named[i]);
    let locals = count(&|i| toks[i].2);
    let keep = |grams: Vec<u64>, sums: &[usize], len: usize, least: usize| -> Vec<u64> {
        grams
            .into_iter()
            .enumerate()
            .map(|(i, g)| {
                if sums[i + len] - sums[i] >= least {
                    g
                } else {
                    u64::MAX
                }
            })
            .collect()
    };
    let exact = keep(exact, &names, FRAG_TOKENS, FRAG_TOKENS / 8);
    let renamed = keep(renamed, &locals, RENAMED_TOKENS, RENAMED_TOKENS / 6);
    let mut out = winnow(&exact, &toks, FRAG_TOKENS, 0);
    out.extend(winnow(&renamed, &toks, RENAMED_TOKENS, 1));
    out
}

/// The rightmost smallest hash of each window of `FRAG_WINDOW` runs, with the lines its run spans; `parity` is
/// the hash's last bit.
fn winnow(
    grams: &[u64],
    toks: &[(u64, u32, bool)],
    len: usize,
    parity: u64,
) -> Vec<(i64, u32, u32)> {
    // a run set aside stays the largest: never picked unless its whole window is set aside
    let grams: Vec<u64> = grams
        .iter()
        .map(|&g| match g {
            u64::MAX => g,
            _ => (g.wrapping_mul(0x9E37_79B9_7F4A_7C15) & !1 & !(1 << 63)) | parity,
        })
        .collect();
    let mut out = Vec::new();
    let mut last = usize::MAX;
    for (s, w) in grams.windows(FRAG_WINDOW).enumerate() {
        let i = s + w
            .iter()
            .enumerate()
            .rev()
            .min_by_key(|(_, h)| **h)
            .map_or(0, |(i, _)| i);
        if i != last && grams[i] != u64::MAX {
            last = i;
            out.push((grams[i] as i64, toks[i].1, toks[i + len - 1].1));
        }
    }
    out
}

fn body_hash(src: &[u8], node: Node, name: &str) -> String {
    let text = String::from_utf8_lossy(&src[node.byte_range()]);
    let text = text.replacen(name, "", 1);
    let squeezed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    blake3::hash(squeezed.as_bytes()).to_hex()[..16].to_owned()
}

fn count_errors(root: Node) -> u32 {
    let mut n = 0;
    let mut cursor = root.walk();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.is_error() || node.is_missing() {
            n += 1;
            continue;
        }
        if node.has_error() {
            stack.extend(node.children(&mut cursor));
        }
    }
    n
}

/// Each reference's source: the innermost definition whose bytes hold it.
/// String literals that read as a function's name (`"stage_fetch"`, `"runAll"`): a call by name (`register`,
/// `getattr`, a handler table), kept as a weak `string` reference. Only names of two words or more: `"name"` or
/// `"open"` say nothing.
fn string_names(src: &[u8], root: Node, out: &mut Vec<Ref>) {
    let mut c = root.walk();
    'walk: loop {
        let n = c.node();
        let stringy = n.kind().contains("string");
        if stringy && n.byte_range().len() <= 66 {
            let text = String::from_utf8_lossy(&src[n.byte_range()]);
            let word = text
                .trim_start_matches(|ch: char| "rRbBfFuU@$".contains(ch))
                .trim_matches(|ch: char| ch == '"' || ch == '\'' || ch == '`');
            if name_like(word) {
                out.push(Ref {
                    name: word.to_owned(),
                    kind: "string".to_owned(),
                    qual: None,
                    line: n.start_position().row as u32 + 1,
                    // the reference's byte, kept until attach() runs
                    src: Some(n.start_byte()),
                });
            }
        }
        if !stringy && c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'walk;
            }
        }
    }
}

fn name_like(w: &str) -> bool {
    let b = w.as_bytes();
    w.len() >= 5
        && b[0].is_ascii_alphabetic()
        && b.iter().all(|&x| x.is_ascii_alphanumeric() || x == b'_')
        && b.iter().any(u8::is_ascii_lowercase)
        && (w.contains('_')
            || b.windows(2)
                .any(|p| p[0].is_ascii_lowercase() && p[1].is_ascii_uppercase()))
}

fn attach(p: &mut Parsed) {
    let mut order: Vec<usize> = (0..p.syms.len()).collect();
    order.sort_by_key(|&i| (p.syms[i].start, std::cmp::Reverse(p.syms[i].end)));
    for r in &mut p.refs {
        let at = r.src.take().unwrap_or(0);
        r.src = order
            .iter()
            .filter(|&&i| p.syms[i].start <= at && at < p.syms[i].end)
            .min_by_key(|&&i| p.syms[i].end - p.syms[i].start)
            .copied();
    }
}

/// Rust: what sits in a `mod tests`/`mod test` (or a module under `#[cfg(test)]`) is test code.
fn mark_rust_tests(lang: Lang, src: &[u8], p: &mut Parsed) {
    if lang != Lang::Rust {
        return;
    }
    let spans: Vec<(usize, usize)> = p
        .syms
        .iter()
        .filter(|s| {
            s.kind == "module"
                && (matches!(s.name.as_str(), "tests" | "test")
                    || String::from_utf8_lossy(&src[s.start.saturating_sub(40)..s.start])
                        .contains("cfg(test)"))
        })
        .map(|s| (s.start, s.end))
        .collect();
    for s in &mut p.syms {
        if spans.iter().any(|&(a, b)| a <= s.start && s.end <= b) {
            s.test = true;
        }
    }
}

/// Repository-relative path with `/` separators.
pub fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_imports_are_path_heads() {
        let src = "use alpha::x;\nextern crate beta;\nfn f() { gamma::m::g(); Vec::new(); std::mem::take(&mut 1); }\n// é→::z\n";
        assert_eq!(rust_imports(src.as_bytes()), ["alpha", "beta", "gamma"]);
    }

    #[test]
    fn qt_headers() {
        let src = "QT_BEGIN_NAMESPACE\nclass QMenu;\nQT_END_NAMESPACE\nclass Dialog : public QDialog\n{\n    Q_OBJECT\n    Q_PROPERTY(int size READ size NOTIFY sizeChanged)\n\npublic:\n    int size() const;\n\npublic Q_SLOTS:\n    void done(int r);\n\nQ_SIGNALS:\n    void sizeChanged();\n\nprivate Q_SLOTS:\n    void on_ok_clicked() { Q_EMIT sizeChanged(); QMetaObject::invokeMethod(this, \"done\", Q_ARG(QMap<int, int>, m), Q_ARG(int, 1)); }\n};\n";
        let blank = crate::macros::Blank::new(std::iter::empty(), &[]);
        let out = blank.apply(src.as_bytes()).unwrap();
        let p = run(Lang::Cpp, std::str::from_utf8(&out).unwrap());
        assert_eq!(p.errors, 0);
        let names: Vec<&str> = p.syms.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"on_ok_clicked"), "{names:?}");
    }

    /// `src` as carto reads a C or C++ file: the macros of `defines` blanked, then expanded.
    fn read_c(lang: Lang, defines: &str, src: &str) -> (String, Parsed) {
        let blank = crate::macros::Blank::new([defines.as_bytes()].into_iter(), &[]);
        let expand = crate::macros::Expander::new([defines.as_bytes()].into_iter(), &[]);
        let b = blank
            .apply(src.as_bytes())
            .unwrap_or(src.as_bytes().to_vec());
        let e = expand
            .apply(&b)
            .map(|e| blank.apply(&e).unwrap_or(e))
            .unwrap_or(b);
        let text = String::from_utf8(e).unwrap();
        let p = run(lang, &text);
        (text, p)
    }

    #[test]
    fn cpp_the_grammar_refuses_more() {
        // a test header that defines a subcase twice, one per counter macro; a calling convention in a macro of the
        // file's own, a real macro of the same name elsewhere
        let defines = "#define CAT_(a, b) a##b\n#define CAT(a, b) CAT_(a, b)\n#ifdef __COUNTER__\n#define ANON(x) CAT(x, __COUNTER__)\n#else\n#define ANON(x) CAT(x, __LINE__)\n#endif\n#define SUBCASE(n) if (const Sub & ANON(SUB_) = Sub(n))\n";
        let src = "#ifdef _WIN32\n#define CALL __cdecl\n#else\n#define CALL\n#endif\n\
                   enum : uint32_t { A, B };\n\
                   using Ptr = Id Defs::*;\n\
                   void* operator new[](size_t n) { return operator new(n); }\n\
                   template class Box<int>;\n\
                   #include <vector>\nSTUB_ALL\n\
                   static_assert(offsetof(union u, a.b) == 0, \"x\");\n\
                   static _Thread_local int tl;\n\
                   static _Atomic(const char *) word;\n\
                   int CALL model(void* p, bool* = nullptr) {\n  using a::b, c::d;\n  x = 1, y += 2, z <<= 1;\n  S s{.target{pc}, .n = 1};\n  auto r = R\"(a \"(\" b)\";\n  SUBCASE(\"one\") { go(); }\n  return p ? 1 : throw std::runtime_error(\"x\");\n}\n";
        let (text, p) = read_c(Lang::Cpp, defines, src);
        assert_eq!(p.errors, 0, "{text}");
        assert!(names(&p).contains(&"model"), "{:?}", names(&p));
        assert!(p.refs.iter().any(|r| r.name == "go"));
    }

    #[test]
    fn pieces_a_build_includes() {
        // the piece closes the function, opens a namespace, or stands for a value; a header leaves a namespace open
        let src = "void f(int x) {\n  if (x) {\n#include \"cut/a.inc\"\n}\n\
                   #include \"cut/b.inc\"\n}  // namespace\n\
                   int g() {\n  auto r =\n#include \"cut/c.inc\"\n  ;\n  return\n#include \"cut/d.inc\"\n    , 1);\n}\n\
                   static int h(int w) {\n#include \"cut/e.inc\"\nstatic int k(void) { return h(1); }\n\
                   namespace open {\nint m() { return 0; }\n";
        let (text, p) = read_c(Lang::Cpp, "", src);
        assert_eq!(p.errors, 0, "{text}");
        let n = names(&p);
        assert!(
            ["f", "g", "h", "k", "m"].iter().all(|x| n.contains(x)),
            "{n:?}"
        );
    }

    #[test]
    fn fifth_pass() {
        // a directive's comment that runs on to the next line, a note before a `\` in a macro's list, a lone
        // macro call and a block macro, calls through member pointers, `decltype(x){}`, a lambda in a comma list,
        // pieces that end with a name, a declaration's head or a function's head
        let src = "extern \"C\" {\n#define N 8 /* a note\n   that goes on) */\n\
                   #define KEYS \\\n  {1, 2}, /* a */ \\\n  {3, 4}, /* b, c */ \\\n  {5, 6}\n\
                   DEFINE_HANDLE(Map)\nint f(void);\n\
                   #include \"cut/sig.inc\"\n);\n\
                   const bool hook = (on_start = [] { go(); }, true);\n\
                   int g(S *s) {\n  SCOPE_EXIT {\n    done();\n  };\n  (this->*s->f)(1);\n  plan = decltype(plan){};\n  return Shader::\n#include \"cut/name.inc\"\n  ;\n}\n\
                   }\n\
                   #include \"cut/head.inc\"\n    lo = 1, hi = 2;\n    return true;\n}\n";
        let (text, p) = read_c(Lang::Cpp, "", src);
        assert_eq!(p.errors, 0, "{text}");
        let n = names(&p);
        assert!(["g", "head"].iter().all(|x| n.contains(x)), "{n:?}");
        assert!(p.refs.iter().any(|r| r.name == "done"));
        // the halves of an `#if`: the `#else` line's comment goes on over two lines
        let src = "int f(void) {\n#ifdef _WIN32\n  win();\n#else   /* (as the loader said: a\n           file's name) */\n  other();\n#endif\n  return 0;\n}\n";
        for half in crate::macros::variants(src.as_bytes()).unwrap() {
            let text = String::from_utf8(half).unwrap();
            assert_eq!(run(Lang::C, &text).errors, 0, "{text}");
        }
        // TypeScript: a comparison with a signed number in a call's arguments
        let p = run(
            Lang::TypeScript,
            "ok(a < -0.5, \"left\");\nok(b > 2 || b < -4, \"far\");\n",
        );
        assert_eq!(p.errors, 0);
    }

    #[test]
    fn cpp_the_grammar_refuses() {
        let defines = "#define redisAtomic _Atomic\n#define redisAtomic\n#define API_INLINE __inline__\n#define API_INLINE\n#define API_RESTRICT __restrict__\n#define SEP_UTF8 \"-\"\n";
        let src = "static API_INLINE void f(int * API_RESTRICT p, Opts o = {}, Opts q = {1, 2}) = delete;\n\
                   static redisAtomic int n;\n\
                   void g(Opts o = {}) {\n  show(\"a\" SEP_UTF8 \"b\" PRIu64);\n  check((x = k(1), err));\n  int big = 10'000;\n  _Pragma(\"unroll\") for (;;) {}\n}\n\
                   class W : public QObject {\nsignals:\n  void changed();\npublic slots:\n  void run() { go(); }\n};\n";
        let (text, p) = read_c(Lang::Cpp, defines, src);
        assert_eq!(p.errors, 0, "{text}");
        let calls: Vec<&str> = p.refs.iter().map(|r| r.name.as_str()).collect();
        assert!(
            calls.contains(&"k") && calls.contains(&"show") && calls.contains(&"go"),
            "{calls:?}"
        );
        assert!(names(&p).contains(&"run"), "{:?}", names(&p));
        // C reads `va_arg(ap, char *)` once the type is gone
        let (text, p) = read_c(
            Lang::C,
            "",
            "void f(va_list ap) { char *s = va_arg(ap, char *); }\n",
        );
        assert_eq!(p.errors, 0, "{text}");
    }

    #[test]
    fn c_macros_that_open_a_block_or_keep_their_code() {
        let defines = "#define UNIT_BEGIN \\\n  (void)arg; \\\n  {\n#define UNIT_END \\\n  } \\\nabort: \\\n  return 1;\n\
                       #define VERBOSE(x) x\n#define VERBOSE(x) nop()\n\
                       #define PROBE(ctx, ev, ...) probe(ctx, ev __VA_OPT__(,) __VA_ARGS__)\n";
        let src = "static int t(const char *arg)\n{\n  UNIT_BEGIN\n  VERBOSE(int n = count());\n  PROBE(net, open);\n  PROBE(net, close, n);\n  UNIT_END\n}\n";
        let (text, p) = read_c(Lang::C, defines, src);
        assert_eq!(p.errors, 0, "{text}");
        let flat: String = text.split_whitespace().collect();
        assert!(
            flat.contains("intn=count()")
                && flat.contains("probe(net,open)")
                && flat.contains("probe(net,close,n)"),
            "{text}"
        );
        // C++: a macro that declares `Guard name{m}`, then `;`; digit separators inside the arguments
        let defines = "#define LOCK(cs) Guard name{cs}\n#define LIMITED(c, n) for (unsigned _k{n}; c && _k; --_k)\n";
        let (text, p) = read_c(
            Lang::Cpp,
            defines,
            "void f() {\n  LOCK(m);\n  LIMITED(ok(), 10'000) { g(); }\n}\n",
        );
        assert_eq!(p.errors, 0, "{text}");
        assert!(text.contains("_k{10'000}"), "{text}");
    }

    #[test]
    fn a_macro_of_one_branch_stays_out_of_the_other() {
        let src = "#ifdef _WIN32\n#define lock(m) Acquire(m)\n#else\nstatic void lock(int *m) { spin(m); }\n#endif\nvoid u(int *m) { lock(m); }\n";
        let (text, p) = read_c(Lang::C, "", src);
        assert!(!text.contains("void Acquire"), "{text}");
        assert!(names(&p).contains(&"lock"));
    }

    #[test]
    fn conditional_lines_inside_a_list() {
        // no `#else`, an `#error` between the values; a Windows line break after a `\`
        let src = "static const char *const protos[] = {\n#ifndef NO_DICT\n  \"dict\",\n#endif\n#ifdef X\n#error \"no\"\n#endif\n  0\n};\n";
        let halves = crate::macros::variants(src.as_bytes()).unwrap();
        assert_eq!(
            run(Lang::C, std::str::from_utf8(&halves[0]).unwrap()).errors,
            0
        );
        let crlf = "#define M(a) \\\r\n  do { a; } while(0)\r\nint x;\r\n";
        let (text, p) = read_c(Lang::C, "", crlf);
        assert_eq!(p.errors, 0, "{text:?}");
    }

    #[test]
    fn a_function_picked_by_a_condition_is_used() {
        let p = run(
            Lang::C,
            "static int a(void) { return 1; }\nstatic int b(void) { return 2; }\nvoid *pick(int c) { return (void *)(c ? a : b); }\n",
        );
        let used: Vec<&str> = p
            .refs
            .iter()
            .filter(|r| r.kind == "callback")
            .map(|r| r.name.as_str())
            .collect();
        assert!(used.contains(&"a") && used.contains(&"b"), "{used:?}");
    }

    #[test]
    fn flow_read_as_typescript() {
        let src = "export opaque type ID: string = string;\nexport type Props<+T> = {|\n  +name: ?string,\n  -id /* note */: number,\n  +[key: string]: mixed,\n  ...Base,\n  ...\n|};\nconst o = {...a.b, ...rest};\n";
        let ts = flow_as_ts(src.as_bytes()).unwrap();
        assert_eq!(ts.len(), src.len());
        let ts = std::str::from_utf8(&ts).unwrap();
        assert_eq!(run(Lang::Tsx, ts).errors, 0, "{ts}");
        assert!(ts.contains("{...a.b,"), "{ts}");
    }

    #[test]
    fn not_code_nor_the_project_s() {
        assert_eq!(
            skip_reason(b"<?xml version=\"1.0\"?>\n<TS version=\"2.1\">"),
            Some("not code")
        );
        assert_eq!(
            skip_reason(b"<!DOCTYPE TS>\n<TS version=\"2.1\">"),
            Some("not code")
        );
        assert_eq!(
            skip_reason(b"(function(){function r(e,n,t){function o(i,f){}}})()"),
            Some("bundled")
        );
        assert_eq!(
            skip_reason(b"/******/ (() => { // webpackBootstrap\n"),
            Some("bundled")
        );
        assert_eq!(skip_reason(b"const a = 1 < 2;\n"), None);
        assert!(is_test_path("fixtures/dom/src/App.js"));
        assert!(is_test_path("src/__fixtures__/input.ts"));
    }

    #[test]
    fn python_functions_found_by_their_prefix() {
        let p = run(
            Lang::Python,
            "def bench_a(d):\n    pass\n\ndef helper():\n    pass\n\ndef collect():\n    for n in globals():\n        if n.startswith('bench_'):\n            yield n\n",
        );
        let get = |n: &str| p.syms.iter().find(|s| s.name == n).unwrap();
        assert!(get("bench_a").implicit && !get("helper").implicit);
    }

    fn run(lang: Lang, src: &str) -> Parsed {
        parse(
            lang,
            src.as_bytes(),
            &mut Parser::new(),
            &lang.query().unwrap(),
        )
        .unwrap()
    }

    fn names(p: &Parsed) -> Vec<&str> {
        p.syms.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn c_definitions_not_prototypes() {
        let p = run(
            Lang::C,
            "int helper(int);\nint helper(int x) { return x; }\nint main(void) { return helper(1); }\n",
        );
        assert_eq!(names(&p), ["helper", "main"]);
        let r = &p.refs[0];
        assert_eq!((r.name.as_str(), r.line), ("helper", 3));
        assert_eq!(p.syms[r.src.unwrap()].name, "main");
    }

    #[test]
    fn cpp_qualified_and_method_calls() {
        let p = run(
            Lang::Cpp,
            "namespace n { int f() { return 1; } }\nstruct S { void m() {} };\nvoid g(S s) { n::f(); s.m(); }\n",
        );
        let calls: Vec<_> = p
            .refs
            .iter()
            .map(|r| (r.name.as_str(), r.kind.as_str()))
            .collect();
        assert_eq!(calls, [("f", "call"), ("m", "method")]);
    }

    #[test]
    fn rust_scoped_call_and_test_module() {
        let p = run(
            Lang::Rust,
            "fn a() { Foo::new(); b(); }\nfn b() {}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n",
        );
        let calls: Vec<_> = p
            .refs
            .iter()
            .filter(|r| r.kind == "call")
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(calls, ["new", "b"]);
        assert!(p.syms.iter().find(|s| s.name == "t").unwrap().test);
        assert!(!p.syms.iter().find(|s| s.name == "a").unwrap().test);
    }

    #[test]
    fn methods_others_implement() {
        let names = |lang, src: &str| run(lang, src).abstracts;
        assert_eq!(
            names(
                Lang::Java,
                "interface Shape { double area(); }\nabstract class B { abstract void step(); void own() {} }\n"
            ),
            ["area", "step"]
        );
        assert_eq!(
            names(
                Lang::CSharp,
                "interface IShape { double Area(); }\nclass B { public virtual void Step() {} void Own() {} }\n"
            ),
            ["Area", "Step"]
        );
        assert_eq!(
            names(
                Lang::Python,
                "class B:\n    @abstractmethod\n    def step(self):\n        pass\n\n    def own(self):\n        pass\n"
            ),
            ["step"]
        );
        assert_eq!(
            names(
                Lang::Cpp,
                "struct B {\n  virtual void f() const = 0;\n  virtual int g(int x) { return x; }\n  void h();\n};\n"
            ),
            ["f", "g"]
        );
    }

    #[test]
    fn implicit_calls_and_test_attribute() {
        let p = run(
            Lang::Rust,
            "impl Drop for X {\n    fn drop(&mut self) {}\n}\nimpl X {\n    fn own(&self) {}\n}\n#[test]\nfn alone() {}\n",
        );
        let get = |n: &str| p.syms.iter().find(|s| s.name == n).unwrap().clone();
        assert!(get("drop").implicit && !get("own").implicit);
        assert!(get("alone").test);
        let p = run(
            Lang::Rust,
            "#[test]
#[ignore = \"a long reason why this one is slow on a laptop, kept for later\"]
#[allow(clippy::x)]
/// what it checks, at length, so that the attribute is far above the function
fn far() {}
fn next() {}
#[bench]
fn speed(b: &mut Bencher) {}
",
        );
        let get = |n: &str| p.syms.iter().find(|s| s.name == n).unwrap().clone();
        assert!(get("far").test && !get("next").test && get("speed").test);
        let p = run(
            Lang::Cpp,
            "struct B : A {\n  void f() override {}\n  void g() {}\n};\n",
        );
        let get = |n: &str| p.syms.iter().find(|s| s.name == n).unwrap().clone();
        assert!(get("f").implicit && !get("g").implicit);
    }

    #[test]
    fn owners_and_qualifiers() {
        let p = run(
            Lang::Rust,
            "impl<T> Foo<T> {\n    fn new() -> Self { Bar::new(); a::b::f(); g() }\n}\n",
        );
        assert_eq!(p.syms[0].owner.as_deref(), Some("Foo"));
        let q: Vec<_> = p.refs.iter().map(|r| r.qual.as_deref()).collect();
        assert_eq!(q, [Some("Bar"), Some("b"), None]);
        let p = run(
            Lang::Cpp,
            "void A::run() { B::go(); }\nclass C { void m() {} };\n",
        );
        assert_eq!(
            p.syms
                .iter()
                .map(|s| s.owner.as_deref())
                .collect::<Vec<_>>(),
            [Some("A"), None, Some("C")]
        );
        let p = run(Lang::Python, "class K:\n    def m(self):\n        pass\n");
        assert_eq!(
            p.syms
                .iter()
                .find(|s| s.name == "m")
                .unwrap()
                .owner
                .as_deref(),
            Some("K")
        );
    }

    #[test]
    fn bash_functions_and_commands() {
        let p = run(Lang::Bash, "greet() {\n  echo hi\n}\ngreet\n");
        assert_eq!(names(&p), ["greet"]);
        assert!(p.refs.iter().any(|r| r.name == "greet" && r.src.is_none()));
    }

    #[test]
    fn crlf_bom_and_invalid_utf8_keep_lines() {
        let mut src =
            b"\xEF\xBB\xBFdef a():\r\n    return 1\r\n\r\ns = '\xff'\r\ndef b():\r\n    a()\r\n"
                .to_vec();
        src.extend_from_slice(b"");
        let p = parse(
            Lang::Python,
            &src,
            &mut Parser::new(),
            &Lang::Python.query().unwrap(),
        )
        .unwrap();
        let b = p.syms.iter().find(|s| s.name == "b").unwrap();
        assert_eq!(b.line, 5);
        assert!(p.refs.iter().any(|r| r.name == "a" && r.line == 6));
    }

    #[test]
    fn skips() {
        assert_eq!(
            skip_reason(b"// Code generated by protoc. DO NOT EDIT.\nfn a(){}"),
            Some("generated")
        );
        assert_eq!(skip_reason(&[b'x'; 5000]), Some("minified"));
        assert_eq!(skip_reason(b"fn a() {}\n"), None);
        assert!(is_test_path("pkg/foo_test.go"));
        assert!(is_test_path("src/__tests__/a.ts"));
        assert!(!is_test_path("src/testing_helpers.rs"));
        assert!(is_test_path("src/core/tests.rs"));
    }
}
