//! `alsem explain` — the evidence-card CLI family (intent-evidence spec
//! `docs/superpowers/specs/2026-10-29-intent-evidence-design.md` §4.4, step 4).
//!
//! Every case spawns the SHIPPED BINARY (`CARGO_BIN_EXE_alsem`), as
//! `cli_query_differential` does: a library-level test would leave the clap
//! arm, the flag validation, the `ViewNeeds::EXPLAIN` demand and the exit-code
//! plumbing deletable while it stayed green.
//!
//! Goldens: `tests/cli-explain-goldens/<slug>.{json,human.txt}`, Rust-owned.
//! Refresh with `REGEN_TEMP_GOLDENS=1 cargo test --test cli
//! cli_explain_differential::` (or `scripts/check-goldens --regen`), then
//! INSPECT the diff. `ws-explain.changed.diff` in the same folder is an input,
//! written by hand, not a golden.
//!
//! What the cases pin:
//! - `--routine` on a routine with rules (`ws-rules` `CheckOrder`: labels, a
//!   `TextConst`, earlier-check `not C`, a global label) and on one with
//!   rules, a write, an event with an `IsHandled` subscriber, a page action
//!   and a test (`ws-explain` `PostOrder`);
//! - `--routine` on a routine with NO rules (`Archive`): `"own": []` is
//!   present, never left out (spec Done 5);
//! - a name no routine has, and a name two routines share: exit 2 with
//!   prove's `routine-not-found` / `routine-ambiguous` wording;
//! - `--diff`: one card per changed routine, the hunk outside any routine
//!   reported as digest reports it;
//! - `--table/--field`: the field's writers (assignment, `Validate` and, since
//!   step 6, `ReopenAll`'s `ModifyAll`) with one card each and each write's
//!   effective rules (the rules index d65 reads), and an unknown field (exit
//!   2);
//! - gaps: a test procedure's calls into a symbol-only `Assert`.
//! - rules across calls (step 5, fixture `ws-explain-calls`): inherited
//!   rules through one and two calls, a matching literal (atom dropped), a
//!   contradicting one (rule dropped), a forwarded parameter (re-anchored), a
//!   callee parameter assigned before its check (not substituted), a callee
//!   called only in a branch and one called after the first write (neither
//!   inherited), a `MayNotStop` callee rule (listed, never applied), a
//!   recursive pair (the walk stops), caller rules with one skipping caller,
//!   table-trigger rules run by `Validate` / `Modify(true)` and skipped by a
//!   plain assignment and `Modify()`, an event subscriber's rule (under its
//!   extension point only), an error collector, and a page action reaching
//!   the routine through `RunObject`.
//!
//! The semantic tests below pin what bytes cannot: the `--diff` routine set
//! equals `digest --diff`'s (the reuse, not a copy), every list is present on
//! every card, and a batch job equals its standalone run.

use std::path::PathBuf;
use std::process::Command;

use crate::regen;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixtures_dir() -> PathBuf {
    repo_root().join("tests").join("r0-corpus")
}

fn goldens_dir() -> PathBuf {
    repo_root().join("tests").join("cli-explain-goldens")
}

fn diff_input() -> String {
    goldens_dir()
        .join("ws-explain.changed.diff")
        .to_string_lossy()
        .into_owned()
}

fn regen_golden(golden_path: &std::path::Path, got: &str) -> bool {
    if !regen::regen_mode() {
        return false;
    }
    if let Some(parent) = golden_path.parent() {
        std::fs::create_dir_all(parent)
            .unwrap_or_else(|e| panic!("regen mkdir {}: {e}", parent.display()));
    }
    regen::write_golden(golden_path, got)
        .unwrap_or_else(|e| panic!("regen write {}: {e}", golden_path.display()));
    true
}

fn strip_cr(s: &str) -> String {
    s.replace('\r', "")
}

/// `alsem <args...>`: `(stdout, stderr, exit code)`.
fn run_alsem(args: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        out.status.code().unwrap_or(-1),
    )
}

/// One golden case: a slug, the fixture, the flags after the workspace, and
/// the exit code both formats must produce.
struct Case {
    slug: &'static str,
    workspace: &'static str,
    args: Vec<String>,
    exit_code: i32,
}

fn case(slug: &'static str, workspace: &'static str, args: &[&str], exit_code: i32) -> Case {
    Case {
        slug,
        workspace,
        args: args.iter().map(|s| s.to_string()).collect(),
        exit_code,
    }
}

fn explain_argv(c: &Case) -> Vec<String> {
    let ws = fixtures_dir().join(c.workspace);
    assert!(ws.is_dir(), "fixture missing: {}", ws.display());
    let mut argv = vec!["explain".to_string(), ws.to_string_lossy().into_owned()];
    argv.extend(c.args.iter().cloned());
    argv
}

