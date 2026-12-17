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

#[test]
fn config_scores_and_why() {
    let root = fixture("entries", "why");
    carto(&root, &["index"]);
    let dead = carto(&root, &["dead"]);
    // vendor/ is excluded by carto.conf, stage_* is an entry, decorated, cgo-exported and constructor functions
    // are called from outside, a name written in notes.md is not a lead
    for gone in [
        "vendored_unused",
        "stage_fetch",
        "run_report",
        "goCallback",
        "boot_early",
        "told_about",
    ] {
        assert!(!dead.contains(gone), "{gone}: {dead}");
    }
    assert!(dead.contains("py/app.py:33  forgotten  (100 %"), "{dead}");
    assert!(dead.contains("c/boot.c:4  c_forgotten  (100 %"), "{dead}");
    // a public API scores lower: callers may live outside the repository
    assert!(
        dead.contains("rs/src/lib.rs:1  api_unused  (70 %"),
        "{dead}"
    );
    assert!(dead.contains("go/hooks.go:10  Unused  (70 %"), "{dead}");
    assert!(
        dead.contains("rs/src/lib.rs:5  private_unused  (100 %"),
        "{dead}"
    );
    assert!(!carto(&root, &["dead", "--min", "80"]).contains("api_unused"));
    // what only forgotten() leads to is dead too; a cycle nobody enters is not reported (could be an unseen entry)
    assert!(!dead.contains("cycle_a"), "{dead}");
    assert!(
        dead.contains("lonely_a  (100 %, 2 lines, only called by dead code)"),
        "{dead}"
    );
    assert!(
        dead.contains("lonely_b  (100 %, 2 lines, only called by dead code)"),
        "{dead}"
    );
    assert!(!dead.contains("orphan_helper"), "{dead}");

    let live = carto(&root, &["why", "fetch_rows"]);
    assert!(live.contains("live: reached from run_report"), "{live}");
    assert!(live.contains("py/app.py:9  build_rows"), "{live}");
    let entry = carto(&root, &["why", "orphan_helper"]);
    assert!(
        entry.contains("reached from stage_fetch (an `entry` of carto.conf)"),
        "{entry}"
    );
    let group = carto(&root, &["why", "lonely_a"]);
    assert!(group.contains("unknown: 1 functions lead to it"), "{group}");
    let dead_one = carto(&root, &["why", "forgotten"]);
    assert!(dead_one.contains("dead lead: no link"), "{dead_one}");
    let named = carto(&root, &["why", "told_about"]);
    assert!(named.contains("notes.md:1"), "{named}");

    // a name in a string is a weak link: shown with --loose, never for a one-word name
    let weak = carto(&root, &["callers", "run_by_name", "--loose"]);
    assert!(weak.contains("mod/hook.js:1  boot  (weak) ?"), "{weak}");
    assert!(!carto(&root, &["callers", "run_by_name"]).contains("weak"));
    assert!(
        carto(&root, &["callers", "fetch", "--loose"])
            .trim()
            .is_empty()
    );
    // ...and only boot() calls it, an exported (so maybe live) function: no surer than boot
    assert!(
        dead.contains("run_by_name  (70 %, 2 lines, only called by dead code)"),
        "{dead}"
    );

    let impact = carto(&root, &["impact", "run_by_name", "--loose"]);
    assert!(
        impact.contains("1 of them only through uncertain links"),
        "{impact}"
    );
    assert!(
        impact.contains("mod/hook.js:1  boot  (depth 1) ?"),
        "{impact}"
    );
    // reach without a file starts from carto.conf's entries
    let reach = carto(&root, &["reach", "--list"]);
    assert!(reach.starts_with("1 roots reach 2 symbols"), "{reach}");
}

