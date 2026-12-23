//! The answer from hand-stated parts (agent-tasks C-10, C-11, C-12): each
//! precondition is constructed literally, never asked of the engine.

use serde_json::{Value, json};

use super::*;
use crate::engine::test_select::render::{RenderOpts, TierPick};

const OPTS: RenderOpts = RenderOpts {
    tier: TierPick::Local,
    max_tests: None,
    json: true,
    surface: crate::engine::follow_up::Surface::Cli,
    single_app: false,
    schema: 2,
};

fn roots(stamp: &str) -> Value {
    json!({
        "schema": "al-sem.tests-roots", "version": 1, "workspace": "/ws/App", "appId": "p",
        "productionSourceStamp": stamp, "workspaceTests": 0,
        "roots": [{"stableId": "p:Codeunit:1#aa", "display": "Codeunit A::R"}],
        "diagnostics": [],
        "scope": {"origin": "auto", "complete": true, "incomplete": [], "searched": 1,
                  "apps": [{"name": "T", "root": "/ws/Test", "appId": "t", "found": "auto",
                            "files": 1}],
                  "skipped": [], "summary": "1 test app discovered (T)"},
    })
}

fn select(stamp: &str, root: Value, tests: Vec<Value>) -> Value {
    json!({
        "schema": "al-sem.tests-select", "version": 1, "universe": "tests:x", "testAppId": "t",
        "productionSourceStamp": stamp, "productionTier": "localApproximate", "testsLoaded": 2,
        "roots": [root], "tests": tests, "universalHub": false, "hidden": [],
        "unresolvedTestCalls": 0, "missingDependencies": [], "limits": [],
    })
}

fn reached() -> Value {
    json!({"stableId": "p:Codeunit:1#aa", "status": "reached"})
}

fn test(tier: &str) -> Value {
    json!({"stableId": "t:Codeunit:9#bb", "display": "Codeunit T::X", "codeunitId": 9,
           "codeunit": "T", "procedure": "X", "file": "x.al", "tier": tier, "class": "direct",
           "hops": 2, "reaches": "p:Codeunit:1#aa", "path": ["Codeunit T::X", "Codeunit A::R"]})
}

fn run_with(answers: Vec<Value>) -> (Value, usize) {
    let req = TestsRequest {
        workspace: "/ws/App".into(),
        routines: vec!["R".into()],
        ..TestsRequest::default()
    };
    let mut answers = answers.into_iter();
    let mut calls = 0;
    let mut run = |_: Target<'_>, _: Vec<String>| -> Result<Value, String> {
        calls += 1;
        Ok(answers.next().expect("one answer per part"))
    };
    let r = orchestrate(&req, OPTS, &mut run).unwrap();
    (serde_json::from_str(&r.text).unwrap(), calls)
}

/// C-10: a test universe built from other production bytes is asked once
/// more with the production part; when the stamps still differ, that test
/// app is not analyzed, with the stamp reason; when they then agree, the
/// answer uses the second pair. Never an answer with mismatched stamps.
///
/// DISCRIMINATION (2026-11-05): skipping the stamp comparison (the `Ok(v) if
/// v[...] != ...` arm never taken) answers the first pair: `calls` is 2 and
/// the refusal is missing; both assertions fail.
#[test]
fn mismatched_production_stamps_are_retried_once_then_refused() {
    let (v, calls) = run_with(vec![
        roots("A"),
        select("B", reached(), vec![test("local")]),
        roots("A"),
        select("B", reached(), vec![test("local")]),
    ]);
    assert_eq!(calls, 4);
    assert_eq!(v["selectionComplete"], false);
    let f = &v["requiredFallback"][0];
    assert_eq!(f["reason"], "test-app-not-analyzed");
    assert!(
        f["detail"]
            .as_str()
            .unwrap()
            .contains("different production bytes")
    );
    assert!(v["runFirst"].as_array().unwrap().is_empty(), "{v:#}");
    let (v, calls) = run_with(vec![
        roots("A"),
        select("B", reached(), vec![test("local")]),
        roots("C"),
        select("C", reached(), vec![test("local")]),
    ]);
    assert_eq!(calls, 4);
    assert_eq!(v["selectionComplete"], true, "{v:#}");
    assert_eq!(v["productionSourceStamp"], "C");
}

/// ENG-1068: the header's `limits` name the apps the production program or a test universe lacks,
/// each once, beside a stopped walk.
#[test]
fn the_header_names_missing_apps() {
    let row = |id: &str, name: &str| json!({"appId": id, "name": name, "source": "missing"});
    let mut production = roots("A");
    production["appsNotLoaded"] = json!([row("s", "System")]);
    let mut part = select("A", reached(), vec![test("local")]);
    part["appsNotLoaded"] = json!([row("m", "Library \"Assert\""), row("s", "System")]);
    part["limits"] = json!(["stateBudget"]);
    let (v, _) = run_with(vec![production, part]);
    assert_eq!(
        v["result"]["scope"]["limits"],
        json!([
            r#"2 apps not loaded: "System" (not found), "Library \"Assert\"" (not found)"#,
            "a walk stopped at its state budget"
        ]),
        "{v:#}"
    );
}

