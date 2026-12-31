//! `alsem tests` (agent-tasks design §4, milestone C), through the SHIPPED
//! binary: test scope, per-root status, run-first ranking, the fallback and
//! `selectionComplete`.
//!
//! Fixtures: `tests/fixtures/test-selection-graph` (the workspace's own tests)
//! and `tests/fixtures/test-universe` (a production app with a sibling test
//! app), copied into a temporary folder holding a `.git` marker so
//! auto-discovery searches only the fixture's apps. Expected tests, hops and
//! statuses are hand-stated from the fixture text.
//!
//! Byte goldens: `tests/cli-output-goldens/tests/`. Refresh:
//! `REGEN_TEMP_GOLDENS=1 cargo test --test cli cli_tests_selection::` — then
//! INSPECT the diff.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::regen;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
        }
    }
}

/// The `test-universe` fixture in a temporary repository (a `.git` marker).
fn universe_repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    copy_dir(&repo_root().join("tests/fixtures/test-universe"), t.path());
    std::fs::create_dir(t.path().join(".git")).unwrap();
    // A sibling that depends on the production app and holds no source (the
    // fixture cannot carry it: the fixture oracles build every app folder).
    std::fs::create_dir(t.path().join("TestExtra")).unwrap();
    std::fs::write(
        t.path().join("TestExtra/app.json"),
        r#"{"id": "7d3c1a20-5b8e-4f61-9a2d-0c4e6b1f8a03", "name": "TU Production Tests Extra",
            "publisher": "al-sem tests", "version": "1.0.0.0",
            "dependencies": [{"id": "7d3c1a20-5b8e-4f61-9a2d-0c4e6b1f8a01", "name": "TU Production",
                              "publisher": "al-sem tests", "version": "1.0.0.0"}]}"#,
    )
    .unwrap();
    t
}

/// `alsem tests <ws> <args>`: (stdout, exit).
fn tests(ws: &Path, args: &[&str]) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("tests")
        .arg(ws)
        .args(args)
        .output()
        .expect("spawn alsem");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.trim().is_empty() || out.status.code() != Some(0),
        "stderr: {stderr}"
    );
    (
        String::from_utf8(out.stdout).expect("utf8"),
        out.status.code().unwrap_or(-1),
    )
}

fn json(ws: &Path, args: &[&str]) -> Value {
    let mut a = args.to_vec();
    a.extend(["--format", "json"]);
    let (out, code) = tests(ws, &a);
    assert_eq!(code, 0, "{out}");
    serde_json::from_str(&out).expect("al-sem.tests JSON")
}

/// The golden check: `text` with the temporary root spelled `<root>`.
fn golden(name: &str, text: &str, root: Option<&Path>) {
    let mut text = match root {
        Some(r) => text.replace(&r.to_string_lossy().to_string(), "<root>"),
        None => text.to_string(),
    };
    // A universe key hashes the (temporary) paths: `tests:<key>`.
    let mut from = 0;
    while let Some(i) = text[from..].find("\"tests:").map(|i| from + i + 7) {
        let hex = text[i..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .count();
        if hex == 16 {
            text.replace_range(i..i + 16, "<key>");
        }
        from = i;
    }
    let path = repo_root()
        .join("tests/cli-output-goldens/tests")
        .join(name);
    if regen::regen_mode() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        regen::write_golden(&path, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "golden {}: {e} (REGEN_TEMP_GOLDENS=1 mints it)",
            path.display()
        )
    });
    assert_eq!(text, want, "golden {name} moved");
}

/// C-1: the workspace's own tests. `ApplyDecay` is reached by
/// `NightlyRecalcDecays` on a local path: the test calls
/// `Acc Loyalty Rules::RecalcNightly`, which runs the codeunit `Acc Nightly
/// Recalc` (its object node), whose `OnRun` calls `ApplyDecay`: 4 hops.
///
/// DISCRIMINATION (2026-11-05): ranking by codeunit id only (dropping the
/// tier and hops from `tests.sort_by` in `render`) does not move this
/// one-test answer, so the order is pinned by `ranks_by_tier_then_hops`
/// below; walking forward edges instead of reversed ones finds no test.
#[test]
fn workspace_tests_select_the_local_test_with_its_hops() {
    let ws = repo_root().join("tests/fixtures/test-selection-graph");
    let v = json(&ws, &["--routine", "ApplyDecay"]);
    assert_eq!(v["schema"], "al-sem.tests");
    assert_eq!(v["version"], 3);
    assert_eq!(v["changed"][0]["testStatus"], "tests with a modeled path");
    assert!(v["changed"][0].get("status").is_none(), "{v:#}");
    let first = &v["runFirst"][0];
    assert_eq!(first["procedure"], "NightlyRecalcDecays");
    assert_eq!(first["pathTier"], "local");
    assert_eq!(first["hops"], 4);
    assert_eq!(first["class"], "direct");
    let (human, code) = tests(&ws, &["--routine", "ApplyDecay"]);
    assert_eq!(code, 0);
    golden("selection-graph.applydecay.human.txt", &human, None);
}