#[test]
fn bad_config_is_refused() {
    let root = fixture("entries", "badconf");
    std::fs::write(root.join("carto.conf"), "exclude a/\nentri x\n").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(["-C", root.to_str().unwrap(), "index"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("line 2") && err.contains("entri"), "{err}");
}

#[test]
fn map_focus_ranks_an_area_first() {
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("focus");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    // two separate chains of 60 calls: more than a 1 KB map holds
    for (file, stem) in [("a.py", "alpha"), ("b.py", "beta")] {
        let src: String = (0..60)
            .map(|i| {
                format!(
                    "def {stem}_{i}():\n    return {stem}_{}()\n\n",
                    (i + 1) % 60
                )
            })
            .collect();
        std::fs::write(root.join(file), src).unwrap();
    }
    carto(&root, &["index"]);
    let a = carto(&root, &["map", "--budget", "1", "--focus", "a.py"]);
    assert!(a.contains("most central definitions"), "{a}");
    assert!(a.contains("fn alpha_") && !a.contains("fn beta_"), "{a}");
    let b = carto(&root, &["map", "--budget", "1", "--focus", "b.py"]);
    assert!(b.contains("fn beta_") && !b.contains("fn alpha_"), "{b}");
    // one definition: it and what it calls first
    let one = carto(&root, &["map", "--budget", "1", "--focus", "beta_7"]);
    assert!(
        one.contains("fn beta_7\n") && one.contains("fn beta_8\n"),
        "{one}"
    );
    assert!(a.len() <= 1024 && b.len() <= 1024);
}

#[test]
fn outline_json_and_since() {
    let root = fixture("entries", "since");
    carto(&root, &["index"]);
    let o = carto(&root, &["outline", "app.py"]);
    assert!(o.starts_with("py/app.py ("), "{o}");
    assert!(
        o.contains("  9 function build_rows (1 callers)\n      calls fetch_rows"),
        "{o}"
    );
    let j: serde_json::Value =
        serde_json::from_str(&carto(&root, &["outline", "py/app.py", "--json"])).unwrap();
    assert_eq!(j["definitions"][1]["name"], "build_rows");
    assert_eq!(j["definitions"][1]["calls"][0], "fetch_rows");
    let c: serde_json::Value =
        serde_json::from_str(&carto(&root, &["--json", "callers", "fetch_rows"])).unwrap();
    assert_eq!(c[0]["name"], "build_rows");

    // a change since a commit: the definitions it touches, then what depends on them
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            // a throwaway repository: none of the machine's own commit hooks
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "core.hooksPath=.no-hooks",
            ])
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    let app = root.join("py/app.py");
    let src = std::fs::read_to_string(&app)
        .unwrap()
        .replace("return [1, 2]", "return [1, 2, 3]");
    std::fs::write(&app, src).unwrap();
    carto(&root, &["index"]);
    let i = carto(&root, &["impact", "--since", "HEAD"]);
    assert!(i.starts_with("1 definitions changed since HEAD"), "{i}");
    assert!(i.contains("build_rows") && i.contains("run_report"), "{i}");
    let bad = std::process::Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(["-C", root.to_str().unwrap(), "impact", "--since", "nope"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("git diff nope failed"));
}

#[test]
fn c_macros_are_read_as_blank() {
    let root = fixture("macros", "blank");
    let out = carto(&root, &["index"]);
    let report = carto(&root, &["report"]);
    assert!(
        !report.contains("lib.c ("),
        "lib.c read without errors: {report}"
    );
    // definitions keep their lines; calls through them are linked
    let callers = carto(&root, &["callers", "entry"]);
    assert_eq!(callers, "lib.c:9  worker  (file)\n", "{out}");
    assert_eq!(
        carto(&root, &["callers", "worker"]),
        "lib.c:15  after  (file)\n"
    );
    assert_eq!(
        carto(&root, &["callers", "helper"]),
        "lib.c:5  entry  (file)\n"
    );
}

#[test]
fn rust_crates_by_their_dependencies() {
    // two crates named `util`; the app depends on one as `util`, on the other renamed `tools`
    let root = fixture("homonyms", "deps");
    carto(&root, &["index"]);
    assert_eq!(
        carto(&root, &["callers", "a/util/src/lib.rs:helper"]),
        "app/src/main.rs:5  main  (unique)\n"
    );
    assert_eq!(carto(&root, &["callers", "b/util/src/lib.rs:helper"]), "");
    assert_eq!(
        carto(&root, &["callers", "a/util/src/lib.rs:shared"]),
        "app/src/main.rs:5  main  (unique)\n"
    );
    assert_eq!(
        carto(&root, &["callers", "b/util/src/lib.rs:shared"]),
        "app/src/extra.rs:3  run  (unique)\n"
    );
}