fn check_case(c: &Case) {
    let argv = explain_argv(c);
    for (format, ext) in [("json", "json"), ("human", "human.txt")] {
        let mut args: Vec<&str> = argv.iter().map(String::as_str).collect();
        args.extend(["--format", format]);
        let (got, stderr, code) = run_alsem(&args);
        assert_eq!(
            code, c.exit_code,
            "[{}/{format}] exit code — stdout:\n{got}\nstderr:\n{stderr}",
            c.slug
        );
        let golden = goldens_dir().join(format!("{}.{ext}", c.slug));
        if regen_golden(&golden, &got) {
            continue;
        }
        let expected = std::fs::read_to_string(&golden).unwrap_or_else(|e| {
            panic!(
                "[{}/{format}] read golden {} failed: {e} — run \
                 REGEN_TEMP_GOLDENS=1 cargo test --test cli cli_explain_differential:: \
                 to (re)capture",
                c.slug,
                golden.display()
            )
        });
        assert_eq!(
            strip_cr(&got),
            strip_cr(&expected),
            "[{}/{format}] diverged from {}",
            c.slug,
            golden.display()
        );
    }
}

fn json_of(c: &Case) -> serde_json::Value {
    let argv = explain_argv(c);
    let mut args: Vec<&str> = argv.iter().map(String::as_str).collect();
    args.extend(["--format", "json"]);
    let (got, stderr, _) = run_alsem(&args);
    serde_json::from_str(&got).unwrap_or_else(|e| panic!("{}: not JSON ({e}): {stderr}", c.slug))
}

fn rules_check_order() -> Case {
    case(
        "rules.checkorder",
        "ws-rules",
        &["--routine", "CheckOrder"],
        0,
    )
}
fn explain_post_order() -> Case {
    case(
        "explain.postorder",
        "ws-explain",
        &["--routine", "PostOrder"],
        0,
    )
}
fn explain_archive() -> Case {
    case(
        "explain.archive",
        "ws-explain",
        &["--routine", "Archive"],
        0,
    )
}
fn explain_diff() -> Case {
    let d = diff_input();
    case("explain.diff", "ws-explain", &["--diff", &d], 0)
}
fn explain_field() -> Case {
    case(
        "explain.field-status",
        "ws-explain",
        &["--table", "Explain Order", "--field", "Status"],
        0,
    )
}

#[test]
fn explain_routine_with_rules() {
    check_case(&rules_check_order());
}

#[test]
fn explain_routine_with_rules_effects_action_event_and_test() {
    check_case(&explain_post_order());
}

#[test]
fn explain_routine_without_rules_lists_own_empty() {
    check_case(&explain_archive());
}

/// A test procedure: its calls into a symbol-only `Assert` are anchored
/// `symbol-only-dependency` gaps.
#[test]
fn explain_gaps_of_symbol_only_calls() {
    check_case(&case(
        "explain.test-routine",
        "ws-explain",
        &["--routine", "PostUnreleasedFails"],
        0,
    ));
}

#[test]
fn explain_unknown_routine_exits_2() {
    check_case(&case(
        "explain.not-found",
        "ws-explain",
        &["--routine", "NoSuchRoutine"],
        2,
    ));
}

#[test]
fn explain_ambiguous_routine_exits_2() {
    check_case(&case(
        "explain.ambiguous",
        "ws-explain",
        &["--routine", "CheckAmount"],
        2,
    ));
}

#[test]
fn explain_diff_one_card_per_changed_routine() {
    check_case(&explain_diff());
}

#[test]
fn explain_field_writers() {
    check_case(&explain_field());
}

/// Step 6: a `ModifyAll` writes its first argument's field, and each write
/// lists its effective rules (from the rules index).
#[test]
fn explain_field_lists_modify_all_and_effective_rules() {
    let doc = json_of(&explain_field());
    let writers = doc["field"]["writers"].as_array().expect("writers");
    let by = |name: &str| {
        writers
            .iter()
            .find(|w| w["routine"].as_str().is_some_and(|r| r.ends_with(name)))
            .unwrap_or_else(|| panic!("no writer {name}: {writers:?}"))
    };
    assert_eq!(by("ReopenAll")["sites"][0]["kind"], "modify-all");
    assert_eq!(by("ReopenAll")["sites"][0]["rules"], serde_json::json!([]));
    assert!(
        texts(&by("PostOrder")["sites"][0]["rules"]).contains(&"Order %1 is not released.".into()),
        "{}",
        by("PostOrder")
    );
}

/// The step-5 routines of `ws-explain-calls` (golden slug, routine), one
/// golden pair each.
const CALLS_ROUTINES: &[(&str, &str)] = &[
    ("calls.postorder", "PostOrder"),
    ("calls.quickpost", "QuickPost"),
    ("calls.forwardpost", "ForwardPost"),
    ("calls.previewpost", "PreviewPost"),
    ("calls.recursivepost", "RecursivePost"),
    ("calls.release", "Release"),
];

fn calls_case(routine: &str) -> Case {
    let (slug, routine) = CALLS_ROUTINES
        .iter()
        .find(|(_, r)| *r == routine)
        .copied()
        .expect("a step-5 routine");
    case(slug, "ws-explain-calls", &["--routine", routine], 0)
}

#[test]
fn explain_rules_across_calls() {
    for (_, r) in CALLS_ROUTINES {
        check_case(&calls_case(r));
    }
}

/// The one card of `--routine <routine>` on `ws-explain-calls`.
fn calls_card(routine: &str) -> serde_json::Value {
    let doc = json_of(&calls_case(routine));
    doc["cards"][0].clone()
}

