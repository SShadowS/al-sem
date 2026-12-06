//! TLS-249: every branch of impact's renderer, from hand-stated parts. Each case
//! renders the human and the JSON answer. With `IMPACT_RENDER_MATRIX_OUT=<file>`
//! the test writes every text to that file, so two revisions' renders can be
//! compared byte for byte (the refactor's proof: the dumps of the commit before
//! the render split and of the split itself are equal).

use serde_json::{Value, json};

use super::tests::{ROOT, main_doc, req, select, up_doc};
use super::*;
use crate::engine::follow_up::Surface;
use crate::engine::impact::render::RenderOpts;

/// A real tests outcome: `tests_outcome` on one stated select answer.
fn tests_ok() -> Result<TestsOutcome, String> {
    let mut main = main_doc();
    let mut up = Ok(up_doc());
    let mut parts = vec![Ok(select("reached", vec![]))].into_iter();
    let mut run = |_: Target<'_>, _: Vec<String>| -> Result<Value, String> {
        parts.next().expect("one answer per part")
    };
    let r = req();
    Ok(tests_outcome(&r, &mut main, &mut up, &r.main_argv(), &mut run).expect("tests outcome"))
}

/// A base whose delta pairs the root, adds and removes a change, and deletes one routine.
fn delta_ok() -> Result<DeltaOutcome, String> {
    Ok(DeltaOutcome {
        block: json!({"commit": "0123456789abcdef0123", "environment": {"packages": ["a.app", "b.app"],
                      "packagesDigest": "sha256:feedfacecafebeef0011"},
                      "packagesRead": {"same": true}, "cache": {"status": "hit"},
                      "dependencyDeclarationChanged": ["Base App 29 -> 30"]}),
        delta: json!({
            "deltas": {ROOT: {"pairing": "id", "cone": [],
                "own": [{"change": "added", "label": "calls Codeunit B::X"},
                        {"change": "removed", "label": "write T Insert (physical)"}]}},
            "paired": 1, "behaviorChanged": 1,
            "deleted": [{"display": "Codeunit A::Gone", "stableId": "p:Codeunit:9#zz",
                         "baseCallers": {"count": 1, "first": [{"display": "Codeunit C::K",
                                                                 "file": "ws:src/c.al", "line": 4}]}}],
            "schemaChanges": {"findings": [], "notComputed": "events"},
        }),
    })
}

fn comparisons() -> Vec<(&'static str, Comparison)> {
    vec![
        (
            "routines",
            Comparison {
                source: "routines",
                ..Default::default()
            },
        ),
        (
            "diff",
            Comparison {
                source: "diff",
                diff_hash: Some("d1ff".into()),
                ..Default::default()
            },
        ),
        (
            "base",
            Comparison {
                source: "base",
                requested_ref: Some("HEAD~1".into()),
                resolved_commit: Some("0123456789abcdef0123".into()),
                comparison_base: Some("0123456789abcdef0123".into()),
                comparison_base_note: "the ref itself".into(),
                committed: vec!["App/src/a.al".into()],
                staged: vec!["App/src/b.al".into()],
                untracked: (1..=7).map(|i| format!("App/src/new{i}.al")).collect(),
                ..Default::default()
            },
        ),
    ]
}

/// A main answer whose diff mismatches the working tree in one file, with a hunk outside
/// routines.
fn main_mismatch() -> Value {
    let mut m = main_doc();
    m["accounting"]["files"] = json!([{"path": "src/a.al", "added": 3, "removed": 2,
        "buckets": {"total": 5, "routineBody": 5},
        "hunks": [{"startLine": 1, "endLine": 2, "routines": [], "buckets": {"total": 1}}],
        "mismatch": {"firstLine": 3, "lines": 1}}]);
    m
}

type Up = Result<Value, String>;
type Tests = fn() -> Result<TestsOutcome, String>;
type Delta = fn() -> Result<DeltaOutcome, String>;

fn ups() -> Vec<(&'static str, Up)> {
    vec![
        ("up-ok", Ok(up_doc())),
        (
            "up-err",
            Err("the engine refused it: over the memory budget".into()),
        ),
    ]
}

fn tests_cases() -> Vec<(&'static str, Tests)> {
    vec![
        ("tests-ok", tests_ok as Tests),
        ("tests-not-asked", || {
            Err("not asked (--no-tests; MCP `tests: false`)".into())
        }),
        ("tests-err", || Err("the test app was not analyzed".into())),
    ]
}

fn delta_cases() -> Vec<(&'static str, Delta)> {
    vec![
        ("delta-ok", delta_ok as Delta),
        ("delta-not-asked", || Err("not asked".into())),
        ("delta-err", || {
            Err("base not built: every place is held".into())
        }),
    ]
}

/// Every case: its name and both renders.
fn cases() -> Vec<(String, Rendered, Rendered)> {
    let mut out = Vec::new();
    let mut push = |name: String,
                    cmp: &Comparison,
                    main: &Value,
                    up: &Up,
                    tests: Tests,
                    delta: Delta,
                    opts: RenderOpts| {
        let human = render(cmp, main, up, &tests(), &delta(), opts);
        let json = render(
            cmp,
            main,
            up,
            &tests(),
            &delta(),
            RenderOpts { json: true, ..opts },
        );
        out.push((name, human, json));
    };
    for (cn, cmp) in comparisons() {
        let main = if cn == "diff" {
            main_mismatch()
        } else {
            main_doc()
        };
        for (un, up) in ups() {
            for (tn, tests) in tests_cases() {
                for (dn, delta) in delta_cases() {
                    push(
                        format!("{cn} {un} {tn} {dn}"),
                        &cmp,
                        &main,
                        &up,
                        tests,
                        delta,
                        RenderOpts::default(),
                    );
                }
            }
        }
    }
    // The display options, each on the fullest case.
    let (_, base) = comparisons().pop().unwrap();
    let up: Up = Ok(up_doc());
    let opts = [
        ("detail", RenderOpts::new(false, None, true)),
        ("max-roots-1", RenderOpts::new(false, Some(1), false)),
        (
            "surface-mcp",
            RenderOpts::default().with_surface(Surface::Mcp),
        ),
        ("single-app", RenderOpts::default().with_single_app(true)),
    ];
    for (on, o) in opts {
        push(
            format!("base up-ok tests-ok delta-ok {on}"),
            &base,
            &main_doc(),
            &up,
            tests_ok,
            delta_ok,
            o,
        );
    }
    out
}

/// Every case renders, and the dump (when asked for) holds every text.
#[test]
fn every_render_branch_renders() {
    let cases = cases();
    assert_eq!(cases.len(), 3 * 2 * 3 * 3 + 4);
    let mut dump = String::new();
    for (name, human, json) in &cases {
        let (human, json) = (&human.text, &json.text);
        assert!(!human.is_empty(), "{name}");
        let _: Value = serde_json::from_str(json).unwrap_or_else(|e| panic!("{name}: {e}"));
        dump.push_str(&format!(
            "===== {name} (human)\n{human}===== {name} (json)\n{json}"
        ));
    }
    if let Ok(path) = std::env::var("IMPACT_RENDER_MATRIX_OUT") {
        std::fs::write(&path, dump).unwrap();
    }
}