/// Output validation r3 T1, through the shipped binary (as
/// `every_v4_document_is_rebuilt_from_v5` for query and digest): every
/// default (schema 3) document read back through `v2_of_v3` equals the
/// `--schema 2` document of the same input — a whole file of changed
/// routines (a non-trivial changed set, routines with and without tests), a
/// sibling test app with two routines, a capped selection, and a routine no
/// test reaches (an empty `runFirst`).
#[test]
fn every_schema_2_document_is_rebuilt_from_schema_3() {
    use al_sem::engine::test_select::render::v2_of_v3;
    let graph = repo_root().join("tests/fixtures/test-selection-graph");
    let t = universe_repo();
    let app = t.path().join("App");
    let cases: Vec<(&Path, Vec<&str>)> = vec![
        (&graph, vec!["--file", "src/Ledger.al"]),
        (&graph, vec!["--file", "src/Loyalty.al", "--max-tests", "1"]),
        (
            &app,
            vec!["--routine", "TU Core::Leaf", "--routine", "TU Core::Calc"],
        ),
        (&app, vec!["--routine", "TU Core::Untested"]),
    ];
    let mut checked_reaches = 0;
    for (ws, args) in cases {
        let v3 = json(ws, &args);
        assert_eq!(v3["version"], 3, "{args:?}");
        checked_reaches += v3["runFirst"].as_array().map_or(0, |r| {
            r.iter().filter(|t| t["reaches"][0].is_object()).count()
        });
        let mut old = args.clone();
        old.extend(["--schema", "2"]);
        let v2 = json(ws, &old);
        assert_eq!(v2["version"], 2, "{args:?}");
        assert_eq!(v2_of_v3(v3), v2, "{args:?}");
    }
    assert!(checked_reaches > 0, "precondition: reach objects rebuilt");
}

/// C-1 order: tier first, then hops, then codeunit id. `Post` is reached at
/// 1 hop and `Calc` at 1 (its own test) and 2 (through `Post`): asking for
/// both ranks the two 1-hop tests before nothing deeper.
#[test]
fn ranks_by_tier_then_hops() {
    let t = universe_repo();
    let v = json(
        &t.path().join("App"),
        &["--routine", "TU Core::Leaf", "--routine", "TU Core::Calc"],
    );
    let hops: Vec<u64> = v["runFirst"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["hops"].as_u64().unwrap())
        .collect();
    let mut sorted = hops.clone();
    sorted.sort_unstable();
    assert_eq!(hops, sorted, "{v:#}");
}

/// C-2 and C-3 through the binary: the sibling test app is discovered (its
/// `TestExtra` sibling skipped `no-source`), the production app is loaded into
/// the test universe as local source, and the changed root's StableRoutineId
/// (resolved in the production universe) is found there: `Post` is reached
/// by `PostUpdatesQty` at 1 hop, and the test's `reaches` names that
/// routine's `changed[]` key.
#[test]
fn a_sibling_test_app_is_discovered_and_reaches_the_production_root() {
    let t = universe_repo();
    let ws = t.path().join("App");
    let v = json(&ws, &["--routine", "TU Core::Post"]);
    let scope = &v["scope"];
    assert_eq!(scope["discovery"], "auto");
    assert_eq!(scope["discoveryComplete"], true);
    assert_eq!(scope["apps"][0]["name"], "TU Production Tests");
    assert_eq!(scope["apps"][0]["testsLoaded"], 2);
    assert_eq!(scope["apps"][0]["productionTier"], "local");
    assert_eq!(scope["apps"][0]["productionApproximate"], true);
    assert_eq!(scope["skipped"][0]["reason"], "no-source");
    assert!(v["changed"][0]["stableId"].is_string(), "{v:#}");
    assert_eq!(v["changed"][0]["testStatus"], "tests with a modeled path");
    assert_eq!(v["runFirst"][0]["procedure"], "PostUpdatesQty");
    assert_eq!(v["runFirst"][0]["hops"], 1);
    // Schema 3: the reach names the changed routine's key.
    assert_eq!(v["changed"][0]["key"], "c:1");
    assert_eq!(v["runFirst"][0]["reaches"][0]["changed"], "c:1");
    assert_eq!(v["selectionComplete"], true, "{v:#}");
    // The test app declares Library Assert (Microsoft), which is not loaded.
    assert!(v["next"].as_str().unwrap().contains("Library Assert"));
    let (human, _) = tests(&ws, &["--routine", "TU Core::Post"]);
    golden("universe.post.human.txt", &human, Some(t.path()));
    let (json_text, _) = tests(&ws, &["--routine", "TU Core::Post", "--format", "json"]);
    golden("universe.post.json", &json_text, Some(t.path()));
}