/// The message texts (or, with none, the whenText) of a rule list.
fn texts(list: &serde_json::Value) -> Vec<String> {
    list.as_array()
        .unwrap_or_else(|| panic!("not a list: {list}"))
        .iter()
        .map(|r| {
            r["message"]["text"].as_str().map_or_else(
                || r["whenText"].as_str().unwrap().to_string(),
                str::to_string,
            )
        })
        .collect()
}

/// The first rule of `list` whose message text is `text`.
fn rule_with<'a>(list: &'a serde_json::Value, text: &str) -> &'a serde_json::Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|r| r["message"]["text"] == text)
        .unwrap_or_else(|| panic!("no rule with message {text:?} in {list}"))
}

/// The inherited `TestField(Amount)` of `CheckOrder` (a platform message).
fn check_order_testfield(list: &serde_json::Value) -> Option<&serde_json::Value> {
    list.as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "TestField" && r["anchor"]["file"] == "ws:src/checks.al")
}

/// Spec §4.3: what is inherited, and what is not.
#[test]
fn inherited_rules_follow_order_conditionality_and_literals() {
    let post = calls_card("PostOrder");
    let inh = &post["rules"]["inherited"];
    let t = texts(inh);
    // One call, and two calls deep.
    assert_eq!(
        rule_with(inh, "The order has no number.")["via"],
        serde_json::json!(["CheckOrder"])
    );
    assert_eq!(
        rule_with(inh, "The customer is blocked.")["via"],
        serde_json::json!(["CheckOrder", "CheckCustomer"])
    );
    // A callee called only in a branch, and one called after the first write.
    assert!(
        !t.contains(&"The amount is too big.".to_string()),
        "conditional call: {t:?}"
    );
    assert!(
        !t.contains(&"The order is already posted.".to_string()),
        "call after the write: {t:?}"
    );
    // A matching literal drops the atom: of `not No. empty`, `Strict` and
    // `Amount empty`, the two field atoms are left.
    let tf =
        check_order_testfield(inh).expect("CheckOrder's TestField, inherited with Strict = true");
    assert_eq!(
        tf["whenText"], "not (Order.\"No.\" = '') and Order.Amount is empty",
        "the matching literal drops the Strict atom: {tf}"
    );
    assert!(
        tf["when"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["kind"] == "FieldEmpty"),
        "the matching literal drops the Strict atom: {tf}"
    );
    // A MayNotStop callee rule is listed, as may-not-stop.
    assert_eq!(
        rule_with(inh, "A negative amount is collected.")["stops"],
        "may-not-stop"
    );
    // Table triggers run by Validate and Modify(true), with the write named.
    let ops: Vec<&str> = inh
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["trigger"]["op"].as_str())
        .collect();
    assert!(
        ops.contains(&"Validate") && ops.contains(&"Modify"),
        "trigger rules: {ops:?}"
    );
    // A subscriber's rule is under its extension point, not inherited.
    assert!(
        !t.contains(&"A zero amount cannot post.".to_string()),
        "{t:?}"
    );
    let subs = &post["extensionPoints"][0]["subscriberRoutines"][0]["rules"];
    assert!(
        texts(subs).contains(&"A zero amount cannot post.".to_string()),
        "{subs}"
    );
    // A page action's RunObject reaches the routine through OnRun.
    assert!(
        post["reachedFrom"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["action"] == "PostIt" && r["runObject"].is_string()),
        "{}",
        post["reachedFrom"]
    );

    // A contradicting literal drops the rule; the rest stay.
    let quick = calls_card("QuickPost");
    let qinh = &quick["rules"]["inherited"];
    assert!(
        check_order_testfield(qinh).is_none(),
        "Strict = false: {qinh}"
    );
    assert!(texts(qinh).contains(&"The order has no number.".to_string()));

    // A forwarded parameter re-anchors the atom to the caller's parameter.
    let fwd = calls_card("ForwardPost");
    let tf = check_order_testfield(&fwd["rules"]["inherited"]).expect("forwarded TestField");
    assert!(
        tf["when"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["kind"] == "ParamBool" && a["index"] == 1),
        "re-anchored to ForwardPost's StrictMode (index 1): {tf}"
    );
    assert!(
        tf["whenText"].as_str().unwrap().contains("StrictMode"),
        "{tf}"
    );

    // A callee parameter assigned before its check is not substituted: the
    // literal `false` does not drop the rule.
    let preview = calls_card("PreviewPost");
    let p = rule_with(&preview["rules"]["inherited"], "A preview cannot post.");
    assert!(
        p["when"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["kind"] == "Other"),
        "kept as written: {p}"
    );

    // A recursive pair: the walk stops, each rule once.
    let rec = calls_card("RecursivePost");
    let n = texts(&rec["rules"]["inherited"])
        .iter()
        .filter(|t| *t == "The amount is negative.")
        .count();
    assert_eq!(n, 1, "{}", rec["rules"]["inherited"]);
}

