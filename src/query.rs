//! Questions asked of a map: callers, callees, impact, reach, dead-code leads, duplicates.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use rayon::prelude::*;
use rusqlite::{Connection, params};

/// Links trusted by default; `ambiguous` ones only on request.
pub(crate) const SURE: &str = "('file','dir','unique','ffi','type','import')";

#[derive(Clone)]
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
    // a name defined twice (`#ifdef` halves, overloads): each caller once
    let mut seen = HashSet::new();
    out.retain(|h| seen.insert((h.path.clone(), h.line, h.name.clone(), h.conf.clone())));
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

/// Names of the definitions carto.conf's `entry` lines match, for `reach` without a roots file.
pub fn entries(db: &Connection, cfg: &crate::config::Config) -> anyhow::Result<Vec<String>> {
    if cfg.entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = db.prepare("select distinct name from symbols where not test")?;
    let names: Vec<String> = q.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(names.into_iter().filter(|n| cfg.entry(n)).collect())
}

/// Why a definition counts as an entry point, if it does.
fn entry_reason(
    name: &str,
    test: bool,
    ffi: bool,
    implicit: bool,
    cfg: &crate::config::Config,
) -> Option<&'static str> {
    if test {
        Some("test code")
    } else if ffi {
        Some("callable from another language (extern \"C\", no_mangle)")
    } else if implicit {
        Some(
            "called by the language or a framework (trait impl, override, decorator, constructor, cgo export)",
        )
    } else if cfg.entry(name) {
        Some("an `entry` of carto.conf")
    } else if !plausible(name) {
        Some(
            "a name the runtime or the toolchain calls (main, init, interface methods, reserved names)",
        )
    } else {
        None
    }
}