/// C-4: a production leaf a test reaches only through another production
/// routine (the kind the pruned export drops) is `reached`, never missing.
#[test]
fn a_leaf_reached_through_production_code_is_reached() {
    let t = universe_repo();
    let v = json(&t.path().join("App"), &["--routine", "TU Core::Leaf"]);
    assert_eq!(v["changed"][0]["testStatus"], "tests with a modeled path");
    assert_eq!(v["runFirst"][0]["procedure"], "PostUpdatesQty");
    assert_eq!(v["runFirst"][0]["hops"], 2);
}

/// Output validation F9 (agent-tasks §12.1): a test path that passes two
/// overloads names each by its handle. The copy's `Post` calls `Send(1)`,
/// `Send(N: Integer)` calls `Send()`, and `Send()` calls `Untested`, so
/// `PostUpdatesQty`'s path to `Untested` passes `Send/1` then `Send/0`.
///
/// Discrimination (2026-11-06): `path_name` printing the bare `display`
/// (no handle) fails at "the two overloads print apart"; restored, passes.
#[test]
fn a_test_path_names_overloads_apart() {
    let t = universe_repo();
    let core = t.path().join("App/src/Core.al");
    let text = std::fs::read_to_string(&core).unwrap();
    let post = "        Leaf();\n        Item.Modify();";
    assert_eq!(text.matches(post).count(), 1, "precondition: Post's body");
    let leaf = "    procedure Leaf()\n";
    assert_eq!(text.matches(leaf).count(), 1, "precondition: Leaf");
    let text = text
        .replace(
            post,
            "        Leaf();\n        Send(1);\n        Item.Modify();",
        )
        .replace(
            leaf,
            "    procedure Send(N: Integer)\n    begin\n        Send();\n    end;\n\n    \
             procedure Send()\n    begin\n        Untested();\n    end;\n\n    procedure Leaf()\n",
        );
    std::fs::write(&core, text).unwrap();
    let ws = t.path().join("App");
    let v = json(&ws, &["--routine", "TU Core::Untested"]);
    let path: Vec<&str> = v["runFirst"][0]["path"]
        .as_array()
        .unwrap_or_else(|| panic!("no path: {v:#}"))
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        path.windows(2).any(|w| w
            == [
                "Codeunit \"TU Core\"::Send(Integer)",
                "Codeunit \"TU Core\"::Send()"
            ]),
        "the two overloads print apart: {path:?}"
    );
    let (human, code) = tests(&ws, &["--routine", "TU Core::Untested"]);
    assert_eq!(code, 0, "{human}");
    assert!(
        human.contains("Codeunit \"TU Core\"::Send(Integer) → Codeunit \"TU Core\"::Send()"),
        "{human}"
    );
}

/// C-6: a routine run only by a subscriber to a platform table event no code
/// raises (`TU Log`'s `OnAfterInsertEvent`; nothing writes `TU Log`) has a
/// selection-relevant hidden channel in its cone: no test reaches it, its
/// status is `analysis-incomplete` (never `no-known-path`), the fallback says
/// why, and `selectionComplete` is false. A routine with no caller at all and
/// no hidden channel is `no-known-path` with a complete selection. Since F1
/// (spec `2026-11-06-db-event-subscribers.md`) a table event a record
/// operation raises is an edge: `Audited`, run by the subscriber of
/// `TU Item`'s `OnAfterModifyEvent`, is reached from `PostUpdatesQty` through
/// `Post`'s `Item.Modify()`.
///
/// DISCRIMINATION (2026-11-05): treating a platform table event as covered
/// (`hidden_class` returning `false` for it) makes the unraised routine's
/// status `no-known-path` and `selectionComplete` true: this test fails on
/// both. (2026-11-06) Returning no route from `resolve_table_events` makes
/// `Audited` `analysis-incomplete` again: fails `audited`.
#[test]
fn a_platform_table_event_in_the_cone_keeps_the_selection_incomplete() {
    let t = universe_repo();
    let ws = t.path().join("App");
    let v = json(&ws, &["--routine", "TU Core::Audited"]);
    assert_eq!(
        v["changed"][0]["testStatus"], "tests with a modeled path",
        "audited: {v:#}"
    );
    let (human, _) = tests(&ws, &["--routine", "TU Core::Audited"]);
    golden("universe.audited.human.txt", &human, Some(t.path()));
    let v = json(&ws, &["--routine", "TU Core::Logged"]);
    assert_eq!(v["changed"][0]["testStatus"], "analysis partial");
    assert_eq!(v["selectionComplete"], false);
    let reasons: Vec<&str> = v["requiredFallback"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["reason"].as_str().unwrap())
        .collect();
    assert!(reasons.contains(&"hidden-callers"), "{reasons:?}");
    // §7.4: `hidden` by class, the reason once per class.
    assert!(
        v["hidden"]["platform-table-event"]["reason"].is_string(),
        "{v:#}"
    );
    assert!(
        !v["hidden"]["platform-table-event"]["nodes"][0].is_null(),
        "{v:#}"
    );
    let (human, _) = tests(&ws, &["--routine", "TU Core::Logged"]);
    // Output validation §5.2: "static reachability, not coverage" is the
    // header's assumption, said once; the selection line is in the body.
    assert!(
        human
            .find("assumptions: static reachability, not coverage")
            .unwrap()
            < human.find("; selection incomplete: ").unwrap()
    );
    let v = json(&ws, &["--routine", "TU Core::Untested"]);
    assert_eq!(v["changed"][0]["testStatus"], "no modeled path");
    assert_eq!(v["selectionComplete"], true, "{v:#}");
}

