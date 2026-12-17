//! Links from references to definitions, by name, with how sure each one is.
//!
//! A reference names its target; carto does not type-check. Among the definitions of that name, in the same
//! language family, it keeps: those of the same file (`file`), else of the same folder (`dir`), else the only one
//! (`unique`), else up to [`FAN`] of them (`ambiguous`, every one linked), else none.
//!
//! Two kinds of reference say little and are held back:
//! - a name of the standard libraries ([`COMMON`]: `unwrap`, `push_back`, `append`, `Ok`...) links only within
//!   its file: elsewhere it is almost always the library's;
//! - a call through a value (`x.f()`) never takes the `ambiguous` rung.
//!
//! Across languages carto links only what declares itself: a Rust call to a function its file declares in an
//! `extern "C"` block goes to the C/C++ definitions of that name, and a C/C++ call with no C/C++ definition goes
//! to a Rust `extern "C"`/`#[no_mangle]` function (`ffi`).

use std::collections::HashMap;

use rusqlite::{Transaction, params};

pub const FAN: usize = 6;

/// Standard-library names (Rust, C++, Python, JavaScript/TypeScript, Go, Java, C#) that a repository also defines
/// often enough to drown the real links.
pub const COMMON: &[&str] = &[
    "Err",
    "None",
    "Ok",
    "Some",
    "abs",
    "add",
    "all",
    "any",
    "append",
    "apply",
    "as_bytes",
    "as_mut",
    "as_mut_ptr",
    "as_ptr",
    "as_ref",
    "as_str",
    "assert",
    "at",
    "begin",
    "compare_exchange",
    "display",
    "exchange",
    "fetch_add",
    "fetch_sub",
    "free",
    "load",
    "malloc",
    "memcpy",
    "memset",
    "move",
    "printf",
    "store",
    "strlen",
    "swap",
    "to_vec",
    "bind",
    "borrow",
    "borrow_mut",
    "c_str",
    "call",
    "catch",
    "chain",
    "clear",
    "clone",
    "cloned",
    "close",
    "collect",
    "contains",
    "copied",
    "count",
    "data",
    "debug",
    "default",
    "delete",
    "emplace_back",
    "empty",
    "end",
    "entry",
    "enumerate",
    "eq",
    "err",
    "error",
    "expect",
    "extend",
    "filter",
    "filter_map",
    "find",
    "first",
    "flat_map",
    "fmt",
    "forEach",
    "for_each",
    "format",
    "from",
    "get",
    "get_mut",
    "has",
    "hash",
    "includes",
    "indexOf",
    "info",
    "insert",
    "into",
    "into_iter",
    "is_empty",
    "is_none",
    "is_some",
    "isinstance",
    "items",
    "iter",
    "iter_mut",
    "join",
    "keys",
    "last",
    "len",
    "length",
    "lock",
    "log",
    "map",
    "map_err",
    "max",
    "min",
    "next",
    "ok",
    "parse",
    "pop",
    "print",
    "println",
    "push",
    "push_back",
    "push_str",
    "range",
    "read",
    "remove",
    "replace",
    "reserve",
    "resize",
    "rev",
    "set",
    "size",
    "skip",
    "slice",
    "sort",
    "sort_by",
    "split",
    "starts_with",
    "str",
    "substr",
    "sum",
    "take",
    "then",
    "toString",
    "to_owned",
    "to_string",
    "trim",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
    "values",
    "warn",
    "with_capacity",
    "write",
    "zip",
    "back",
    "erase",
    "front",
    "emplace",
    "pop_front",
    "push_front",
    // library calls by path (`fs::metadata`, `mem::zeroed`) and Python builtins and string methods
    "canonicalize",
    "concat",
    "create_dir_all",
    "dumps",
    "elapsed",
    "exists",
    "loads",
    "metadata",
    "now",
    "open",
    "read_dir",
    "read_to_string",
    "round",
    "sleep",
    "sorted",
    "spawn",
    "strip",
    "zeroed",
];

struct Def {
    id: i64,
    file: i64,
    dir: String,
    family: &'static str,
    kind: String,
    ffi: bool,
    test: bool,
    owner: Option<String>,
    /// File name without extension.
    stem: String,
    /// Rust: the crate it is in, `name@folder` (from its Cargo.toml).
    krate: Option<String>,
}

