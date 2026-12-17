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
    "inline",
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
            .filter(|n| !other.contains(n) && is_macro_name(n))
            .map(|n| (n.into_bytes(), false))
            .collect();
        names.extend(conf.iter().map(|n| (n.clone().into_bytes(), true)));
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
                directive = directive && i > 0 && src[i - 1] == b'\\';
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
            out[start..i].fill(b' ');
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
        changed.then_some(out)
    }
}

/// Two readings of a file whose `#if`/`#else` halves do not parse together: every first branch kept, then every
/// last one, the others blanked (lines kept); conditional directives blanked too, `#if 0` bodies always. `None`
/// when no conditional has a second branch.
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
                _ => {}
            }
        }
        continued = directive && t.trim_end().ends_with('\\');
        lines.push((start, end, directive, stack.clone()));
    }
    if !branches.iter().any(|&n| n > 1) {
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
    fn conditional_halves_read_apart() {
        let src = b"#ifndef A_H\n#ifdef _WIN32\nint f(void) {\n#else\nint f(int x) {\n#endif\n  return 0;\n}\n#if 0\nold();\n#endif\n#endif\n";
        let [a, b] = variants(src).unwrap();
        let s = |v: &[u8]| String::from_utf8(v.to_vec()).unwrap().replace(' ', "");
        assert_eq!(s(&a), "\n\nintf(void){\n\n\n\nreturn0;\n}\n\n\n\n\n");
        assert_eq!(s(&b), "\n\n\n\nintf(intx){\n\nreturn0;\n}\n\n\n\n\n");
        assert_eq!(a.len(), src.len());
        assert!(variants(b"#ifndef A\nint x;\n#endif\n").is_none());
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