/// C-11: a root the test universe does not load is `not-loaded` (never
/// `no-known-path`) and sets the fallback.
///
/// DISCRIMINATION (2026-11-05): dropping `not-loaded` from the fallback
/// statuses in `render` leaves `selectionComplete` true: fails.
#[test]
fn a_root_not_loaded_requires_the_fallback() {
    let (v, _) = run_with(vec![
        roots("A"),
        select(
            "A",
            json!({"stableId": "p:Codeunit:1#aa", "status": "not-loaded"}),
            vec![],
        ),
    ]);
    assert_eq!(v["changed"][0]["testStatus"], "not loaded");
    assert_eq!(v["selectionComplete"], false);
    assert_eq!(v["requiredFallback"][0]["reason"], "root-not-loaded");
}

/// C-12: through-dependency tests reached only via dependency nodes whose
/// cones cover most of the graph get the sameness line.
///
/// DISCRIMINATION (2026-11-05): ignoring `sameness` (the `same` flag forced
/// false) prints "(--tier dependency lists them)" instead: fails.
#[test]
fn through_dependency_sameness_is_said() {
    let mut root = reached();
    root["throughDependency"] =
        json!({"tests": 1, "sameness": true, "via": [], "viaMeasured": true});
    let parts = vec![
        roots("A"),
        select("A", root, vec![test("local"), test("throughDependency")]),
    ];
    let req = TestsRequest {
        workspace: "/ws/App".into(),
        routines: vec!["R".into()],
        ..TestsRequest::default()
    };
    let mut parts = parts.into_iter();
    let mut run =
        |_: Target<'_>, _: Vec<String>| -> Result<Value, String> { Ok(parts.next().unwrap()) };
    let human = orchestrate(
        &req,
        RenderOpts {
            json: false,
            ..OPTS
        },
        &mut run,
    )
    .unwrap()
    .text;
    // Round-3 c07: the line says what the rule measured, never that the
    // tests are "not specific to this change".
    assert!(
        human.contains(
            "[via-dependency] 1 test in 1 codeunit of the suite's 2, not listed at this tier — \
             a broad set: each one's path enters dependency code that may run more than half \
             of the program; nearest: Codeunit T::X [code] (2 hops); --tier dependency lists \
             them"
        ),
        "{human}"
    );
    assert!(!human.contains("not specific"), "{human}");
}

/// A roots part with `id` as its one root, two test apps T1 and T2, on `stamp`.
fn roots2(stamp: &str, id: &str) -> Value {
    let mut r = roots(stamp);
    r["roots"] = json!([{"stableId": id, "display": "Codeunit A::R"}]);
    r["scope"]["apps"] = json!([
        {"name": "T1", "root": "/ws/T1", "appId": "t1", "found": "auto", "files": 1},
        {"name": "T2", "root": "/ws/T2", "appId": "t2", "found": "auto", "files": 1},
    ]);
    r
}

/// Run `select_parts` over `first`'s universes with scripted answers, keeping each call's
/// argv. Returns (parts, final roots, argvs).
fn select_with(first: Value, answers: Vec<Value>) -> (Vec<Part>, Value, Vec<Vec<String>>) {
    let mut roots = first;
    let mut answers = answers.into_iter();
    let mut argvs: Vec<Vec<String>> = Vec::new();
    let mut run = |_: Target<'_>, argv: Vec<String>| -> Result<Value, String> {
        argvs.push(argv);
        Ok(answers.next().expect("one answer per part"))
    };
    let parts = select_parts(&mut roots, "/ws/App", &mut run, &["tests".into()]).unwrap();
    (parts, roots, argvs)
}

/// ENG-271: after a retry the select part is asked about the FRESH roots' ids, never the
/// first part's.
///
/// DISCRIMINATION (ENG-271 notes): asking the retry with the ids computed once before the
/// loop (the old code) puts `aa` in the second select's argv: fails.
#[test]
fn a_retry_asks_about_the_fresh_roots() {
    let first = roots2("A", "p:Codeunit:1#aa");
    let (parts, roots, argvs) = select_with(
        first,
        vec![
            select("B", reached(), vec![]), // T1 on other bytes
            roots2("C", "p:Codeunit:1#cc"), // the retry's roots: a new root
            select("C", reached(), vec![]), // T1 again
            select("C", reached(), vec![]), // T2
        ],
    );
    assert_eq!(roots["productionSourceStamp"], "C");
    let t1_again = argvs[2].join(" ");
    assert!(t1_again.contains("p:Codeunit:1#cc"), "{t1_again}");
    assert!(!t1_again.contains("p:Codeunit:1#aa"), "{t1_again}");
    // The next universe's FIRST ask uses the fresh ids too (r1 P2-1: the call site at the
    // loop's top).
    let t2_first = argvs[3].join(" ");
    assert!(t2_first.contains("/ws/T2"), "{t2_first}");
    assert!(t2_first.contains("p:Codeunit:1#cc"), "{t2_first}");
    assert!(!t2_first.contains("p:Codeunit:1#aa"), "{t2_first}");
    assert_eq!(
        argvs.len(),
        4,
        "no part asked again: all on the final stamp and ids"
    );
    assert!(parts.iter().all(|p| p.result.is_ok()));
}