/// Round-2 c06: a caller's checking call counts before its call when it runs
/// on every path to it, not only when it is top-level. Fixture
/// `tests/fixtures/caller-rule-paths/App`: `AdmitSwimmer`'s callers call
/// `WaterIsSafe`, whose `RequireWaterTest` (two calls deep) errors when the
/// water was not tested. The check counts top-level before the call, in the
/// call's own branch before it (as a statement of its own or inside an
/// assignment), in the condition of the branch around it, and in the
/// condition of a nested branch around it; not in the other branch, nor
/// after the call. The human line names both sides.
///
/// DISCRIMINATION (2026-12-30): taking top-level steps only again
/// (`on_every_path` returning `s.top_level`) drops `SameBranch`,
/// `AssignedInBranch` and `NestedCondition` from `appliedBy` (a call in an
/// outermost `if` condition is already top-level, so `InCondition` stays);
/// `evaluates` not looking into `condition_leaves` drops only
/// `AssignedInBranch`. Each fails at "every path"; restored, passes.
#[test]
fn caller_rules_count_a_check_on_every_path_to_the_call() {
    let ws = repo_root().join("tests/fixtures/caller-rule-paths/App");
    let run = |format: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("explain")
            .arg(&ws)
            .args([
                "--routine",
                "CRP Lifeguard::AdmitSwimmer",
                "--format",
                format,
            ])
            .output()
            .expect("spawn alsem");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let doc: serde_json::Value = serde_json::from_str(&run("json")).unwrap();
    let callers = &doc["cards"][0]["rules"]["callers"];
    let rule = rule_with(callers, "The water was not tested today.");
    assert_eq!(
        rule["appliedBy"],
        serde_json::json!([
            "Codeunit \"CRP Callers\"::TopLevel",
            "Codeunit \"CRP Callers\"::SameBranch",
            "Codeunit \"CRP Callers\"::AssignedInBranch",
            "Codeunit \"CRP Callers\"::InCondition",
            "Codeunit \"CRP Callers\"::NestedCondition"
        ]),
        "every path: {rule}"
    );
    assert_eq!(
        rule["skippedBy"],
        serde_json::json!([
            "Codeunit \"CRP Callers\"::OtherBranch",
            "Codeunit \"CRP Callers\"::After"
        ]),
        "{rule}"
    );
    assert_eq!(
        rule["via"],
        serde_json::json!(["WaterIsSafe", "RequireWaterTest"])
    );
    let human = run("human");
    assert!(
        human.contains("caller rule (checked by 5 callers: "),
        "{human}"
    );
    assert!(
        human.contains("; no equivalent check recognized in 2 analyzed callers: "),
        "{human}"
    );
}

/// Spec §4.3 caller rules and §5's table-trigger and error-collector gaps.
#[test]
fn caller_rules_and_trigger_and_collector_gaps() {
    let release = calls_card("Release");
    let callers = &release["rules"]["callers"];
    let own = rule_with(callers, "A posted order cannot be released.");
    assert_eq!(
        own["appliedBy"],
        serde_json::json!(["Codeunit \"Calls Post\"::ReleaseChecked"])
    );
    assert_eq!(
        own["skippedBy"],
        serde_json::json!([
            "Codeunit \"Calls Post\"::ReleaseDirect",
            "Codeunit \"Calls Post\"::ReleaseBranch",
            "Codeunit \"Calls Post\"::ReleaseLoop",
            "Codeunit \"Calls Post\"::ReleaseGuarded",
            "Codeunit \"Calls Post\"::ReleaseElse"
        ])
    );
    // A MayNotStop rule is present, never applied.
    let collected = rule_with(callers, "A negative amount is collected.");
    assert_eq!(
        collected["presentIn"],
        serde_json::json!(["Codeunit \"Calls Post\"::ReleaseChecked"])
    );
    assert_eq!(collected["appliedBy"], serde_json::json!([]));
    assert_eq!(release["rules"]["knownCallers"], 6);

    // Step 6, on the path: a caller's check counts only when every path to
    // its call passes it. In the other branch (ReleaseBranch) or in a loop
    // body (ReleaseLoop, and CheckLines' loop) it does not; in the same
    // branch (ReleaseGuarded) or with the call in its `else` (ReleaseElse)
    // it does.
    let t = texts(callers);
    for absent in [
        "A zero line cannot be released.",
        "A line amount is negative.",
    ] {
        assert!(!t.contains(&absent.to_string()), "{absent}: {t:?}");
    }
    let quick = callers
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["message"]["text"] == "A blocked order cannot be released quickly.")
        .collect::<Vec<_>>();
    assert_eq!(quick.len(), 1, "only ReleaseGuarded's check: {quick:?}");
    assert_eq!(
        quick[0]["appliedBy"],
        serde_json::json!(["Codeunit \"Calls Post\"::ReleaseGuarded"])
    );
    assert_eq!(
        rule_with(callers, "An order without a number cannot be released.")["appliedBy"],
        serde_json::json!(["Codeunit \"Calls Post\"::ReleaseElse"])
    );

    let quick = calls_card("QuickPost");
    let gaps = quick["gaps"].as_array().unwrap();
    let skipped: Vec<&serde_json::Value> = gaps
        .iter()
        .filter(|g| g["kind"] == "table-trigger-rules-skipped")
        .collect();
    assert!(
        skipped
            .iter()
            .any(|g| g["op"] == "assign" && g["field"] == "Amount"),
        "a plain assignment skips OnValidate: {skipped:?}"
    );
    assert!(
        skipped.iter().any(|g| g["op"] == "modify"),
        "Modify() skips OnModify: {skipped:?}"
    );
    assert!(
        gaps.iter().any(|g| g["kind"] == "error-collector"),
        "LogIfBlocked's call to an error collector: {gaps:?}"
    );
    // PostOrder runs both triggers: nothing skipped.
    let post = calls_card("PostOrder");
    assert!(
        !post["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["kind"] == "table-trigger-rules-skipped"),
        "{}",
        post["gaps"]
    );
}

