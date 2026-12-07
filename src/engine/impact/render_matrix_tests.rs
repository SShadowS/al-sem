//! TLS-249: impact's renderer on hand-stated parts: each comparison, up, tests and
//! delta state, the render options, several roots (with a budget cut) and none. Each
//! case renders the human and the JSON answer. With `ALSEM_IMPACT_RENDER_MATRIX_OUT=<file>`
//! the test writes every text to that file, so two revisions' renders can be compared
//! byte for byte (the refactor's proof: the dumps of the commit before the render split
//! and of the split itself differ only by the added `result.computation`). With
//! `ALSEM_IMPACT_RENDER_MATRIX_ANSWERS=<folder>` it writes each case's JSON answer
//! there: the inputs of the standing `--from-json` goldens
//! (`tests/cli-output-goldens/impact/render/`, `cli_impact::from_json_renders_every_kept_answer`).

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

/// Three changed routines (one added) and a file only the diff names (review r1, sol and
/// Fable: every other case has one root).
fn main_many() -> Value {
    let mut m = main_doc();
    let one = m["roots"][0].clone();
    for (id, display, line, status) in [
        ("p:Codeunit:1#ab", "Codeunit A::S", 9, "changed"),
        ("p:Codeunit:3#cc", "Codeunit C::T", 1, "added"),
    ] {
        let mut r = one.clone();
        r["stableId"] = json!(id);
        r["display"] = json!(display);
        r["anchor"]["line"] = json!(line);
        r["status"] = json!(status);
        m["roots"].as_array_mut().unwrap().push(r);
    }
    m["accounting"]["onlyIn"] = json!([{"path": "src/gone.al", "workspaceFile": false}]);
    m
}

/// The up part of [`main_many`], with a dependency loaded from a source folder.
fn up_many() -> Value {
    let mut u = up_doc();
    let one = u["roots"][0].clone();
    for id in ["p:Codeunit:1#ab", "p:Codeunit:3#cc"] {
        let mut r = one.clone();
        r["stableId"] = json!(id);
        u["roots"].as_array_mut().unwrap().push(r);
    }
    u["union"]["ancestors"]["total"] = json!(2);
    u["localSourceDependencies"] = json!(true);
    u
}

/// No changed routine.
fn main_none() -> Value {
    let mut m = main_doc();
    m["roots"] = json!([]);
    m
}

/// The real base-plus-diff tuple (`compare::for_base_and_diff`).
fn base_and_diff() -> Comparison {
    Comparison {
        source: "base+diff",
        requested_ref: Some("origin/master".into()),
        resolved_commit: Some("89abcdef0123456789ab".into()),
        merge_base: Some("0123456789abcdef0123".into()),
        comparison_base: Some("0123456789abcdef0123".into()),
        comparison_base_note: "the merge base of the requested ref and HEAD; the diff's \
                               pre-images are checked against it"
            .into(),
        head_commit: Some("fedcba9876543210fedc".into()),
        diff_hash: Some("blake3:d1ffd1ffd1ffd1ffd1ffd1ff".into()),
        ..Default::default()
    }
}

const STATUSES: [(&str, &str, &str); 4] = [
    ("p:Codeunit:4#d1", "Codeunit D::Sig", "signatureChanged"),
    ("p:Codeunit:4#d2", "Codeunit D::New", "addedInDiff"),
    (
        "p:Codeunit:4#d3",
        "Codeunit D::Lines",
        "signatureLinesChanged",
    ),
    ("p:Codeunit:4#d4", "Codeunit D::Moved", "positionUncertain"),
];

/// A root of each status the main part writes, and a file whose removed lines held
/// routine headers.
fn main_statuses() -> Value {
    let mut m = main_doc();
    let one = m["roots"][0].clone();
    for (i, (id, display, status)) in STATUSES.iter().enumerate() {
        let mut r = one.clone();
        r["stableId"] = json!(id);
        r["display"] = json!(display);
        r["anchor"]["line"] = json!(10 * (i + 1));
        r["status"] = json!(status);
        m["roots"].as_array_mut().unwrap().push(r);
    }
    m["accounting"]["files"] = json!([{"path": "src/d.al", "added": 4, "removed": 3,
        "buckets": {"total": 7, "routineBody": 7}, "hunks": [],
        "removedRoutineNames": ["OldProc", "OtherOldProc"]}]);
    m
}

/// The up part of [`main_statuses`]: one walk stopped by its budget.
fn up_statuses() -> Value {
    let mut u = up_doc();
    let one = u["roots"][0].clone();
    for (id, display, _) in STATUSES {
        let mut r = one.clone();
        r["stableId"] = json!(id);
        r["display"] = json!(display);
        u["roots"].as_array_mut().unwrap().push(r);
    }
    u["roots"][1]["limited"] = json!("the state budget");
    u
}