#[test]
fn imports_lead_to_their_module() {
    // two definitions of each name; the import says which one
    let root = fixture("imports", "links");
    carto(&root, &["index"]);
    let callers = |t: &str| carto(&root, &["callers", t, "--loose"]);
    assert_eq!(
        callers("py/pkg/alpha.py:compute_total"),
        "py/app.py:6  run  (import)\n"
    );
    assert_eq!(
        callers("py/pkg/beta.py:compute_total"),
        "py/app.py:6  run  (import)\npy/other.py:4  other  (import)\n"
    );
    assert_eq!(callers("dumps"), "", "json.dumps is the standard library's");
    assert_eq!(
        callers("js/a.js:formatDate"),
        "js/main.js:5  main  (import)\n"
    );
    assert_eq!(
        callers("js/b.js:formatDate"),
        "js/main.js:5  main  (import)\njs/main.js:10  second  (import)\n"
    );
    assert_eq!(
        callers("ts/util/index.ts:parseArgs"),
        "ts/cli.ts:3  cli  (import)\n"
    );
    assert_eq!(callers("ts/other.ts:parseArgs"), "");
    assert_eq!(
        callers("go/alpha/alpha.go:Render"),
        "go/main.go:10  main  (import)\n"
    );
    assert_eq!(
        callers("go/beta/beta.go:Render"),
        "go/main.go:10  main  (import)\n"
    );
    assert_eq!(
        callers("Println"),
        "",
        "fmt.Println is the standard library's"
    );
}

#[test]
fn dead_branches_are_listed() {
    let root = fixture("branches", "dead");
    carto(&root, &["index"]);
    let out = carto(&root, &["dead"]);
    let branches = out.split("dead branches").nth(1).unwrap_or("");
    assert_eq!(
        branches.lines().skip(1).collect::<Vec<_>>(),
        [
            "flow.c:4  flow  (if 0, 3 lines)",
            "flow.c:7  flow  (#if 0, 3 lines)",
            "flow.c:18  flow  (after return, 2 lines)",
            "pick.rs:2  pick  (if false, 3 lines)",
            "pick.rs:6  pick  (after return, 2 lines)",
            "stop.py:4  stop  (after raise, 1 line)",
        ],
        "{out}"
    );
    let j: serde_json::Value = serde_json::from_str(&carto(&root, &["dead", "--json"])).unwrap();
    assert_eq!(j["branches"].as_array().unwrap().len(), 6);
}

#[test]
fn functions_kept_in_variables_are_used() {
    let root = fixture("pointers", "held");
    carto(&root, &["index"]);
    for (f, by) in [
        ("on_read", "ptr.c:5  pick"),
        ("on_write", "ptr.c:5  pick"),
        ("double", "ptr.rs:9  table"),
        ("triple", "ptr.rs:9  table"),
        ("onA", "ptr.go:7  Wire"),
        ("onB", "ptr.go:7  Wire"),
        ("onC", "ptr.go:7  Wire"),
        ("handle_get", "ptr.py:13  routes"),
        ("handle_put", "ptr.py:13  routes"),
        ("handle_del", "ptr.py:13  routes"),
        ("onOpen", "ptr.js:4  events"),
        ("onClose", "ptr.js:4  events"),
    ] {
        assert_eq!(
            carto(&root, &["callers", f]),
            format!("{by}  (file)\n"),
            "{f}"
        );
    }
}