#[test]
fn explain_unknown_field_exits_2() {
    check_case(&case(
        "explain.field-unknown",
        "ws-explain",
        &["--table", "Explain Order", "--field", "NoSuchField"],
        2,
    ));
}

// ---------------------------------------------------------------------------
// Semantic assertions: the goldens pin bytes, these pin meaning.
// ---------------------------------------------------------------------------

/// `--diff` resolves its routines with `digest --diff`'s code, so the two
/// commands name the same changed set for the same diff.
#[test]
fn explain_diff_names_the_routines_digest_diff_names() {
    let ws = fixtures_dir().join("ws-explain");
    let ws = ws.to_string_lossy();
    let d = diff_input();
    let (digest, _, code) = run_alsem(&["digest", &ws, "--diff", &d, "--format", "json"]);
    assert_eq!(code, 0, "digest --diff");
    let digest: serde_json::Value = serde_json::from_str(&digest).unwrap();
    let mut from_digest: Vec<String> = digest["payload"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["routine"]["stableId"].as_str().unwrap().to_string())
        .collect();
    from_digest.sort();
    let explain = json_of(&explain_diff());
    let mut from_explain: Vec<String> = explain["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["routine"]["id"].as_str().unwrap().to_string())
        .collect();
    from_explain.sort();
    assert!(!from_digest.is_empty(), "the diff changes routines");
    assert_eq!(from_explain, from_digest);
    // And digest's changed-roots diagnostics come through unchanged.
    assert_eq!(
        explain["diagnostics"], digest["payload"]["changedRootsDiagnostics"],
        "explain --diff reports digest's changed-roots diagnostics"
    );
}

/// Spec Done 5 and §4.4: every list of every card is present, an empty one
/// included. Since step 5 the cross-call lists are computed, so no card
/// carries step 4's `cross-call-rules-not-computed` gap any more.
#[test]
fn every_card_lists_are_present_and_cross_call_rules_are_computed() {
    let mut all = vec![
        rules_check_order(),
        explain_post_order(),
        explain_archive(),
        explain_diff(),
        explain_field(),
    ];
    all.extend(CALLS_ROUTINES.iter().map(|(_, r)| calls_case(r)));
    for c in all {
        let doc = json_of(&c);
        assert_eq!(doc["schema"], "al-sem.explain/5", "{}", c.slug);
        assert_eq!(doc["lineBase"], 1, "{}: lines are 1-based", c.slug);
        assert!(doc["diagnostics"].is_array(), "{}: diagnostics", c.slug);
        let cards = doc["cards"].as_array().expect("cards");
        assert!(!cards.is_empty(), "{}: cards", c.slug);
        for card in cards {
            for path in [
                "/rules/own",
                "/rules/inherited",
                "/rules/callers",
                "/effects/writes",
                "/effects/commitSites",
                "/effects/events",
                "/effects/ui",
                "/effects/http",
                "/effects/file",
                "/effects/backgroundTasks",
                "/effects/isolatedStorage",
                "/effects/telemetry",
                "/effects/errors",
                "/effects/crossings",
                "/reachedFrom",
                "/extensionPoints",
                "/tests",
                "/gaps",
            ] {
                assert!(
                    card.pointer(path).is_some_and(serde_json::Value::is_array),
                    "{}: {path} missing or not a list",
                    c.slug
                );
            }
            assert!(card["effects"]["commits"].is_string(), "{}", c.slug);
            assert!(card["rules"]["knownCallers"].is_u64(), "{}", c.slug);
            assert!(
                !card["gaps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|g| g["kind"] == "cross-call-rules-not-computed"),
                "{}: step 5 computes the cross-call lists",
                c.slug
            );
        }
    }
    // The routine with no checks says so with an empty list.
    let archive = json_of(&explain_archive());
    assert_eq!(archive["cards"][0]["rules"]["own"], serde_json::json!([]));
}

/// The cards of a `--diff` and of a `--table/--field` run come sorted by
/// their routine's anchor.
#[test]
fn cards_are_sorted_by_anchor() {
    for c in [explain_diff(), explain_field()] {
        let doc = json_of(&c);
        let keys: Vec<(String, u64, u64)> = doc["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|card| {
                let a = &card["routine"]["anchor"];
                (
                    a["file"].as_str().unwrap().to_string(),
                    a["line"].as_u64().unwrap(),
                    a["column"].as_u64().unwrap(),
                )
            })
            .collect();
        assert!(keys.len() >= 2, "{}: two cards to order", c.slug);
        if let Some(writers) = doc["field"]["writers"].as_array() {
            let ids = |v: &[serde_json::Value], key: &str| -> Vec<String> {
                v.iter()
                    .map(|x| x.pointer(key).unwrap().as_str().unwrap().to_string())
                    .collect()
            };
            assert_eq!(
                ids(writers, "/id"),
                ids(doc["cards"].as_array().unwrap(), "/routine/id"),
                "{}: the writers list in the cards' order",
                c.slug
            );
        }
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted, "{}: cards sorted by anchor", c.slug);
    }
}