/// ENG-271 (r2 P2-A): a part answered on the FINAL stamp but about other ids (the roots were
/// asked again and named other routines under the same stamp) is asked once more.
///
/// DISCRIMINATION (ENG-271 notes): comparing only the stamp in the reconcile keeps T1's
/// answer about `aa`: 6 calls, not 7: fails.
#[test]
fn a_part_about_other_ids_is_re_asked_under_one_stamp() {
    let (parts, _, argvs) = select_with(
        roots2("A", "p:Codeunit:1#aa"),
        vec![
            select("B", reached(), vec![]), // T1 on other bytes
            roots2("C", "p:Codeunit:1#aa"), // T1's retry: stamp C, root aa
            select("C", reached(), vec![]), // T1 on C about aa
            select("D", reached(), vec![]), // T2 on other bytes
            roots2("C", "p:Codeunit:1#cc"), // T2's retry: stamp C again, root cc
            select("C", reached(), vec![]), // T2 on C about cc
            select("C", reached(), vec![]), // the reconcile: T1 about cc
        ],
    );
    assert_eq!(argvs.len(), 7, "{argvs:?}");
    let t1 = argvs[6].join(" ");
    assert!(
        t1.contains("/ws/T1") && t1.contains("p:Codeunit:1#cc"),
        "{t1}"
    );
    assert!(parts.iter().all(|p| p.result.is_ok()));
}

/// ENG-271 (r1 P2-2): the parts follow the FINAL roots' scope. A test app the retry's roots
/// newly name is asked with the final ids; one they no longer name is dropped.
///
/// DISCRIMINATION (ENG-271 notes): reconciling over the first roots' universes leaves T3
/// unasked and T1 kept: `parts` names T1 and T2, not T2 and T3: fails.
#[test]
fn the_parts_follow_the_final_scope() {
    let mut fresh = roots2("C", "p:Codeunit:1#cc");
    fresh["scope"]["apps"] = json!([
        {"name": "T2", "root": "/ws/T2", "appId": "t2", "found": "auto", "files": 1},
        {"name": "T3", "root": "/ws/T3", "appId": "t3", "found": "auto", "files": 1},
    ]);
    let (parts, _, argvs) = select_with(
        roots2("A", "p:Codeunit:1#aa"),
        vec![
            select("A", reached(), vec![]), // T1 on the first roots
            select("B", reached(), vec![]), // T2 on other bytes
            fresh,                          // T2's retry: new roots, T1 gone, T3 new
            select("C", reached(), vec![]), // T2 again
            select("C", reached(), vec![]), // T3, asked in the reconcile
        ],
    );
    let names: Vec<&str> = parts
        .iter()
        .map(|p| p.app["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["T2", "T3"]);
    let t3 = argvs[4].join(" ");
    assert!(
        t3.contains("/ws/T3") && t3.contains("p:Codeunit:1#cc"),
        "{t3}"
    );
    assert!(parts.iter().all(|p| p.result.is_ok()));
}

/// ENG-271: a part answered before a LATER universe's retry replaced the roots is asked
/// once more with the final ids; if its stamp still differs it is not analyzed. Never a
/// part kept on a stamp the final roots do not have.
///
/// DISCRIMINATION (ENG-271 notes): dropping the final pass keeps T1 on stamp A beside roots
/// C: `calls` is 5, and T1's result is Ok on A: fails both halves.
#[test]
fn an_earlier_part_is_re_asked_after_a_later_retry() {
    let answers = |t1_again: &str| {
        vec![
            select("A", reached(), vec![]),      // T1 on the first roots
            select("B", reached(), vec![]),      // T2 on other bytes
            roots2("C", "p:Codeunit:1#cc"),      // T2's retry: new roots
            select("C", reached(), vec![]),      // T2 again
            select(t1_again, reached(), vec![]), // the final pass: T1 again
        ]
    };
    let (parts, roots, argvs) = select_with(roots2("A", "p:Codeunit:1#aa"), answers("C"));
    assert_eq!(argvs.len(), 5);
    assert_eq!(roots["productionSourceStamp"], "C");
    assert!(argvs[4].join(" ").contains("p:Codeunit:1#cc"));
    assert!(
        argvs[4].join(" ").contains("/ws/T1"),
        "the final pass asks T1"
    );
    let t1 = parts[0].result.as_ref().expect("T1 re-asked and agreeing");
    assert_eq!(t1["productionSourceStamp"], "C");
    let (parts, _, _) = select_with(roots2("A", "p:Codeunit:1#aa"), answers("D"));
    let e = parts[0]
        .result
        .as_ref()
        .expect_err("T1 still on other bytes");
    assert!(e.contains("different production bytes"), "{e}");
}