/// C-5: no scope at all (no `[Test]` in the workspace, `testApps: []`): the
/// "none — no test was considered" text, exit 0, and never "none reach it".
///
/// DISCRIMINATION (2026-11-05): dropping the `!any_scope` line in `render`
/// fails the `test scope: none` assertion.
#[test]
fn no_test_scope_says_no_test_was_considered() {
    let t = universe_repo();
    let ws = t.path().join("App");
    std::fs::write(ws.join(".al-sem.json"), r#"{"testApps": []}"#).unwrap();
    let (human, code) = tests(&ws, &["--routine", "TU Core::Post"]);
    assert_eq!(code, 0);
    assert!(human.contains("test scope: none — "), "{human}");
    assert!(human.contains("This does not mean no tests are needed."));
    assert!(!human.contains("none reach"));
    assert!(human.contains("selection incomplete"));
    golden("universe.noscope.human.txt", &human, Some(t.path()));
}

/// C-7: explain's `tests:` line reads the same scope and never analyzes it:
/// "1 test app discovered (…); not analyzed in this call" when a sibling
/// qualifies, the switched-off scope when `testApps: []`, and JSON
/// `testScope.analyzed: false`. (That explain starts no test engine is pinned
/// at the MCP level, `mcp_tests`.)
///
/// DISCRIMINATION (2026-11-05): dropping the `siblings` arm of explain's
/// tests line (reverting to "no test code loaded") fails the first
/// assertion.
///
/// The summary's `tests:` clause agrees with that line (milestone C item 1):
/// "none in the workspace; 1 test app discovered (not analyzed here; alsem
/// tests)", JSON `summary.testApps`; with `testApps: []` it is "none (no
/// test code loaded)" again.
/// DISCRIMINATION (2026-11-05): passing `None` for the summary's scope
/// (`totals.sibling_tests = None` in `Card::build`) fails the summary
/// assertion with "tests: none (no test code loaded)"; restored, passes.
#[test]
fn explain_names_the_discovered_test_apps_without_analyzing_them() {
    let t = universe_repo();
    let ws = t.path().join("App");
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("explain")
            .arg(&ws)
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let human = run(&["--routine", "TU Core::Post"]);
    assert!(
        human.contains(
            "  tests: no [Test] procedure in the workspace app; 1 test app discovered (TU Production Tests); not analyzed in this call — alsem tests --routine 'Codeunit \"TU Core\"::Post' selects them"
        ),
        "{human}"
    );
    // Round-2 G25: the `tests:` line above is the one copy; the summary's
    // `callers and tests:` line is not printed beside it.
    assert!(!human.contains("callers and tests:"), "{human}");
    let v: Value =
        serde_json::from_str(&run(&["--routine", "TU Core::Post", "--format", "json"])).unwrap();
    assert_eq!(v["cards"][0]["testScope"]["analyzed"], false);
    assert_eq!(v["cards"][0]["testScope"]["apps"][0], "TU Production Tests");
    assert_eq!(
        v["cards"][0]["summary"]["testApps"],
        json!({"discovered": 1, "discoveryComplete": true})
    );
    std::fs::write(ws.join(".al-sem.json"), r#"{"testApps": []}"#).unwrap();
    let human = run(&["--routine", "TU Core::Post"]);
    assert!(
        human.contains("sibling test apps turned off (testApps: [] in .al-sem.json)"),
        "{human}"
    );
    assert!(!human.contains("callers and tests:"), "{human}");
}

/// R0-3: explain's `callers:` count (the model's call adjacency) equals the
/// reverse cone's direct callers (`select::direct_callers` over the sited
/// graph) for every workspace routine of the fixture. explain keeps reading
/// the model: building the sited graph for every explain would cost each
/// edit 0.93-1.19 s and 45 MiB on CDO (M0's measured lazy-graph decision);
/// this test is what keeps the two readers from drifting apart. The second
/// fixture, `caller-relations`, adds a page extension: a run of the base page
/// runs the extension's `OnOpenPage` (the resolver's `run_triggers`), and
/// its action is a page action (F16j), not a routine caller.
#[test]
fn explain_callers_equal_the_cones_direct_callers() {
    explain_callers_equal_direct_callers_in("tests/fixtures/test-selection-graph", 20);
    explain_callers_equal_direct_callers_in("tests/fixtures/caller-relations/ws", 18);
}

fn explain_callers_equal_direct_callers_in(fixture: &str, min_checked: usize) {
    use al_sem::engine::test_select::select::direct_callers;
    let ws = repo_root().join(fixture);
    let inputs = al_sem::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
    let p = al_sem::program::resolved::ResolvedProgram::build(
        &inputs,
        al_sem::program::resolved::ProgramScope::CrossApp,
    )
    .unwrap();
    let g = al_sem::program::impact_graph::sited_from_program(&p, &|| false).unwrap();
    let mut checked = 0;
    let mut differ = Vec::new();
    for n in 0..g.node_count() as u32 {
        let (Some(id), Some(_)) = (g.stable_id(n), g.local_name(n)) else {
            continue;
        };
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["explain"])
            .arg(&ws)
            .args(["--routine", &id, "--format", "json"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let model = v["cards"][0]["summary"]["callers"].as_u64().unwrap_or(0) as usize;
        let callers = direct_callers(&g, n);
        let cone = callers.len();
        if model != cone {
            let names: Vec<String> = callers.iter().map(|c| g.display(*c)).collect();
            differ.push(format!(
                "{}: explain {model}, cone {cone} ({})",
                g.display(n),
                names.join(", ")
            ));
        }
        checked += 1;
    }
    assert!(checked >= min_checked, "{fixture}: {checked}");
    assert!(differ.is_empty(), "{fixture}:\n{}", differ.join("\n"));
}

/// ENG-1205: three pages that run an object by a number that isn't known: a report for "S Row", a page for
/// "H Row", an XMLport for "B Row", where the only one with code modifies the row. A test calls the page of
/// "S Row"; the subscriber of an event that nothing raises calls the page of "H Row"; both call the one of
/// "B Row". A test modifies "C Row" itself. The folder of the app.
fn undecided_ways(t: &tempfile::TempDir) -> std::path::PathBuf {
    std::fs::create_dir(t.path().join(".git")).unwrap();
    let ws = t.path().join("App");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id": "0a5e0000-0000-0000-0000-000000001205", "name": "Ways", "publisher": "p", "version": "1.0.0.0",
            "runtime": "13.0", "idRanges": [{"from": 50100, "to": 50199}]}"#,
    )
    .unwrap();
    let code = r#"
table 50101 "S Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify() begin V := V + 1; end;
}
page 50101 "S Page"
{
    procedure SaveIt() var N: Integer; begin Report.Run(N); end;
}
report 50101 "S Report"
{
    trigger OnPreReport() var S: Record "S Row"; begin S.Modify(true); end;
}
table 50102 "C Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify() begin V := V + 1; end;
}
codeunit 50103 "S Tests"
{
    Subtype = Test;
    [Test] procedure SavesByPage() var P: Page "S Page"; begin P.SaveIt(); end;
    [Test] procedure ModifiesItself() var C: Record "C Row"; begin C.Modify(true); end;
    [Test] procedure SavesBoth() var P: Page "B Page"; begin P.SaveIt(); end;
}
table 50104 "H Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify() begin OnHidden(); end;
    [IntegrationEvent(false, false)] local procedure OnHidden() begin end;
}
page 50104 "H Page"
{
    procedure SaveIt() var N: Integer; begin Page.Run(N); end;
}
page 50108 "H Run"
{
    trigger OnOpenPage() var H: Record "H Row"; begin H.Modify(true); end;
}
table 50105 "B Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify() begin V := V + 1; end;
}
page 50105 "B Page"
{
    procedure SaveIt() var N: Integer; begin XmlPort.Run(N); end;
}
xmlport 50105 "B Port"
{
    trigger OnPreXmlPort() var B: Record "B Row"; begin B.Modify(true); end;
}
codeunit 50106 "Quiet"
{
    [IntegrationEvent(false, false)] procedure OnQuiet() begin end;
}
codeunit 50107 "Listens"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Quiet", 'OnQuiet', '', false, false)]
    local procedure Hears() var H: Page "H Page"; B: Page "B Page"; begin H.SaveIt(); B.SaveIt(); end;
}
"#;
    std::fs::write(ws.join("src/All.al"), code).unwrap();
    ws
}

