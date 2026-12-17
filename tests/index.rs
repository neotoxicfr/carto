mod common;
use common::*;

#[test]
fn reads_every_language_and_skips_generated() {
    let root = fixture("mini", "index");
    carto(&root, &["index"]);
    let c = db(&root);
    let langs: String = one(
        &c,
        "select group_concat(lang, ',') from (select distinct lang from files order by lang)",
    );
    assert_eq!(langs, "bash,c,cpp,go,javascript,python,rust,typescript");
    let skipped: String = one(
        &c,
        "select group_concat(path || '=' || skipped, ' ') from (select * from files where skipped is not null order by path)",
    );
    assert_eq!(skipped, "gen/table.rs=generated web/bundle.min.js=minified");
    // the header's prototype is not a definition: one `add`, the C one
    let adds: String = one(
        &c,
        "select group_concat(f.path) from symbols s join files f on f.id = s.file where s.name = 'add' and s.kind != 'foreign'",
    );
    assert_eq!(adds, "native/ffi.c");
    let test: i64 = one(&c, "select test from symbols where name = 't'");
    assert_eq!(test, 1);
}

#[test]
fn links_with_confidence() {
    let root = fixture("mini", "links");
    carto(&root, &["index"]);
    let c = db(&root);
    let link = |from: &str, to: &str| -> String {
        c.query_row(
            "select e.conf from edges e join symbols a on a.id = e.src join symbols b on b.id = e.dst \
             where a.name = ?1 and b.name = ?2",
            [from, to],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "none".into())
    };
    assert_eq!(link("total", "add"), "ffi"); // Rust -> C through extern "C"
    assert_eq!(link("twice", "total"), "file");
    assert_eq!(link("main", "run"), "file");
    assert_eq!(link("start", "helper"), "file");
    assert_eq!(link("main", "greet"), "file");
    assert_eq!(link("t", "twice"), "file");
}

#[test]
fn reindex_reads_only_what_changed() {
    let root = fixture("mini", "incr");
    let first = carto(&root, &["index"]);
    assert!(first.contains("9 files (9 read, 0 removed)"), "{first}");
    let again = carto(&root, &["index"]);
    assert!(again.contains("(0 read, 0 removed)"), "{again}");
    std::fs::write(root.join("go/main.go"), "package main\n\nfunc main() {}\n").unwrap();
    std::fs::remove_file(root.join("scripts/build.sh")).unwrap();
    let third = carto(&root, &["index"]);
    assert!(third.contains("(1 read, 1 removed)"), "{third}");
    let c = db(&root);
    let greet: i64 = one(&c, "select count(*) from symbols where name = 'greet'");
    assert_eq!(greet, 0);
    let to_greet: i64 = one(
        &c,
        "select count(*) from edges e join symbols s on s.id = e.dst where s.name = 'build'",
    );
    assert_eq!(to_greet, 0);
}

#[test]
fn another_crate_only_when_named() {
    let root = fixture("crates", "links");
    carto(&root, &["index"]);
    let c = db(&root);
    let link = |from: &str| -> String {
        c.query_row(
            "select e.conf from edges e join symbols a on a.id = e.src join symbols b on b.id = e.dst \
             where a.name = ?1 and b.name = 'shared_thing'",
            [from],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "none".into())
    };
    assert_eq!(link("caller_b"), "unique"); // `use alpha_core::...`: the package name, not the folder `a`
    assert_eq!(link("caller_c"), "none"); // never names alpha_core
    assert_eq!(link("caller_d"), "unique"); // `alpha_core::shared_thing()` with no `use`
}

#[test]
fn functions_passed_as_values_and_self_calls() {
    let root = fixture("values", "links");
    carto(&root, &["index"]);
    let c = db(&root);
    let links = |from: &str, to: &str| -> Vec<(String, String)> {
        c.prepare(
            "select e.kind, e.conf from edges e join symbols a on a.id = e.src join symbols b on b.id = e.dst \
             where a.name = ?1 and b.name = ?2",
        )
        .unwrap()
        .query_map([from, to], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
    };
    let one = |k: &str, c: &str| vec![(k.to_owned(), c.to_owned())];
    assert_eq!(links("start_worker", "worker"), one("callback", "file")); // thread entry
    assert!(links("start_worker", "count").is_empty()); // a variable, not a function
    // an enum value and a macro passed as arguments are not the functions of the same name in other.c
    assert!(links("io_sync", "SYNC").is_empty());
    assert!(links("io_sync", "LIMIT").is_empty());
    assert_eq!(links("io_sync", "worker"), one("callback", "file"));
    assert_eq!(links("run_all", "double"), one("callback", "file")); // .map(double)
    // self.bump() is Acc's bump, not Other's
    let bump: Vec<i64> = c
        .prepare("select b.line from edges e join symbols a on a.id = e.src join symbols b on b.id = e.dst where a.name = 'twice'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(bump, [4, 4]);
    assert_eq!(links("go", "step"), one("method", "type"));
    let dead = carto(&root, &["dead"]);
    for used in ["worker", "on_read", "double", "loop", "boot", "stage_fetch"] {
        // linked: never a lead without links (worker is only called by start_worker, itself unused here)
        let lead = dead
            .lines()
            .any(|l| l.contains(&format!("  {used}  ")) && !l.contains("dead code"));
        assert!(!lead, "{used} listed as dead:\n{dead}");
    }
    assert!(
        dead.contains("  worker  (100 %, 3 lines, only called by dead code)"),
        "{dead}"
    );
}
