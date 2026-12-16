//! Questions asked of a map: callers, callees, impact, reach, dead-code leads, duplicates.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use rayon::prelude::*;
use rusqlite::{Connection, params};

/// Links trusted by default; `ambiguous` ones only on request.
const SURE: &str = "('file','dir','unique','ffi','type')";

pub struct Hit {
    pub path: String,
    pub line: i64,
    pub name: String,
    pub conf: String,
}

/// Symbols a target names: `name`, `path:name`, or every symbol of a file when `target` is a file's path.
pub fn resolve_target(db: &Connection, target: &str) -> anyhow::Result<Vec<i64>> {
    let (file, name) = match target.rsplit_once(':') {
        Some((f, n)) if !f.is_empty() && !n.is_empty() => (Some(f), Some(n)),
        _ => (None, Some(target)),
    };
    let mut q = db.prepare(
        "select s.id from symbols s join files f on f.id = s.file where s.kind != 'foreign' \
         and (?1 is null or f.path = ?1 or f.path like '%/' || ?1) and s.name = ?2",
    )?;
    let mut ids: Vec<i64> = q
        .query_map(params![file, name], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if ids.is_empty() {
        let mut q = db.prepare("select s.id from symbols s join files f on f.id = s.file where f.path = ?1 and s.kind != 'foreign'")?;
        ids = q
            .query_map([target], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
    }
    anyhow::ensure!(!ids.is_empty(), "nothing named {target} in the map");
    Ok(ids)
}

/// Direct callers (`incoming`) or callees of the symbols `target` names.
pub fn neighbours(
    db: &Connection,
    target: &str,
    incoming: bool,
    loose: bool,
) -> anyhow::Result<Vec<Hit>> {
    let ids = resolve_target(db, target)?;
    let (from, to) = if incoming {
        ("dst", "src")
    } else {
        ("src", "dst")
    };
    let filter = if loose {
        String::new()
    } else {
        format!("and e.conf in {SURE}")
    };
    let sql = format!(
        "select f.path, coalesce(s.line, 0), coalesce(s.name, '(top level)'), e.conf from edges e \
         left join symbols s on s.id = e.{to} join files f on f.id = coalesce(s.file, e.src_file) \
         where e.{from} = ?1 {filter} group by f.path, s.id, e.conf order by f.path, s.line"
    );
    let mut q = db.prepare(&sql)?;
    let mut out = Vec::new();
    for id in ids {
        out.extend(
            q.query_map([id], |r| {
                Ok(Hit {
                    path: r.get(0)?,
                    line: r.get(1)?,
                    name: r.get(2)?,
                    conf: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?,
        );
    }
    Ok(out)
}

/// Every symbol reached from `start` along the links, with its distance: forward (what it runs) or backward
/// (what depends on it).
pub fn walk(
    db: &Connection,
    start: &[i64],
    forward: bool,
    depth: u32,
    loose: bool,
) -> anyhow::Result<HashMap<i64, u32>> {
    let filter = if loose {
        String::new()
    } else {
        format!("where conf in {SURE}")
    };
    let sql = format!("select src, dst from edges {filter}");
    let mut next: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut q = db.prepare(&sql)?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let (Some(s), d): (Option<i64>, i64) = (r.get(0)?, r.get(1)?) else {
            continue;
        };
        if forward {
            next.entry(s).or_default().push(d);
        } else {
            next.entry(d).or_default().push(s);
        }
    }
    let mut seen: HashMap<i64, u32> = start.iter().map(|&s| (s, 0)).collect();
    let mut queue: VecDeque<i64> = start.iter().copied().collect();
    while let Some(s) = queue.pop_front() {
        let d = seen[&s];
        if d >= depth {
            continue;
        }
        for &n in next.get(&s).into_iter().flatten() {
            if let std::collections::hash_map::Entry::Vacant(e) = seen.entry(n) {
                e.insert(d + 1);
                queue.push_back(n);
            }
        }
    }
    Ok(seen)
}

/// Roots from a file: one per line, `name` or `path:name`; `#` starts a comment.
pub fn roots(db: &Connection, text: &str) -> anyhow::Result<(Vec<i64>, Vec<String>)> {
    let mut ids = Vec::new();
    let mut missing = Vec::new();
    for line in text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
    {
        match resolve_target(db, line) {
            Ok(v) => ids.extend(v),
            Err(_) => missing.push(line.to_owned()),
        }
    }
    Ok((ids, missing))
}

/// Per file: how many of `syms` it holds, most first.
pub fn by_file(db: &Connection, syms: &HashMap<i64, u32>) -> anyhow::Result<Vec<(String, usize)>> {
    let mut q =
        db.prepare("select f.path from symbols s join files f on f.id = s.file where s.id = ?1")?;
    let mut count: HashMap<String, usize> = HashMap::new();
    for id in syms.keys() {
        *count.entry(q.query_row([id], |r| r.get(0))?).or_default() += 1;
    }
    let mut v: Vec<_> = count.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(v)
}

pub fn describe(db: &Connection, id: i64) -> anyhow::Result<(String, i64, String)> {
    Ok(db.query_row(
        "select f.path, s.line, s.name from symbols s join files f on f.id = s.file where s.id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?)
}

/// Dead-code leads: functions nothing links to, whose name the rest of the repository never writes either (a
/// name in a string, a config, a template or a doc counts as a use). Leads to verify, not a list to delete.
pub fn dead(db: &Connection, root: &Path) -> anyhow::Result<Vec<Hit>> {
    let mut q = db.prepare(
        "select f.path, s.line, s.name, s.end_line - s.line + 1 from symbols s join files f on f.id = s.file \
         where s.kind in ('function','method','macro') and not s.test and not f.test and not s.ffi and not s.implicit \
         and f.skipped is null and not exists (select 1 from edges e where e.dst = s.id)",
    )?;
    let cands: Vec<(String, i64, String, i64)> = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    let cands: Vec<_> = cands
        .into_iter()
        .filter(|c| plausible(&c.2) && !(is_js(&c.0) && handler(&c.2)))
        .collect();
    let names: HashSet<&str> = cands.iter().map(|c| c.2.as_str()).collect();
    // how many times each candidate name is written anywhere in the repository
    let exclude = crate::index::excludes(db)?;
    let files = text_files(root, &exclude)?;
    let counts: HashMap<String, usize> = files
        .par_iter()
        .map(|p| {
            let mut m: HashMap<String, usize> = HashMap::new();
            if let Ok(b) = std::fs::read(p) {
                for w in words(&String::from_utf8_lossy(&b)) {
                    if names.contains(w) {
                        *m.entry(w.to_owned()).or_default() += 1;
                    }
                }
            }
            m
        })
        .reduce(HashMap::new, |mut a, b| {
            for (k, v) in b {
                *a.entry(k).or_default() += v;
            }
            a
        });
    let defs: HashMap<&str, usize> = cands.iter().fold(HashMap::new(), |mut m, c| {
        *m.entry(c.2.as_str()).or_default() += 1;
        m
    });
    let mut out: Vec<Hit> = cands
        .iter()
        .filter(|c| counts.get(&c.2).copied().unwrap_or(0) <= defs[c.2.as_str()])
        .map(|c| Hit {
            path: c.0.clone(),
            line: c.1,
            name: c.2.clone(),
            conf: format!("{} lines", c.3),
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    Ok(out)
}

/// Names a tool calls by convention, or that a language calls without naming them.
fn is_js(path: &str) -> bool {
    [".js", ".mjs", ".cjs", ".jsx", ".ts", ".tsx"]
        .iter()
        .any(|e| path.ends_with(e))
}

/// JavaScript event handlers the browser calls: onclick, onmessage...
fn handler(name: &str) -> bool {
    name.len() > 3 && name.starts_with("on") && name[2..].chars().all(|c| c.is_ascii_lowercase())
}

fn plausible(name: &str) -> bool {
    let entry = matches!(
        name,
        "main" | "init" | "setup" | "new" | "default" | "drop" | "fmt" | "from" | "into" | "deref"
            // Go methods the standard library calls through an interface
            | "Error" | "String" | "Unwrap" | "Is" | "As" | "ServeHTTP" | "Read" | "Write" | "Close"
            | "Len" | "Less" | "Swap" | "Format" | "MarshalJSON" | "UnmarshalJSON" | "MarshalYAML"
            | "UnmarshalYAML" | "MarshalText" | "UnmarshalText" | "Scan" | "Value"
    );
    let special = name.to_ascii_lowercase().starts_with("test")
        || name.starts_with("__")
        || name.starts_with('~')
        || name.starts_with("operator");
    let caps = name.len() > 1
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit());
    !(entry || special || caps)
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// Every text file of the repository (code or not), with the index's exclusions.
fn text_files(root: &Path, exclude: &[String]) -> anyhow::Result<Vec<std::path::PathBuf>> {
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
        if e.file_type().is_some_and(|t| t.is_file())
            && e.metadata()
                .is_ok_and(|m| m.len() < crate::scan::MAX_BYTES as u64)
        {
            out.push(e.into_path());
        }
    }
    Ok(out)
}

/// Functions whose bodies are the same once whitespace and the name are set aside (5 lines or more).
pub fn dupes(db: &Connection) -> anyhow::Result<Vec<Vec<Hit>>> {
    let mut q = db.prepare(
        "select s.body, f.path, s.line, s.name, s.end_line - s.line + 1 from symbols s join files f on f.id = s.file \
         where s.body in (select body from symbols where body is not null and not test group by body having count(*) > 1) \
         and not s.test order by s.end_line - s.line desc, s.body, f.path",
    )?;
    let mut groups: Vec<(String, Vec<Hit>)> = Vec::new();
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let body: String = r.get(0)?;
        let hit = Hit {
            path: r.get(1)?,
            line: r.get(2)?,
            name: r.get(3)?,
            conf: format!("{} lines", r.get::<_, i64>(4)?),
        };
        match groups.last_mut() {
            Some((b, v)) if *b == body => v.push(hit),
            _ => groups.push((body, vec![hit])),
        }
    }
    Ok(groups.into_iter().map(|(_, v)| v).collect())
}