/// ENG-1205: a test that may reach the change only over a call that al-sem can't decide isn't picked,
/// so the selection isn't called complete, and the answer names the test. With `--tier all` it is picked.
#[test]
fn a_test_left_out_behind_an_undecided_call_makes_the_selection_maybe_incomplete() {
    let t = tempfile::tempdir().unwrap();
    let ws = undecided_ways(&t);
    let mut wrong = Vec::new();
    for (routine, tier, maybe, picked) in [
        ("S Row::OnModify", "local", true, ""),
        ("S Row::OnModify", "dependency", true, ""),
        ("S Row::OnModify", "all", false, "SavesByPage"),
        ("C Row::OnModify", "local", false, "ModifiesItself"),
    ] {
        let ask = ["--routine", routine, "--tier", tier];
        let (human, code) = tests(&ws, &ask);
        let v = json(&ws, &ask);
        let named = human.contains(
            "; selection may be incomplete: 1 test may reach the change over a call that is not decided \
             (first: Codeunit \"S Tests\"::SavesByPage); --tier all adds them",
        );
        let reason = &v["requiredFallback"][0]["reason"];
        if code != 0
            || named != maybe
            || human.contains("selection complete") == maybe
            || human.contains("whole suite")
            || v["selectionComplete"] == maybe
            || (reason == "tests-left-out") != maybe
            || run_first(&v) != picked
        {
            wrong.push(format!(
                "{routine}, {tier} (exit {code}):\n{human}{}",
                v["requiredFallback"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The procedures of `runFirst`, with a comma between them.
fn run_first(v: &Value) -> String {
    let rows = v["runFirst"].as_array().unwrap().iter();
    rows.map(|t| t["procedure"].as_str().unwrap())
        .collect::<Vec<_>>()
        .join(",")
}

/// The reasons of `requiredFallback`.
fn reasons(v: &Value) -> Vec<&str> {
    let rows = v["requiredFallback"].as_array().unwrap().iter();
    rows.map(|f| f["reason"].as_str().unwrap()).collect()
}

/// ENG-1205: behind an undecided call stands a subscriber of an event that nothing raises. A test may raise
/// it, and no tier lists that test: the selection is incomplete, though it is the only way to the change.
#[test]
fn a_hidden_caller_behind_an_undecided_call_makes_the_selection_incomplete() {
    let t = tempfile::tempdir().unwrap();
    let ws = undecided_ways(&t);
    let mut wrong = Vec::new();
    for tier in ["local", "dependency", "all"] {
        let ask = ["--routine", "H Row::OnModify", "--tier", tier];
        let (human, _) = tests(&ws, &ask);
        let v = json(&ws, &ask);
        if v["selectionComplete"] != false
            || reasons(&v) != ["root-analysis-incomplete", "hidden-callers"]
            || !human.contains("whole suite")
        {
            wrong.push(format!("{tier}:\n{human}{}", v["requiredFallback"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// ENG-1205: such a subscriber beside a known test. `--tier all` adds the known one only, so no tier calls
/// the selection complete, nor says that `--tier all` is enough.
#[test]
fn tier_all_is_not_complete_with_a_hidden_caller_behind_an_undecided_call() {
    let t = tempfile::tempdir().unwrap();
    let ws = undecided_ways(&t);
    let mut wrong = Vec::new();
    for (tier, why, picked) in [
        ("local", vec!["hidden-callers", "tests-left-out"], ""),
        ("all", vec!["hidden-callers"], "SavesBoth"),
    ] {
        let ask = ["--routine", "B Row::OnModify", "--tier", tier];
        let (human, _) = tests(&ws, &ask);
        let v = json(&ws, &ask);
        if reasons(&v) != why
            || v["selectionComplete"] != false
            || run_first(&v) != picked
            || !human.contains("whole suite")
            || human.contains("may be incomplete")
        {
            wrong.push(format!("{tier}:\n{human}{}", v["requiredFallback"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// ENG-1205: `--events` has the same rule: an event raised only behind such a subscriber is not flagged as
/// one that no test reaches.
#[test]
fn an_event_raised_behind_a_hidden_caller_and_an_undecided_call_is_not_flagged() {
    let t = tempfile::tempdir().unwrap();
    let ws = undecided_ways(&t);
    let (human, _) = tests(&ws, &["--events", "--event", "OnHidden"]);
    assert!(
        human.contains("analysis incomplete, not flagged") && human.contains("OnQuiet"),
        "{human}"
    );
}

/// `--test-app` names the app (no discovery); a routine no selector finds
/// exits 2 and selects nothing.
#[test]
fn named_test_apps_and_unresolved_routines() {
    let t = universe_repo();
    let ws = t.path().join("App");
    let test = t.path().join("Test");
    let v = json(
        &ws,
        &[
            "--routine",
            "TU Core::Calc",
            "--test-app",
            test.to_str().unwrap(),
        ],
    );
    assert_eq!(v["scope"]["discovery"], "call");
    assert_eq!(v["runFirst"][0]["procedure"], "CalcAddsOne");
    let (human, code) = tests(&ws, &["--routine", "TU Core::Nope"]);
    assert_eq!(code, 2, "{human}");
    assert!(human.contains("changed: no routine resolved"));
}

/// C-9 (CDO ratchet, `scripts/cdo-gate`): `alsem tests Cloud --routine
/// "CDO Telemetry::UpdateLastUpload"` lists exactly the
/// local tests, one hop away (the pruned export has no such routine;
/// the sited graph does). The sibling test app is auto-discovered beside the
/// pinned baseline (`DO-cdo-baseline/Test`). Also RunReportID's local
/// tests and their codeunits, and IssueReminder's lack of any, with a nearest test
/// through dependency code; `selectionComplete` false with its one reason,
/// `unresolved-test-calls`. `hidden-callers` was a reason too until the
/// integration of F1 with the `declaredRunnable` narrowing: F1 alone left two
/// unraised platform publishers in these cones (`Table 1900` "Cancelled
/// Document" `OnAfterModifyEvent`/`OnAfterRenameEvent`, whose Base App
/// subscribers no loaded record operation raises), and with the narrowing
/// their subscribers no longer reach RunReportID or IssueReminder (measured
/// on a master + reach + F1 probe build: no hidden node, the same as the
/// full integration). The C-6 fixture test still pins the `hidden-callers`
/// reason. And (milestone C item 4, C-12 on CDO) RunReportID's human answer prints
/// the dependency-tier sameness line exactly: its through-dependency
/// tests reach it via dependency nodes that may execute most of the program.
/// History (all 2026-11-06, measured on the release-fast build of each, as
/// ratios to the count before): the declaredRunnable narrowing alone gave x0.94
/// (the rest reached it only over a `declaredRunnable` edge from a routine that declares a page
/// variable and never runs it, e.g. `Codeunit 6489::ServiceLineCheck ->
/// Page 6489`; round-1 c12); F1 alone gave x1.98 (the record operations of the
/// posting tests' dependency code raise the table events whose subscribers
/// reach it); both together give x1.25 (`integrate/outval-r1-fixes`), because
/// the narrowing removes only `declaredRunnable` edges (and the test walk
/// skips `clientEvent` ones), so 37 % of F1's (the ones above and most of
/// those F1 added) reached it only over such an edge. One fewer since the
/// round-2 table-event guard fix (2026-11-07): that test reached it only
/// through a table event raised on a temporary record (or with RunTrigger
/// false) whose subscriber exits on it first thing.
/// DISCRIMINATION (2026-11-05, cdo profile): `render`'s `same` never true
/// fails it ("through dependency code: <n> tests (--tier dependency lists
/// them)", the CLI spelling; since TLS-75 the answer comes over MCP and spells
/// the hint `tier: "dependency"`); restored, passes.
/// Run by `output_cdo::cdo_test_selection_ratchets` (the module `cdo-gate`
/// runs).
pub(crate) fn cdo_selection_ratchets() {
    let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
        return;
    };
    // TLS-75: asked of the CDO server `output_cdo`'s tests share (one model, not a
    // one-shot build per call); its answers are the CLI's stdout with the MCP
    // surface's follow-up wording.
    let mut id = 9100;
    let mut ask = |args: Value| -> String {
        id += 1;
        let r = crate::output_cdo::with_cdo_server(&ws, |s| s.call(id, "alsem_tests", args));
        let (stdout, stderr, exit) = crate::mcp_server::cli_bytes(&crate::mcp_server::envelope(&r));
        assert_eq!(exit, 0, "{}", String::from_utf8_lossy(&stderr));
        // The one-shot call's guard: the envelope's stderr is what the command
        // writes through its job output; what the engine prints itself
        // (`eprintln!`, the logger) is `engineStderr`, which
        // `with_cdo_server` refuses (TLS-78).
        let stderr = String::from_utf8_lossy(&stderr);
        assert!(stderr.trim().is_empty(), "stderr: {stderr}");
        String::from_utf8(stdout).expect("utf8")
    };
    let json = |text: String| -> Value { serde_json::from_str(&text).expect("al-sem.tests JSON") };
    // Every question first, then the release, so a failed check below still lets
    // the last user close the server and check its exit.
    let human = ask(json!({"routines": ["CDO E-Mail Handler::RunReportID"]}));
    let telemetry = json(ask(
        json!({"routines": ["CDO Telemetry::UpdateLastUpload"], "format": "json"}),
    ));
    let both = json(ask(json!({
        "routines": ["CDO E-Mail Handler::RunReportID", "CDO Issue Document::IssueReminder"],
        "format": "json"
    })));
    crate::output_cdo::release_cdo_server("cdo_test_selection_ratchets");
    let tier_hint = al_sem::engine::follow_up::Input::TierDependency
        .on(al_sem::engine::follow_up::Surface::Mcp);
    let via_dependency: usize = human
        .lines()
        .filter(|l| {
            l.contains(" — a broad set: each one's path enters dependency code that may run more than half of the program")
                && l.ends_with(&format!("; {tier_hint} lists them"))
        })
        .find_map(|l| l.strip_prefix("[via-dependency] ")?.split_once(" tests in ")?.0.parse().ok())
        .expect("a broad via-dependency set");
    let v = telemetry;
    let names: Vec<&str> = v["runFirst"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["procedure"].as_str().unwrap())
        .collect();
    // The routine's own tests, which are named after it, all of one codeunit.
    for t in v["runFirst"].as_array().unwrap() {
        assert_eq!(t["codeunit"], v["runFirst"][0]["codeunit"]);
        assert_eq!(t["pathTier"], "local");
        assert_eq!(t["hops"], 1);
    }
    assert!(!names.is_empty(), "no test picked");
    // Not the list: its length is a pinned count.
    for n in &names {
        assert!(n.starts_with("UpdateLastUpload_"), "a test of another name");
    }
    let v = both;
    let local: Vec<&Value> = v["runFirst"].as_array().unwrap().iter().collect();
    let codeunits: std::collections::BTreeSet<&str> = local
        .iter()
        .map(|t| t["codeunit"].as_str().unwrap())
        .collect();
    crate::cdo_goldens::check_counts(
        &ws,
        &[
            ("tests RunReportID: via dependency", via_dependency),
            ("tests UpdateLastUpload: run first", names.len()),
            ("tests two routines: run first", local.len()),
            ("tests two routines: codeunits", codeunits.len()),
        ],
    );
    let ir = v["changed"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["display"] == "Codeunit \"CDO Issue Document\"::IssueReminder")
        .expect("IssueReminder resolved");
    // ENG-647: the CDO test app's closure is incomplete (Continia Core Internal Activation App,
    // Tests-TestLibraries, Test Runner, Library Assert, Permissions Mock, Any and System
    // Application Test Library are not loaded), so a parens-less record-operation read in test
    // code on another app's table may be a field a missing app adds: one unresolved call. One such
    // call reaches the universal hub, which brings IssueReminder's nearest test to `via-hub` (was
    // `via-dependency`) and adds the `universal-hub` fallback. The selection itself is unchanged:
    // incomplete, the whole suite. Narrowing the condition: ENG-661.
    // ENG-312: a routine marked by an object's expressions (a page field's source calling it)
    // gets the `expressionCaller` hidden caller, a caller no test path shows, so the
    // `hidden-callers` fallback joins the list. The selection stays the whole suite.
    // ENG-1205: the default tier leaves out the tests that may reach the change through dependency code
    // or over an open call only. Now the answer says so: `tests-left-out` joins the list.
    assert_eq!(ir["nearest"]["tier"], "via-hub", "{ir}");
    assert_eq!(v["selectionComplete"], false);
    let reasons: Vec<&str> = v["requiredFallback"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        [
            "universal-hub",
            "hidden-callers",
            "unresolved-test-calls",
            "tests-left-out"
        ],
        "{reasons:?}"
    );
}

/// C-8 (agent-tasks §4.8): `alsem graph` on a test app naming the production
/// app as a source dependency keeps every production routine through pruning
/// by default (`Untested`, which nothing calls, included) and names the
/// folder in `meta.apps[].sourceRoot`; `--keep-local-sources=false` prunes as
/// before. (With no local-source app loaded the export is byte-identical:
/// `cli_graph_export`'s golden.)
///
/// DISCRIMINATION (2026-11-05): defaulting `keep_local` to false drops
/// `Untested` from the default export: fails.
#[test]
fn graph_keeps_local_source_routines() {
    let t = universe_repo();
    let test = t.path().join("Test");
    std::fs::write(
        test.join("al-sem.dependencies.json"),
        r#"{ "sources": ["../App"] }"#,
    )
    .unwrap();
    let graph = |args: &[&str]| -> Vec<Value> {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("graph")
            .arg(&test)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };
    let has_untested = |rows: &[Value]| {
        rows.iter()
            .any(|r| r["t"] == "node" && r["v"]["memberName"].as_str() == Some("Untested"))
    };
    let rows = graph(&[]);
    let app = rows[0]["v"]["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "TU Production")
        .unwrap()
        .clone();
    assert_eq!(app["source"], "localApproximate");
    assert!(
        app["sourceRoot"].as_str().unwrap().ends_with("App"),
        "{app}"
    );
    assert!(has_untested(&rows), "kept by default");
    assert!(!has_untested(&graph(&["--keep-local-sources=false"])));
}