/// Usage errors, before any build: no mode exits 1 (digest's no-input
/// code); two modes, `--table` without `--field` and `--diff-root` without
/// `--diff` exit 3; a bad `--format` exits 1.
#[test]
fn explain_usage_errors() {
    let ws = fixtures_dir().join("ws-explain");
    let ws = ws.to_string_lossy();
    let d = diff_input();
    for (args, exit) in [
        (vec!["explain", &ws], 1),
        (vec!["explain", &ws, "--routine", "X", "--diff", &d], 3),
        (vec!["explain", &ws, "--table", "Explain Order"], 3),
        (
            vec!["explain", &ws, "--routine", "X", "--diff-root", "."],
            3,
        ),
        (vec!["explain", &ws, "--routine", "X", "--format", "xml"], 1),
    ] {
        let (stdout, stderr, code) = run_alsem(&args);
        assert_eq!(code, exit, "{args:?}: stderr {stderr}");
        assert!(stdout.is_empty(), "{args:?}: no output");
        assert!(!stderr.is_empty(), "{args:?}: says why");
    }
}

// ── repeatable `--routine` (context-server design r3 §6.12, T-multi) ──

/// `explain ws-explain <args> --format <format>`: (stdout, stderr, exit).
fn explain_ws(args: &[&str], format: &str) -> (String, String, i32) {
    let ws = fixtures_dir().join("ws-explain");
    let ws = ws.to_string_lossy();
    let mut argv = vec!["explain", &ws];
    argv.extend(args.iter().copied());
    argv.extend(["--format", format]);
    run_alsem(&argv)
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).expect("JSON document")
}

/// Two selectors: one card per routine, each the card its single run writes,
/// in the cards' anchor order; `"selectors"` in input order in place of
/// `"selector"`, the rest of the document as `--diff` writes it (no
/// diagnostics here); exit 0.
#[test]
fn multi_routine_cards_are_the_single_runs_cards() {
    let (out, err, code) = explain_ws(&["--routine", "Archive", "--routine", "PostOrder"], "json");
    assert_eq!(code, 0, "{err}");
    let doc = json(&out);
    assert_eq!(
        doc["selectors"],
        serde_json::json!(["Archive", "PostOrder"])
    );
    assert!(doc.get("selector").is_none(), "no single selector field");
    assert_eq!(doc["mode"], "routine");
    assert_eq!(doc["diagnostics"], serde_json::json!([]));
    let keys: Vec<&String> = doc.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "cards",
            "diagnostics",
            "lineBase",
            "mode",
            "result",
            "schema",
            "selectors"
        ]
    );
    let single = |r: &str| json(&explain_ws(&["--routine", r], "json").0)["cards"][0].clone();
    // PostOrder (line 5) is above Archive (line 23): anchor order, not input.
    assert_eq!(
        doc["cards"],
        serde_json::json!([single("PostOrder"), single("Archive")])
    );
    // Human: the two single runs' cards, in the same order.
    // Output validation §5.2: one header for the answer; each card is the
    // single run's card with its summary line (the single run's `answer:`)
    // back under its title.
    let (human, _, code) = explain_ws(&["--routine", "Archive", "--routine", "PostOrder"], "human");
    assert_eq!(code, 0);
    let one = |r: &str| card_of(&explain_ws(&["--routine", r], "human").0);
    assert_eq!(
        after_header(&human),
        format!("{}{}", one("PostOrder"), one("Archive"))
    );
}

/// A human answer after its four header lines (output validation §5.2).
fn after_header(human: &str) -> &str {
    let mut parts = human.splitn(5, '\n');
    assert!(
        parts.next().is_some_and(|l| l.starts_with("explain ")),
        "{human}"
    );
    assert!(
        parts.next().is_some_and(|l| l.starts_with("answer: ")),
        "{human}"
    );
    parts.nth(2).unwrap_or("")
}