#[test]
fn fragments_copied_into_longer_functions() {
    let root = fixture("fragments", "dupes");
    carto(&root, &["index"]);
    let out = carto(&root, &["dupes"]);
    let frags = out.split("fragments found").nth(1).unwrap_or("");
    assert!(
        frags.contains("a.c:")
            && frags.contains("  score  (lines ")
            && frags.contains("b.c:")
            && frags.contains("  report  (lines "),
        "{out}"
    );
    assert!(out.contains("\n1 fragments found"), "{out}");
    // c.c holds the same loop with its names changed
    let renamed = out.split("local names changed").nth(1).unwrap_or("");
    assert!(
        renamed.contains("c.c:")
            && renamed.contains("  tally  (lines ")
            && renamed.contains("  score  (lines "),
        "{out}"
    );
    assert!(
        !out.contains("\n0 fragments found in two functions with"),
        "{out}"
    );
}

#[test]
fn ifdef_halves_are_read_apart() {
    let root = fixture("halves", "read");
    carto(&root, &["index"]);
    let report = carto(&root, &["report"]);
    assert!(
        !report.contains("dev.c ("),
        "dev.c read without errors: {report}"
    );
    let callers = carto(&root, &["callers", "helper"]);
    assert!(callers.contains("open_device  (file)"), "{callers}");
    let callers = carto(&root, &["callers", "open_device"]);
    assert_eq!(callers, "dev.c:17  use_device  (file)\n");
    // Windows' `wmain` is an entry point, never dead
    let dead = carto(&root, &["dead"]);
    assert!(!dead.contains("wmain"), "{dead}");
}

#[test]
fn c_macros_are_expanded() {
    let root = fixture("expand", "macros");
    carto(&root, &["index"]);
    let report = carto(&root, &["report"]);
    assert!(
        !report.contains("ops.c ("),
        "ops.c read without errors: {report}"
    );
    // the calls and definitions the macros hold, at the lines of their use
    assert_eq!(
        carto(&root, &["callers", "check_ready"]),
        "ops.c:11  run  (file)\n"
    );
    assert_eq!(
        carto(&root, &["callers", "helper_add"]),
        "ops.c:8  op_add  (file)\n"
    );
    assert_eq!(
        carto(&root, &["callers", "op_add"]),
        "ops.c:11  run  (file)\n"
    );
    // a call over two lines: the lines after it keep their numbers
    assert_eq!(
        carto(&root, &["callers", "run"]),
        "ops.c:18  last  (file)\n"
    );
    // `CALL` means something else in alt.c: each file its own
    assert_eq!(
        carto(&root, &["callers", "alt_call"]),
        "alt.c:3  alt  (file)\n"
    );
}

#[test]
fn packages_by_name_and_nearest_module() {
    let root = fixture("mono", "links");
    carto(&root, &["index"]);
    let callers = |t: &str| carto(&root, &["callers", t, "--loose"]);
    // a package of the repository by its name, a tsconfig path
    assert_eq!(
        callers("packages/util/src/index.ts:pad"),
        "packages/web/src/page.ts:5  page  (import)\n"
    );
    assert_eq!(callers("packages/web/src/lib/text.ts:pad"), "");
    assert_eq!(
        callers("slug"),
        "packages/web/src/page.ts:5  page  (import)\n"
    );
    // a Python module in two places: the one beside the file
    assert_eq!(
        callers("tools/one/helpers.py:clean"),
        "tools/one/run.py:4  main  (import)\n"
    );
    assert_eq!(callers("tools/two/helpers.py:clean"), "");
    // a module the runtime provides, found by its path; a path from an extended tsconfig
    assert_eq!(
        callers("runtime/ui/kit.tsx:Panel"),
        "mods/fov/src/view.tsx:5  view  (import)\n"
    );
    assert_eq!(
        callers("mods/fov/src/panel.tsx:Panel"),
        "mods/fov/src/view.tsx:5  view  (import)\n"
    );
}

