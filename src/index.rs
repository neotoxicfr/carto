//! `carto index`: read what changed since the last run, then rebuild the links.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rayon::prelude::*;
use rusqlite::{Connection, params};
use tree_sitter::{Parser, Query};

use crate::lang::{self, Lang};
use crate::scan::{self, Parsed};

pub struct Stats {
    pub files: usize,
    pub read: usize,
    pub removed: usize,
    pub symbols: i64,
    pub edges: i64,
}

struct Job {
    path: String,
    lang: Lang,
    src: Vec<u8>,
    hash: String,
}

/// The files carto reads under `root`: .gitignore and hidden folders honoured, `exclude` globs (gitignore syntax)
/// left out, the map's own folder never read.
pub fn walk(root: &Path, exclude: &[String]) -> anyhow::Result<Vec<(String, Lang)>> {
    let mut ov = ignore::overrides::OverrideBuilder::new(root);
    for g in exclude {
        ov.add(&format!("!{g}"))?;
    }
    let mut out = Vec::new();
    for e in ignore::WalkBuilder::new(root)
        .overrides(ov.build()?)
        .build()
    {
        let e = e?;
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let rel = scan::rel(root, e.path());
        // a script without an extension: by its `#!` line
        let lang = Lang::of(&rel).or_else(|| {
            let name = rel.rsplit('/').next().unwrap_or(&rel);
            if name.contains('.') {
                return None;
            }
            let mut head = [0u8; 128];
            let n =
                std::io::Read::read(&mut std::fs::File::open(e.path()).ok()?, &mut head).ok()?;
            Lang::of_shebang(&head[..n])
        });
        if let Some(l) = lang {
            out.push((rel, l));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// The name a Cargo.toml gives its crate in `use` paths: `[lib] name`, else `[package] name`, `-` as `_`.
fn cargo_name(toml: &str) -> Option<String> {
    let (mut section, mut package, mut lib) = ("", None, None);
    for l in toml.lines().map(str::trim) {
        if l.starts_with('[') {
            section = l;
        } else if let Some(v) = l
            .strip_prefix("name")
            .map(str::trim_start)
            .and_then(|v| v.strip_prefix('='))
        {
            let v = Some(v.trim().trim_matches(['"', '\'']).replace('-', "_"));
            match section {
                "[package]" => package = v,
                "[lib]" => lib = v,
                _ => {}
            }
        }
    }
    lib.or(package)
}

/// Rust: per crate (`name@folder`), what its Cargo.toml lets it name: `use` name → the crate of the repository it
/// is (a `path` dependency, renamed or not), or `None` for one from outside (crates.io, git). A crate whose
/// Cargo.toml cannot be read is left out: its files keep linking by crate name.
pub type CrateDeps = HashMap<String, HashMap<String, Option<String>>>;

fn crate_deps(root: &Path, krates: &[String]) -> CrateDeps {
    let read = |dir: &str| -> Option<toml::Table> {
        std::fs::read_to_string(root.join(dir).join("Cargo.toml"))
            .ok()?
            .parse()
            .ok()
    };
    let by_dir: HashMap<&str, &String> = krates
        .iter()
        .map(|k| (k.split_once('@').map_or("", |(_, d)| d), k))
        .collect();
    let mut out = CrateDeps::new();
    for k in krates {
        let (name, dir) = k.split_once('@').unwrap_or((k, ""));
        let Some(toml) = read(dir) else {
            continue;
        };
        // the workspace above it, for `x = { workspace = true }`
        let mut ws: Option<(String, toml::Table)> = None;
        let mut d = Some(dir);
        while let Some(cur) = d {
            if let Some(t) = read(cur).filter(|t| t.contains_key("workspace")) {
                ws = Some((cur.to_owned(), t));
                break;
            }
            d = (!cur.is_empty()).then(|| cur.rsplit_once('/').map_or("", |(p, _)| p));
        }
        let ws_deps = ws.as_ref().and_then(|(d, t)| {
            Some((
                d.as_str(),
                t.get("workspace")?.get("dependencies")?.as_table()?,
            ))
        });
        let mut tables: Vec<&toml::Table> = Vec::new();
        for sec in ["dependencies", "dev-dependencies", "build-dependencies"] {
            tables.extend(toml.get(sec).and_then(|v| v.as_table()));
            for t in toml
                .get("target")
                .and_then(|v| v.as_table())
                .into_iter()
                .flat_map(|t| t.values())
            {
                tables.extend(t.get(sec).and_then(|v| v.as_table()));
            }
        }
        let mut deps: HashMap<String, Option<String>> = HashMap::new();
        deps.insert(name.to_owned(), Some(k.clone()));
        for (alias, spec) in tables.into_iter().flatten() {
            let (base, spec) = match spec.get("workspace").and_then(|w| w.as_bool()) {
                Some(true) => match ws_deps.and_then(|(d, t)| Some((d, t.get(alias)?))) {
                    Some(found) => found,
                    None => continue,
                },
                _ => (dir, spec),
            };
            let target = spec
                .get("path")
                .and_then(|p| p.as_str())
                .and_then(|p| by_dir.get(join(base, p).as_str()).map(|k| (*k).clone()));
            deps.insert(alias.replace('-', "_"), target);
        }
        out.insert(k.clone(), deps);
    }
    out
}

/// Go: each go.mod above a Go file, as (its folder, its module path).
fn go_modules(root: &Path, tx: &Connection) -> anyhow::Result<Vec<(String, String)>> {
    let dirs: Vec<String> = tx
        .prepare("select distinct path from files where lang = 'go'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .filter_map(|p| {
            p.ok().map(|p| {
                p.rsplit_once('/')
                    .map_or(String::new(), |(d, _)| d.to_owned())
            })
        })
        .collect();
    let mut seen: HashMap<String, Option<String>> = HashMap::new();
    for d in dirs {
        let mut cur = Some(d.as_str());
        while let Some(c) = cur {
            if seen.contains_key(c) {
                break;
            }
            let module = std::fs::read_to_string(root.join(c).join("go.mod"))
                .ok()
                .and_then(|t| {
                    t.lines()
                        .find_map(|l| l.trim().strip_prefix("module "))
                        .map(|m| m.trim().trim_matches('"').to_owned())
                });
            let found = module.is_some();
            seen.insert(c.to_owned(), module);
            if found {
                break;
            }
            cur = (!c.is_empty()).then(|| c.rsplit_once('/').map_or("", |(p, _)| p));
        }
    }
    let mut out: Vec<(String, String)> = seen
        .into_iter()
        .filter_map(|(d, m)| Some((d, m?)))
        .collect();
    out.sort();
    Ok(out)
}

/// `dir/rel` with `.` and `..` resolved, `/` separated.
/// A folder of the repository holding a `package.json`, a `tsconfig.json` or a `jsconfig.json`: what JS/TS
/// imports of a bare name (`@scope/pkg`, `@app/x`) lead to from the files under it.
#[derive(Debug, Default, Clone)]
pub struct JsRoot {
    pub dir: String,
    /// The package's name, and its entry files (repository paths, extension optional).
    pub name: Option<String>,
    pub entries: Vec<String>,
    /// The packages it depends on: an import of one of them leaves the repository.
    pub deps: Option<Vec<String>>,
    /// tsconfig `baseUrl` and `paths` (repository paths, `*` kept).
    pub base: Option<String>,
    pub paths: Vec<(String, Vec<String>)>,
}

impl JsRoot {
    pub fn print(&self) -> String {
        format!(
            "js:{}={:?}{:?}{:?}{:?}{:?}",
            self.dir, self.name, self.entries, self.deps, self.base, self.paths
        )
    }
}

/// JSON with comments and trailing commas, as tsconfig allows, made plain.
fn jsonc(t: &str) -> String {
    let b = t.as_bytes();
    let mut out = String::with_capacity(t.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' {
            let mut j = i + 1;
            while j < b.len() && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let j = (j + 1).min(b.len());
            out.push_str(&t[i..j]);
            i = j;
        } else if t[i..].starts_with("//") {
            i = t[i..].find('\n').map_or(b.len(), |e| i + e);
        } else if t[i..].starts_with("/*") {
            i = t[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
        } else if b[i] == b',' && t[i + 1..].trim_start().starts_with(['}', ']']) {
            i += 1;
        } else {
            let ch = t[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Every folder from a JS/TS file up to the root that holds a package.json or a ts/jsconfig.
fn js_roots(root: &Path, tx: &Connection) -> anyhow::Result<Vec<JsRoot>> {
    let dirs: Vec<String> = tx
        .prepare(
            "select distinct path from files where lang in ('javascript', 'typescript', 'tsx')",
        )?
        .query_map([], |r| r.get::<_, String>(0))?
        .filter_map(|p| {
            p.ok().map(|p| {
                p.rsplit_once('/')
                    .map_or(String::new(), |(d, _)| d.to_owned())
            })
        })
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for d in dirs {
        let mut cur = Some(d);
        while let Some(c) = cur {
            if !seen.insert(c.clone()) {
                break;
            }
            let read = |f: &str| -> Option<serde_json::Value> {
                let t = std::fs::read_to_string(root.join(&c).join(f)).ok()?;
                serde_json::from_str(&jsonc(&t)).ok()
            };
            let mut r = JsRoot {
                dir: c.clone(),
                ..JsRoot::default()
            };
            let mut found = false;
            if let Some(p) = read("package.json") {
                found = true;
                r.name = p["name"].as_str().map(str::to_owned);
                let mut entries: Vec<String> = Vec::new();
                for k in ["source", "module", "main", "types", "browser"] {
                    entries.extend(p[k].as_str().map(str::to_owned));
                }
                // exports: "./x" or {".": "./x"} or {".": {"import": "./x", ...}}
                let dot = if p["exports"].is_object() {
                    &p["exports"]["."]
                } else {
                    &p["exports"]
                };
                match dot {
                    serde_json::Value::String(s) => entries.push(s.clone()),
                    serde_json::Value::Object(o) => {
                        entries.extend(o.values().filter_map(|v| v.as_str().map(str::to_owned)))
                    }
                    _ => {}
                }
                entries.extend(["src/index", "index", "lib/index"].map(str::to_owned));
                r.entries = entries
                    .iter()
                    .map(|e| join(&c, e.trim_start_matches("./")))
                    .collect();
                let mut deps = Vec::new();
                for k in [
                    "dependencies",
                    "devDependencies",
                    "peerDependencies",
                    "optionalDependencies",
                ] {
                    if let Some(o) = p[k].as_object() {
                        deps.extend(o.keys().cloned());
                    }
                }
                deps.sort();
                r.deps = Some(deps);
            }
            for f in ["tsconfig.json", "jsconfig.json"] {
                if read(f).is_none() {
                    continue;
                }
                found = true;
                // `extends` followed: an option set nearer wins; its paths are from the file that sets them
                let (mut base, mut paths) = (None, None);
                let mut at = join(&c, f);
                for _ in 0..4 {
                    let Some(t) = std::fs::read_to_string(root.join(&at))
                        .ok()
                        .and_then(|t| serde_json::from_str::<serde_json::Value>(&jsonc(&t)).ok())
                    else {
                        break;
                    };
                    let here = at
                        .rsplit_once('/')
                        .map_or(String::new(), |(d, _)| d.to_owned());
                    let o = &t["compilerOptions"];
                    if base.is_none() {
                        base = o["baseUrl"]
                            .as_str()
                            .map(|b| join(&here, b.trim_start_matches("./")));
                    }
                    if paths.is_none() && o["paths"].is_object() {
                        paths = Some((o["paths"].clone(), base.clone().unwrap_or(here.clone())));
                    }
                    match t["extends"].as_str() {
                        Some(e) if e.starts_with('.') => {
                            let e = if e.ends_with(".json") {
                                e.to_owned()
                            } else {
                                format!("{e}.json")
                            };
                            at = join(&here, &e);
                        }
                        _ => break,
                    }
                }
                let (ps, from): (serde_json::Value, String) = paths.unwrap_or_default();
                if let Some(ps) = ps.as_object() {
                    for (k, v) in ps {
                        let to = v
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|x| x.as_str())
                            .map(|x| join(&from, x.trim_start_matches("./")))
                            .collect();
                        r.paths.push((k.clone(), to));
                    }
                }
                r.paths.sort();
                r.base = base;
                break;
            }
            if found {
                out.push(r);
            }
            cur = (!c.is_empty()).then(|| {
                c.rsplit_once('/')
                    .map_or(String::new(), |(p, _)| p.to_owned())
            });
        }
    }
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    Ok(out)
}

pub fn join(dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for p in rel.split(['/', '\\']) {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// The Rust crate a file is in, as `name@folder`: the nearest Cargo.toml above it that has a package.
fn crate_of(root: &Path, path: &str, seen: &mut HashMap<String, Option<String>>) -> Option<String> {
    let mut dir = path;
    while let Some((d, _)) = dir
        .rsplit_once('/')
        .or_else(|| (!dir.is_empty()).then_some(("", "")))
    {
        dir = d;
        let found = seen
            .entry(dir.to_owned())
            .or_insert_with(|| {
                let toml = std::fs::read_to_string(root.join(dir).join("Cargo.toml")).ok()?;
                cargo_name(&toml).map(|n| format!("{n}@{dir}"))
            })
            .clone();
        if found.is_some() || dir.is_empty() {
            return found;
        }
    }
    None
}

pub fn run(root: &Path, exclude: &[String], macros: &[String]) -> anyhow::Result<Stats> {
    let mut db = crate::db::open(root)?;
    let known: HashMap<String, String> = db
        .prepare("select path, hash from files")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let files = walk(root, exclude)?;
    let present: HashSet<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    let gone: Vec<&String> = known
        .keys()
        .filter(|p| !present.contains(p.as_str()))
        .collect();

    // C and C++: the macros to blank, from every file's `#define` lines; a new set reads them all again
    let is_source = |p: &str| {
        let ext = p
            .rsplit_once('.')
            .map_or("", |(_, e)| e)
            .to_ascii_lowercase();
        matches!(
            ext.as_str(),
            "c" | "cc" | "cpp" | "cxx" | "c++" | "m" | "mm" | "cu"
        )
    };
    let c_like = |l: &Lang| matches!(l, Lang::C | Lang::Cpp);
    let defines: Vec<(bool, Vec<u8>)> = files
        .par_iter()
        .filter(|(_, l)| c_like(l))
        .filter_map(|(path, _)| Some((is_source(path), std::fs::read(root.join(path)).ok()?)))
        .collect();
    let blank = crate::macros::Blank::new(defines.iter().map(|(_, d)| d.as_slice()), macros);
    // a macro to expand in another file is one a header shares; a source file's own are its own
    let expand = crate::macros::Expander::new(
        defines
            .iter()
            .filter(|(s, _)| !s)
            .map(|(_, d)| d.as_slice()),
        macros,
    );
    drop(defines);
    let jobs: Vec<Job> = files
        .par_iter()
        .filter_map(|(path, lang)| {
            let src = std::fs::read(root.join(path)).ok()?;
            let mut h = blake3::Hasher::new();
            h.update(&src);
            if c_like(lang) {
                h.update(blank.fingerprint.as_bytes());
                h.update(expand.fingerprint.as_bytes());
            }
            let hash = h.finalize().to_hex().to_string();
            (known.get(path) != Some(&hash)).then(|| Job {
                path: path.clone(),
                lang: *lang,
                src,
                hash,
            })
        })
        .collect();
    let queries: HashMap<Lang, Query> = lang::ALL
        .iter()
        .map(|&l| Ok((l, l.query()?)))
        .collect::<anyhow::Result<_>>()?;
    let parsed: Vec<(Job, Option<&str>, Parsed)> = jobs
        .into_par_iter()
        .map_init(Parser::new, |parser, job| {
            let skip = scan::skip_reason(&job.src).or_else(|| scan::vendored(&job.path));
            // a file carto trips on is left out, not the whole index
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match skip {
                Some(_) => Parsed::default(),
                None => {
                    // `#ifdef __cplusplus` settled as the language's compiler does, then the macros read as blank
                    let settled = c_like(&job.lang)
                        .then(|| crate::macros::settle_language(&job.src, job.lang == Lang::Cpp))
                        .flatten();
                    let src = settled.as_deref().unwrap_or(&job.src);
                    let blanked = c_like(&job.lang).then(|| blank.apply(src)).flatten();
                    let src = blanked.as_deref().unwrap_or(src);
                    let q = &queries[&job.lang];
                    let whole = scan::parse(job.lang, src, parser, q).unwrap_or_default();
                    // JavaScript with Flow types (`x: number`, `type T = ...`): the TypeScript grammar reads them
                    let whole = match job.lang {
                        Lang::JavaScript if whole.errors > 0 => {
                            let ts = scan::flow_as_ts(src);
                            let ts = ts.as_deref().unwrap_or(src);
                            match scan::parse(Lang::Tsx, ts, parser, &queries[&Lang::Tsx]) {
                                Ok(t) if t.errors < whole.errors => t,
                                _ => whole,
                            }
                        }
                        _ => whole,
                    };
                    // the repository's macros expanded, when that reads at least as well
                    let expanded = c_like(&job.lang)
                        .then(|| expand.apply(src))
                        .flatten()
                        // what the expansions brought in (`__attribute__((unused))`), blanked as well
                        .map(|e| blank.apply(&e).unwrap_or(e));
                    let (src, whole) = match expanded {
                        Some(e) => match scan::parse(job.lang, &e, parser, q) {
                            Ok(p) if p.errors <= whole.errors => (std::borrow::Cow::Owned(e), p),
                            _ => (std::borrow::Cow::Borrowed(src), whole),
                        },
                        None => (std::borrow::Cow::Borrowed(src), whole),
                    };
                    let src: &[u8] = &src;
                    // C/C++ misread because of `#if`/`#else` halves: read each half apart, keep what they hold
                    match c_like(&job.lang)
                        .then_some(())
                        .filter(|_| whole.errors > 0)
                        .and_then(|_| crate::macros::variants(src))
                    {
                        Some(halves) => {
                            let readings: Vec<Parsed> = halves
                                .iter()
                                .filter_map(|h| scan::parse(job.lang, h, parser, q).ok())
                                .collect();
                            if readings.iter().all(|r| r.errors >= whole.errors) {
                                whole
                            } else {
                                let branches = whole.branches.clone();
                                // a half still misread leaves its part of the file misread
                                let worst = readings.iter().map(|r| r.errors).max().unwrap_or(0);
                                let mut p = scan::merge(readings);
                                p.branches = branches;
                                p.errors = worst.min(whole.errors);
                                p
                            }
                        }
                        None => whole,
                    }
                }
            }));
            let (skip, mut p) = match read {
                Ok(p) => (skip, p),
                Err(_) => {
                    eprintln!("carto: {} left out: carto failed to read it", job.path);
                    (Some("failed to read"), Parsed::default())
                }
            };
            if skip.is_none() && c_like(&job.lang) {
                p.aliases = crate::macros::aliases(&job.src);
            }
            (job, skip, p)
        })
        .collect();

    let mut crates = HashMap::new();
    let tx = db.transaction()?;
    for p in &gone {
        tx.execute("delete from files where path = ?1", [p])?;
    }
    for (job, skip, p) in &parsed {
        tx.execute("delete from files where path = ?1", [&job.path])?;
        let lines = (job.src.iter().filter(|&&b| b == b'\n').count()
            + usize::from(!job.src.ends_with(b"\n"))) as i64;
        let bytes = job.src.len() as i64;
        tx.execute(
            "insert into files(path, lang, hash, bytes, lines, test, errors, skipped, imports, krate) \
             values (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                job.path,
                job.lang.name(),
                job.hash,
                bytes,
                lines,
                scan::is_test_path(&job.path),
                p.errors,
                skip,
                p.imports.join(" "),
                (job.lang == Lang::Rust).then(|| crate_of(root, &job.path, &mut crates)).flatten()
            ],
        )?;
        let file = tx.last_insert_rowid();
        let mut ids = Vec::with_capacity(p.syms.len());
        {
            let mut ins = tx.prepare_cached(
                "insert into symbols(file, name, kind, line, end_line, test, ffi, implicit, public, owner, body, shape, sig, frags) \
                 values (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            )?;
            for s in &p.syms {
                let frags: Option<Vec<u8>> = (!s.frags.is_empty()).then(|| {
                    s.frags
                        .iter()
                        .flat_map(|(h, a, b)| {
                            h.to_le_bytes()
                                .into_iter()
                                .chain(a.to_le_bytes())
                                .chain(b.to_le_bytes())
                        })
                        .collect()
                });
                ins.execute(params![
                    file, s.name, s.kind, s.line, s.end_line, s.test, s.ffi, s.implicit, s.public,
                    s.owner, s.body, s.shape, s.sig, frags
                ])?;
                let id = tx.last_insert_rowid();
                ids.push(id);
            }
            let mut ins = tx.prepare_cached(
                "insert into refs(file, src, name, kind, qual, line) values (?1,?2,?3,?4,?5,?6)",
            )?;
            for r in &p.refs {
                ins.execute(params![
                    file,
                    r.src.map(|i| ids[i]),
                    r.name,
                    r.kind,
                    r.qual,
                    r.line
                ])?;
            }
            let mut ins = tx.prepare_cached(
                "insert into imports(file, alias, name, module) values (?1,?2,?3,?4)",
            )?;
            for u in &p.uses {
                ins.execute(params![file, u.alias, u.name, u.module])?;
            }
            let mut ins = tx.prepare_cached(
                "insert into branches(file, line, end_line, why) values (?1,?2,?3,?4)",
            )?;
            for (a, b, why) in &p.branches {
                ins.execute(params![file, a, b, why])?;
            }
            let mut ins = tx.prepare_cached("insert into abstracts(file, name) values (?1,?2)")?;
            for a in &p.abstracts {
                ins.execute(params![file, a])?;
            }
            let mut ins =
                tx.prepare_cached("insert into aliases(file, name, target) values (?1,?2,?3)")?;
            for (n, t) in &p.aliases {
                ins.execute(params![file, n, t])?;
            }
        }
    }
    tx.execute(
        "insert or replace into meta(key, value) values ('exclude', ?1)",
        [exclude.join("\n")],
    )?;
    // Rust crates' dependencies: read again each run, the links rebuilt when they change
    let krates: Vec<String> = tx
        .prepare("select distinct krate from files where krate is not null order by krate")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let deps = crate_deps(root, &krates);
    let go_mods = go_modules(root, &tx)?;
    let js = js_roots(root, &tx)?;
    let mut print: Vec<String> = deps
        .iter()
        .map(|(k, d)| {
            let mut d: Vec<String> = d
                .iter()
                .map(|(a, t)| format!("{a}={}", t.as_deref().unwrap_or("")))
                .collect();
            d.sort();
            format!("{k}:{}", d.join(","))
        })
        .collect();
    print.sort();
    print.extend(go_mods.iter().map(|(d, m)| format!("go:{d}={m}")));
    print.extend(js.iter().map(JsRoot::print));
    let print = print.join("\n");
    let before: Option<String> = tx
        .query_row("select value from meta where key = 'deps'", [], |r| {
            r.get(0)
        })
        .ok();
    tx.execute(
        "insert or replace into meta(key, value) values ('deps', ?1)",
        [&print],
    )?;
    let changed = !gone.is_empty() || !parsed.is_empty() || before.as_ref() != Some(&print);
    if changed {
        crate::resolve::rebuild(&tx, &deps, &go_mods, &js)?;
    }
    tx.commit()?;
    let count = |q: &str| db.query_row(q, [], |r| r.get::<_, i64>(0));
    Ok(Stats {
        files: files.len(),
        read: parsed.len(),
        removed: gone.len(),
        symbols: count("select count(*) from symbols")?,
        edges: count("select count(*) from edges")?,
    })
}

/// The exclusions the last `carto index` was given, for the commands that read files again.
pub fn excludes(db: &Connection) -> anyhow::Result<Vec<String>> {
    let v: Option<String> = db
        .query_row("select value from meta where key = 'exclude'", [], |r| {
            r.get(0)
        })
        .ok();
    Ok(v.map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default())
}

pub fn summary(db: &Connection) -> anyhow::Result<Vec<(String, i64, i64, i64)>> {
    let mut q = db.prepare(
        "select f.lang, count(distinct f.id), sum(f.lines), (select count(*) from symbols s join files g on g.id = s.file \
         where g.lang = f.lang) from files f group by f.lang order by 3 desc",
    )?;
    let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn cargo_name_prefers_lib() {
        let toml = "[package]\nname = \"my-crate\"\n[lib]\nname = \"my_lib\"\n[dependencies]\nname = \"x\"\n";
        assert_eq!(super::cargo_name(toml).as_deref(), Some("my_lib"));
        assert_eq!(
            super::cargo_name("[package]\nname = 'a-b'\n").as_deref(),
            Some("a_b")
        );
        assert_eq!(super::cargo_name("[workspace]\nmembers = []\n"), None);
    }
}
