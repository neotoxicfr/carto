//! C/C++ macros a parser cannot read without a preprocessor (`DWORD WINAPI run(…)`, `EXPORT void f(…)`): blanked
//! before reading, with as many spaces as bytes so that lines and offsets stay where they are.
//!
//! Three sources: well-known calling-convention and export macros of system headers; the repository's own
//! `#define NAME` whose body is empty or only attributes (`__attribute__((…))`, `__declspec(…)`, `__cdecl`…);
//! and `macro NAME` lines of carto.conf, which also blank the `(…)` that follows (`LS_TEST(case)`).

use std::collections::{HashMap, HashSet};

/// Calling-convention and export macros of common system and graphics headers, read as blank.
const PRESET: &[&str] = &[
    "WINAPI",
    "WINAPIV",
    "APIENTRY",
    "CALLBACK",
    "NTAPI",
    "STDMETHODCALLTYPE",
    "VKAPI_ATTR",
    "VKAPI_CALL",
    "VKAPI_PTR",
    "XRAPI_ATTR",
    "XRAPI_CALL",
    "XRAPI_PTR",
    "GLAPI",
    "GLAPIENTRY",
    "EGLAPI",
    "EGLAPIENTRY",
    "KHRONOS_APICALL",
    "KHRONOS_APIENTRY",
    "SDLCALL",
    "DECLSPEC",
    "JNIEXPORT",
    "JNICALL",
    "CL_API_ENTRY",
    "CL_API_CALL",
    // Qt: `Q_OBJECT`, `public Q_SLOTS:`, `Q_EMIT changed();`; `Q_SIGNALS:` reads as `public:`
    "Q_OBJECT",
    "Q_GADGET",
    "Q_SLOTS",
    "Q_SIGNALS",
    "Q_EMIT",
    "Q_INVOKABLE",
    "Q_ARG",
    "Q_RETURN_ARG",
    "QT_BEGIN_NAMESPACE",
    "QT_END_NAMESPACE",
];

/// Qt declarations inside a class, blanked with their `( ... )`: `Q_PROPERTY(int x READ x)`.
const QT_ARGS: &[&str] = &[
    "Q_PROPERTY",
    "Q_ENUM",
    "Q_ENUMS",
    "Q_FLAG",
    "Q_CLASSINFO",
    "Q_INTERFACES",
    "Q_PLUGIN_METADATA",
    "Q_DISABLE_COPY",
    "Q_DISABLE_COPY_MOVE",
    "Q_DECLARE_METATYPE",
    "Q_DECLARE_PRIVATE",
    "Q_DECLARE_PUBLIC",
];

/// Words an attribute-only `#define` body may hold.
const ATTRIBUTE_WORDS: &[&str] = &[
    "__cdecl",
    "__stdcall",
    "__fastcall",
    "__vectorcall",
    "__thiscall",
    "__forceinline",
    "__inline",
    "__inline__",
    "inline",
    "restrict",
    "__restrict",
    "__restrict__",
    "_Atomic",
    "volatile",
    "static",
    "extern",
];

#[derive(Default)]
pub struct Blank {
    /// Name → also blank the `(…)` right after it (carto.conf lines).
    names: HashMap<Vec<u8>, bool>,
    /// Changes when the set changes, so that C and C++ files are read again.
    pub fingerprint: String,
}