#[test]
fn called_through_interfaces_runtimes_and_traces() {
    let root = fixture("alive", "dead");
    carto(&root, &["index"]);
    let dead = carto(&root, &["dead"]);
    // the dead ones still are
    for name in ["  Unused  (", "  spare  (", "  idle  (", "  never_ran  ("] {
        assert!(dead.contains(name), "{name} in {dead}");
    }
    // an interface's method, a pure virtual's override, what the runtime or the browser calls, what ran
    for name in [
        "Area",
        "draw",
        "constructor",
        "render",
        "step",
        "wholeFile",
        "seen_at_run",
        "warm",
    ] {
        assert!(!dead.contains(&format!("  {name}  (")), "{name} in {dead}");
    }
    let why = carto(&root, &["why", "Area"]);
    assert!(
        why.contains("an interface or a base class declares"),
        "{why}"
    );
    let why = carto(&root, &["why", "seen_at_run"]);
    assert!(why.contains("seen running"), "{why}");
    let why = carto(&root, &["why", "never_ran"]);
    assert!(
        why.contains("no link") && !why.contains("run.lcov"),
        "{why}"
    );
}

#[test]
fn macro_aliases_lists_and_cplusplus_guards() {
    let root = fixture("alias", "aliases");
    carto(&root, &["index"]);
    let report = carto(&root, &["report"]);
    assert!(
        !report.contains("shared.h ("),
        "shared.h read without errors: {report}"
    );
    assert!(
        !report.contains("codec.c ("),
        "codec.c read without errors: {report}"
    );
    // `#define drawIt rc_draw`: the call goes to the function the name stands for
    assert_eq!(
        carto(&root, &["callers", "rc_draw"]),
        "use.c:2  frame  (dir)\n"
    );
    // a list of macro calls building `tag##_init` entries of a table, `;` kept after the `= {...}`
    for f in ["av1_init", "vp9_init", "h264_init"] {
        assert_eq!(
            carto(&root, &["callers", f]),
            "codec.c:0  (top level)  (file)\n",
            "{f}"
        );
    }
}

#[test]
fn frameworks_call_what_they_mark() {
    let root = fixture("frameworks", "frameworks");
    carto(&root, &["index"]);
    let dead = carto(&root, &["dead"]);
    // notes (`@Deprecated`, `[Obsolete]`) say nothing of a caller: still leads
    assert!(
        dead.contains("unusedOld") && dead.contains("UnusedLegacy"),
        "{dead}"
    );
    assert!(
        [
            "unusedPlain",
            "unusedProto",
            "unusedCached",
            "unusedHelper",
            "UnusedExported",
            "unusedOwn"
        ]
        .iter()
        .all(|n| dead.contains(n)),
        "{dead}"
    );
    for alive in [
        "thing",                  // @Bean
        "isHandler",              // @Override: the base class calls it
        "setLocations",           // a setter of a class a framework binds
        "setDepth",               // the same, in a nested class
        "runsInDocker",           // src/dockerTest/: tests
        "GetItems",               // [HttpGet]
        "Java_com_x_Engine_init", // JNIEXPORT
        "registered",             // passed through casts
        "onCancel",               // in an object the function returns
        "onDone",
        "onClickInner",  // a named function used as a value
        "holdReady",     // jquery-1.7.2.js: a library's copy, not read
        "fetchAll",      // @command(...): registered by its decorator
        "onPassword",    // stored on an object that calls it
        "setUp",         // the test runner calls it
        "Chown",         // an exported method of an unexported Go type: through an interface
        "Build",         // a mage target
        "toDOM",         // a method of a class that extends a package's class
        "getScriptKind", // ... or implements a package's interface
    ] {
        assert!(!dead.contains(alive), "{alive} listed dead: {dead}");
    } // JavaScript with Flow types, read with the TypeScript grammar
    assert_eq!(
        carto(&root, &["callers", "helperFlow"]),
        "web/js/typed.js:3  typed  (file)
"
    );
}

#[test]
fn a_map_from_another_version_is_kept_and_named() {
    let root = fixture("alias", "version");
    carto(&root, &["index"]);
    db(&root).execute_batch("pragma user_version = 1").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_carto"))
        .arg("-C")
        .arg(&root)
        .args(["dead"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("another carto version"));
    // still there for a later `carto index` to update
    assert!(root.join(".carto/graph.db").exists());
    carto(&root, &["index"]);
    carto(&root, &["dead"]);
}