/// A base whose delta pairs the root by signature only.
fn delta_signature() -> Result<DeltaOutcome, String> {
    let mut d = delta_ok()?;
    d.delta["deltas"][ROOT]["pairing"] = json!("signature");
    d.delta["deleted"] = json!([]);
    Ok(d)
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

/// A case's parts, as `render` took them.
struct Input {
    cmp: Comparison,
    up: Up,
    tests: Tests,
    delta: Delta,
    opts: RenderOpts,
}

/// Every case: its name, both renders and its parts.
fn cases() -> Vec<(String, Rendered, Rendered, Input)> {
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
        let input = Input {
            cmp: cmp.clone(),
            up: up.clone(),
            tests,
            delta,
            opts,
        };
        out.push((name, human, json, input));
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
    // Several roots with each display option and a budget that cuts the list; a base
    // with a diff; no root at all (review r1).
    let (_, routines) = comparisons().swap_remove(0);
    let not_asked: Tests = || Err("not asked (--no-tests; MCP `tests: false`)".into());
    let no_delta: Delta = || Err("not asked".into());
    let many: Up = Ok(up_many());
    let many_opts = [
        ("default", RenderOpts::default()),
        ("detail", RenderOpts::new(false, None, true)),
        ("max-roots-1", RenderOpts::new(false, Some(1), false)),
        (
            "budget-cut",
            RenderOpts {
                budget: Some(2048),
                ..RenderOpts::default()
            },
        ),
    ];
    for (on, o) in many_opts {
        push(
            format!("many routines up-ok {on}"),
            &routines,
            &main_many(),
            &many,
            not_asked,
            no_delta,
            o,
        );
    }
    let base_diff = Comparison {
        diff_hash: Some("d1ff".into()),
        ..base.clone()
    };
    push(
        "many base-with-diff-hash up-ok tests-ok delta-ok".into(),
        &base_diff,
        &main_many(),
        &many,
        tests_ok,
        delta_ok,
        RenderOpts::default(),
    );
    // A request that names routines has no diff, so no accounting (review r1: a check
    // that wanted an object here broke every such answer).
    let mut no_accounting = main_doc();
    no_accounting["accounting"] = Value::Null;
    push(
        "routines no-accounting up-ok".into(),
        &routines,
        &no_accounting,
        &Ok(up_doc()),
        not_asked,
        no_delta,
        RenderOpts::default(),
    );
    // No root resolved: the states `run` gives every part then (run.rs).
    let none: Up = Err("no changed routine resolved".into());
    let none_tests: Tests = || Err("no changed routine resolved".into());
    for (cn, cmp) in comparisons() {
        let mut main = main_none();
        if cn == "routines" {
            // Named routines have no diff to account (Fable r3).
            main["accounting"] = Value::Null;
        }
        push(
            format!("none {cn}"),
            &cmp,
            &main,
            &none,
            none_tests,
            no_delta,
            RenderOpts::default(),
        );
    }
    // Review r2 (sol, Fable): the sources, exit and root states no case above reached.
    push(
        "base+diff-real up-ok tests-ok delta-ok".into(),
        &base_and_diff(),
        &main_doc(),
        &Ok(up_doc()),
        tests_ok,
        delta_ok,
        RenderOpts::default(),
    );
    let files = Comparison {
        source: "files",
        comparison_base_note: "none: no diff and no base were given (no before/after)".into(),
        ..Default::default()
    };
    push(
        "files up-ok tests-ok".into(),
        &files,
        &no_accounting,
        &Ok(up_doc()),
        tests_ok,
        no_delta,
        RenderOpts::default(),
    );
    // A selector that matched nothing: no answer (exit 2).
    let mut unmatched = main_none();
    unmatched["diagnostics"] = json!(["selector unmatched: Nope"]);
    unmatched["diagnosticsDetail"] =
        json!([{"kind": "selector-unmatched", "text": "selector unmatched: Nope"}]);
    unmatched["accounting"] = Value::Null;
    push(
        "exit-2 selector-unmatched".into(),
        &routines,
        &unmatched,
        &none,
        none_tests,
        no_delta,
        RenderOpts::default(),
    );
    push(
        "statuses base+diff up-limited delta-signature".into(),
        &base_and_diff(),
        &main_statuses(),
        &Ok(up_statuses()),
        tests_ok,
        delta_signature,
        RenderOpts::default(),
    );
    // A diff without a base on MCP: the line naming `base: "<ref>"` (sol r3).
    let (_, diff) = comparisons().swap_remove(1);
    push(
        "diff surface-mcp no-base".into(),
        &diff,
        &main_doc(),
        &Ok(up_doc()),
        tests_ok,
        no_delta,
        RenderOpts::default().with_surface(Surface::Mcp),
    );
    out
}

/// The standing `--from-json` goldens' answers.
const KEPT: &str = "tests/cli-output-goldens/impact/render";

/// Every case renders, and the dump (when asked for) holds every text. Each JSON
/// answer equals its kept copy in [`KEPT`] (Fable r2: a kept answer the writer no
/// longer writes would pin nothing), and no other answer is kept.
#[test]
fn every_render_branch_renders() {
    let cases = cases();
    assert_eq!(cases.len(), 3 * 2 * 3 * 3 + 4 + 4 + 1 + 1 + 3 + 5);
    let answers = std::env::var("ALSEM_IMPACT_RENDER_MATRIX_ANSWERS").ok();
    let kept = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(KEPT);
    let mut dump = String::new();
    for (i, (name, human, json, _)) in cases.iter().enumerate() {
        let (human, json) = (&human.text, &json.text);
        assert!(!human.is_empty(), "{name}");
        let _: Value = serde_json::from_str(json).unwrap_or_else(|e| panic!("{name}: {e}"));
        dump.push_str(&format!(
            "===== {name} (human)\n{human}===== {name} (json)\n{json}"
        ));
        let file = format!("{:02}-{}.json", i + 1, name.replace([' ', '+'], "-"));
        match &answers {
            Some(dir) => std::fs::write(std::path::Path::new(dir).join(file), json).unwrap(),
            None => assert!(
                std::fs::read_to_string(kept.join(&file)).ok().as_ref() == Some(json),
                "{KEPT}/{file} is not the answer the writer gives: write the answers again \
                 with ALSEM_IMPACT_RENDER_MATRIX_ANSWERS=<folder> and mint the goldens"
            ),
        }
    }
    if answers.is_none() {
        let n = std::fs::read_dir(&kept)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "json")
            })
            .count();
        assert_eq!(n, cases.len(), "{KEPT} keeps an answer no case writes");
    }
    if let Ok(path) = std::env::var("ALSEM_IMPACT_RENDER_MATRIX_OUT") {
        std::fs::write(&path, dump).unwrap();
    }
}

