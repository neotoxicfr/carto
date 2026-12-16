//! `carto report`: the repository in one Markdown page, code only (docs, READMEs and tests are not code).

use std::collections::HashMap;
use std::fmt::Write;

use rusqlite::Connection;

use crate::community::{self, Block};

pub fn render(db: &Connection) -> anyhow::Result<String> {
    let mut out = String::new();
    let g = community::graph(db)?;
    let blocks = community::blocks(&g);
    let lines: i64 = g.files.values().map(|f| f.1).sum();
    writeln!(out, "# Code map report\n")?;
    writeln!(
        out,
        "{} production files, {lines} lines (tests and generated files left out).\n",
        g.files.len()
    )?;
    writeln!(
        out,
        "| Language | Files | Lines | Definitions |\n|---|---:|---:|---:|"
    )?;
    for (l, f, n, s) in crate::index::summary(db)? {
        writeln!(out, "| {l} | {f} | {n} | {s} |")?;
    }

    let block_of: HashMap<i64, usize> = blocks
        .iter()
        .enumerate()
        .flat_map(|(i, b)| b.files.iter().map(move |&f| (f, i)))
        .collect();
    writeln!(
        out,
        "\n## Blocks\n\nFiles that call each other more than the rest (largest first; {} in all).\n",
        blocks.len()
    )?;
    writeln!(
        out,
        "| Block | Files | Lines | Largest files |\n|---|---:|---:|---|"
    )?;
    for b in blocks.iter().filter(|b| b.files.len() > 1).take(30) {
        writeln!(
            out,
            "| {} | {} | {} | {} |",
            b.name,
            b.files.len(),
            b.lines,
            largest(&g, b)
        )?;
    }

    writeln!(
        out,
        "\n## Links between blocks\n\n| From | To | Links |\n|---|---|---:|"
    )?;
    let mut between: HashMap<(usize, usize), f64> = HashMap::new();
    for (&(a, b), &w) in &g.weights {
        let (x, y) = (block_of[&a], block_of[&b]);
        if x != y {
            *between.entry((x.min(y), x.max(y))).or_default() += w;
        }
    }
    let mut v: Vec<_> = between.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    for ((a, b), w) in v.into_iter().take(20) {
        writeln!(out, "| {} | {} | {w} |", blocks[a].name, blocks[b].name)?;
    }

    writeln!(
        out,
        "\n## Pivots\n\nDefinitions called from the most files (trusted links only).\n"
    )?;
    writeln!(
        out,
        "| Definition | Where | Calling files |\n|---|---|---:|"
    )?;
    let mut q = db.prepare(
        "select s.name, f.path, s.line, count(distinct e.src_file) n from edges e join symbols s on s.id = e.dst \
         join files f on f.id = s.file where e.conf != 'ambiguous' and not s.test and not f.test \
         group by s.id order by n desc, f.path limit 20",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        writeln!(
            out,
            "| `{}` | {}:{} | {} |",
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?
        )?;
    }

    let cycles = community::folder_cycles(&g, db)?;
    writeln!(
        out,
        "\n## Folder cycles\n\nFolders that call each other round in a loop ({} groups).\n",
        cycles.len()
    )?;
    for c in cycles.iter().take(10) {
        let shown: Vec<_> = c.iter().take(8).map(|d| format!("`{d}/`")).collect();
        let more = if c.len() > 8 {
            format!(" and {} more", c.len() - 8)
        } else {
            String::new()
        };
        writeln!(out, "- {} folders: {}{more}", c.len(), shown.join(", "))?;
    }

    writeln!(
        out,
        "\n## Across languages\n\nDeclared foreign calls (Rust `extern \"C\"`, exported Rust functions).\n"
    )?;
    let mut q = db.prepare(
        "select fa.path, fb.path, count(*) n from edges e join symbols s on s.id = e.dst join files fb on fb.id = s.file \
         join files fa on fa.id = e.src_file where e.conf = 'ffi' and not fa.test and not fb.test group by fa.path, fb.path order by n desc limit 20",
    )?;
    let mut rows = q.query([])?;
    let mut any = false;
    while let Some(r) = rows.next()? {
        any = true;
        writeln!(
            out,
            "- {} → {} ({} links)",
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?
        )?;
    }
    if !any {
        writeln!(out, "None found.")?;
    }

    let (bad, all): (i64, i64) = db.query_row(
        "select count(*) filter (where errors > 0), count(*) from files where skipped is null",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    writeln!(
        out,
        "\n## How well the code was read\n\n{bad} of {all} files have parts the grammar did not understand (macros, \
        unusual syntax): their links may be missing. The worst:\n"
    )?;
    let mut q = db.prepare("select path, errors, lines from files where errors > 0 order by errors * 1.0 / lines desc limit 10")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        writeln!(
            out,
            "- {} ({} errors in {} lines)",
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?
        )?;
    }
    let skipped: Vec<(String, i64)> = db
        .prepare("select skipped, count(*) from files where skipped is not null group by skipped")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    if !skipped.is_empty() {
        let s: Vec<_> = skipped.iter().map(|(k, n)| format!("{n} {k}")).collect();
        writeln!(out, "\nNot read: {}.", s.join(", "))?;
    }
    writeln!(
        out,
        "\nLinks are found by name: `carto callers --loose` shows the uncertain ones too; `carto dead` and \
        `carto dupes` list leads to verify."
    )?;
    Ok(out)
}

fn largest(g: &community::Graph, b: &Block) -> String {
    let mut v: Vec<&(String, i64)> = b.files.iter().map(|f| &g.files[f]).collect();
    v.sort_by_key(|a| std::cmp::Reverse(a.1));
    v.iter()
        .take(3)
        .map(|(p, _)| p.rsplit('/').next().unwrap_or(p).to_owned())
        .collect::<Vec<_>>()
        .join(", ")
}
