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
        if let Some(l) = Lang::of(&rel) {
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
    let c_like = |l: &Lang| matches!(l, Lang::C | Lang::Cpp);
    let defines: Vec<Vec<u8>> = files
        .par_iter()
        .filter(|(_, l)| c_like(l))
        .filter_map(|(path, _)| std::fs::read(root.join(path)).ok())
        .collect();
    let blank = crate::macros::Blank::new(defines.iter().map(Vec::as_slice), macros);
    drop(defines);
    let jobs: Vec<Job> = files
        .par_iter()
        .filter_map(|(path, lang)| {
            let src = std::fs::read(root.join(path)).ok()?;
            let mut h = blake3::Hasher::new();
            h.update(&src);
            if c_like(lang) {
                h.update(blank.fingerprint.as_bytes());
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
            let skip = scan::skip_reason(&job.src);
            let p = match skip {
                Some(_) => Parsed::default(),
                None => {
                    let blanked = c_like(&job.lang).then(|| blank.apply(&job.src)).flatten();
                    let src = blanked.as_deref().unwrap_or(&job.src);
                    scan::parse(job.lang, src, parser, &queries[&job.lang]).unwrap_or_default()
                }
            };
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
                "insert into symbols(file, name, kind, line, end_line, test, ffi, implicit, public, owner, body, shape, sig) \
                 values (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            )?;
            for s in &p.syms {
                ins.execute(params![
                    file, s.name, s.kind, s.line, s.end_line, s.test, s.ffi, s.implicit, s.public,
                    s.owner, s.body, s.shape, s.sig
                ])?;
                ids.push(tx.last_insert_rowid());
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
        }
    }
    tx.execute(
        "insert or replace into meta(key, value) values ('exclude', ?1)",
        [exclude.join("\n")],
    )?;
    let changed = !gone.is_empty() || !parsed.is_empty();
    if changed {
        crate::resolve::rebuild(&tx)?;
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