/// The human answer is the JSON answer rendered (TLS-249): for every case, the human
/// render of the JSON text equals the direct human render, exit, outcome and summary too.
#[test]
fn every_json_answer_renders_its_human() {
    for (name, human, json, _) in cases() {
        let doc: Value = serde_json::from_str(&json.text).unwrap();
        let again = crate::engine::impact::render::render_human(&doc)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(again.text, human.text, "{name}");
        assert_eq!(again.exit, human.exit, "{name}");
        assert_eq!(again.outcome, human.outcome, "{name}");
        assert_eq!(again.summary, human.summary, "{name}");
        assert_eq!(json.exit, human.exit, "{name}");
    }
}

/// `View::of` rebuilds, from the JSON text alone, every part the human render reads
/// as `render` was given it (TLS-249): the comparison, the up part (its union and
/// local-source flag), the tests block, the base block and delta totals, the error
/// texts of parts not computed, the render options and the exit. Both renders go
/// through `View::of`, so the two tests above cannot see a part it drops.
#[test]
fn the_json_answer_carries_every_part_render_was_given() {
    use crate::engine::impact::render::View;
    for (name, _, json, i) in cases() {
        let doc: Value = serde_json::from_str(&json.text).unwrap();
        let v = View::of(&doc).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(v.cmp, i.cmp, "{name}");
        match (&v.up, &i.up) {
            (Ok(got), Ok(want)) => {
                assert_eq!(got["union"], want["union"], "{name}");
                // The render reads it as "is it true" (absent = false).
                let local = |u: &Value| u["localSourceDependencies"] == json!(true);
                assert_eq!(local(got), local(want), "{name}");
            }
            (got, want) => assert_eq!(got, want, "{name}"),
        }
        assert_eq!(v.tests, (i.tests)().map(|t| t.doc), "{name}");
        match (&v.delta, &(i.delta)()) {
            (Ok(got), Ok(want)) => {
                assert_eq!(got.block, want.block, "{name}");
                for k in ["paired", "behaviorChanged", "deleted", "schemaChanges"] {
                    assert_eq!(got.delta[k], want.delta[k], "{name}: {k}");
                }
            }
            (Err(got), Err(want)) => assert_eq!(got, want, "{name}"),
            _ => panic!("{name}: the delta's state moved"),
        }
        assert_eq!(
            v.opts,
            RenderOpts {
                json: false,
                ..i.opts
            },
            "{name}"
        );
        assert_eq!(v.exit, json.exit, "{name}");
    }
}
