//! carto: an offline map of a code repository, for people and for AI agents.

mod community;
mod config;
mod db;
mod html;
mod index;
mod lang;
mod macros;
mod map;
mod query;
mod report;
mod resolve;
mod scan;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// The repository to map (default: the current folder).
    #[arg(long, short = 'C', global = true, default_value = ".")]
    root: PathBuf,
    /// JSON output, for scripts and agents (callers, callees, impact, reach, why, dead, dupes, outline).
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Read the repository (only what changed since the last run) into .carto/graph.db.
    Index {
        /// Paths to leave out, gitignore syntax (repeatable), e.g. --exclude third_party/
        #[arg(long)]
        exclude: Vec<String>,
    },
    /// Who calls it: `name`, `path:name` or a file's path.
    Callers {
        target: String,
        /// Also the uncertain links, marked `?`: `ambiguous` (a name several definitions share) and `weak` (the
        /// function's name written in a string: a call by name, or only a mention).
        #[arg(long)]
        loose: bool,
    },
    /// What it calls.
    Callees {
        target: String,
        #[arg(long)]
        loose: bool,
    },
    /// What a change to it can reach: its callers, their callers, up to --depth. With --since, what changed since
    /// a git revision (working tree included) is the target.
    Impact {
        #[arg(required_unless_present = "since")]
        target: Option<String>,
        /// A git revision (`main`, `HEAD~3`): the definitions changed since then.
        #[arg(long, conflicts_with = "target")]
        since: Option<String>,
        #[arg(long, default_value_t = 3)]
        depth: u32,
        #[arg(long)]
        loose: bool,
    },
    /// What runs from the roots a file lists (one `name` or `path:name` a line, `#` comments); without a file,
    /// from the `entry` lines of carto.conf.
    Reach {
        roots: Option<PathBuf>,
        #[arg(long, default_value_t = 12)]
        depth: u32,
        /// Every symbol reached, not only the count per file.
        #[arg(long)]
        list: bool,
        #[arg(long)]
        loose: bool,
    },
    /// Dead-code leads: nothing links to them and their name is written nowhere else. To verify, not to delete.
    /// Each has a score: 100 when nothing could call it unseen, less for a public API, a method, a misread file.
    Dead {
        /// Only leads scored this much or more.
        #[arg(long, default_value_t = 0)]
        min: u32,
    },
    /// One file's definitions: line, comment, how many call it, what it calls.
    Outline { file: String },
    /// Why a definition is live (the chain of calls from an entry point) or listed as dead.
    Why {
        target: String,
        #[arg(long)]
        loose: bool,
    },
    /// Copied code: functions with the same body (local names changed or not), near copies, copied fragments.
    Dupes,
    /// A condensed text map for an agent's prompt: files, definitions with their line and comment.
    Map {
        /// Rank around this area first: a file, a folder or a definition (repeatable). The rest of the map stays,
        /// cut to what matters most to that area.
        #[arg(long)]
        focus: Vec<String>,
        /// Only paths under these folders or files (repeatable).
        #[arg(long)]
        scope: Vec<String>,
        /// Include test code.
        #[arg(long)]
        tests: bool,
        /// Size limit in KB: past it, only the most used definitions are kept.
        #[arg(long, default_value_t = 60)]
        budget: usize,
    },
    /// The repository in one Markdown page: languages, blocks, links between them, pivots, cycles.
    Report,
    /// A visual map in one self-contained page, written to .carto/map.html (or --out).
    Html {
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn hits_json(hits: &[query::Hit]) -> serde_json::Value {
    hits.iter()
        .map(
            |h| serde_json::json!({"path": h.path, "line": h.line, "name": h.name, "conf": h.conf}),
        )
        .collect()
}

fn print_json(v: &serde_json::Value) {
    println!("{v:#}");
}

fn print_hits(hits: &[query::Hit]) {
    for h in hits {
        // uncertain links, shown by --loose
        let mark = if matches!(h.conf.as_str(), "ambiguous" | "weak") {
            " ?"
        } else {
            ""
        };
        println!("{}:{}  {}  ({}){mark}", h.path, h.line, h.name, h.conf);
    }
}

/// With `--loose`, what only uncertain links (ambiguous, weak) reach: counted apart and marked `?` in lists.
fn uncertain(
    db: &rusqlite::Connection,
    start: &[i64],
    forward: bool,
    depth: u32,
    loose: bool,
) -> anyhow::Result<Option<std::collections::HashMap<i64, u32>>> {
    Ok(if loose {
        Some(query::walk(db, start, forward, depth, false)?)
    } else {
        None
    })
}

fn loose_note(seen: usize, sure: &Option<std::collections::HashMap<i64, u32>>) -> String {
    match sure {
        Some(s) => format!(
            ", {} of them only through uncertain links (marked ?)",
            seen - s.len()
        ),
        None => String::new(),
    }
}

fn reached_json(
    db: &rusqlite::Connection,
    seen: &std::collections::HashMap<i64, u32>,
    sure: &Option<std::collections::HashMap<i64, u32>>,
) -> anyhow::Result<serde_json::Value> {
    let mut v: Vec<_> = seen
        .iter()
        .map(|(&id, &d)| Ok((query::describe(db, id)?, d, id)))
        .collect::<anyhow::Result<_>>()?;
    v.sort();
    Ok(v.into_iter()
        .map(|((path, line, name), d, id)| {
            let uncertain = sure.as_ref().is_some_and(|s| !s.contains_key(&id));
            serde_json::json!({"path": path, "line": line, "name": name, "depth": d, "uncertain": uncertain})
        })
        .collect())
}

fn print_reached(
    db: &rusqlite::Connection,
    seen: &std::collections::HashMap<i64, u32>,
    list: bool,
    sure: &Option<std::collections::HashMap<i64, u32>>,
) -> anyhow::Result<()> {
    if list {
        let mut v: Vec<_> = seen
            .iter()
            .map(|(&id, &d)| Ok((query::describe(db, id)?, d, id)))
            .collect::<anyhow::Result<_>>()?;
        v.sort();
        for ((path, line, name), d, id) in v {
            let mark = match sure {
                Some(s) if !s.contains_key(&id) => " ?",
                _ => "",
            };
            println!("{path}:{line}  {name}  (depth {d}){mark}");
        }
    } else {
        for (path, n) in query::by_file(db, seen)? {
            println!("{n:>6}  {path}");
        }
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    // output cut short by its reader (`| head`): stop quietly
    std::panic::set_hook(Box::new(|info| {
        if info.to_string().contains("failed printing to stdout") {
            std::process::exit(0);
        }
        eprintln!("{info}");
    }));
    let cli = Cli::parse();
    let root = cli.root.canonicalize()?;
    let cfg = config::load(&root)?;
    let incoming = matches!(cli.cmd, Cmd::Callers { .. });
    match cli.cmd {
        Cmd::Index { exclude } => {
            let t = std::time::Instant::now();
            let exclude: Vec<String> = cfg.exclude.iter().cloned().chain(exclude).collect();
            let s = index::run(&root, &exclude, &cfg.macros)?;
            println!(
                "{} files ({} read, {} removed), {} definitions, {} links in {:.1} s",
                s.files,
                s.read,
                s.removed,
                s.symbols,
                s.edges,
                t.elapsed().as_secs_f64()
            );
            for (lang, files, lines, syms) in index::summary(&db::open_existing(&root)?)? {
                println!("  {lang:<11} {files:>6} files {lines:>9} lines {syms:>7} definitions");
            }
        }
        Cmd::Callers { target, loose } | Cmd::Callees { target, loose } => {
            let hits = query::neighbours(&db::open_existing(&root)?, &target, incoming, loose)?;
            if cli.json {
                print_json(&hits_json(&hits));
            } else {
                print_hits(&hits);
            }
        }
        Cmd::Outline { file } => {
            let (path, lines, lang, defs) =
                query::outline(&db::open_existing(&root)?, &root, &file)?;
            if cli.json {
                let defs: Vec<_> = defs
                    .iter()
                    .map(|d| {
                        serde_json::json!({"line": d.line, "kind": d.kind, "name": d.name, "owner": d.owner,
                            "doc": d.doc, "callers": d.callers, "calls": d.calls})
                    })
                    .collect();
                print_json(
                    &serde_json::json!({"path": path, "lines": lines, "lang": lang, "definitions": defs}),
                );
            } else {
                println!("{path} ({lines} lines, {lang})");
                for d in &defs {
                    let owner = d
                        .owner
                        .as_deref()
                        .map(|o| format!("{o}::"))
                        .unwrap_or_default();
                    let doc = d
                        .doc
                        .as_deref()
                        .map(|c| format!(" — {c}"))
                        .unwrap_or_default();
                    println!(
                        "  {} {} {owner}{} ({} callers){doc}",
                        d.line, d.kind, d.name, d.callers
                    );
                    if !d.calls.is_empty() {
                        println!("      calls {}", d.calls.join(", "));
                    }
                }
            }
        }
        Cmd::Impact {
            target,
            since,
            depth,
            loose,
        } => {
            let db = db::open_existing(&root)?;
            let start = match (&target, &since) {
                (Some(t), _) => query::resolve_target(&db, t)?,
                (None, Some(rev)) => query::changed_since(&db, &root, rev)?,
                (None, None) => unreachable!("clap requires one"),
            };
            let seen = query::walk(&db, &start, false, depth, loose)?;
            let sure = uncertain(&db, &start, false, depth, loose)?;
            if cli.json {
                let changed: Vec<_> = start
                    .iter()
                    .map(|&id| {
                        query::describe(&db, id)
                            .map(|(p, l, n)| serde_json::json!({"path": p, "line": l, "name": n}))
                    })
                    .collect::<anyhow::Result<_>>()?;
                print_json(
                    &serde_json::json!({"targets": changed, "affected": reached_json(&db, &seen, &sure)?}),
                );
                return Ok(());
            }
            if let Some(rev) = &since {
                println!("{} definitions changed since {rev}", start.len());
            }
            println!(
                "{} symbols in {} files can be affected (depth {depth}){}",
                seen.len() - start.len(),
                query::by_file(&db, &seen)?.len(),
                loose_note(seen.len(), &sure)
            );
            print_reached(&db, &seen, true, &sure)?;
        }
        Cmd::Reach {
            roots,
            depth,
            list,
            loose,
        } => {
            let db = db::open_existing(&root)?;
            let text = match roots {
                // a relative path: from the current folder, else from the repository
                Some(r) if r.exists() => std::fs::read_to_string(r)?,
                Some(r) => std::fs::read_to_string(root.join(r))?,
                None => query::entries(&db, &cfg)?.join("\n"),
            };
            if text.trim().is_empty() {
                anyhow::bail!(
                    "no roots: give a file, or `entry` lines in carto.conf that match definitions"
                );
            }
            let (start, missing) = query::roots(&db, &text)?;
            for m in &missing {
                eprintln!("root not found: {m}");
            }
            let seen = query::walk(&db, &start, true, depth, loose)?;
            let sure = uncertain(&db, &start, true, depth, loose)?;
            if cli.json {
                print_json(
                    &serde_json::json!({"roots": start.len(), "missing": missing,
                    "reached": reached_json(&db, &seen, &sure)?}),
                );
                return Ok(());
            }
            println!(
                "{} roots reach {} symbols (depth {depth}){}",
                start.len(),
                seen.len(),
                loose_note(seen.len(), &sure)
            );
            print_reached(&db, &seen, list, &sure)?;
        }
        Cmd::Why { target, loose } => {
            let lines = query::why(&db::open_existing(&root)?, &root, &cfg, &target, loose)?;
            if cli.json {
                print_json(&serde_json::json!({"target": target, "lines": lines}));
            } else {
                for l in lines {
                    println!("{l}");
                }
            }
        }
        Cmd::Dead { min } => {
            let db = db::open_existing(&root)?;
            let hits = query::dead(&db, &root, &cfg, min)?;
            let branches = query::branches(&db)?;
            if cli.json {
                print_json(
                    &serde_json::json!({"leads": hits_json(&hits), "branches": hits_json(&branches)}),
                );
                return Ok(());
            }
            println!(
                "{} dead-code leads (to verify: reflection, callbacks, exports, macros can hide a use)",
                hits.len()
            );
            print_hits(&hits);
            println!(
                "\n{} dead branches (code that cannot run: `if (0)`, `#if 0`, after a `return`)",
                branches.len()
            );
            print_hits(&branches);
        }
        Cmd::Map {
            focus,
            scope,
            tests,
            budget,
        } => {
            print!(
                "{}",
                map::render(
                    &db::open_existing(&root)?,
                    &root,
                    &scope,
                    tests,
                    budget,
                    &focus
                )?
            );
        }
        Cmd::Report => print!("{}", report::render(&db::open_existing(&root)?)?),
        Cmd::Html { out } => {
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let page = html::render(&db::open_existing(&root)?, &name)?;
            let out = out.unwrap_or_else(|| db::dir(&root).join("map.html"));
            std::fs::write(&out, page)?;
            println!("{}", out.display());
        }
        Cmd::Dupes => {
            let d = query::dupes(&db::open_existing(&root)?)?;
            if cli.json {
                let groups =
                    |g: &[Vec<query::Hit>]| g.iter().map(|h| hits_json(h)).collect::<Vec<_>>();
                let near: Vec<_> = d
                    .near
                    .iter()
                    .map(|(g, pct)| serde_json::json!({"similarity": pct, "members": hits_json(g)}))
                    .collect();
                let fragments: Vec<_> = d.fragments.iter().map(|p| hits_json(p)).collect();
                let renamed_fragments: Vec<_> =
                    d.renamed_fragments.iter().map(|p| hits_json(p)).collect();
                print_json(
                    &serde_json::json!({"identical": groups(&d.exact), "renamed": groups(&d.renamed),
                    "near": near, "fragments": fragments, "renamed_fragments": renamed_fragments}),
                );
                return Ok(());
            }
            println!("{} groups of identical functions", d.exact.len());
            for g in &d.exact {
                println!();
                print_hits(g);
            }
            println!(
                "\n{} groups identical but for names and values",
                d.renamed.len()
            );
            for g in &d.renamed {
                println!();
                print_hits(g);
            }
            println!(
                "\n{} families of near copies (about 80 % of their code in common or more)",
                d.near.len()
            );
            for (g, pct) in &d.near {
                println!("\n{pct} % alike or more");
                print_hits(g);
            }
            println!(
                "\n{} fragments found in two functions (6 lines or more, not the whole function)",
                d.fragments.len()
            );
            for p in &d.fragments {
                println!();
                print_hits(p);
            }
            println!(
                "\n{} fragments found in two functions with their local names changed (8 lines or more)",
                d.renamed_fragments.len()
            );
            for p in &d.renamed_fragments {
                println!();
                print_hits(p);
            }
        }
    }
    Ok(())
}