/// A crate's name in `use` paths, from `name@folder`.
fn crate_name(krate: &str) -> &str {
    krate.split('@').next().unwrap_or(krate)
}

/// The Rust module names a definition can be reached by: its file's stem, and its folder for mod.rs/lib.rs.
fn module_of(d: &Def) -> impl Iterator<Item = &str> {
    let stem = d.stem.as_str();
    let dir = d.dir.rsplit('/').next().unwrap_or("");
    // `other_crate::f()` for what sits at the top of its `src/`
    let at_top = d.dir == "src" || d.dir.ends_with("/src");
    let krate = d.krate.as_deref().filter(|_| at_top).map_or("", crate_name);
    [stem, dir, krate, "crate", "super", "self"]
        .into_iter()
        .filter(|m| !m.is_empty())
}

fn family(lang: &str) -> &'static str {
    match lang {
        "c" | "cpp" => "c",
        "javascript" | "typescript" | "tsx" => "js",
        "rust" => "rust",
        "go" => "go",
        "python" => "python",
        "java" => "java",
        "csharp" => "csharp",
        _ => "bash",
    }
}

fn parent(path: &str) -> String {
    path.rsplit_once('/')
        .map_or(String::new(), |(d, _)| d.to_owned())
}

/// What a reference of this kind can point at.
fn targets(ref_kind: &str, def_kind: &str) -> bool {
    match ref_kind {
        "macro" => def_kind == "macro",
        "call" | "send" | "method" => matches!(def_kind, "function" | "method" | "class"),
        "callback" => matches!(def_kind, "function" | "method"),
        _ => matches!(def_kind, "class" | "interface" | "type" | "module"),
    }
}