/// A lookup miss's diagnostic as a multi-selector answer prints it (round-2
/// G40): the miss prints its failure sentence once, on its `answer:` line,
/// and the hint lines after it; beside a card, the diagnostic is whole.
fn miss_block(human: &str) -> String {
    let mut lines = human.lines();
    assert!(
        lines.next().is_some_and(|l| l.starts_with("explain ")),
        "{human}"
    );
    let first = lines
        .next()
        .and_then(|l| l.strip_prefix("answer: no answer — "))
        .unwrap_or_else(|| panic!("a miss: {human}"));
    let mut out = format!("explain: {first}\n");
    for l in lines {
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// A single-card answer's card as a card of several prints it: its
/// `answer:` line as `summary — …` under the title (the analysis here is
/// complete and nothing is limited, so the card adds no analysis line).
fn card_of(single: &str) -> String {
    let lines: Vec<&str> = single.lines().collect();
    let answer = lines[1].strip_prefix("answer: ").expect("an answer line");
    assert!(
        lines[2].starts_with("analysis complete") && lines[2].contains("limits: none"),
        "precondition: {single}"
    );
    let body = after_header(single);
    let (title, rest) = body.split_once('\n').expect("a title line");
    format!("{title}\n  summary — {answer}\n{rest}")
}

/// Duplicates collapse: a selector given twice writes the single run's bytes
/// (both formats, exit included); two selectors naming one routine (a name
/// and its stable id) give one card.
#[test]
fn multi_routine_duplicates_collapse() {
    for format in ["json", "human"] {
        assert_eq!(
            explain_ws(
                &["--routine", "PostOrder", "--routine", "PostOrder"],
                format
            ),
            explain_ws(&["--routine", "PostOrder"], format),
            "{format}: a repeated selector is the single document"
        );
    }
    let single = json(&explain_ws(&["--routine", "PostOrder"], "json").0);
    let id = single["cards"][0]["routine"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (out, _, code) = explain_ws(&["--routine", "PostOrder", "--routine", &id], "json");
    assert_eq!(code, 0);
    let doc = json(&out);
    assert_eq!(doc["selectors"], serde_json::json!(["PostOrder", id]));
    assert_eq!(doc["cards"], single["cards"], "one routine, one card");
}

/// Mixed: a found routine, an unknown name and an ambiguous one → exit 0 with
/// the one card and both diagnostics in input order (prove's wording); none
/// found → exit 2, no card, every selector's diagnostic.
#[test]
fn multi_routine_unmatched_selectors_are_diagnostics() {
    let args = [
        "--routine",
        "NoSuchRoutine",
        "--routine",
        "PostOrder",
        "--routine",
        "CheckAmount",
    ];
    let (out, err, code) = explain_ws(&args, "json");
    assert_eq!(code, 0, "{err}");
    let doc = json(&out);
    let names: Vec<&str> = doc["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["routine"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["PostOrder"]);
    let kinds: Vec<(&str, &str)> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["kind"].as_str().unwrap(), d["selector"].as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("routine-not-found", "NoSuchRoutine"),
            ("routine-ambiguous", "CheckAmount")
        ]
    );
    let (human, _, code) = explain_ws(&args, "human");
    assert_eq!(code, 0);
    let not_found = explain_ws(&["--routine", "NoSuchRoutine"], "human").0;
    let ambiguous = explain_ws(&["--routine", "CheckAmount"], "human").0;
    let card = explain_ws(&["--routine", "PostOrder"], "human").0;
    // One card: the single run's header and body; then the diagnostics.
    assert_eq!(
        after_header(&human),
        format!(
            "{}{}{}",
            after_header(&card),
            miss_block(&not_found),
            miss_block(&ambiguous)
        ),
        "the cards, then a diagnostics block"
    );
    let (out, _, code) = explain_ws(
        &["--routine", "NoSuchRoutine", "--routine", "CheckAmount"],
        "json",
    );
    assert_eq!(code, 2, "no card: the family's no-root exit");
    let doc = json(&out);
    assert_eq!(doc["cards"], serde_json::json!([]));
    assert_eq!(doc["diagnostics"].as_array().unwrap().len(), 2);
}

/// `explain` runs as a batch job: next to a digest on the same workspace
/// (one view, whose union of needs builds the rules for both), each job's
/// output equals its standalone run.
#[test]
fn explain_runs_in_a_batch_like_standalone() {
    use crate::cli_batch_plan::{argv, assert_each_standalone, batch_in};
    let root = repo_root();
    let ws = "tests/r0-corpus/ws-explain";
    let d = "tests/cli-explain-goldens/ws-explain.changed.diff";
    let jobs = vec![
        argv(&["explain", ws, "--routine", "PostOrder", "--format", "json"]),
        argv(&["digest", ws, "--routine", "PostOrder", "--deterministic"]),
        argv(&["explain", ws, "--diff", d]),
    ];
    let run = batch_in(&jobs, Some(&root), &[]);
    assert_each_standalone(&run, &jobs, Some(&root));
}

// ── callers and page actions add up (output-validation c06) ──

const CALLERS_APP_JSON: &str = r#"{"id":"c06c06c0-0000-0000-0000-00000000c006","name":"ExplainCallers","publisher":"Test","version":"1.0.0.0","platform":"26.0.0.0","runtime":"13.0","dependencies":[]}"#;

/// `ExTarget` is called by a procedure, a codeunit's `OnRun`, a page's
/// `OnOpenPage`, `OnAfterGetCurrRecord` and a field's `OnAssistEdit`, a page
/// extension's `OnOpenPage`, another page's `OnOpenPage`, a third page's
/// field `OnValidate`, and an action's `OnAction`. A role center's actions
/// run the codeunit, the journal page, the card page (reached through three
/// of its triggers: one action all the same) and the third page (whose only
/// caller is a field trigger, which opening the page does not run).
const CALLERS_AL: &str = r#"table 50110 "Ex Rec"
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
    keys
    {
        key(PK; Code) { }
    }
}

codeunit 50100 "Ex Handler"
{
    procedure ExTarget()
    begin
    end;

    procedure ExHelper()
    begin
        ExTarget();
    end;
}

codeunit 50101 "Ex Runner"
{
    trigger OnRun()
    var
        H: Codeunit "Ex Handler";
    begin
        H.ExTarget();
    end;
}

page 50102 "Ex Card"
{
    PageType = Card;
    SourceTable = "Ex Rec";

    layout
    {
        area(Content)
        {
            field(CodeField; Rec.Code)
            {
                trigger OnAssistEdit()
                var
                    H: Codeunit "Ex Handler";
                begin
                    H.ExTarget();
                end;
            }
        }
    }

    actions
    {
        area(Processing)
        {
            action(DoIt)
            {
                Caption = 'Do It';

                trigger OnAction()
                var
                    H: Codeunit "Ex Handler";
                begin
                    H.ExTarget();
                end;
            }
        }
    }

    trigger OnOpenPage()
    var
        H: Codeunit "Ex Handler";
    begin
        H.ExTarget();
    end;

    trigger OnAfterGetCurrRecord()
    var
        H: Codeunit "Ex Handler";
    begin
        H.ExTarget();
    end;
}

pageextension 50103 "Ex Card Ext" extends "Ex Card"
{
    trigger OnOpenPage()
    var
        H: Codeunit "Ex Handler";
    begin
        H.ExTarget();
    end;
}

page 50104 "Ex Journal"
{
    PageType = Worksheet;
    SourceTable = "Ex Rec";

    trigger OnOpenPage()
    var
        H: Codeunit "Ex Handler";
    begin
        H.ExTarget();
    end;
}

page 50105 "Ex Other"
{
    PageType = Card;
    SourceTable = "Ex Rec";

    layout
    {
        area(Content)
        {
            field(CodeField; Rec.Code)
            {
                trigger OnValidate()
                var
                    H: Codeunit "Ex Handler";
                begin
                    H.ExTarget();
                end;
            }
        }
    }
}

page 50106 "Ex Home"
{
    PageType = RoleCenter;

    actions
    {
        area(Processing)
        {
            action(JournalAction)
            {
                Caption = 'Journal';
                RunObject = page "Ex Journal";
            }
            action(RunnerAction)
            {
                Caption = 'Runner';
                RunObject = codeunit "Ex Runner";
            }
            action(CardAction)
            {
                Caption = 'Card';
                RunObject = page "Ex Card";
            }
            action(OtherAction)
            {
                Caption = 'Other';
                RunObject = page "Ex Other";
            }
        }
    }
}
"#;

/// Every direct caller is counted once, as a routine caller or under page
/// actions (c06: 11 page triggers such as `OnOpenPage` were in neither), and
/// a `RunObject = page X` action is reached when a run of X reaches the
/// routine (c06: only `RunObject = codeunit` was followed), once per action.
#[test]
fn explain_counts_every_caller_and_page_runs() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("app.json"), CALLERS_APP_JSON).unwrap();
    std::fs::write(ws.join("src/Callers.al"), CALLERS_AL).unwrap();
    let ws_s = ws.to_string_lossy();
    let (out, stderr, code) = run_alsem(&[
        "explain",
        &ws_s,
        "--routine",
        "ExTarget",
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "{out}\n{stderr}");
    let doc = json(&out);
    let card = &doc["cards"][0];
    // Nine direct callers: eight routine callers and one action trigger.
    assert_eq!(card["rules"]["knownCallers"], 9, "{card:#}");
    assert_eq!(card["summary"]["callers"], 8, "{card:#}");
    let mut actions: Vec<&str> = card["reachedFrom"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["action"].as_str().unwrap())
        .collect();
    actions.sort_unstable();
    assert_eq!(
        actions,
        ["CardAction", "DoIt", "JournalAction", "RunnerAction"],
        "{card:#}"
    );
    assert_eq!(card["summary"]["pageActions"], 4, "{card:#}");
    let (human, _, _) = run_alsem(&[
        "explain",
        &ws_s,
        "--routine",
        "ExTarget",
        "--format",
        "human",
    ]);
    let line = human
        .lines()
        .find(|l| l.trim_start().starts_with("callers:"))
        .unwrap_or_else(|| panic!("a callers line: {human}"));
    for name in [
        // V3 §2.1: the one display (AL quoting, the field of a field
        // trigger).
        "Page \"Ex Card\"::OnOpenPage",
        "Page \"Ex Card\"::OnAfterGetCurrRecord",
        "Page \"Ex Card\".CodeField::OnAssistEdit",
        "PageExtension \"Ex Card Ext\"::OnOpenPage",
        "Page \"Ex Journal\"::OnOpenPage",
        "Page \"Ex Other\".CodeField::OnValidate",
    ] {
        assert!(line.contains(name), "{name} in {line}");
    }
    // Round-2 r2 §2.3 (G3): the callers line counts the direct set (the
    // eight routine and trigger callers and the action trigger).
    assert!(
        line.starts_with("  callers: 9 direct — 8 routines and triggers: "),
        "{line}"
    );
    assert!(line.contains("; 1 page action in 1 object"), "{line}");
    assert!(line.contains("4 page actions reach it in all"), "{line}");
}
