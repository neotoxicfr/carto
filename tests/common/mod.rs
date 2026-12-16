#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// A fresh copy of `tests/fixtures/<name>` (the map is written into the copy, never into the repository).
pub fn fixture(name: &str, tag: &str) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let to = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{tag}"));
    let _ = std::fs::remove_dir_all(&to);
    copy(&from, &to);
    to
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), t).unwrap();
        }
    }
}

/// Runs carto in `root`; its stdout, or a panic with its stderr.
pub fn carto(root: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_carto"))
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "carto {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

pub fn db(root: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(root.join(".carto/graph.db")).unwrap()
}

pub fn one<T: rusqlite::types::FromSql>(c: &rusqlite::Connection, q: &str) -> T {
    c.query_row(q, [], |r| r.get(0)).unwrap()
}