pub fn rebuild(tx: &Transaction, deps: &crate::index::CrateDeps) -> anyhow::Result<()> {
    tx.execute("delete from edges", [])?;
    let mut by_name: HashMap<String, Vec<Def>> = HashMap::new();
    {
        let mut q = tx.prepare(
            "select s.id, s.file, s.name, s.kind, s.ffi, f.path, f.lang, s.test or f.test, s.owner, f.krate from symbols s \
             join files f on f.id = s.file",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(5)?;
            let lang: String = r.get(6)?;
            let def = Def {
                id: r.get(0)?,
                file: r.get(1)?,
                kind: r.get(3)?,
                ffi: r.get(4)?,
                test: r.get(7)?,
                owner: r.get(8)?,
                stem: path
                    .rsplit('/')
                    .next()
                    .and_then(|f| f.split('.').next())
                    .unwrap_or("")
                    .replace('-', "_"),
                krate: r.get(9)?,
                dir: parent(&path),
                family: family(&lang),
            };
            by_name.entry(r.get(2)?).or_default().push(def);
        }
    }
    let mut ins =
        tx.prepare("insert into edges(src, src_file, dst, kind, conf) values (?1,?2,?3,?4,?5)")?;
    let mut q = tx.prepare(
        "select r.src, r.file, r.name, r.kind, f.path, f.lang, f.test or coalesce(s.test, 0), r.qual, s.owner, f.imports, f.krate from refs r \
         join files f on f.id = r.file left join symbols s on s.id = r.src",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let (src, file): (Option<i64>, i64) = (r.get(0)?, r.get(1)?);
        let (name, kind): (String, String) = (r.get(2)?, r.get(3)?);
        let Some(defs) = by_name.get(&name) else {
            continue;
        };
        let (path, lang, in_test): (String, String, bool) = (r.get(4)?, r.get(5)?, r.get(6)?);
        // a name in a string: the one function of that name, in any language (a mod naming a host function).
        // Not from tests: they quote names in their checks far more than they call by name
        if kind == "string" {
            if in_test {
                continue;
            }
            let f: Vec<&Def> = defs
                .iter()
                .filter(|d| matches!(d.kind.as_str(), "function" | "method") && !d.test)
                .collect();
            if let [d] = f[..]
                && Some(d.id) != src
            {
                ins.execute(params![src, file, d.id, kind, "weak"])?;
            }
            continue;
        }
        let (dir, fam) = (parent(&path), family(&lang));
        // production code never calls into tests
        let same: Vec<&Def> = defs
            .iter()
            .filter(|d| d.family == fam && targets(&kind, &d.kind) && (in_test || !d.test))
            .collect();
        // Rust: another crate only if this file imports it; by the crate its Cargo.toml names under that name
        // (a `path` dependency, perhaps renamed), else by crate name
        let own: Option<String> = r.get(10)?;
        let own_deps = own.as_ref().and_then(|o| deps.get(o));
        let same: Vec<&Def> = if fam == "rust" {
            let imports: Option<String> = r.get(9)?;
            let imports = imports.unwrap_or_default();
            same.into_iter()
                .filter(|d| match &d.krate {
                    None => true,
                    Some(k) if Some(k) == own.as_ref() => true,
                    Some(k) => match own_deps {
                        Some(m) => imports
                            .split(' ')
                            .any(|i| m.get(i) == Some(&Some(k.clone()))),
                        None => imports.split(' ').any(|i| i == crate_name(k)),
                    },
                })
                .collect()
        } else {
            same
        };
        // `Foo::new()`: the `new` of type Foo; with no type of that name, a free function (`module::f()`)
        let mut qual: Option<String> = r.get(7)?;
        // `self.f()`, `this.f()`: the current type's f; if it has none (inherited, trait default), as unqualified
        let on_self = qual.as_deref() == Some("Self") && kind == "method";
        if qual.as_deref() == Some("Self") {
            qual = r.get(8)?;
        }
        if let Some(q) = &qual {
            let owned: Vec<&Def> = same
                .iter()
                .copied()
                .filter(|d| d.owner.as_deref() == Some(q.as_str()))
                .collect();
            if !owned.is_empty() {
                if owned.len() <= FAN {
                    for d in owned.into_iter().filter(|d| Some(d.id) != src) {
                        ins.execute(params![src, file, d.id, kind, "type"])?;
                    }
                }
                continue;
            }
        }
        if on_self {
            qual = None;
        }
        let same: Vec<&Def> = match &qual {
            // Rust `module::f()`: a function of a file or folder of that name, else a library's (`fs::`, `mem::`)
            Some(q) if fam == "rust" => {
                // `alias::f()`: the crate the alias names, and that crate only
                let named = own_deps.and_then(|m| m.get(q.as_str()));
                same.into_iter()
                    .filter(|d| {
                        d.owner.is_none()
                            && match named {
                                Some(t) if d.krate.is_some() && d.krate != own => {
                                    t.is_some()
                                        && d.krate == *t
                                        && module_of(d)
                                            .any(|m| Some(m) == d.krate.as_deref().map(crate_name))
                                }
                                _ => module_of(d).any(|m| m == q),
                            }
                    })
                    .collect()
            }
            Some(_) => same.into_iter().filter(|d| d.owner.is_none()).collect(),
            None => same,
        };
        if same.is_empty() && kind == "call" {
            let foreign =
                fam == "rust" && defs.iter().any(|d| d.file == file && d.kind == "foreign");
            let ffi: Vec<&Def> = defs
                .iter()
                .filter(|d| d.kind == "function")
                .filter(|d| {
                    (foreign && d.family == "c") || (fam == "c" && d.family == "rust" && d.ffi)
                })
                .collect();
            if !ffi.is_empty() && ffi.len() <= FAN {
                for d in ffi {
                    ins.execute(params![src, file, d.id, kind, "ffi"])?;
                }
            }
            continue;
        }
        let common = name.len() < 3 || COMMON.contains(&name.as_str());
        let callback = kind == "callback";
        // a call through a value is only trusted when one definition can be meant
        let most = if kind == "method" || callback { 1 } else { FAN };
        let in_dir = same.iter().filter(|d| d.dir == dir).count();
        let (picked, conf): (Vec<&Def>, &str) = if same.iter().any(|d| d.file == file) {
            (
                same.into_iter().filter(|d| d.file == file).collect(),
                "file",
            )
        } else if common {
            continue;
        } else if in_dir > 0 && !callback {
            if in_dir > most {
                continue;
            }
            (same.into_iter().filter(|d| d.dir == dir).collect(), "dir")
        } else if same.len() == 1 {
            // `x.f()` with one `f` elsewhere in the repository: as often a library method of the same name
            (
                same,
                if kind == "method" {
                    "ambiguous"
                } else {
                    "unique"
                },
            )
        } else if !same.is_empty() && same.len() <= FAN && kind != "method" && !callback {
            (same, "ambiguous")
        } else {
            continue;
        };
        for d in picked.into_iter().filter(|d| Some(d.id) != src) {
            ins.execute(params![src, file, d.id, kind, conf])?;
        }
    }
    Ok(())
}