/// Methods an interface or a base class of the same language declares: called through it.
fn through_interfaces(db: &Connection) -> anyhow::Result<HashSet<i64>> {
    Ok(db
        .prepare(
            "select s.id from symbols s join files f on f.id = s.file \
             where (s.kind = 'method' or s.owner is not null) and exists (select 1 from abstracts a \
             join files g on g.id = a.file where a.name = s.name and (g.lang = f.lang \
             or (g.lang in ('c','cpp') and f.lang in ('c','cpp')) \
             or (g.lang in ('javascript','typescript','tsx') and f.lang in ('javascript','typescript','tsx'))))",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

/// Why `target` is live (the shortest chain of calls from an entry point) or listed as dead (no link, and where
/// else its name is written, if anywhere).
pub fn why(
    db: &Connection,
    root: &Path,
    cfg: &crate::config::Config,
    target: &str,
    loose: bool,
) -> anyhow::Result<Vec<String>> {
    let filter = if loose {
        String::new()
    } else {
        format!("and conf in {SURE}")
    };
    let mut callers = db.prepare(&format!(
        "select distinct src from edges where dst = ?1 and src is not null {filter}"
    ))?;
    let mut info = db.prepare(
        "select s.name, s.test or f.test, s.ffi, s.implicit, f.path, s.line from symbols s join files f on f.id = s.file \
         where s.id = ?1",
    )?;
    let mut row = |id: i64| -> rusqlite::Result<(String, bool, bool, bool, String, i64)> {
        info.query_row([id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
    };
    let through = through_interfaces(db)?;
    let seen = traced(root, &cfg.traces)?;
    let reason = |id: i64, n: &str, t: bool, f: bool, i: bool| -> Option<&'static str> {
        entry_reason(n, t, f, i, cfg).or_else(|| {
            if through.contains(&id) {
                Some("an implementation of a method an interface or a base class declares")
            } else if seen.contains(n) {
                Some("seen running (a trace in carto.conf)")
            } else {
                None
            }
        })
    };
    let mut out = Vec::new();
    for id in resolve_target(db, target)? {
        let (name, test, ffi, implicit, path, line) = row(id)?;
        out.push(format!("{path}:{line}  {name}"));
        if let Some(r) = reason(id, &name, test, ffi, implicit) {
            out.push(format!("  live: an entry point, {r}"));
            continue;
        }
        // backward search: the nearest caller that is an entry point
        let mut parent: HashMap<i64, i64> = HashMap::new();
        let mut queue = VecDeque::from([id]);
        let mut found = None;
        while let Some(s) = queue.pop_front() {
            let up: Vec<i64> = callers
                .query_map([s], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for c in up {
                if c == id || parent.contains_key(&c) {
                    continue;
                }
                parent.insert(c, s);
                let (n, t, f, i, ..) = row(c)?;
                if reason(c, &n, t, f, i).is_some() {
                    found = Some(c);
                    break;
                }
                queue.push_back(c);
            }
            if found.is_some() {
                break;
            }
        }
        if let Some(mut s) = found {
            let (n, t, f, i, ..) = row(s)?;
            out.push(format!(
                "  live: reached from {n} ({})",
                reason(s, &n, t, f, i).unwrap_or("")
            ));
            while s != id {
                let (n, .., p, l) = row(s)?;
                out.push(format!("    {p}:{l}  {n}"));
                s = parent[&s];
            }
            out.push(format!("    {path}:{line}  {name}"));
        } else if !parent.is_empty() {
            let mut some: Vec<String> = parent
                .keys()
                .take(5)
                .map(|&c| row(c).map(|r| r.0))
                .collect::<Result<_, _>>()?;
            some.sort();
            out.push(format!(
                "  unknown: {} functions lead to it, none reached from a known entry point: a dead group, or an \
                 entry carto cannot see (name it in carto.conf). Among them: {}",
                parent.len(),
                some.join(", ")
            ));
        } else {
            // a trace names what did not run too: not a use
            let mut exclude = crate::index::excludes(db)?;
            exclude.extend(
                cfg.traces
                    .iter()
                    .map(|t| format!("/{}", t.trim_start_matches("./"))),
            );
            let places = mentions(root, &exclude, &name, &path, line)?;
            if places.is_empty() {
                out.push(
                    "  dead lead: no link, and its name is written nowhere else in the repository"
                        .to_owned(),
                );
            } else {
                out.push(format!(
                    "  no link, but its name is written elsewhere (a call by name, a config, a doc?): {} places",
                    places.len()
                ));
                out.extend(places.iter().take(5).map(|p| format!("    {p}")));
            }
        }
    }
    Ok(out)
}

/// Where `name` is written as a word, other than its definition line.
fn mentions(
    root: &Path,
    exclude: &[String],
    name: &str,
    def_path: &str,
    def_line: i64,
) -> anyhow::Result<Vec<String>> {
    let files = text_files(root, exclude)?;
    let mut out: Vec<String> = files
        .par_iter()
        .flat_map_iter(|p| {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read(p)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            text.lines()
                .enumerate()
                .filter(|(i, l)| {
                    words(l).any(|w| w == name) && !(rel == def_path && *i as i64 + 1 == def_line)
                })
                .map(|(i, _)| format!("{rel}:{}", i + 1))
                .collect::<Vec<_>>()
        })
        .collect();
    out.sort();
    Ok(out)
}

pub struct OutlineDef {
    pub line: i64,
    pub kind: String,
    pub name: String,
    pub owner: Option<String>,
    pub doc: Option<String>,
    pub callers: i64,
    pub calls: Vec<String>,
}

/// One file's definitions, each with its comment, how many call it and what it calls (sure links).
pub fn outline(
    db: &Connection,
    root: &Path,
    target: &str,
) -> anyhow::Result<(String, i64, String, Vec<OutlineDef>)> {
    let target = target.trim_start_matches("./").replace('\\', "/");
    let (id, path, lines, lang): (i64, String, i64, String) = db
        .query_row(
            "select id, path, lines, lang from files where path = ?1 or path like '%/' || ?1 order by length(path) limit 1",
            [&target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|_| anyhow::anyhow!("no file {target} in the map"))?;
    let text = std::fs::read(root.join(&path)).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let src: Vec<&str> = text.lines().collect();
    let mut q = db.prepare(&format!(
        "select s.id, s.line, s.kind, s.name, s.owner, \
         (select count(distinct coalesce(e.src, -e.src_file)) from edges e where e.dst = s.id and e.conf in {SURE}) \
         from symbols s where s.file = ?1 and s.kind != 'foreign' order by s.line"
    ))?;
    let mut calls = db.prepare(&format!(
        "select distinct d.name from edges e join symbols d on d.id = e.dst where e.src = ?1 and e.conf in {SURE} \
         order by d.name"
    ))?;
    let mut out = Vec::new();
    let rows: Vec<(i64, i64, String, String, Option<String>, i64)> = q
        .query_map([id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    for (sid, line, kind, name, owner, callers) in rows {
        out.push(OutlineDef {
            line,
            doc: crate::map::doc(&src, line as usize),
            kind,
            name,
            owner,
            callers,
            calls: calls
                .query_map([sid], |r| r.get(0))?
                .collect::<Result<_, _>>()?,
        });
    }
    Ok((path, lines, lang, out))
}

/// The definitions a change since `rev` touches: lines `git diff` reports, working tree included.
pub fn changed_since(db: &Connection, root: &Path, rev: &str) -> anyhow::Result<Vec<i64>> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "diff",
            "--relative",
            "--no-color",
            "--no-ext-diff",
            "-U0",
            rev,
            "--",
        ])
        .output()
        .map_err(|e| anyhow::anyhow!("git could not run: {e}"))?;
    anyhow::ensure!(
        out.status.success(),
        "git diff {rev} failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let mut q = db.prepare(
        "select s.id from symbols s join files f on f.id = s.file where f.path = ?1 and s.kind != 'foreign' \
         and s.line <= ?3 and s.end_line >= ?2",
    )?;
    let mut ids = Vec::new();
    let mut file: Option<String> = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(p) = line.strip_prefix("+++ ") {
            file = p.strip_prefix("b/").map(str::to_owned);
        } else if let (Some(f), Some(h)) = (&file, line.strip_prefix("@@ ")) {
            // `@@ -a,b +c,d @@`: lines c to c+d-1 of the new file; d = 0, a removal after line c
            let Some(new) = h.split(' ').find_map(|t| t.strip_prefix('+')) else {
                continue;
            };
            let (start, len) = new.split_once(',').unwrap_or((new, "1"));
            let (start, len): (i64, i64) = (start.parse()?, len.parse()?);
            let end = start + len.max(1) - 1;
            for id in q.query_map(params![f, start, end], |r| r.get::<_, i64>(0))? {
                ids.push(id?);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// Code that cannot run (`if (0)`, after a `return`...) in production files, with the definition around it.
pub fn branches(db: &Connection) -> anyhow::Result<Vec<Hit>> {
    let mut q = db.prepare(
        "select f.path, b.line, b.end_line, b.why, \
         (select s.name from symbols s where s.file = b.file and s.line <= b.line and s.end_line >= b.end_line \
          order by s.end_line - s.line limit 1) \
         from branches b join files f on f.id = b.file where not f.test order by f.path, b.line",
    )?;
    let hits = q
        .query_map([], |r| {
            let (line, end): (i64, i64) = (r.get(1)?, r.get(2)?);
            let why: String = r.get(3)?;
            let n = end - line + 1;
            Ok(Hit {
                path: r.get(0)?,
                line,
                name: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "-".into()),
                conf: format!("{why}, {n} line{}", if n > 1 { "s" } else { "" }),
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(hits)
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
/// How sure a dead-code lead is (100: nothing could call it unseen), and why it is less.
fn dead_score(path: &str, kind: &str, public: bool, errors: i64) -> u32 {
    let header = [".h", ".hh", ".hpp", ".hxx", ".inl"]
        .iter()
        .any(|e| path.ends_with(e));
    let mut s = 100;
    // part of an API: callers can live outside the repository
    if public || header {
        s -= 30;
    }
    // called through an interface or a base class, which carto does not follow
    if kind == "method" {
        s -= 20;
    }
    // a file the grammar misread: some of its calls are missing from the map
    if errors > 0 {
        s -= 20;
    }
    s
}

pub fn dead(
    db: &Connection,
    root: &Path,
    cfg: &crate::config::Config,
    min: u32,
) -> anyhow::Result<Vec<Hit>> {
    let mut q = db.prepare(
        "select f.path, s.line, s.name, s.end_line - s.line + 1, s.kind, s.public, f.errors, s.id, \
         exists (select 1 from edges e where e.dst = s.id) from symbols s join files f on f.id = s.file \
         where s.kind in ('function','method','macro') and not s.test and not f.test and not s.ffi and not s.implicit \
         and f.skipped is null",
    )?;
    type Cand = (String, i64, String, i64, u32, i64, bool);
    let all: Vec<Cand> = q
        .query_map([], |r| {
            let kind: String = r.get(4)?;
            let path: String = r.get(0)?;
            let score = dead_score(&path, &kind, r.get(5)?, r.get(6)?);
            Ok((
                path,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                score,
                r.get(7)?,
                r.get(8)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let through = through_interfaces(db)?;
    let seen = traced(root, &cfg.traces)?;
    let worth = |c: &Cand| {
        plausible(&c.2)
            && !cfg.entry(&c.2)
            && !(is_js(&c.0) && (handler(&c.2) || protocol(&c.2)))
            && !c.0.ends_with(".d.ts")
            && !through.contains(&c.5)
            && !seen.contains(&c.2)
    };
    let cands: Vec<&Cand> = all.iter().filter(|c| !c.6 && worth(c)).collect();
    let names: HashSet<&str> = cands.iter().map(|c| c.2.as_str()).collect();
    // how many times each candidate name is written anywhere in the repository
    let exclude = crate::index::excludes(db)?;
    let mut files = text_files(root, &exclude)?;
    // a trace names what ran, and what did not (lcov's `FNDA:0,f`): not a use
    let traces: Vec<std::path::PathBuf> = cfg.traces.iter().map(|t| root.join(t)).collect();
    files.retain(|p| !traces.iter().any(|t| same_file(t, p)));
    let (counts, built): (HashMap<String, usize>, HashSet<String>) = files
        .par_iter()
        .map(|p| {
            let mut m: HashMap<String, usize> = HashMap::new();
            let mut built = HashSet::new();
            if let Ok(b) = std::fs::read(p) {
                let text = String::from_utf8_lossy(&b);
                for w in words(&text) {
                    if names.contains(w) {
                        *m.entry(w.to_owned()).or_default() += 1;
                    }
                }
                built.extend(built_prefixes(&text));
            }
            (m, built)
        })
        .reduce(
            || (HashMap::new(), HashSet::new()),
            |(mut a, mut pa), (b, pb)| {
                for (k, v) in b {
                    *a.entry(k).or_default() += v;
                }
                pa.extend(pb);
                (a, pa)
            },
        );
    let defs: HashMap<&str, usize> = cands.iter().fold(HashMap::new(), |mut m, c| {
        *m.entry(c.2.as_str()).or_default() += 1;
        m
    });
    let leads: Vec<&Cand> = cands
        .into_iter()
        .filter(|c| counts.get(&c.2).copied().unwrap_or(0) <= defs[c.2.as_str()])
        // `"stage_$x"`, `x_##f`, `f"part_{name}"`: names put together at run or build time
        .filter(|c| {
            !built
                .iter()
                .any(|p| c.2.len() > p.len() && c.2.starts_with(p.as_str()))
        })
        .collect();
    // dead groups: code whose every caller is a lead or already in a group, along every link (ambiguous ones
    // too). A cycle nobody enters stays out: one false link (`x.frame()` taken for this file's `frame`) would
    // otherwise sink a whole live subsystem whose entry carto cannot see. A member is no surer than its callers
    let mut callers: HashMap<i64, Vec<Option<i64>>> = HashMap::new();
    let mut q = db.prepare("select src, dst from edges")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        callers.entry(r.get(1)?).or_default().push(r.get(0)?);
    }
    let mut gone: HashMap<i64, u32> = leads.iter().map(|c| (c.5, c.4)).collect();
    let mut group: Vec<(&Cand, u32)> = Vec::new();
    loop {
        let before = gone.len();
        for c in all.iter().filter(|c| c.6 && worth(c)) {
            if gone.contains_key(&c.5) {
                continue;
            }
            let Some(v) = callers.get(&c.5) else {
                continue;
            };
            let mut score = c.4;
            let all_dead = v.iter().all(|s| match s {
                Some(s) if *s == c.5 => true,
                Some(s) => gone.get(s).map(|&g| score = score.min(g)).is_some(),
                None => false,
            });
            if all_dead {
                gone.insert(c.5, score);
                // written inside a lead: that lead already covers it
                let inside = leads
                    .iter()
                    .any(|l| l.0 == c.0 && l.1 < c.1 && c.1 + c.3 <= l.1 + l.3);
                if !inside {
                    group.push((c, score));
                }
            }
        }
        if gone.len() == before {
            break;
        }
    }
    let hit = |c: &Cand, score: u32, why: &str| Hit {
        path: c.0.clone(),
        line: c.1,
        name: c.2.clone(),
        conf: format!("{score} %, {} lines{why}", c.3),
    };
    let mut out: Vec<Hit> = leads
        .iter()
        .filter(|c| c.4 >= min)
        .map(|c| hit(c, c.4, ""))
        .collect();
    out.extend(
        group
            .iter()
            .filter(|(_, s)| *s >= min)
            .map(|(c, s)| hit(c, *s, ", only called by dead code")),
    );
    // surest first
    out.sort_by_cached_key(|h| {
        let s: u32 = h
            .conf
            .split(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        (std::cmp::Reverse(s), h.path.clone(), h.line)
    });
    Ok(out)
}

/// Prefixes a name is built from: the word before `$`, `##`, `%s` or a `" +`, when it ends in `_`. Not `{`:
/// format strings (`"has_{}"`) build far more file and key names than function names.
fn built_prefixes(text: &str) -> Vec<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    for m in ["$", "##", "%s", "\" +", "' +", "\"+", "'+"] {
        for (at, _) in text.match_indices(m) {
            let before = &text[..at];
            let start = before
                .char_indices()
                .rev()
                .find(|&(_, c)| !word(c))
                .map_or(0, |(i, c)| i + c.len_utf8());
            let p = &before[start..];
            if p.len() >= 2 && p.ends_with('_') && !p.starts_with(|c: char| c.is_ascii_digit()) {
                out.push(p.to_owned());
            }
        }
    }
    out
}

fn is_js(path: &str) -> bool {
    [".js", ".mjs", ".cjs", ".jsx", ".ts", ".tsx"]
        .iter()
        .any(|e| path.ends_with(e))
}

/// The names a trace shows running: from lcov, the functions run at least once (`FNDA:<count>,<name>`, count
/// above 0); from anything else (a profiler's report, a log), every word.
fn traced(root: &Path, traces: &[String]) -> anyhow::Result<HashSet<String>> {
    let mut seen = HashSet::new();
    for t in traces {
        let path = root.join(t);
        // a trace is often not committed with carto.conf: without it, nothing is known to have run
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("carto: trace {} left out: {e}", path.display());
                continue;
            }
        };
        let lcov = text.lines().any(|l| l.starts_with("FNDA:"));
        for line in text.lines() {
            if lcov {
                if let Some((n, name)) = line.strip_prefix("FNDA:").and_then(|r| r.split_once(','))
                    && n.trim().parse::<u64>().is_ok_and(|n| n > 0)
                {
                    seen.extend(function_name(name));
                }
            } else {
                for w in words(line) {
                    seen.extend(function_name(w));
                    seen.insert(w.to_owned());
                }
            }
        }
    }
    Ok(seen)
}

/// The function a name in a trace stands for: `ns::Foo<int>::bar(int) const` is `bar`, a mangled C++ or Rust
/// name (`_ZN3Foo3barEi`, `_ZN4core3fmt5write17h…E`) its last part, a plain name itself.
fn function_name(name: &str) -> Option<String> {
    let name = name.trim();
    if let Some(rest) = name.strip_prefix("_Z") {
        // <length><part>… after an optional `N`, the Rust hash (`h` and 16 hex digits) set aside
        let rest = rest.strip_prefix('N').unwrap_or(rest);
        let b = rest.as_bytes();
        let mut i = 0;
        let mut last = None;
        while i < b.len() && b[i].is_ascii_digit() {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let len: usize = rest[start..i].parse().ok()?;
            let part = rest.get(i..i + len)?;
            i += len;
            let hash = part.len() == 17
                && part.starts_with('h')
                && part[1..].bytes().all(|c| c.is_ascii_hexdigit());
            if !hash {
                last = Some(part.to_owned());
            }
        }
        return last;
    }
    let mut head = name.split('(').next().unwrap_or(name).to_owned();
    // template arguments out, nested ones included
    while let Some(open) = head.rfind('<') {
        match head[open..].find('>') {
            Some(close) => head.replace_range(open..open + close + 1, ""),
            None => break,
        }
    }
    let last = head
        .rsplit([':', '.', ' ', '*', '&'])
        .next()
        .unwrap_or("")
        .trim();
    (!last.is_empty() && last.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
        .then(|| last.to_owned())
}

/// Methods a browser, React or the language itself calls on an object: `connectedCallback`, `render`,
/// `toJSON`...
fn protocol(name: &str) -> bool {
    matches!(
        name,
        "constructor"
            | "render"
            | "connectedCallback"
            | "disconnectedCallback"
            | "adoptedCallback"
            | "attributeChangedCallback"
            | "componentDidMount"
            | "componentDidUpdate"
            | "componentWillUnmount"
            | "shouldComponentUpdate"
            | "getDerivedStateFromProps"
            | "getSnapshotBeforeUpdate"
            | "componentDidCatch"
            | "getDerivedStateFromError"
            | "handleEvent"
            | "toString"
            | "toJSON"
            | "valueOf"
    )
}

/// JavaScript event handlers the browser calls: onclick, onmessage...
fn handler(name: &str) -> bool {
    name.len() > 3 && name.starts_with("on") && name[2..].chars().all(|c| c.is_ascii_lowercase())
}

fn plausible(name: &str) -> bool {
    let entry = matches!(
        name,
        "main" | "init" | "setup" | "new" | "default" | "drop" | "fmt" | "from" | "into" | "deref"
            // Windows' entry points
            | "wmain" | "_tmain" | "WinMain" | "wWinMain" | "DllMain"
            // Go methods the standard library calls through an interface
            | "Error" | "String" | "Unwrap" | "Is" | "As" | "ServeHTTP" | "Read" | "Write" | "Close"
            | "Len" | "Less" | "Swap" | "Format" | "MarshalJSON" | "UnmarshalJSON" | "MarshalYAML"
            | "UnmarshalYAML" | "MarshalText" | "UnmarshalText" | "Scan" | "Value"
            // test fixtures the runner calls (unittest, JUnit 3, pytest)
            | "setUp" | "tearDown" | "setUpClass" | "tearDownClass" | "setUpModule"
            | "tearDownModule" | "asyncSetUp" | "asyncTearDown" | "setup_method"
            | "teardown_method" | "setup_class" | "teardown_class" | "setup_module"
            | "teardown_module" | "setup_function" | "teardown_function"
    );
    // `_Init_thread_header`: reserved names, called by the compiler or the C runtime
    let reserved = name.starts_with('_') && name[1..].starts_with(|c: char| c.is_ascii_uppercase());
    let special = name.to_ascii_lowercase().starts_with("test")
        || reserved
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
fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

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
/// Copies: identical bodies, bodies identical once names and values are set aside, and pairs of bodies that
/// share most of their token sequences (copied, then a few lines changed).
pub struct Dupes {
    pub exact: Vec<Vec<Hit>>,
    pub renamed: Vec<Vec<Hit>>,
    /// Families of near copies, with the lowest similarity between two linked members (%).
    pub near: Vec<(Vec<Hit>, u32)>,
    /// A run of code found in two functions (at least one longer than the run): each side's lines.
    pub fragments: Vec<[Hit; 2]>,
    /// The same, with the local names changed.
    pub renamed_fragments: Vec<[Hit; 2]>,
}

/// The lines a fragment's hit covers: `lines a-b` in its conf.
fn span(h: &Hit) -> (i64, i64) {
    h.conf
        .strip_prefix("lines ")
        .and_then(|r| r.split_once('-'))
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
        .unwrap_or((h.line, h.line))
}

/// Runs of code shared by two functions that are not copies of each other as a whole: a fragment pasted into a
/// longer function. Production code only; a run must span `min_lines` lines on both sides.
fn fragments(
    db: &Connection,
    min_lines: i64,
    grouped: &HashSet<(&str, i64, &str, i64)>,
    renamed: bool,
) -> anyhow::Result<Vec<[Hit; 2]>> {
    struct S {
        path: String,
        name: String,
        line: i64,
        end: i64,
    }
    let mut syms: HashMap<i64, S> = HashMap::new();
    let mut by_hash: HashMap<i64, Vec<(i64, i64, i64)>> = HashMap::new();
    let mut q = db.prepare(
        "select s.frags, s.id, f.path, s.name, s.line, s.end_line from symbols s join files f on f.id = s.file \
         where s.frags is not null and not s.test and not f.test",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let sym: i64 = r.get(1)?;
        let blob: Vec<u8> = r.get(0)?;
        for c in blob.as_chunks::<16>().0 {
            let h = i64::from_le_bytes(c[..8].try_into()?);
            if (h & 1 == 1) != renamed {
                continue;
            }
            let a = u32::from_le_bytes(c[8..12].try_into()?);
            let b = u32::from_le_bytes(c[12..].try_into()?);
            by_hash
                .entry(h)
                .or_default()
                .push((sym, a.into(), b.into()));
        }
        syms.insert(
            sym,
            S {
                path: r.get(2)?,
                name: r.get(3)?,
                line: r.get(4)?,
                end: r.get(5)?,
            },
        );
    }
    // pair of functions → the lines each shared run covers in both
    // a run's first and last lines in one function, then in the other
    type Run = (i64, i64, i64, i64);
    let mut pairs: HashMap<(i64, i64), Vec<Run>> = HashMap::new();
    for group in by_hash.values() {
        let mut ids: Vec<i64> = group.iter().map(|g| g.0).collect();
        ids.sort_unstable();
        ids.dedup();
        // boilerplate found everywhere says nothing
        if ids.len() < 2 || ids.len() > 6 {
            continue;
        }
        for (i, a) in group.iter().enumerate() {
            for b in &group[i + 1..] {
                if a.0 == b.0 {
                    continue;
                }
                let (a, b) = if a.0 < b.0 { (a, b) } else { (b, a) };
                pairs
                    .entry((a.0, b.0))
                    .or_default()
                    .push((a.1, a.2, b.1, b.2));
            }
        }
    }
    let mut out: Vec<([Hit; 2], i64)> = Vec::new();
    for ((ia, ib), mut runs) in pairs {
        let (sa, sb) = (&syms[&ia], &syms[&ib]);
        // already a pair of copies above
        if grouped.contains(&(sa.path.as_str(), sa.line, sb.path.as_str(), sb.line))
            || grouped.contains(&(sb.path.as_str(), sb.line, sa.path.as_str(), sa.line))
        {
            continue;
        }
        // one inside the other (a closure in its function) is the same code
        if sa.path == sb.path
            && ((sa.line <= sb.line && sb.end <= sa.end)
                || (sb.line <= sa.line && sa.end <= sb.end))
        {
            continue;
        }
        // shared runs one after the other on both sides make one fragment
        runs.sort_unstable();
        let mut cur: Option<(i64, i64, i64, i64)> = None;
        let mut best: Vec<(i64, i64, i64, i64)> = Vec::new();
        for r in runs {
            cur = match cur {
                Some(c) if r.0 <= c.1 + 2 && r.2 >= c.2 && r.2 <= c.3 + 2 => {
                    Some((c.0, c.1.max(r.1), c.2, c.3.max(r.3)))
                }
                Some(c) => {
                    best.push(c);
                    Some(r)
                }
                None => Some(r),
            };
        }
        best.extend(cur);
        for (a0, a1, b0, b1) in best {
            let (la, lb) = (a1 - a0 + 1, b1 - b0 + 1);
            let whole = |s: &S, n: i64| n * 10 >= (s.end - s.line + 1) * 9;
            // a whole function copied is for the groups above
            if la < min_lines || lb < min_lines || (whole(sa, la) && whole(sb, lb)) {
                continue;
            }
            let hit = |s: &S, from: i64, to: i64| Hit {
                path: s.path.clone(),
                line: from,
                name: s.name.clone(),
                conf: format!("lines {from}-{to}"),
            };
            out.push(([hit(sa, a0, a1), hit(sb, b0, b1)], la.max(lb)));
        }
    }
    out.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| (&a.0[0].path, a.0[0].line).cmp(&(&b.0[0].path, b.0[0].line)))
    });
    Ok(out.into_iter().map(|(h, _)| h).collect())
}

/// Share of equal MinHash values for two bodies to count as near copies (an estimate of their similarity).
const NEAR: usize = 26; // of 32: about 80 %
/// A bucket this full holds boilerplate (getters, tiny visitors), not copies worth reading.
const BUCKET: usize = 40;
/// The largest family of near copies shown.
const FAMILY: usize = 12;

pub fn dupes(db: &Connection) -> anyhow::Result<Dupes> {
    let exact = exact_dupes(db)?;
    let hit = |r: &rusqlite::Row| -> rusqlite::Result<Hit> {
        Ok(Hit {
            path: r.get(1)?,
            line: r.get(2)?,
            name: r.get(3)?,
            conf: format!("{} lines", r.get::<_, i64>(4)?),
        })
    };
    // same shape, not all the same body
    let mut q = db.prepare(
        "select s.shape, f.path, s.line, s.name, s.end_line - s.line + 1 from symbols s join files f on f.id = s.file \
         where not s.test and not f.test and s.shape in (select shape from symbols where shape is not null and not test \
         group by shape having count(*) > 1 and count(distinct body) > 1) order by s.end_line - s.line desc, s.shape, f.path",
    )?;
    let mut renamed: Vec<(String, Vec<Hit>)> = Vec::new();
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let shape: String = r.get(0)?;
        let h = hit(r)?;
        match renamed.last_mut() {
            Some((s, v)) if *s == shape => v.push(h),
            _ => renamed.push((shape, vec![h])),
        }
    }
    // near copies: MinHash in 8 bands of 4, pairs that share a band, kept when most values agree
    let mut q = db.prepare(
        "select s.sig, f.path, s.line, s.name, s.end_line - s.line + 1, s.shape from symbols s join files f on f.id = s.file \
         where s.sig is not null and not s.test and not f.test",
    )?;
    let mut all: Vec<(Vec<u32>, Hit, String, i64)> = Vec::new();
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let b: Vec<u8> = r.get(0)?;
        let sig = b
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        all.push((sig, hit(r)?, r.get(5)?, r.get(4)?));
    }
    let mut pairs: HashSet<(usize, usize)> = HashSet::new();
    for band in 0..crate::scan::SIG / 4 {
        let mut buckets: HashMap<&[u32], Vec<usize>> = HashMap::new();
        for (i, a) in all.iter().enumerate() {
            buckets
                .entry(&a.0[band * 4..band * 4 + 4])
                .or_default()
                .push(i);
        }
        for v in buckets
            .values()
            .filter(|v| v.len() > 1 && v.len() <= BUCKET)
        {
            for (k, &i) in v.iter().enumerate() {
                for &j in &v[k + 1..] {
                    pairs.insert((i, j));
                }
            }
        }
    }
    // a function and one written inside it are not copies of each other
    let nested = |i: usize, j: usize| {
        let (a, b) = (&all[i], &all[j]);
        a.1.path == b.1.path
            && (a.1.line..a.1.line + a.3).contains(&b.1.line)
                | (b.1.line..b.1.line + b.3).contains(&a.1.line)
    };
    let mut parent: Vec<usize> = (0..all.len()).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    let mut low: HashMap<usize, u32> = HashMap::new();
    let mut linked: Vec<(usize, usize, u32)> = Vec::new();
    for (i, j) in pairs {
        if all[i].2 == all[j].2 || nested(i, j) {
            continue;
        }
        let same = all[i]
            .0
            .iter()
            .zip(&all[j].0)
            .filter(|(a, b)| a == b)
            .count();
        if same >= NEAR {
            linked.push((i, j, (same * 100 / crate::scan::SIG) as u32));
        }
    }
    for &(i, j, _) in &linked {
        let (a, b) = (find(&mut parent, i), find(&mut parent, j));
        parent[a] = b;
    }
    for &(i, _, pct) in &linked {
        let r = find(&mut parent, i);
        let e = low.entry(r).or_insert(100);
        *e = (*e).min(pct);
    }
    let mut fam: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(i, j, _) in &linked {
        for k in [i, j] {
            let r = find(&mut parent, k);
            fam.entry(r).or_default().push(k);
        }
    }
    let mut near: Vec<(Vec<Hit>, u32, i64)> = fam
        .into_iter()
        .map(|(r, mut v)| {
            v.sort_unstable();
            v.dedup();
            v.sort_by(|&a, &b| {
                (&all[a].1.path, all[a].1.line).cmp(&(&all[b].1.path, all[b].1.line))
            });
            let lines = v.iter().map(|&k| all[k].3).min().unwrap_or(0) * (v.len() as i64 - 1);
            (
                v.iter().map(|&k| all[k].1.clone()).collect(),
                low[&r],
                lines,
            )
        })
        .collect();
    // past this, a family is a pattern repeated across the code base (visitors, handlers), not copies to merge
    near.retain(|f| f.0.len() <= FAMILY);
    // most code to save first
    near.sort_by(|a, b| b.2.cmp(&a.2).then(a.0[0].path.cmp(&b.0[0].path)));
    let near: Vec<(Vec<Hit>, u32)> = near.into_iter().map(|(v, pct, _)| (v, pct)).collect();
    let renamed: Vec<Vec<Hit>> = renamed.into_iter().map(|(_, v)| v).collect();
    let mut grouped = HashSet::new();
    for g in exact
        .iter()
        .chain(&renamed)
        .chain(near.iter().map(|(g, _)| g))
    {
        for a in g {
            for b in g {
                grouped.insert((a.path.as_str(), a.line, b.path.as_str(), b.line));
            }
        }
    }
    let exact_fragments = fragments(db, 6, &grouped, false)?;
    // renamed: 8 lines or more, and not a fragment found above with its names
    let overlaps = |a: &Hit, b: &Hit| {
        a.path == b.path && a.name == b.name && span(a).0 <= span(b).1 && span(b).0 <= span(a).1
    };
    let renamed_fragments = fragments(db, 8, &grouped, true)?
        .into_iter()
        .filter(|[a, b]| {
            !exact_fragments.iter().any(|[x, y]| {
                (overlaps(a, x) && overlaps(b, y)) || (overlaps(a, y) && overlaps(b, x))
            })
        })
        .collect();
    Ok(Dupes {
        exact,
        renamed,
        near,
        fragments: exact_fragments,
        renamed_fragments,
    })
}

fn exact_dupes(db: &Connection) -> anyhow::Result<Vec<Vec<Hit>>> {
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

#[cfg(test)]
mod tests {
    #[test]
    fn names_in_traces() {
        let f = |s: &str| super::function_name(s);
        assert_eq!(
            f("ns::Foo<std::vector<int>>::bar(int) const").as_deref(),
            Some("bar")
        );
        assert_eq!(f("_ZN3Foo3barEi").as_deref(), Some("bar"));
        assert_eq!(
            f("_ZN4core3fmt5write17h0123456789abcdefE").as_deref(),
            Some("write")
        );
        assert_eq!(f("_Z4tickv").as_deref(), Some("tick"));
        assert_eq!(f("seen_at_run").as_deref(), Some("seen_at_run"));
        assert_eq!(f("<lambda>").as_deref(), None);
    }
}