impl Blank {
    /// `defines`: each C/C++ file's text (only its `#define` lines are read).
    pub fn new<'a>(defines: impl Iterator<Item = &'a [u8]>, conf: &[String]) -> Blank {
        let mut attr: HashSet<String> = HashSet::new();
        let mut other: HashSet<String> = HashSet::new();
        let mut pending: Vec<(String, Vec<String>)> = Vec::new();
        for src in defines {
            for (name, body) in define_lines(src) {
                match body {
                    Body::FunctionLike | Body::Other => {
                        other.insert(name);
                    }
                    Body::Words(w) if w.is_empty() => {
                        attr.insert(name);
                    }
                    Body::Words(w) => pending.push((name, w)),
                }
            }
        }
        // a body made of other attribute macros (`#define API EXPORT NOINLINE`): to a fixed point
        attr.extend(PRESET.iter().map(|s| s.to_string()));
        loop {
            let before = attr.len();
            pending.retain(|(name, words)| {
                if words.iter().all(|w| attr.contains(w)) {
                    attr.insert(name.clone());
                    false
                } else {
                    true
                }
            });
            if attr.len() == before {
                break;
            }
        }
        other.extend(pending.into_iter().map(|(n, _)| n));
        let mut names: HashMap<Vec<u8>, bool> = attr
            .into_iter()
            // a name also defined otherwise somewhere (`#define LOG(x) …`, `#define SIZE 4`) is a real macro
            .filter(|n| !other.contains(n) && made_up(n))
            .map(|n| (n.into_bytes(), false))
            .collect();
        names.extend(conf.iter().map(|n| (n.clone().into_bytes(), true)));
        // `va_arg(ap, char *)`: a type as an argument, which the grammar does not take
        names.insert(b"va_arg".to_vec(), false);
        // compiler attributes the grammar takes in some places only (`int x __attribute__((unused));`)
        names.extend(
            GNU.iter()
                .chain(TYPEOF)
                .chain(QT_ARGS)
                .map(|n| (n.as_bytes().to_vec(), true)),
        );
        let mut list: Vec<String> = names
            .iter()
            .map(|(n, args)| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(n),
                    if *args { "()" } else { "" }
                )
            })
            .collect();
        list.sort();
        Blank {
            names,
            fingerprint: list.join(","),
        }
    }

    /// `src` with every listed macro blanked (and, for carto.conf ones, the parentheses after it), outside
    /// preprocessor lines.
    pub fn apply(&self, src: &[u8]) -> Option<Vec<u8>> {
        if self.names.is_empty() {
            return None;
        }
        let mut out = src.to_vec();
        let mut changed = false;
        let mut i = 0;
        let mut directive = false; // inside a `#…` line, continuations included
        let mut line_start = true;
        while i < src.len() {
            let b = src[i];
            if b == b'\n' {
                directive = directive && continues(src, i);
                line_start = true;
                i += 1;
                continue;
            }
            if line_start && !b.is_ascii_whitespace() {
                line_start = false;
                if b == b'#' {
                    directive = true;
                }
            }
            if directive || !(b.is_ascii_alphabetic() || b == b'_') {
                i += 1;
                continue;
            }
            let start = i;
            while i < src.len() && (src[i].is_ascii_alphanumeric() || src[i] == b'_') {
                i += 1;
            }
            let Some(&args) = self.names.get(&src[start..i]) else {
                continue;
            };
            // an attribute that says who runs the function (`constructor`, `cleanup(f)`) stays: carto reads it
            let gnu = GNU.iter().any(|g| g.as_bytes() == &src[start..i]);
            if gnu {
                let end = src[i..]
                    .iter()
                    .position(|&c| c == b';' || c == b'{')
                    .map_or(src.len(), |e| i + e);
                let args = String::from_utf8_lossy(&src[i..end]);
                if ["constructor", "destructor", "cleanup"]
                    .iter()
                    .any(|k| args.contains(k))
                {
                    continue;
                }
            }
            out[start..i].fill(b' ');
            if &src[start..i] == b"Q_SIGNALS" {
                out[start..start + 6].copy_from_slice(b"public");
            }
            // `Q_ARG(bool, done)`: a type, then a value; the value stays, in parentheses; `va_arg(ap, int)`: the
            // other way round
            let va = &src[start..i] == b"va_arg";
            if (va || matches!(&src[start..i], b"Q_ARG" | b"Q_RETURN_ARG"))
                && src.get(i) == Some(&b'(')
            {
                let mut depth = 0;
                let mut j = i + 1;
                while j < src.len() && !(depth == 0 && matches!(src[j], b',' | b')')) {
                    match src[j] {
                        b'(' | b'<' => depth += 1,
                        b')' | b'>' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if va && src.get(j) == Some(&b',') {
                    let mut k = j;
                    let mut depth = 0;
                    while k < src.len() && !(depth == 0 && src[k] == b')') {
                        match src[k] {
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        k += 1;
                    }
                    out[j..k]
                        .iter_mut()
                        .filter(|c| **c != b'\n')
                        .for_each(|c| *c = b' ');
                } else if src.get(j) == Some(&b',') {
                    out[i + 1..=j]
                        .iter_mut()
                        .filter(|c| **c != b'\n')
                        .for_each(|c| *c = b' ');
                }
            }
            // `__typeof__(x)`, a type the C grammar does not know: read as a pointer
            if TYPEOF.iter().any(|g| g.as_bytes() == &src[start..i]) {
                out[start..start + 5].copy_from_slice(b"void*");
            }
            changed = true;
            if args {
                let mut j = i;
                while j < src.len() && (src[j] == b' ' || src[j] == b'\t') {
                    j += 1;
                }
                if src.get(j) == Some(&b'(') {
                    let mut depth = 0;
                    while j < src.len() {
                        match src[j] {
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        if src[j] != b'\n' {
                            out[j] = b' ';
                        }
                        j += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    i = j;
                }
            }
        }
        match grammar_gaps(&out) {
            Some(g) => Some(g),
            None => changed.then_some(out),
        }
    }
}

/// C++ the grammar refuses, written as it reads: `void f(int) = delete;` loses its `= delete`, a default value
/// `opts = {}` in a parameter list becomes `opts = 0`, an assignment in a parenthesized list (`(x = f(), err)`)
/// becomes one more item, `(x , f(), err)`; Qt's `signals:` reads as `public:`, `public slots:` as `public:`.
/// Lines kept. `None` when there is none.
fn grammar_gaps(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = src.to_vec();
    let mut changed = false;
    let mut open: Vec<(u8, usize)> = Vec::new(); // the brackets around, and where they open
    let mut i = 0;
    let mut line_start = true;
    let mut directive = false;
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        out[from..to]
            .iter_mut()
            .filter(|c| **c != b'\n')
            .for_each(|c| *c = b' ');
    };
    while i < src.len() {
        let c = src[i];
        if c == b'\n' {
            directive = directive && continues(src, i);
            line_start = true;
            i += 1;
            continue;
        }
        if line_start && !c.is_ascii_whitespace() {
            line_start = false;
            directive = c == b'#';
        }
        if directive {
            i += 1;
            continue;
        }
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
                .map_or(src.len(), |e| i + 2 + e + 2);
            continue;
        }
        if (c == b's') && (i == 0 || !is_word(src[i - 1])) {
            let e = (i..src.len())
                .find(|&k| !is_word(src[k]))
                .unwrap_or(src.len());
            let colon = src[e..].iter().find(|b| !b.is_ascii_whitespace()) == Some(&b':')
                && !src[e..].trim_ascii_start().starts_with(b"::");
            let before = src[..i].trim_ascii_end();
            let access = [&b"public"[..], b"protected", b"private"]
                .iter()
                .any(|a| before.ends_with(a));
            match &src[i..e] {
                b"signals" if colon && matches!(before.last(), Some(b'{' | b';' | b'}' | b':')) => {
                    out[i..e].copy_from_slice(b"public ");
                    changed = true;
                }
                b"slots" if colon && access => {
                    out[i..e].fill(b' ');
                    changed = true;
                }
                _ => {}
            }
            i = e;
            continue;
        }
        match c {
            b'"' | b'\'' => {
                i = literal_end(src, i);
                // `"%" PRIu64 "\n"`: a macro that stands for a string, after one; the C++ grammar takes none
                let w = i + src[i..].len() - src[i..].trim_ascii_start().len();
                let e = (w..src.len())
                    .find(|&k| !is_word(src[k]))
                    .unwrap_or(src.len());
                let name = String::from_utf8_lossy(&src[w..e]);
                let next = src[e..].trim_ascii_start().first();
                if c == b'"'
                    && w > i
                    && (is_macro_name(&name) || name.starts_with("PRI") || name.starts_with("SCN"))
                    && matches!(next, Some(b'"' | b')' | b',' | b';' | b']' | b'}' | b':'))
                {
                    out[w..e].fill(b' ');
                    changed = true;
                    i = e;
                }
                continue;
            }
            b'(' | b'[' | b'{' => open.push((c, i)),
            b')' | b']' | b'}' => {
                open.pop();
            }
            b'=' if !matches!(src.get(i + 1), Some(b'='))
                && (i == 0 || !b"=<>!+-*/%&|^".contains(&src[i - 1])) =>
            {
                let mut j = i + 1;
                while j < src.len() && src[j].is_ascii_whitespace() {
                    j += 1;
                }
                if src[j..].starts_with(b"delete") && !src.get(j + 6).is_some_and(|&b| is_word(b)) {
                    let mut k = j + 6;
                    while k < src.len() && src[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if src.get(k) == Some(&b';') {
                        blank(&mut out, i, j + 6);
                        changed = true;
                    }
                } else if let Some(&(b'(', at)) = open.last()
                    && src.get(j) != Some(&b'{')
                    && list(src, at, i)
                {
                    out[i] = b',';
                    changed = true;
                } else if src.get(j) == Some(&b'{') && open.last().map(|o| o.0) == Some(b'(') {
                    let mut depth = 0;
                    let mut k = j;
                    while k < src.len() {
                        match src[k] {
                            b'"' | b'\'' => {
                                k = literal_end(src, k);
                                continue;
                            }
                            b'{' => depth += 1,
                            b'}' => depth -= 1,
                            _ => {}
                        }
                        k += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    blank(&mut out, j, k);
                    out[j] = b'0';
                    changed = true;
                    i = k;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    changed.then_some(out)
}

/// Whether the `(` at `at` opens an expression (after `(`, `=`, `,` or `return`) whose items, from `from` on, are
/// split by a comma before its `)`.
fn list(src: &[u8], at: usize, from: usize) -> bool {
    let before = src[..at].trim_ascii_end();
    if !(matches!(before.last(), Some(b'(' | b'=' | b',')) || before.ends_with(b"return")) {
        return false;
    }
    let mut depth = 0;
    let mut k = from;
    while k < src.len() {
        match src[k] {
            b'"' | b'\'' => {
                k = literal_end(src, k);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if depth == 0 => return false,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => return true,
            b';' => return false,
            _ => {}
        }
        k += 1;
    }
    false
}

/// Compiler attributes, blanked with their `(( ... ))`.
const GNU: &[&str] = &[
    "__attribute__",
    "__attribute",
    "__declspec",
    // `_Pragma("unroll")` inside a function
    "_Pragma",
    "__pragma",
];
/// `typeof` and its spellings (C23, GNU): blanked with its `( ... )`, `void*` in its place.
const TYPEOF: &[&str] = &["__typeof__", "__typeof", "typeof"];

/// What the compiler of the language read settles alone: `#ifdef __cplusplus` (`#ifndef`, `#if defined(...)`,
/// `#if !defined(...)`) is true in C++ and false in C. Those groups' directives and the branch that compiler skips
/// are blanked (lines kept), so a header's `extern "C" {`, opened and closed in two such groups, reads as one
/// block. `None` when there is none, or one has an `#elif`.
/// `#define name target`: a name standing for another (`#define vkCmdDraw rc_vkCmdDraw`, `#define f (g)`).
pub fn aliases(src: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(src);
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(r) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let Some(r) = r.trim_start().strip_prefix("define") else {
            continue;
        };
        let r = r.trim_start();
        let name: String = r
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let rest = &r[name.len()..];
        // `NAME(` is a macro with parameters
        if name.is_empty() || !rest.starts_with([' ', '\t']) {
            continue;
        }
        let body = rest
            .split("//")
            .next()
            .unwrap_or("")
            .split("/*")
            .next()
            .unwrap_or("")
            .trim();
        let body = body.trim_start_matches('(').trim_end_matches(')').trim();
        if body != name
            && !body.is_empty()
            && !body.as_bytes()[0].is_ascii_digit()
            && body.bytes().all(is_word)
        {
            out.push((name, body.to_owned()));
        }
    }
    out
}

pub fn settle_language(src: &[u8], cpp: bool) -> Option<Vec<u8>> {
    // per open group: Some(is its current branch taken) for a `__cplusplus` group, None for any other
    let mut stack: Vec<Option<bool>> = Vec::new();
    let mut out = src.to_vec();
    let mut changed = false;
    let (mut at, mut continued, mut blanked_before) = (0, false, false);
    for line in src.split_inclusive(|&b| b == b'\n') {
        let (start, end) = (at, at + line.len());
        at = end;
        let t = String::from_utf8_lossy(line);
        let trimmed = t.trim_start();
        let mut own = continued && blanked_before;
        let directive = !continued && trimmed.starts_with('#');
        if directive {
            let rest = trimmed[1..].trim_start();
            let w = rest
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or("");
            let cond: String = rest[w.len()..]
                .split("//")
                .next()
                .unwrap_or("")
                .split("/*")
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            match w {
                "if" | "ifdef" | "ifndef" => {
                    let says = match (w, cond.as_str()) {
                        ("ifdef", "__cplusplus") => Some(true),
                        ("ifndef", "__cplusplus") => Some(false),
                        ("if", "__cplusplus" | "defined(__cplusplus)" | "defined__cplusplus") => {
                            Some(true)
                        }
                        (
                            "if",
                            "!defined(__cplusplus)" | "!defined__cplusplus" | "!__cplusplus",
                        ) => Some(false),
                        _ => None,
                    };
                    own = says.is_some();
                    stack.push(says.map(|s| s == cpp));
                }
                "else" => {
                    if let Some(Some(taken)) = stack.last_mut() {
                        *taken = !*taken;
                        own = true;
                    }
                }
                "elif" | "elifdef" | "elifndef" if matches!(stack.last(), Some(Some(_))) => {
                    return None;
                }
                "endif" => own = matches!(stack.pop(), Some(Some(_))),
                _ => {}
            }
        }
        let skipped = stack.contains(&Some(false));
        if own || skipped {
            changed = true;
            for c in &mut out[start..end] {
                if *c != b'\n' {
                    *c = b' ';
                }
            }
        }
        blanked_before = own || skipped;
        continued = (directive || continued) && t.trim_end().ends_with('\\');
    }
    changed.then_some(out)
}

/// Two readings of a file whose `#if`/`#else` halves do not parse together: every first branch kept, then every
/// last one, the others blanked (lines kept); conditional directives blanked too, `#if 0` bodies always. `None`
/// when there is no conditional.
pub fn variants(src: &[u8]) -> Option<[Vec<u8>; 2]> {
    // each line: its byte range, and (directive?, the stack of (group, branch) it sits in)
    type Line = (usize, usize, bool, Vec<(usize, usize)>);
    let mut lines: Vec<Line> = Vec::new();
    let mut branches: Vec<usize> = Vec::new(); // per group, how many
    let mut zero: Vec<bool> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    let mut continued = false;
    for line in src.split_inclusive(|&b| b == b'\n') {
        let (start, end) = (at, at + line.len());
        at = end;
        let t = String::from_utf8_lossy(line);
        let trimmed = t.trim_start();
        let directive_word = trimmed.strip_prefix('#').map(|r| {
            r.trim_start()
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or("")
        });
        let mut directive = continued;
        if !continued && let Some(w) = directive_word {
            match w {
                "if" | "ifdef" | "ifndef" => {
                    let cond = trimmed[1..].trim_start()[w.len()..].trim();
                    stack.push((branches.len(), 0));
                    branches.push(1);
                    zero.push(w == "if" && cond.split("//").next().unwrap_or("").trim() == "0");
                    directive = true;
                }
                "else" | "elif" | "elifdef" | "elifndef" => {
                    if let Some(top) = stack.last_mut() {
                        top.1 += 1;
                        branches[top.0] += 1;
                    }
                    directive = true;
                }
                "endif" => {
                    stack.pop();
                    directive = true;
                }
                // `#error "..."` inside a list of values: it says nothing to a reader
                "error" | "warning" => directive = true,
                _ => {}
            }
        }
        continued = directive && t.trim_end().ends_with('\\');
        lines.push((start, end, directive, stack.clone()));
    }
    // with no `#else` either, the halves are one: the file without its `#if` lines (`{ "dict", #endif ... }`, a
    // list the grammar takes no directive in)
    if branches.is_empty() {
        return None;
    }
    let make = |last: bool| -> Vec<u8> {
        let mut out = src.to_vec();
        for (start, end, directive, stack) in &lines {
            let active = !directive
                && stack.iter().all(|&(g, b)| {
                    let want = if zero[g] {
                        1
                    } else if last {
                        branches[g] - 1
                    } else {
                        0
                    };
                    b == want
                });
            if !active {
                for c in &mut out[*start..*end] {
                    if *c != b'\n' {
                        *c = b' ';
                    }
                }
            }
        }
        out
    };
    Some([make(false), make(true)])
}

/// The repository's C/C++ macros with parameters, defined once (or always alike): expanded before reading, as
/// the compiler would, so that the calls and definitions they hold are seen (`CALL(int (*)(void), f)(x)`,
/// `DEFINE_OP(add)`). An expansion stays on its call's first line; the call's line breaks follow it, so the
/// lines after it keep their numbers.
#[derive(Default)]
pub struct Expander {
    defs: HashMap<String, Macro>,
    /// Changes when a macro changes, so that C and C++ files are read again.
    pub fingerprint: String,
}

struct Macro {
    params: Vec<String>,
    variadic: bool,
    body: String,
    /// No parentheses: the name alone is replaced.
    object: bool,
}

impl Expander {
    pub fn new<'a>(defines: impl Iterator<Item = &'a [u8]>, conf: &[String]) -> Expander {
        type Def = (Vec<String>, bool, String, bool);
        let mut all: HashMap<String, Vec<Def>> = HashMap::new();
        for src in defines {
            for (name, params, variadic, body, object) in function_defines(src) {
                let defs = all.entry(name).or_default();
                let def = (params, variadic, body, object);
                if !defs.contains(&def) {
                    defs.push(def);
                }
            }
        }
        // defined twice, otherwise: which one applies is the preprocessor's to tell; unless every definition is
        // empty or a compiler attribute (`GUARDED_BY(x)` for clang, empty elsewhere): then it is nothing; or only
        // one keeps its arguments (`#define VERBOSE(x) x`, else `#define VERBOSE(x)`): that one, the code it holds
        // is the project's
        let seen: HashMap<String, Option<Def>> = all
            .into_iter()
            .map(|(name, mut defs)| {
                let keeps = |(params, _, body, _): &Def| {
                    params
                        .iter()
                        .any(|p| body.split(|c: char| !is_word(c as u8)).any(|w| w == p))
                };
                let def = match defs.len() {
                    1 => defs.pop(),
                    _ if defs.iter().all(|(_, _, b, _)| decoration(b)) => {
                        let (params, variadic, _, object) = defs.swap_remove(0);
                        Some((params, variadic, String::new(), object))
                    }
                    _ if defs.iter().filter(|d| keeps(d)).count() == 1 => {
                        defs.into_iter().find(|d| keeps(d))
                    }
                    _ => None,
                };
                (name, def)
            })
            .collect();
        let defs: HashMap<String, Macro> = seen
            .into_iter()
            .filter(|(n, _)| !conf.contains(n))
            // `vkCmdDraw(...)` named like the function it stands for: only in the file that defines it, other
            // files may define the function itself
            .filter(|(n, _)| !n.bytes().any(|b| b.is_ascii_lowercase()))
            .filter_map(|(n, d)| {
                let (params, variadic, body, object) = d?;
                (body.len() <= 4000).then_some((
                    n,
                    Macro {
                        params,
                        variadic,
                        body,
                        object,
                    },
                ))
            })
            .collect();
        let mut list: Vec<String> = defs
            .iter()
            .map(|(n, m)| {
                format!(
                    "{n}{}({}{})={}",
                    if m.object { "#" } else { "" },
                    m.params.join(","),
                    if m.variadic { "..." } else { "" },
                    m.body
                )
            })
            .collect();
        list.sort();
        let fingerprint = blake3::hash(list.join("\n").as_bytes())
            .to_hex()
            .to_string();
        Expander { defs, fingerprint }
    }

    /// `src` with the macros expanded, or `None` when it uses none.
    pub fn apply(&self, src: &[u8]) -> Option<Vec<u8>> {
        // the file's own macros as the preprocessor sees them: from their `#define` on, until an `#undef`;
        // `None`: not a macro with parameters here, whatever other files say
        let mut local: HashMap<String, Option<Macro>> = HashMap::new();
        // per open `#if`: what its current branch defined, and what the name was before; the next branch (`#else`)
        // does not see it
        type Undo = Vec<(String, Option<Option<Macro>>)>;
        let mut undo: Vec<Undo> = Vec::new();
        let text = String::from_utf8_lossy(src);
        let mut out = String::with_capacity(text.len());
        let mut changed = false;
        let b = text.as_bytes();
        let mut i = 0;
        let mut directive = false;
        let mut line_start = true;
        while i < b.len() {
            let c = b[i];
            if c == b'\n' {
                directive = directive && continues(b, i);
                line_start = true;
                out.push('\n');
                i += 1;
                continue;
            }
            if line_start && !c.is_ascii_whitespace() {
                line_start = false;
                // a directive's continuation line stays in it
                if !directive && c == b'#' {
                    directive = true;
                    // the whole directive, continuation lines included
                    let mut e = i;
                    loop {
                        match text[e..].find('\n').map(|n| e + n) {
                            Some(n) if continues(b, n) => e = n + 1,
                            Some(n) => {
                                e = n;
                                break;
                            }
                            // the file's last line, with no line break after it
                            None => {
                                e = b.len();
                                break;
                            }
                        }
                    }
                    let line = &text[i..e.clamp(i, b.len())];
                    let rest = line[1..].trim_start();
                    let mut set = |n: String, m: Option<Macro>| {
                        let before = local.insert(n.clone(), m);
                        if let Some(u) = undo.last_mut() {
                            u.push((n, before));
                        }
                    };
                    match rest.split(|c: char| !c.is_ascii_alphanumeric()).next() {
                        Some("if" | "ifdef" | "ifndef") => undo.push(Vec::new()),
                        Some("else" | "elif" | "elifdef" | "elifndef") => {
                            for (n, before) in undo
                                .last_mut()
                                .map(std::mem::take)
                                .unwrap_or_default()
                                .into_iter()
                                .rev()
                            {
                                match before {
                                    Some(m) => local.insert(n, m),
                                    None => local.remove(&n),
                                };
                            }
                        }
                        Some("endif") => {
                            let done = undo.pop().unwrap_or_default();
                            if let Some(u) = undo.last_mut() {
                                u.extend(done);
                            }
                        }
                        Some("undef") => set(rest[5..].trim().to_owned(), None),
                        Some("define") => {
                            match function_defines(line.as_bytes()).into_iter().next() {
                                Some((n, params, variadic, body, object)) => set(
                                    n,
                                    Some(Macro {
                                        params,
                                        variadic,
                                        body,
                                        object,
                                    }),
                                ),
                                None => set(
                                    rest[6..]
                                        .trim_start()
                                        .chars()
                                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                                        .collect(),
                                    None,
                                ),
                            }
                        }
                        _ => {}
                    }
                }
            }
            // comments and literals as they are
            let skip = if directive {
                None
            } else if text[i..].starts_with("//") {
                Some(text[i..].find('\n').map_or(b.len(), |e| i + e))
            } else if text[i..].starts_with("/*") {
                Some(text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2))
            } else if c == b'"' || c == b'\'' {
                Some(literal_end(b, i))
            } else {
                None
            };
            if let Some(end) = skip {
                out.push_str(&text[i..end]);
                i = end;
                continue;
            }
            if directive || !(c.is_ascii_alphabetic() || c == b'_') || (i > 0 && is_word(b[i - 1]))
            {
                let ch = text[i..].chars().next().unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            let start = i;
            while i < b.len() && is_word(b[i]) {
                i += 1;
            }
            let name = &text[start..i];
            match self.call(&local, &text, start, name, &mut Vec::new(), 0) {
                Some((expansion, mut end)) => {
                    // `REAL(f);` whose expansion ends with its own `;` or `}`: the second `;` is an empty
                    // declaration the grammar refuses
                    // (not after `= {...}`: an initializer needs its `;`)
                    let tail = expansion.trim_end();
                    if tail.ends_with(';') || (tail.ends_with('}') && !initializer(tail)) {
                        let after =
                            text[end..].len() - text[end..].trim_start_matches([' ', '\t']).len();
                        if text[end + after..].starts_with(';') {
                            end += after + 1;
                        }
                    }
                    let breaks = text[start..end].matches('\n').count();
                    out.push_str(&expansion);
                    out.extend(std::iter::repeat_n('\n', breaks));
                    changed = true;
                    // the call's last line: what follows `)` stays on its line
                    line_start = false;
                    i = end;
                }
                None => out.push_str(name),
            }
        }
        let out = match block_macros(&out) {
            Some(o) => {
                changed = true;
                o
            }
            None => out,
        };
        changed.then(|| out.into_bytes())
    }

    /// The expansion of the call to `name` at `start` in `text` (one line), and where the call ends.
    fn call(
        &self,
        local: &HashMap<String, Option<Macro>>,
        text: &str,
        start: usize,
        name: &str,
        active: &mut Vec<String>,
        depth: u32,
    ) -> Option<(String, usize)> {
        let m = match local.get(name) {
            Some(m) => m.as_ref()?,
            None => self.defs.get(name)?,
        };
        if depth > 4 || active.iter().any(|a| a == name) {
            return None;
        }
        if m.object {
            return Some((m.body.clone(), start + name.len()));
        }
        let b = text.as_bytes();
        let mut j = start + name.len();
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if b.get(j) != Some(&b'(') {
            return None;
        }
        // the arguments, split at commas outside brackets and literals
        let mut args: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut level = 0;
        let mut k = j + 1;
        loop {
            let c = *b.get(k)?;
            match c {
                b'"' | b'\'' => {
                    let e = literal_end(b, k);
                    cur.push_str(&text[k..e]);
                    k = e;
                    continue;
                }
                b'(' | b'[' | b'{' => level += 1,
                b')' | b']' | b'}' if level > 0 => level -= 1,
                b')' => {
                    args.push(cur.trim().to_owned());
                    k += 1;
                    break;
                }
                b',' if level == 0 => {
                    args.push(cur.trim().to_owned());
                    cur.clear();
                    k += 1;
                    continue;
                }
                _ => {}
            }
            let ch = text[k..].chars().next()?;
            cur.push(if ch == '\n' { ' ' } else { ch });
            k += ch.len_utf8();
        }
        if args.len() == 1 && args[0].is_empty() && m.params.is_empty() {
            args.clear();
        }
        if args.len() < m.params.len() || (args.len() > m.params.len() && !m.variadic) {
            return None;
        }
        let rest = args.split_off(m.params.len()).join(", ");
        let value = |w: &str| -> Option<String> {
            if w == "__VA_ARGS__" && m.variadic {
                return Some(rest.clone());
            }
            m.params
                .iter()
                .position(|p| p == w)
                .map(|i| args[i].clone())
        };
        // substitute: `#p` makes a string, `a ## b` pastes, `__VA_OPT__(x)` is `x` when there are extra arguments
        let body = m.body.as_bytes();
        let mut s = String::new();
        let mut p = 0;
        let mut drop = Vec::new(); // the `)` of a `__VA_OPT__(` kept
        while p < body.len() {
            let c = body[p];
            if drop.contains(&p) {
                p += 1;
                continue;
            }
            if m.body[p..].starts_with("__VA_OPT__") && m.variadic {
                let open = p + 10 + m.body[p + 10..].len() - m.body[p + 10..].trim_start().len();
                let mut depth = 0;
                let close = (open..body.len()).find(|&x| {
                    match body[x] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                });
                if body.get(open) == Some(&b'(')
                    && let Some(close) = close
                {
                    if rest.trim().is_empty() {
                        p = close + 1;
                    } else {
                        drop.push(close);
                        p = open + 1;
                    }
                    continue;
                }
            }
            if c == b'"' || c == b'\'' {
                let e = literal_end(body, p);
                s.push_str(&m.body[p..e]);
                p = e;
            } else if m.body[p..].starts_with("##") {
                while s.ends_with(' ') {
                    s.pop();
                }
                p += 2;
                while p < body.len() && body[p] == b' ' {
                    p += 1;
                }
            } else if c == b'#' {
                let mut q = p + 1;
                while q < body.len() && body[q] == b' ' {
                    q += 1;
                }
                let e = (q..body.len())
                    .find(|&x| !is_word(body[x]))
                    .unwrap_or(body.len());
                match value(&m.body[q..e]) {
                    Some(v) => s.push_str(&format!("{:?}", v)),
                    None => s.push('#'),
                }
                p = if e > q { e } else { p + 1 };
            } else if c.is_ascii_alphabetic() || c == b'_' {
                let e = (p..body.len())
                    .find(|&x| !is_word(body[x]))
                    .unwrap_or(body.len());
                let w = &m.body[p..e];
                s.push_str(&value(w).unwrap_or_else(|| w.to_owned()));
                p = e;
            } else {
                let ch = m.body[p..].chars().next().unwrap_or(' ');
                s.push(ch);
                p += ch.len_utf8();
            }
        }
        // macros inside the expansion
        active.push(name.to_owned());
        let sb = s.as_bytes();
        let mut out = String::new();
        let mut q = 0;
        while q < sb.len() {
            let c = sb[q];
            if c == b'"' || c == b'\'' {
                let e = literal_end(sb, q);
                out.push_str(&s[q..e]);
                q = e;
            } else if (c.is_ascii_alphabetic() || c == b'_') && (q == 0 || !is_word(sb[q - 1])) {
                let e = (q..sb.len()).find(|&x| !is_word(sb[x])).unwrap_or(sb.len());
                match self.call(local, &s, q, &s[q..e], active, depth + 1) {
                    Some((x, end)) => {
                        out.push_str(&x);
                        q = end;
                    }
                    None => {
                        out.push_str(&s[q..e]);
                        q = e;
                    }
                }
            } else {
                let ch = s[q..].chars().next().unwrap_or(' ');
                out.push(ch);
                q += ch.len_utf8();
            }
        }
        active.pop();
        Some((out, k))
    }
}

/// Macros carto does not know (from a header it does not read, such as a test framework's) used as the head of a
/// block: `TEST_CASE("name") { ... }` at the start of a line becomes `void TEST_CASE() { ... }`, a function;
/// `SUBCASE("x") { ... }` further in becomes `if (SUBCASE("x")) { ... }`; one alone on a line at its start
/// (`LS_SELF_MAIN(run)`, declarations it writes) is blanked. Lines are kept. `None` when there is none.
fn block_macros(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    let mut i = 0;
    let mut line_start = 0;
    let mut directive = false;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            directive = directive && continues(b, i);
            line_start = i + 1;
            out.push('\n');
            i += 1;
            continue;
        }
        if text[line_start..i].trim().is_empty() && c == b'#' {
            directive = true;
        }
        let skip = if directive {
            None
        } else if text[i..].starts_with("//") {
            Some(text[i..].find('\n').map_or(b.len(), |e| i + e))
        } else if text[i..].starts_with("/*") {
            Some(text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2))
        } else if c == b'"' || c == b'\'' {
            Some(literal_end(b, i))
        } else {
            None
        };
        if let Some(end) = skip {
            out.push_str(&text[i..end]);
            i = end;
            continue;
        }
        let word_start =
            !directive && (c.is_ascii_uppercase() || c == b'_') && (i == 0 || !is_word(b[i - 1]));
        if !word_start {
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let start = i;
        while i < b.len() && is_word(b[i]) {
            i += 1;
        }
        let name = &text[start..i];
        let caps = name.len() >= 3
            && name.bytes().any(|x| x.is_ascii_uppercase())
            && !name.bytes().any(|x| x.is_ascii_lowercase());
        // its `(...)`, then what follows
        let mut j = i;
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        let close = (caps && b.get(j) == Some(&b'(')).then(|| {
            let mut level = 0;
            let mut k = j;
            while k < b.len() {
                match b[k] {
                    b'"' | b'\'' => {
                        k = literal_end(b, k);
                        continue;
                    }
                    b'(' => level += 1,
                    b')' => {
                        level -= 1;
                        if level == 0 {
                            return Some(k + 1);
                        }
                    }
                    b'{' | b'}' | b';' => return None,
                    _ => {}
                }
                k += 1;
            }
            None
        });
        let Some(Some(end)) = close else {
            out.push_str(name);
            continue;
        };
        let mut n = end;
        while n < b.len() && b[n].is_ascii_whitespace() {
            n += 1;
        }
        let first = text[line_start..start].trim().is_empty();
        let at_column0 = start == line_start;
        let breaks = text[start..end].matches('\n').count();
        let call = text[start..end].replace('\n', " ");
        let replaced = if b.get(n) == Some(&b'{') && at_column0 {
            Some(format!("void {name}()"))
        } else if b.get(n) == Some(&b'{') && first {
            Some(format!("if ({call})"))
        } else if at_column0
            && (n >= b.len() || text[end..n].contains('\n'))
            && b.get(n) != Some(&b'#')
        {
            Some(String::new())
        } else {
            None
        };
        match replaced {
            Some(r) => {
                out.push_str(&r);
                out.extend(std::iter::repeat_n('\n', breaks));
                changed = true;
                i = end;
            }
            None => out.push_str(name),
        }
    }
    changed.then_some(out)
}

/// Whether the `}` that ends `text` closes an initializer (`= {a, b}`, `f(x, {...})`, `Guard name{m}`), not a
/// block.
fn initializer(text: &str) -> bool {
    let b = text.as_bytes();
    let mut depth = 0usize;
    for i in (0..b.len()).rev() {
        match b[i] {
            b'}' => depth += 1,
            b'{' => {
                depth -= 1;
                if depth == 0 {
                    let before = text[..i].trim_end();
                    let word = &before[before
                        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                        .map_or(0, |w| w + 1)..];
                    // after a name: brace initialization, unless the name is a keyword that opens a block
                    let named = word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                        && ![
                            "else", "do", "try", "const", "noexcept", "override", "final",
                            "mutable",
                        ]
                        .contains(&word)
                        && !before[..before.len() - word.len()]
                            .trim_end()
                            .ends_with("namespace");
                    return before.ends_with(['=', ',', '(', '['])
                        || before.ends_with("return")
                        || named;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether the line break at `at` is escaped (`\` before it, a Windows `\r` between them allowed).
fn continues(b: &[u8], at: usize) -> bool {
    let end = if at > 0 && b[at - 1] == b'\r' {
        at - 1
    } else {
        at
    };
    end > 0 && b[end - 1] == b'\\'
}

/// A macro body that says nothing to a reader of the code: empty, or compiler attributes only.
fn decoration(body: &str) -> bool {
    let mut rest = body.trim();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("[[") {
            match r.find("]]") {
                Some(e) => {
                    rest = r[e + 2..].trim_start();
                    continue;
                }
                None => return false,
            }
        }
        let Some(open) = ["__attribute__", "__declspec"]
            .iter()
            .find_map(|w| rest.strip_prefix(w))
            .map(|r| r.trim_start())
        else {
            return false;
        };
        // the attribute's parentheses or brackets
        let (o, c) = if open.starts_with('(') {
            (b'(', b')')
        } else {
            (b'[', b']')
        };
        let mut depth = 0usize;
        let mut end = None;
        for (i, &b) in open.as_bytes().iter().enumerate() {
            if b == o {
                depth += 1;
            } else if b == c {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end = Some(i + 1);
                    break;
                }
            }
        }
        match end {
            Some(e) => rest = open[e..].trim_start(),
            None => return false,
        }
    }
    true
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Where the string or character literal opening at `i` ends; a digit separator (`10'000`) is no literal.
fn literal_end(b: &[u8], i: usize) -> usize {
    let q = b[i];
    if q == b'\'' {
        let mut k = i;
        while k > 0 && (is_word(b[k - 1]) || b[k - 1] == b'\'') {
            k -= 1;
        }
        if k < i && b[k].is_ascii_digit() {
            return i + 1;
        }
    }
    let mut j = i + 1;
    while j < b.len() && b[j] != q && b[j] != b'\n' {
        j += if b[j] == b'\\' { 2 } else { 1 };
    }
    (j + 1).min(b.len())
}

/// Each `#define NAME(params) body` of a file, continuation lines joined: (name, params, variadic, body, object);
/// `object`: a `#define NAME body` with no parameters whose body opens or closes a block (`{` without its `}`).
fn function_defines(src: &[u8]) -> Vec<(String, Vec<String>, bool, String, bool)> {
    let text = String::from_utf8_lossy(src);
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(rest) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix("define") else {
            continue;
        };
        let mut full = rest.to_owned();
        while full.ends_with('\\') {
            full.pop();
            full.push(' ');
            match lines.next() {
                Some(l) => full.push_str(l),
                None => break,
            }
        }
        if !full.starts_with([' ', '\t']) {
            continue;
        }
        let full = full.trim_start();
        let end = full
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(full.len());
        let (name, rest) = full.split_at(end);
        // `#define BEGIN (void)arg; {`: no parameters, a body that opens or closes a block
        let object = !rest.starts_with('(');
        let (list, rest) = match rest.strip_prefix('(') {
            Some(r) => match r.find(')') {
                Some(close) => (&r[..close], &r[close + 1..]),
                None => continue,
            },
            None => ("", rest),
        };
        let mut params: Vec<String> = list.split(',').map(|p| p.trim().to_owned()).collect();
        if params.len() == 1 && params[0].is_empty() {
            params.clear();
        }
        let variadic = params.last().is_some_and(|p| p == "...");
        if variadic {
            params.pop();
        }
        // a body cut of its comments, on one line
        let mut body = rest.to_owned();
        while let Some(a) = body.find("/*") {
            match body[a..].find("*/") {
                Some(e) => body.replace_range(a..a + e + 2, " "),
                None => body.truncate(a),
            }
        }
        if let Some(a) = body.find("//") {
            body.truncate(a);
        }
        if name.is_empty()
            || params.iter().any(|p| p.is_empty() || p.contains(' '))
            || (object && body.matches('{').count() == body.matches('}').count())
        {
            continue;
        }
        out.push((
            name.to_owned(),
            params,
            variadic,
            body.split_whitespace().collect::<Vec<_>>().join(" "),
            object,
        ));
    }
    out
}

/// A name a project made up, to blank when it stands for nothing: in capitals (`EXPORT`), or with a capital or an
/// underscore in it (`redisAtomic`, `__stored_key`); a plain word (`inline`, `const`) is the language's.
fn made_up(n: &str) -> bool {
    is_macro_name(n)
        || (n.len() >= 3 && (n.contains('_') || n.bytes().any(|b| b.is_ascii_uppercase())))
}

/// An all-capitals name of three characters or more: the macro convention, so that `inline` or `assert` stay.
fn is_macro_name(n: &str) -> bool {
    n.len() >= 3
        && n.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && n.bytes().any(|b| b.is_ascii_uppercase())
}

enum Body {
    FunctionLike,
    /// Only attributes (removed) and these words.
    Words(Vec<String>),
    Other,
}

/// Each one-line `#define NAME body` of a file.
fn define_lines(src: &[u8]) -> Vec<(String, Body)> {
    let text = String::from_utf8_lossy(src);
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix("define") else {
            continue;
        };
        if !rest.starts_with([' ', '\t']) || line.ends_with('\\') {
            continue;
        }
        let rest = rest.trim_start();
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let (name, body) = rest.split_at(end);
        if name.is_empty() {
            continue;
        }
        let body = if body.starts_with('(') {
            Body::FunctionLike
        } else {
            attribute_body(strip_comment(body))
        };
        out.push((name.to_owned(), body));
    }
    out
}

fn strip_comment(s: &str) -> &str {
    let cut = [s.find("//"), s.find("/*")].into_iter().flatten().min();
    cut.map_or(s, |c| &s[..c])
}

/// The words of a body once `__attribute__((…))`, `__declspec(…)` and `[[…]]` are removed, if all are attribute
/// words or names (other macros, checked later); `Other` for anything else.
fn attribute_body(body: &str) -> Body {
    let b = body.as_bytes();
    let mut words = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if body[i..].starts_with("[[") {
            match body[i..].find("]]") {
                Some(e) => i += e + 2,
                None => return Body::Other,
            }
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let w = &body[s..i];
            if w == "__attribute__" || w == "__declspec" {
                // the parenthesised group after it
                while i < b.len() && b[i].is_ascii_whitespace() {
                    i += 1;
                }
                if b.get(i) != Some(&b'(') {
                    return Body::Other;
                }
                let mut depth = 0;
                while i < b.len() {
                    match b[i] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                    if depth == 0 {
                        break;
                    }
                }
            } else if ATTRIBUTE_WORDS.contains(&w) {
            } else if is_macro_name(w) {
                words.push(w.to_owned());
            } else {
                return Body::Other;
            }
        } else if body[i..].starts_with("\"C\"") {
            i += 3; // extern "C"
        } else {
            return Body::Other;
        }
    }
    Body::Words(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macros_expand_in_place() {
        let defs: &[u8] = b"#define LOG(fmt, ...) log_at(__LINE__, fmt, __VA_ARGS__)\n#define SELF(x) SELF(x + 1)\n#define TWICE(x) LOG(\"%d\", x); LOG(\"%d\", x)\n";
        let e = Expander::new([defs].into_iter(), &[]);
        let out = |s: &str| String::from_utf8(e.apply(s.as_bytes()).unwrap()).unwrap();
        assert_eq!(out("LOG(\"a\", 1, 2);"), "log_at(__LINE__, \"a\", 1, 2);");
        // a macro naming itself stops there; strings and comments stay as they are
        assert_eq!(out("SELF(1); // LOG(x)"), "SELF(1 + 1); // LOG(x)");
        // a call over two lines keeps its line count
        assert_eq!(
            out("TWICE(\n 3);\nnext();"),
            "log_at(__LINE__, \"%d\", 3); log_at(__LINE__, \"%d\", 3)\n;\nnext();"
        );
        assert!(e.apply(b"plain(1);").is_none());
    }

    #[test]
    fn macros_in_reading_order_and_unknown_blocks() {
        let e = Expander::new(std::iter::empty(), &[]);
        let out = |s: &str| String::from_utf8(e.apply(s.as_bytes()).unwrap()).unwrap();
        // what a `#define` says holds until the next one or an `#undef`
        let s = "#define F(x) a(x)\nF(1);\n#undef F\nF(0);\n#define F(x) \\\n  b(x)\nF(2);\n";
        let o = out(s);
        assert!(
            o.contains("\na(1);\n") && o.contains("\nF(0);\n") && o.contains("\nb(2);\n"),
            "{o}"
        );
        assert_eq!(o.lines().count(), s.lines().count());
        // a directive's continuation lines are its own, never expanded
        let s = "#define F(x) a(x)\n#define G(x) \\\n  F(x)\nG(3);\n";
        let o = out(s);
        assert!(o.contains("\\\n  F(x)\n") && o.ends_with("a(3);\n"), "{o}");
        // an expansion that ends a declaration takes the `;` after the call
        let s = "#define DECL(n) int n;\nDECL(a);\nDECL(b) ;\n";
        assert!(out(s).ends_with("\nint a;\nint b;\n"), "{}", out(s));
        // a test framework's macros, not read: blocks become a function and an `if`, a lone call goes
        let s = "TEST_CASE(\"t\") {\n  SUBCASE(\"s\") {\n    run();\n  }\n}\nLS_MAIN(run)\nint x = MAX(1, 2);\n";
        assert_eq!(
            out(s),
            "void TEST_CASE() {\n  if (SUBCASE(\"s\")) {\n    run();\n  }\n}\n\nint x = MAX(1, 2);\n"
        );
    }

    #[test]
    fn attribute_or_nothing() {
        assert!(super::decoration("") && super::decoration("__attribute__((guarded_by(x)))"));
        assert!(super::decoration("[[nodiscard]] __declspec(dllexport)"));
        assert!(!super::decoration("__attribute__((x)) int") && !super::decoration("f(x)"));
        let h = b"#ifdef __clang__
#define GUARDED_BY(x) __attribute__((guarded_by(x)))
#else
#define GUARDED_BY(x)
#endif
";
        let e = Expander::new(std::iter::once(&h[..]), &[]);
        let out = String::from_utf8(
            e.apply(
                b"int n GUARDED_BY(cs);
",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            out.split_whitespace().collect::<Vec<_>>(),
            ["int", "n", ";"]
        );
    }

    #[test]
    fn windows_line_breaks() {
        let e = Expander::new(std::iter::empty(), &[]);
        let src = b"#define REG(n) \\
    reg(#n, RM_ ## n)
void f(void) {
    REG(Alloc);
}
";
        let out = String::from_utf8(e.apply(src).unwrap()).unwrap();
        assert!(out.contains("reg(\"Alloc\", RM_Alloc);"), "{out}");
    }

    #[test]
    fn directive_on_the_last_line() {
        let e = Expander::new(std::iter::empty(), &[]);
        let srcs: [&[u8]; 4] = [b"int a;\n#endif", b"#", b"#define F(x) x \\", b"F(1);\n#"];
        for src in srcs {
            let _ = e.apply(src);
        }
    }

    #[test]
    fn cplusplus_settled_by_language() {
        let src = b"#ifdef __cplusplus\nextern \"C\" {\n#endif\nvoid g(void);\n#if !defined(__cplusplus)\nint c_only;\n#else\nint cpp_only;\n#endif\n#ifdef __cplusplus\n}\n#endif\n";
        let words = |v: Vec<u8>| {
            String::from_utf8(v)
                .unwrap()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(
            words(super::settle_language(src, true).unwrap()),
            "extern \"C\" { void g(void); int cpp_only; }"
        );
        assert_eq!(
            words(super::settle_language(src, false).unwrap()),
            "void g(void); int c_only;"
        );
        let out = super::settle_language(src, true).unwrap();
        assert_eq!(out.len(), src.len());
        assert_eq!(out.iter().filter(|&&b| b == b'\n').count(), 12);
        assert!(super::settle_language(b"#ifdef X\nint a;\n#endif\n", true).is_none());
    }

    #[test]
    fn conditional_halves_read_apart() {
        let src = b"#ifndef A_H\n#ifdef _WIN32\nint f(void) {\n#else\nint f(int x) {\n#endif\n  return 0;\n}\n#if 0\nold();\n#endif\n#endif\n";
        let [a, b] = variants(src).unwrap();
        let s = |v: &[u8]| String::from_utf8(v.to_vec()).unwrap().replace(' ', "");
        assert_eq!(s(&a), "\n\nintf(void){\n\n\n\nreturn0;\n}\n\n\n\n\n");
        assert_eq!(s(&b), "\n\n\n\nintf(intx){\n\nreturn0;\n}\n\n\n\n\n");
        assert_eq!(a.len(), src.len());
        assert!(variants(b"int x;\n").is_none());
    }

    #[test]
    fn compiler_attributes_and_typeof() {
        let b = Blank::new(std::iter::empty(), &[]);
        let out = |s: &str| String::from_utf8(b.apply(s.as_bytes()).unwrap()).unwrap();
        let s = "static int x __attribute__((unused));\n__typeof__(&f) g = 0;\n";
        let o = out(s);
        assert_eq!(o.len(), s.len());
        assert_eq!(
            o.split_whitespace().collect::<Vec<_>>(),
            ["static", "int", "x", ";", "void*", "g", "=", "0;"]
        );
        // who runs it stays written
        assert!(
            b.apply(b"__attribute__((constructor)) static void init(void) {}\n")
                .is_none()
        );
    }

    #[test]
    fn attribute_macros_are_blanked_in_place() {
        let header = b"#define MY_API __attribute__((visibility(\"default\")))\n#define MY_CALL\n\
            #define BOTH MY_API MY_CALL\n#define SIZE 4\n#define LOG(x) puts(x)\n#define MY_H\n";
        let b = Blank::new([&header[..]].into_iter(), &["TEST_CASE".into()]);
        let src =
            b"#ifndef MY_H\nBOTH void WINAPI f(int SIZE);\nTEST_CASE(\"a\n b\") { LOG(\"x\"); }\n";
        let out = b.apply(src).unwrap();
        assert_eq!(out.len(), src.len());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "#ifndef MY_H\n     void        f(int SIZE);\n            \n     { LOG(\"x\"); }\n"
        );
        assert!(b.fingerprint.contains("TEST_CASE()") && !b.fingerprint.contains("SIZE"));
    }
}
