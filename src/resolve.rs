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

/// Where Python, JS/TS and Go imports lead: the files of a module.
struct Modules {
    path: HashMap<i64, (String, String)>,
    by_path: HashMap<String, i64>,
    /// Python: every trailing part of a module's dotted path (`pkg/mod`, `mod`) → its files.
    py: HashMap<String, Vec<i64>>,
    go_dirs: HashMap<String, Vec<i64>>,
    go_mods: Vec<(String, String)>,
    /// file → alias → (name, module)
    uses: HashMap<i64, HashMap<String, (Option<String>, String)>>,
}

impl Modules {
    fn load(tx: &Transaction, go_mods: &[(String, String)]) -> anyhow::Result<Modules> {
        let mut m = Modules {
            path: HashMap::new(),
            by_path: HashMap::new(),
            py: HashMap::new(),
            go_dirs: HashMap::new(),
            go_mods: go_mods.to_vec(),
            uses: HashMap::new(),
        };
        let mut q = tx.prepare("select id, path, lang from files")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (id, path, lang): (i64, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            match lang.as_str() {
                "python" => {
                    let module = path.trim_end_matches(".py");
                    let module = module.strip_suffix("/__init__").unwrap_or(module);
                    let parts: Vec<&str> = module.split('/').collect();
                    for i in 0..parts.len() {
                        m.py.entry(parts[i..].join("/")).or_default().push(id);
                    }
                }
                "go" => m.go_dirs.entry(parent(&path)).or_default().push(id),
                _ => {}
            }
            m.by_path.insert(path.clone(), id);
            m.path.insert(id, (path, lang));
        }
        let mut q = tx.prepare("select file, alias, name, module from imports")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            m.uses
                .entry(r.get(0)?)
                .or_default()
                .insert(r.get(1)?, (r.get(2)?, r.get(3)?));
        }
        Ok(m)
    }

    /// The files of `module` imported from `file`: `Some(empty)` for a module from outside the repository,
    /// `None` when it cannot be told.
    fn files(&self, file: i64, module: &str) -> Option<Vec<i64>> {
        let (path, lang) = self.path.get(&file)?;
        let dir = parent(path);
        let exact = |cands: &[String]| -> Option<Vec<i64>> {
            let found: Vec<i64> = cands
                .iter()
                .filter_map(|c| self.by_path.get(c).copied())
                .collect();
            (!found.is_empty()).then_some(found)
        };
        match lang.as_str() {
            "python" => {
                let dots = module.len() - module.trim_start_matches('.').len();
                let rest = module[dots..].replace('.', "/");
                if dots > 0 {
                    let mut base = dir;
                    for _ in 1..dots {
                        base = parent(&base);
                    }
                    let t = crate::index::join(&base, &rest);
                    return exact(&[format!("{t}.py"), format!("{t}/__init__.py")]);
                }
                match self.py.get(&rest).map(Vec::as_slice) {
                    None => Some(Vec::new()),
                    Some([one]) => Some(vec![*one]),
                    Some(_) => None,
                }
            }
            "go" => {
                if self.go_mods.is_empty() {
                    return None;
                }
                for (d, m) in &self.go_mods {
                    let rest = if module == m {
                        Some("")
                    } else {
                        module
                            .strip_prefix(m.as_str())
                            .and_then(|r| r.strip_prefix('/'))
                    };
                    if let Some(rest) = rest {
                        return self.go_dirs.get(&crate::index::join(d, rest)).cloned();
                    }
                }
                Some(Vec::new())
            }
            _ if module.starts_with("./") || module.starts_with("../") => {
                let t = crate::index::join(&dir, module);
                let stem = t
                    .strip_suffix(".js")
                    .or_else(|| t.strip_suffix(".mjs"))
                    .or_else(|| t.strip_suffix(".jsx"))
                    .unwrap_or(&t);
                let mut cands = vec![t.clone()];
                for ext in ["ts", "tsx", "js", "jsx", "mjs", "cjs"] {
                    cands.push(format!("{stem}.{ext}"));
                    cands.push(format!("{t}/index.{ext}"));
                }
                exact(&cands)
            }
            _ => None,
        }
    }
}

pub fn rebuild(
    tx: &Transaction,
    deps: &crate::index::CrateDeps,
    go_mods: &[(String, String)],
) -> anyhow::Result<()> {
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
    let modules = Modules::load(tx, go_mods)?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let (src, file): (Option<i64>, i64) = (r.get(0)?, r.get(1)?);
        let (name, mut kind): (String, String) = (r.get(2)?, r.get(3)?);
        let mut qual: Option<String> = r.get(7)?;
        // Python, JS/TS, Go: a name the file imports, or `m.f()` on an imported module, goes to that module
        let mut from_import = false;
        if let Some(uses) = modules.uses.get(&file) {
            let by_alias = qual.is_some();
            let hit = uses.get(qual.as_deref().unwrap_or(&name));
            let here = by_name
                .get(&name)
                .is_some_and(|ds| ds.iter().any(|d| d.file == file));
            if let Some((iname, module)) = hit.filter(|_| by_alias || !here) {
                // (files, the name looked for, the type it belongs to)
                let target = match (by_alias, iname) {
                    (false, n) => modules
                        .files(file, module)
                        .map(|f| (f, n.clone().unwrap_or(name.clone()), None)),
                    (true, None) => modules.files(file, module).map(|f| (f, name.clone(), None)),
                    // `from pkg import mod` then `mod.f()`; else an imported class: `Foo.bar()`
                    (true, Some(n)) => {
                        let sub = if module.ends_with('.') {
                            format!("{module}{n}")
                        } else {
                            format!("{module}.{n}")
                        };
                        match modules.files(file, &sub).filter(|f| !f.is_empty()) {
                            Some(f) => Some((f, name.clone(), None)),
                            None => modules
                                .files(file, module)
                                .map(|f| (f, name.clone(), Some(n.clone()))),
                        }
                    }
                };
                match target {
                    // from outside the repository
                    Some((files, _, _)) if files.is_empty() => continue,
                    Some((files, wanted, owner)) => {
                        let found: Vec<&Def> = by_name
                            .get(&wanted)
                            .into_iter()
                            .flatten()
                            .filter(|d| {
                                files.contains(&d.file)
                                    && targets(&kind, &d.kind)
                                    && d.owner == owner
                                    && Some(d.id) != src
                            })
                            .collect();
                        if !found.is_empty() && found.len() <= FAN {
                            for d in found {
                                ins.execute(params![src, file, d.id, kind, "import"])?;
                            }
                            continue;
                        }
                    }
                    None => {}
                }
                // not told: `m.f()` stays a call through a value, as before imports were read (`Foo.bar()` on an
                // imported class still tries Foo's methods first)
                if by_alias {
                    kind = "method".into();
                    from_import = true;
                    if iname.is_none() {
                        qual = None;
                    }
                }
            }
        }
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
        // a bare name passed as a value is a function: a method needs its type (`Self::f`, `Foo::bar`), Java and C#
        // aside (`this::f`, a method group)
        let bare_value = kind == "callback" && qual.is_none() && !matches!(fam, "java" | "csharp");
        let same: Vec<&Def> = defs
            .iter()
            .filter(|d| d.family == fam && targets(&kind, &d.kind) && (in_test || !d.test))
            .filter(|d| !bare_value || d.kind == "function")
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
        if on_self || from_import {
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
