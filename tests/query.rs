mod common;
use common::*;

#[test]
fn callers_callees_impact() {
    let root = fixture("mini", "query");
    carto(&root, &["index"]);
    let callers = carto(&root, &["callers", "total"]);
    assert!(callers.contains("src/lib.rs:9  twice  (file)"), "{callers}");
    let callees = carto(&root, &["callees", "src/lib.rs:total"]);
    assert!(callees.contains("native/ffi.c:3  add  (ffi)"), "{callees}");
    // a change to add() reaches total(), twice() and the test that calls twice()
    let impact = carto(&root, &["impact", "add"]);
    assert!(impact.starts_with("3 symbols in"), "{impact}");
}

#[test]
fn reach_from_roots() {
    let root = fixture("mini", "reach");
    carto(&root, &["index"]);
    std::fs::write(
        root.join("roots.txt"),
        "# entry points\nmain  # python and go\nnope\n",
    )
    .unwrap();
    let out = carto(&root, &["reach", "roots.txt", "--list"]);
    assert!(out.starts_with("2 roots reach 4 symbols"), "{out}");
    assert!(out.contains("app/main.py:5  run  (depth 1)"), "{out}");
}

#[test]
fn map_for_agents() {
    let root = fixture("mini", "map");
    carto(&root, &["index"]);
    let full = carto(&root, &["map"]);
    assert!(
        full.contains("\n## src/\nsrc/lib.rs (19 lines, rust)\n  5 fn total\n"),
        "{full}"
    );
    assert!(!full.contains(" t\n"), "tests are left out: {full}");
    let scoped = carto(&root, &["map", "--scope", "app"]);
    assert!(
        scoped.contains("app/main.py") && !scoped.contains("src/lib.rs"),
        "{scoped}"
    );
    let tiny = carto(&root, &["map", "--budget", "0"]);
    assert!(
        tiny.contains("folders only") && !tiny.contains("orphan"),
        "{tiny}"
    );
}

#[test]
fn report_and_self_contained_html() {
    let root = fixture("mini", "report");
    carto(&root, &["index"]);
    let report = carto(&root, &["report"]);
    assert!(
        report.contains("## Blocks") && report.contains("src/lib.rs → native/ffi.c (1 links)"),
        "{report}"
    );
    assert!(!report.contains("bundle.min.js |"), "{report}");
    let out = carto(&root, &["html"]);
    let page = std::fs::read_to_string(out.trim()).unwrap();
    assert!(page.contains("const D={\"blocks\":["));
    // nothing loaded from elsewhere
    assert!(
        !page.contains("src=\"http") && !page.contains("href=\"http") && !page.contains("@import")
    );
}

#[test]
fn dead_leads_and_dupes() {
    let root = fixture("mini", "dead");
    carto(&root, &["index"]);
    let dead = carto(&root, &["dead"]);
    // orphan() is a lead; by_name() is named in a string, start() is exported to callers outside the repo
    assert!(dead.contains("app/main.py:9  orphan"), "{dead}");
    assert!(dead.contains("native/ffi.c:7  unused_c"), "{dead}");
    assert!(!dead.contains("by_name"), "{dead}");
    let dupes = carto(&root, &["dupes"]);
    assert!(dupes.starts_with("1 groups"), "{dupes}");
    assert!(
        dupes.contains("web/app.ts:5  helper") && dupes.contains("web/app.ts:12  helperCopy"),
        "{dupes}"
    );
}

#[test]
fn renamed_and_near_copies() {
    let root = fixture("values", "dupes");
    carto(&root, &["index"]);
    let d = carto(&root, &["dupes"]);
    let renamed = d
        .split("groups identical but for names and values")
        .nth(1)
        .unwrap();
    let renamed = renamed.split("families of near copies").next().unwrap();
    assert!(
        renamed.contains("total_price") && renamed.contains("total_cost"),
        "{d}"
    );
    // different closures: not the same code with names changed
    assert!(!renamed.contains("onStart"), "{d}");
    let near = d.split("families of near copies").nth(1).unwrap();
    assert!(near.contains("total_weight"), "{d}");
}
