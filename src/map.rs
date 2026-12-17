//! `carto map`: a condensed text map of the repository for an agent's prompt (files with their sizes, each
//! definition with its line and the first line of its comment), cut to a byte budget by keeping the most central
//! definitions: a PageRank of the call graph, personalised to the `--focus` area when one is given.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;

use rusqlite::Connection;

struct Def {
    id: i64,
    line: i64,
    kind: String,
    name: String,
    callers: i64,
    rank: f64,
    doc: Option<String>,
}

struct File {
    path: String,
    lines: i64,
    lang: String,
    errors: i64,
    defs: Vec<Def>,
}

fn short(kind: &str) -> &str {
    match kind {
        "function" => "fn",
        "interface" => "iface",
        "module" => "mod",
        "constant" => "const",
        k => k,
    }
}

/// The first line of the comment right above `line` (1-based), or of a Python docstring right below it.
pub(crate) fn doc(lines: &[&str], line: usize) -> Option<String> {
    let mut i = line.checked_sub(2)?;
    let mut first = None;
    loop {
        let t = lines.get(i)?.trim();
        let body = ["///", "//!", "//", "#", "/**", "/*", "*", "--"]
            .iter()
            .find_map(|p| t.strip_prefix(p));
        match body {
            Some(b)
                if !t.starts_with("#[")
                    && !t.starts_with("#!")
                    && !t.starts_with("#include")
                    && !t.starts_with("#define") =>
            {
                let b = b.trim().trim_end_matches("*/").trim();
                if !b.is_empty() {
                    first = Some(b.to_owned());
                }
            }
            // attributes and decorators between the comment and the definition
            _ if t.starts_with("#[") || t.starts_with('@') => {}
            _ => break,
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    first
        .or_else(|| {
            let t = lines.get(line)?.trim();
            let q = t.strip_prefix("\"\"\"").or_else(|| t.strip_prefix("'''"))?;
            Some(
                q.trim_end_matches("\"\"\"")
                    .trim_end_matches("'''")
                    .trim()
                    .to_owned(),
            )
            .filter(|s| !s.is_empty())
        })
        .map(|s| s.chars().take(100).collect())
}

pub fn render(
    db: &Connection,
    root: &Path,
    scope: &[String],
    tests: bool,
    budget_kb: usize,
    focus: &[String],
) -> anyhow::Result<String> {
    let mut files: Vec<File> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    {
        let mut q = db.prepare("select id, path, lines, lang, errors, test from files where skipped is null order by path")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(1)?;
            let test: bool = r.get(5)?;
            if (!tests && test)
                || (!scope.is_empty()
                    && !scope
                        .iter()
                        .any(|s| path.starts_with(s.trim_start_matches("./"))))
            {
                continue;
            }
            index.insert(r.get(0)?, files.len());
            files.push(File {
                path,
                lines: r.get(2)?,
                lang: r.get(3)?,
                errors: r.get(4)?,
                defs: Vec::new(),
            });
        }
    }
    {
        let mut q = db.prepare(
            "select s.file, s.line, s.kind, s.name, (select count(distinct coalesce(e.src, -e.src_file)) from edges e \
             where e.dst = s.id), s.id from symbols s where s.kind != 'foreign' and (?1 or not s.test) order by s.file, s.line",
        )?;
        let mut rows = q.query([tests])?;
        while let Some(r) = rows.next()? {
            if let Some(&i) = index.get(&r.get::<_, i64>(0)?) {
                files[i].defs.push(Def {
                    id: r.get(5)?,
                    line: r.get(1)?,
                    kind: r.get(2)?,
                    name: r.get(3)?,
                    callers: r.get(4)?,
                    rank: 0.0,
                    doc: None,
                });
            }
        }
    }
    let rank = pagerank(db, &focus_ids(db, focus)?)?;
    for f in &mut files {
        let text = std::fs::read(root.join(&f.path)).ok();
        let text = text.as_deref().map(String::from_utf8_lossy);
        let lines: Vec<&str> = text
            .as_deref()
            .map(|t| t.lines().collect())
            .unwrap_or_default();
        for d in &mut f.defs {
            d.rank = rank.get(&d.id).copied().unwrap_or(0.0);
            d.doc = doc(&lines, d.line as usize);
        }
    }
    // by folder, then name: `a/b.rs` sorts after `a/b/c.rs`, so a folder's files stay together
    files.sort_by(|a, b| {
        let split = |p: &str| {
            p.rsplit_once('/')
                .map_or((String::new(), p.to_owned()), |(d, f)| {
                    (d.to_owned(), f.to_owned())
                })
        };
        split(&a.path).cmp(&split(&b.path))
    });
    let budget = budget_kb * 1024;
    // 1. every file, and its `k` most central definitions: the most a budget holds, by dichotomy (ties broken by
    // callers, then place, so that `k` is exact)
    let mut order: Vec<&Def> = files.iter().flat_map(|f| &f.defs).collect();
    order.sort_by(|a, b| b.rank.total_cmp(&a.rank).then(b.callers.cmp(&a.callers)));
    let top = |k: usize| -> HashSet<i64> { order[..k].iter().map(|d| d.id).collect() };
    let out = write(&files, None, false)?;
    if out.len() <= budget {
        return Ok(out);
    }
    if write(&files, Some(&top(0)), false)?.len() <= budget {
        let (mut lo, mut hi) = (0, order.len()); // lo definitions fit, hi do not
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if write(&files, Some(&top(mid)), false)?.len() <= budget {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        return write(&files, Some(&top(lo)), false);
    }
    // 1b. with a focus, too many files to list them all: only those holding the most central definitions
    if !focus.is_empty() && write(&files, Some(&top(1)), true)?.len() <= budget {
        let (mut lo, mut hi) = (1, order.len());
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if write(&files, Some(&top(mid)), true)?.len() <= budget {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        return write(&files, Some(&top(lo)), true);
    }
    // 2. folders only, with their most central definitions; then folders merged by depth
    let mut last = String::new();
    for (depth, top) in [
        (usize::MAX, 5),
        (usize::MAX, 3),
        (usize::MAX, 1),
        (3, 3),
        (2, 3),
        (1, 3),
        (1, 0),
    ] {
        last = folders(&files, depth, top)?;
        if last.len() <= budget {
            break;
        }
    }
    Ok(last)
}

/// The definitions `--focus` names: every definition of a file or folder given by its path, or a name
/// (`name`, `path:name`).
fn focus_ids(db: &Connection, focus: &[String]) -> anyhow::Result<HashSet<i64>> {
    let mut ids = HashSet::new();
    for f in focus {
        let prefix = f.trim_start_matches("./");
        let mut q = db.prepare(
            "select s.id from symbols s join files f on f.id = s.file where f.path = ?1 or f.path like ?2 || '/%'",
        )?;
        let in_path: Vec<i64> = q
            .query_map([prefix, prefix.trim_end_matches('/')], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        if in_path.is_empty() {
            ids.extend(crate::query::resolve_target(db, f)?);
        } else {
            ids.extend(in_path);
        }
    }
    Ok(ids)
}

/// PageRank of the definitions along the sure links, the way Aider ranks a repository: a link counts ten times
/// more to a long, specific name, ten times less to a `_private` one or a name defined in more than five files.
/// With a focus, the random jumps land mostly there, so the ranking is that area's neighbourhood first.
fn pagerank(db: &Connection, focus: &HashSet<i64>) -> anyhow::Result<HashMap<i64, f64>> {
    let mut idx: HashMap<i64, usize> = HashMap::new();
    let mut spread: HashMap<String, HashSet<i64>> = HashMap::new();
    let mut names: Vec<String> = Vec::new();
    {
        let mut q = db.prepare("select id, name, file from symbols")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let name: String = r.get(1)?;
            spread.entry(name.clone()).or_default().insert(r.get(2)?);
            idx.insert(r.get(0)?, names.len());
            names.push(name);
        }
    }
    let n = names.len();
    if n == 0 {
        return Ok(HashMap::new());
    }
    let weight = |name: &str| {
        let specific = name.len() >= 8
            && (name.contains('_')
                || name
                    .as_bytes()
                    .windows(2)
                    .any(|p| p[0].is_ascii_lowercase() && p[1].is_ascii_uppercase()));
        let mut w = if specific { 10.0 } else { 1.0 };
        if name.starts_with('_') || spread.get(name).is_some_and(|f| f.len() > 5) {
            w *= 0.1;
        }
        w
    };
    let mut out_edges: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    {
        let mut q = db.prepare(&format!(
            "select src, dst from edges where src is not null and conf in {}",
            crate::query::SURE
        ))?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (Some(&s), Some(&d)) = (idx.get(&r.get(0)?), idx.get(&r.get(1)?)) else {
                continue;
            };
            if s != d {
                out_edges[s].push((d, weight(&names[d])));
            }
        }
    }
    let jump: Vec<f64> = if focus.is_empty() {
        vec![1.0 / n as f64; n]
    } else {
        // mostly to the focus; a tenth everywhere, so what the focus does not reach keeps its global order
        let mut v = vec![0.1 / n as f64; n];
        let hits: Vec<usize> = focus.iter().filter_map(|id| idx.get(id).copied()).collect();
        for &i in &hits {
            v[i] += 0.9 / hits.len() as f64;
        }
        v
    };
    let totals: Vec<f64> = out_edges
        .iter()
        .map(|e| e.iter().map(|x| x.1).sum())
        .collect();
    let mut rank = jump.clone();
    for _ in 0..30 {
        let mut next: Vec<f64> = jump.iter().map(|j| 0.15 * j).collect();
        let mut dangling = 0.0;
        for (s, edges) in out_edges.iter().enumerate() {
            if edges.is_empty() {
                dangling += rank[s];
                continue;
            }
            for &(d, w) in edges {
                next[d] += 0.85 * rank[s] * w / totals[s];
            }
        }
        for (x, j) in next.iter_mut().zip(&jump) {
            *x += 0.85 * dangling * j;
        }
        rank = next;
    }
    Ok(idx.into_iter().map(|(id, i)| (id, rank[i])).collect())
}

/// Folders (cut to `depth` levels) with their size and their `top` most called definitions.
fn folders(files: &[File], depth: usize, top: usize) -> anyhow::Result<String> {
    let mut by: Vec<(String, Vec<&File>)> = Vec::new();
    for f in files {
        let d = f.path.rsplit_once('/').map_or(".", |(d, _)| d);
        let d = d.split('/').take(depth).collect::<Vec<_>>().join("/");
        match by.last_mut() {
            Some((k, v)) if *k == d => v.push(f),
            _ => by.push((d, vec![f])),
        }
    }
    let mut out = String::new();
    let total: i64 = files.iter().map(|f| f.lines).sum();
    writeln!(out, "# Code map: {} files, {total} lines", files.len())?;
    writeln!(
        out,
        "(cut to fit: folders only; `carto map --scope <folder>` for one folder's files and definitions)"
    )?;
    for (d, fs) in by {
        let lines: i64 = fs.iter().map(|f| f.lines).sum();
        let mut langs: Vec<&str> = fs.iter().map(|f| f.lang.as_str()).collect();
        langs.sort();
        langs.dedup();
        writeln!(
            out,
            "{d}/ ({} files, {lines} lines, {})",
            fs.len(),
            langs.join(" ")
        )?;
        let mut defs: Vec<(&File, &Def)> = fs
            .iter()
            .flat_map(|f| f.defs.iter().map(move |d| (*f, d)))
            .collect();
        defs.sort_by(|a, b| b.1.rank.total_cmp(&a.1.rank));
        for (f, d) in defs.into_iter().take(top).filter(|(_, d)| d.callers > 0) {
            writeln!(
                out,
                "  {} {} {}:{} ({} callers)",
                short(&d.kind),
                d.name,
                f.path,
                d.line,
                d.callers
            )?;
        }
    }
    Ok(out)
}

/// Every file (or, `only_kept`, those holding a kept definition), with its definitions: all, or the `kept` ones
/// (and how many, in the header).
fn write(files: &[File], kept: Option<&HashSet<i64>>, only_kept: bool) -> anyhow::Result<String> {
    let mut out = String::new();
    let total: i64 = files.iter().map(|f| f.lines).sum();
    writeln!(out, "# Code map: {} files, {total} lines", files.len())?;
    if let Some(k) = kept.map(HashSet::len) {
        let files = if only_kept {
            ", and only the files holding them"
        } else {
            ""
        };
        writeln!(
            out,
            "(cut to fit: the {k} most central definitions{files}; `carto map --scope <folder>` or `--focus <area>` \
             for more)"
        )?;
    }
    let mut dir = "";
    let shown =
        |f: &&File| !only_kept || kept.is_some_and(|k| f.defs.iter().any(|d| k.contains(&d.id)));
    for f in files.iter().filter(shown) {
        let d = f.path.rsplit_once('/').map_or("", |(d, _)| d);
        if d != dir {
            dir = d;
            writeln!(out, "\n## {}/", if d.is_empty() { "." } else { d })?;
        }
        let errs = if f.errors > 0 {
            format!(", {} parse errors", f.errors)
        } else {
            String::new()
        };
        writeln!(out, "{} ({} lines, {}{errs})", f.path, f.lines, f.lang)?;
        for d in f
            .defs
            .iter()
            .filter(|d| kept.is_none_or(|k| k.contains(&d.id)))
        {
            write!(out, "  {} {} {}", d.line, short(&d.kind), d.name)?;
            if let Some(c) = &d.doc {
                write!(out, " — {c}")?;
            }
            out.push('\n');
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::doc;

    #[test]
    fn comments_and_docstrings() {
        let src = "/// Adds them.\n/// More.\n#[inline]\nfn add() {}\n\ndef f():\n    \"\"\"Says hi.\"\"\"\n# not a doc\n\nint g();\n";
        let lines: Vec<&str> = src.lines().collect();
        assert_eq!(doc(&lines, 4).as_deref(), Some("Adds them."));
        assert_eq!(doc(&lines, 6).as_deref(), Some("Says hi."));
        assert_eq!(doc(&lines, 10), None);
    }
}
