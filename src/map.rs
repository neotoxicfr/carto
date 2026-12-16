//! `carto map`: a condensed text map of the repository for an agent's prompt (files with their sizes, each
//! definition with its line and the first line of its comment), cut to a byte budget by keeping the most used
//! definitions.

use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;

use rusqlite::Connection;

struct Def {
    line: i64,
    kind: String,
    name: String,
    callers: i64,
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
fn doc(lines: &[&str], line: usize) -> Option<String> {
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
             where e.dst = s.id) from symbols s where s.kind != 'foreign' and (?1 or not s.test) order by s.file, s.line",
        )?;
        let mut rows = q.query([tests])?;
        while let Some(r) = rows.next()? {
            if let Some(&i) = index.get(&r.get::<_, i64>(0)?) {
                files[i].defs.push(Def {
                    line: r.get(1)?,
                    kind: r.get(2)?,
                    name: r.get(3)?,
                    callers: r.get(4)?,
                });
            }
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
    // 1. every file, its definitions with at least `min` callers (comments only when all are there)
    let most = files
        .iter()
        .flat_map(|f| &f.defs)
        .map(|d| d.callers)
        .max()
        .unwrap_or(0);
    let mut min = 0;
    while min <= most {
        let out = write(&files, root, min, min == 0)?;
        if out.len() <= budget {
            return Ok(out);
        }
        min = if min == 0 { 1 } else { min * 2 };
    }
    // 2. folders only, with their most called definitions; then folders merged by depth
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
        defs.sort_by_key(|a| std::cmp::Reverse(a.1.callers));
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

fn write(files: &[File], root: &Path, min_callers: i64, docs: bool) -> anyhow::Result<String> {
    let mut out = String::new();
    let total: i64 = files.iter().map(|f| f.lines).sum();
    writeln!(out, "# Code map: {} files, {total} lines", files.len())?;
    if min_callers > 0 {
        writeln!(
            out,
            "(cut to fit: only definitions with {min_callers}+ callers; `carto map --scope <folder>` for the rest)"
        )?;
    }
    let mut dir = "";
    for f in files {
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
        let text = if docs {
            std::fs::read(root.join(&f.path)).ok()
        } else {
            None
        };
        let text = text.as_deref().map(String::from_utf8_lossy);
        let lines: Vec<&str> = text
            .as_deref()
            .map(|t| t.lines().collect())
            .unwrap_or_default();
        for d in f.defs.iter().filter(|d| d.callers >= min_callers) {
            write!(out, "  {} {} {}", d.line, short(&d.kind), d.name)?;
            if let Some(c) = docs.then(|| doc(&lines, d.line as usize)).flatten() {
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
