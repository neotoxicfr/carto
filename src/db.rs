//! The map's store: `.carto/graph.db` in the repository analysed (SQLite).

use std::path::Path;

use rusqlite::Connection;

/// Bumped whenever the tables, the queries or the link rules change: an older map is dropped and read again.
const VERSION: i64 = 52;

const SCHEMA: &str = "
pragma journal_mode = wal;
pragma foreign_keys = on;
create table if not exists files(
  id integer primary key, path text not null unique, lang text not null, hash text not null,
  bytes integer not null, lines integer not null, test integer not null, errors integer not null,
  skipped text, imports text, krate text);
create table if not exists symbols(
  id integer primary key, file integer not null references files(id) on delete cascade,
  name text not null, kind text not null, line integer not null, end_line integer not null,
  test integer not null, ffi integer not null, implicit integer not null, public integer not null, owner text, body text, shape text, sig blob, frags blob);
create table if not exists refs(
  id integer primary key, file integer not null references files(id) on delete cascade,
  src integer references symbols(id) on delete cascade, name text not null, kind text not null,
  qual text, line integer not null);
create table if not exists imports(
  file integer not null references files(id) on delete cascade, alias text not null, name text,
  module text not null);
create table if not exists branches(
  file integer not null references files(id) on delete cascade, line integer not null, end_line integer not null,
  why text not null);
create table if not exists abstracts(
  file integer not null references files(id) on delete cascade, name text not null);
create table if not exists aliases(
  file integer not null references files(id) on delete cascade, name text not null, target text not null);
create table if not exists edges(
  src integer, src_file integer not null, dst integer not null, kind text not null, conf text not null);
create table if not exists meta(key text primary key, value text not null);
create index if not exists symbols_name on symbols(name);
create index if not exists symbols_file on symbols(file);
create index if not exists refs_file on refs(file);
create index if not exists refs_src on refs(src);
create index if not exists edges_src on edges(src);
create index if not exists edges_dst on edges(dst);
";

pub fn dir(root: &Path) -> std::path::PathBuf {
    root.join(".carto")
}

pub fn open(root: &Path) -> anyhow::Result<Connection> {
    let d = dir(root);
    std::fs::create_dir_all(&d)?;
    let path = d.join("graph.db");
    let mut c = Connection::open(&path)?;
    let v: i64 = c.query_row("pragma user_version", [], |r| r.get(0))?;
    let empty: bool = c.query_row("select count(*) = 0 from sqlite_master", [], |r| r.get(0))?;
    if v != VERSION && !empty {
        drop(c);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(d.join(format!("graph.db{ext}")));
        }
        c = Connection::open(&path)?;
    }
    c.busy_timeout(std::time::Duration::from_secs(30))?;
    c.execute_batch(SCHEMA)?;
    c.execute_batch(&format!("pragma user_version = {VERSION}"))?;
    Ok(c)
}

/// An existing map, for the read-only commands.
pub fn open_existing(root: &Path) -> anyhow::Result<Connection> {
    let p = dir(root).join("graph.db");
    anyhow::ensure!(
        p.exists(),
        "no map in {}: run `carto index` first",
        root.display()
    );
    // a map from another carto version: say so, rather than wipe it and answer from an empty one
    let v: i64 = Connection::open(&p)?.query_row("pragma user_version", [], |r| r.get(0))?;
    anyhow::ensure!(
        v == VERSION,
        "the map in {} was made by another carto version: run `carto index` again",
        root.display()
    );
    open(root)
}
