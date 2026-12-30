//! ENG-762 stage (e): prove's and query's answers over the conditional class, on
//! `tests/fixtures/dependency-callers` (its README states the paths) with these edits:
//! - the `PostCode()` arm commits (`Commit()` in the arm body: the dispatcher's own fact);
//! - its target `PostIt` shows a message and raises an error (UI and error reached only
//!   through the arm, stage e part 1);
//! - the `DoNothingCode()` arm inserts into `WF Arm Log` and through a `RecordRef` (a table
//!   not resolved): record operations at a configured site, which query's db-effect index
//!   sees one routine into the dependency;
//! - `CF Target.Target` assigns `CF Log."Entry No."` (a field consumer `Approve` reaches only
//!   through the `PostCode()` arm);
//! - `CF Mixed2.Mixed2Root` modifies `CF Log` by code and calls the dispatcher (whose arm
//!   inserts it);
//! - `CF Between.BetweenRoot` has two sites around its call of the dispatcher.
//!
//! Every answer goes through the command's own job (`alsem prove`, `alsem query`), so a test
//! pins the use. F1: a conditional row may only weaken an answer: never a `no` (rule A),
//! never a MUST `yes` (rule B), never a code positive; F3: after every slice override too.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use super::configured_fold_tests::edited;
use super::configured_tree_tests::{cond, digest, entry};
use crate::engine::l5::prove_slice::SliceRequest;
use crate::program::inputs::{WorkspaceInputs, WorkspaceNeeds};

const ROOTS: &str = "codeunit 52891 \"CF Between\"
{
    procedure BetweenRoot()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        Log: Record \"CF Log\";
        V: Variant;
    begin
        Log.Insert(); // SITE-A
        Handling.ExecuteResponse(V, StepInstance, V);
        Log.Modify(); // SITE-B
    end;
}

codeunit 52892 \"CF Mixed2\"
{
    procedure Mixed2Root()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        Log: Record \"CF Log\";
        V: Variant;
    begin
        Log.Modify();
        Handling.ExecuteResponse(V, StepInstance, V);
    end;
}

codeunit 52808 \"CF Outer\"";

const ARM_TABLE: &str = "table 52905 \"WF Arm Log\"
{
    fields
    {
        field(1; \"No.\"; Integer)
        {
        }
    }
}

codeunit 52904 \"Workflow Response Handling\"";

/// Roots whose effects a literal Boolean argument kills inside a recursive SCC (G23: the cone
/// keeps them, the literal pass rules them out), each also calling the dispatcher, with a
/// control that does not.
const LITERAL: &str = "codeunit 52893 \"CF Literal\"
{
    procedure LitRoot()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        LitRec(false, 0);
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    procedure LitOnly()
    begin
        LitRec(false, 0);
    end;

    procedure LitLive()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        LitRec(false, 0);
        Commit(); // LIVE
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    local procedure LitRec(DoCommit: Boolean; Depth: Integer)
    begin
        LitRecId(DoCommit, Depth);
    end;

    local procedure LitRecId(DoCommit: Boolean; Depth: Integer)
    begin
        if Depth < 3 then
            LitRec(DoCommit, Depth + 1);
        if DoCommit then
            Commit();
    end;

    procedure GroupRoot()
    var
        Lit: Codeunit \"WF Literal\";
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        Lit.Enter(false);
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    procedure GroupOnly()
    var
        Lit: Codeunit \"WF Literal\";
    begin
        Lit.Enter(false);
    end;
}

codeunit 52808 \"CF Outer\"";

/// A dependency routine that writes one table, and another only under a dead literal.
const DEP_LITERAL: &str = "table 52906 \"WF Other Log\"
{
    fields
    {
        field(1; \"No.\"; Integer)
        {
        }
    }
}

codeunit 52907 \"WF Literal\"
{
    procedure Enter(DoLog: Boolean)
    var
        Other: Record \"WF Other Log\";
    begin
        Other.Insert();
        if DoLog then
            WriteArm();
    end;

    local procedure WriteArm()
    var
        ArmLog: Record \"WF Arm Log\";
    begin
        ArmLog.Insert();
    end;
}

table 52905 \"WF Arm Log\"";

/// A hole (an interface call, whose implementation may not be loaded) that `HoleRoot` reaches by
/// code only under a dead literal, and through the `PostCode()` arm's subscriber. Not a
/// `Codeunit.Run` of a variable: its coverage reason keeps a root partial also when no route
/// runs the site (as before ENG-762), so it would not show the arm's hole.
const HOLE: &str = "interface \"CF Open\"
{
    procedure Go()
}

codeunit 52894 \"CF Hole\"
{
    [IntegrationEvent(false, false)]
    procedure OnNever()
    begin
    end;

    procedure HoleRoot()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        HoleRec(false, 0);
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    procedure HoleOnly()
    begin
        HoleRec(false, 0);
    end;

    local procedure HoleRec(DoRun: Boolean; Depth: Integer)
    begin
        HoleRecId(DoRun, Depth);
    end;

    local procedure HoleRecId(DoRun: Boolean; Depth: Integer)
    begin
        if Depth < 3 then
            HoleRec(DoRun, Depth + 1);
        if DoRun then
            RunIt();
    end;

    local procedure RunIt()
    var
        Open: Interface \"CF Open\";
    begin
        Open.Go(); // HOLE
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Workflow Response Handling\", 'OnAfterPostIt', '', false, false)]
    local procedure HoleAfterPostIt()
    begin
        RunIt();
    end;
}

codeunit 52808 \"CF Outer\"";

/// The edited fixture (module doc).
fn ws() -> tempfile::TempDir {
    ws_with(&[])
}

/// [`ws`] with more edits, applied last.
fn ws_with(more: &[(&str, &str, &str)]) -> tempfile::TempDir {
    let base = [
        (
            "dep/src/Workflow.al",
            "                PostIt(Variant);\n",
            "                begin\n                    PostIt(Variant);\n                    Commit();\n                end;\n",
        ),
        (
            "dep/src/Workflow.al",
            "        OnAfterPostIt();\n",
            "        Message('arm');\n        OnAfterPostIt();\n        Error('arm');\n",
        ),
        (
            "dep/src/Workflow.al",
            "codeunit 52904 \"Workflow Response Handling\"",
            ARM_TABLE,
        ),
        (
            "dep/src/Workflow.al",
            "        WorkflowResponse: Record \"Workflow Response\";\n",
            "        WorkflowResponse: Record \"Workflow Response\";\n        ArmLog: Record \"WF Arm Log\";\n        ArmRef: RecordRef;\n",
        ),
        (
            "dep/src/Workflow.al",
            "                DoNothing();\n",
            "                begin\n                    DoNothing();\n                    ArmLog.Insert();\n                    ArmRef.Insert();\n                end;\n",
        ),
        (
            "ws/src/Callers.al",
            "        Log.Insert();\n",
            "        Log.\"Entry No.\" := 1;\n        Log.Insert();\n",
        ),
        ("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", ROOTS),
    ];
    edited(&[&base[..], more].concat())
}

fn inputs(ws: &Path) -> Arc<WorkspaceInputs> {
    WorkspaceInputs::read(
        ws,
        &WorkspaceNeeds {
            build_only: false,
            fingerprint_rows: true,
        },
    )
}

/// `alsem prove <ws> <routine> <question>` (with a slice), as JSON.
fn prove(
    ws: &Path,
    routine: &str,
    question: &str,
    slice: Option<SliceRequest>,
) -> serde_json::Value {
    prove_with(ws, routine, question, slice, false)
}

/// [`prove`], with `--assume-no-dependents`.
pub(super) fn prove_with(
    ws: &Path,
    routine: &str,
    question: &str,
    slice: Option<SliceRequest>,
    assume_no_dependents: bool,
) -> serde_json::Value {
    prove_world(ws, routine, question, slice, assume_no_dependents, false)
}

/// [`prove_with`], with `--closed-world`.
fn prove_world(
    ws: &Path,
    routine: &str,
    question: &str,
    slice: Option<SliceRequest>,
    assume_no_dependents: bool,
    closed_world: bool,
) -> serde_json::Value {
    let inputs = inputs(ws);
    let job = crate::engine::l5::prove::ProveJob {
        detectors: crate::engine::l5::detectors::default_detectors(),
        inputs: &inputs,
        routine_selector: routine,
        question_text: question,
        alsem_ver: "test",
        deterministic: true,
        single_app: false,
        closed_world,
        assume_no_dependents,
        human: false,
        detail: true,
        out: None,
        slice,
        surface: Default::default(),
    };
    let r = crate::engine::batch::run_doc(&job)
        .one::<Result<crate::engine::l5::prove::ProveRunResult, String>>()
        .unwrap()
        .unwrap_or_else(|e| panic!("prove failed: {e}"));
    assert_eq!(r.exit_code, 0, "answered: {}", r.json_text);
    serde_json::from_str(&r.json_text).unwrap()
}

pub(super) fn answer(v: &serde_json::Value) -> &str {
    v["payload"]["result"]["answer"].as_str().unwrap()
}

pub(super) fn blocker_kinds(v: &serde_json::Value) -> Vec<String> {
    v["payload"]["result"]["blockedBy"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|b| b["kind"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The answer is `unknown`, and a conditional row blocks it (rule A: never `no`; it is no
/// `yes` either).
fn assert_conditional(v: &serde_json::Value, what: &str) {
    let kinds = blocker_kinds(v);
    assert_eq!(answer(v), "unknown", "{what}: {kinds:?}");
    assert!(
        kinds.iter().any(|k| k == "configured-dispatch"),
        "{what}: {kinds:?}"
    );
}

/// 1-based line of the one line holding `mark` in the edited `ws/src/Callers.al`.
fn line_of(ws: &Path, mark: &str) -> usize {
    line_in(ws, "ws/src/Callers.al", mark)
}

/// [`line_of`] in `file`.
pub(super) fn line_in(ws: &Path, file: &str, mark: &str) -> usize {
    let text = std::fs::read_to_string(ws.join(file)).unwrap();
    let lines: Vec<usize> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.contains(mark))
        .map(|(i, _)| i + 1)
        .collect();
    assert_eq!(lines.len(), 1, "{mark}");
    lines[0]
}

/// `CF Log` is written by `Approve` only through the `PostCode()` arm: `writes-table` is not
/// `no` (rule A) and not `yes` (no code write).
#[test]
fn a_write_only_through_an_arm_is_never_no() {
    let t = ws();
    let v = prove(
        &t.path().join("ws"),
        "CF Approver.Approve",
        "writes-table:CF Log",
        None,
    );
    assert_conditional(&v, "writes-table");
}

/// Buttons that hand a parcel to `Route`, which puts it on hold or calls the dispatcher.
const BUTTONS: &str = "codeunit 52893 \"CF Buttons\"
{
    procedure HoldNow()
    begin
        Route(true);
    end;

    procedure HoldOn()
    begin
        PassOn(true);
    end;

    procedure ReleaseNow()
    begin
        PassOn(false);
    end;

    procedure Asked()
    var
        OnHold: Boolean;
    begin
        OnHold := true;
        Ask(OnHold);
        Route(OnHold);
    end;

    procedure SetAgain()
    begin
        Overrule(true);
    end;

    local procedure Overrule(OnHold: Boolean)
    begin
        OnHold := false;
        Route(OnHold);
    end;

    local procedure Ask(var OnHold: Boolean)
    begin
        OnHold := false;
    end;

    procedure EachOne()
    var
        Flags: List of [Boolean];
    begin
        InEach(true, Flags);
    end;

    local procedure InEach(OnHold: Boolean; Flags: List of [Boolean])
    begin
        foreach OnHold in Flags do
            Route(OnHold);
    end;

    procedure Counted()
    begin
        InFor(true);
    end;

    local procedure InFor(OnHold: Boolean)
    begin
        for OnHold := false to true do
            Route(OnHold);
    end;

    procedure Evaluated()
    begin
        ByEvaluate(true);
    end;

    local procedure ByEvaluate(OnHold: Boolean)
    begin
        if Evaluate(OnHold, 'false') then
            Route(OnHold);
    end;

    procedure Cleared()
    begin
        ByClear(true);
    end;

    local procedure ByClear(OnHold: Boolean)
    begin
        Clear(OnHold);
        Route(OnHold);
    end;

    procedure Listed()
    var
        Flags: List of [Boolean];
    begin
        FromList(true, Flags);
    end;

    local procedure FromList(OnHold: Boolean; Flags: List of [Boolean])
    begin
        if Flags.Get(1, OnHold) then
            Route(OnHold);
    end;

    procedure Looked()
    var
        Flags: Dictionary of [Integer, Boolean];
    begin
        FromDictionary(true, Flags);
    end;

    local procedure FromDictionary(OnHold: Boolean; Flags: Dictionary of [Integer, Boolean])
    begin
        if Flags.Get(1, OnHold) then
            Route(OnHold);
    end;

    procedure Streamed()
    var
        S: InStream;
    begin
        FromStream(true, S);
    end;

    local procedure FromStream(OnHold: Boolean; S: InStream)
    begin
        S.Read(OnHold);
        Route(OnHold);
    end;

    procedure EachWrites()
    var
        Flags: List of [Boolean];
    begin
        WriteEach(true, Flags);
    end;

    local procedure WriteEach(Quiet: Boolean; Flags: List of [Boolean])
    begin
        foreach Quiet in Flags do
            WriteUnless(Quiet);
    end;

    procedure CountWrites()
    begin
        WriteCounted(true);
    end;

    local procedure WriteCounted(Quiet: Boolean)
    begin
        for Quiet := false to true do
            WriteUnless(Quiet);
    end;

    local procedure WriteUnless(Quiet: Boolean)
    var
        Log: Record \"CF Log\";
    begin
        if not Quiet then
            Log.Insert();
    end;

    local procedure PassOn(OnHold: Boolean)
    begin
        Route(OnHold);
    end;

    local procedure Route(OnHold: Boolean)
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        if OnHold then
            Clear(V)
        else
            Handling.ExecuteResponse(V, StepInstance, V);
    end;
}

codeunit 52808 \"CF Outer\"";

pub(super) fn buttons_ws() -> tempfile::TempDir {
    ws_with(&[("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", BUTTONS)])
}

/// A button that only puts on hold never runs the workflow: its literal `true` closes the branch
/// that calls the dispatcher, also through a routine that passes the value on, so no conditional row
/// blocks its `no`. Its twin that releases has one, and so has every caller whose value is
/// not known: one a helper sets by `var`, and a parameter the routine sets itself.
///
/// Breaks: the walk to the dispatcher without its guards -> `HoldNow` is `unknown`; closing on
/// a value not known (`param_guard::across_edge`) -> `Asked` is `no`.
#[test]
fn a_button_that_only_holds_has_no_conditional_row() {
    let t = buttons_ws();
    let w = t.path().join("ws");
    let ask = |r: &str| prove(&w, &format!("CF Buttons.{r}"), "writes-table:CF Log", None);
    for holds in ["HoldNow", "HoldOn"] {
        let v = ask(holds);
        assert_eq!(answer(&v), "no", "{holds}: {:?}", blocker_kinds(&v));
    }
    for releases in ["ReleaseNow", "Asked", "SetAgain"] {
        assert_conditional(&ask(releases), releases);
    }
}

/// Every way AL changes a by-value Boolean parameter without an assignment (each compiles, alc
/// 18.0.41): a `foreach` variable, a `for` counter, and a platform method's `var` argument. The
/// caller's literal says nothing of the changed value, so it closes no way: neither to the
/// workflow nor to a write in code. (`+=` takes no Boolean, `:=` is no expression, and a page
/// field cannot show a parameter: the compiler refuses all three.)
///
/// Break: `param_guard::frame_guards` without the loop variables -> `EachOne` is `no`.
#[test]
fn a_flag_the_routine_changes_without_an_assignment_closes_no_way() {
    let t = buttons_ws();
    let w = t.path().join("ws");
    let ask = |r: &str| prove(&w, &format!("CF Buttons.{r}"), "writes-table:CF Log", None);
    let mut wrong = Vec::new();
    for r in [
        "EachOne",
        "Counted",
        "Evaluated",
        "Cleared",
        "Listed",
        "Looked",
        "Streamed",
    ] {
        let v = ask(r);
        let kinds = blocker_kinds(&v);
        // The workflow alone blocks the `no`: nothing about the flag itself does.
        let by_workflow = !kinds.is_empty() && kinds.iter().all(|k| k == "configured-dispatch");
        if answer(&v) != "unknown" || !by_workflow {
            wrong.push((r, answer(&v).to_string(), kinds));
        }
    }
    for r in ["EachWrites", "CountWrites"] {
        let v = ask(r);
        if answer(&v) != "yes" {
            wrong.push((r, answer(&v).to_string(), blocker_kinds(&v)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The arm's `Commit()`: `commits-on-success-path` is no MUST `yes` (rule B) and no `no`
/// (rule A); `may-commit` is not `no`.
#[test]
fn a_commit_only_in_an_arm_is_neither_a_must_yes_nor_a_no() {
    let t = ws();
    let w = t.path().join("ws");
    let v = prove(&w, "CF Approver.Approve", "commits-on-success-path", None);
    assert_conditional(&v, "commits-on-success-path");
    let v = prove(&w, "CF Approver.Approve", "may-commit", None);
    assert_conditional(&v, "may-commit");
}

/// `CF Mixed2.Mixed2Root` modifies `CF Log` by code; the arm's insert of it stays a
/// conditional row (op identity). The code answer stands: `yes`, as before.
#[test]
fn a_code_write_keeps_its_code_answer_beside_a_conditional_one() {
    let t = ws();
    let w = t.path().join("ws");
    // The precondition, stated: a conditional insert of `CF Log` beside the code modify.
    let (base, entries) = digest(&w, &["Mixed2Root"]);
    let e = entry(&base, &entries, "Mixed2Root");
    assert_eq!(
        cond(e, "DB_INSERT")
            .iter()
            .filter(|c| c.resource_display.as_deref() == Some("CF Log"))
            .count(),
        1,
        "{:?}",
        e.conditional
    );
    let v = prove(&w, "CF Mixed2.Mixed2Root", "writes-table:CF Log", None);
    assert_eq!(answer(&v), "yes", "{:?}", blocker_kinds(&v));
}

/// F3: a filtered question (`--op Insert`) answers over code sites only (the arm's insert is
/// no matching site: never a code `yes`), and the conditional row still blocks its `no`.
#[test]
fn a_filtered_question_keeps_rule_a() {
    let t = ws();
    let slice = SliceRequest::of(
        "writes-table:CF Log",
        None,
        None,
        Some("Insert"),
        None,
        None,
    )
    .unwrap();
    let v = prove(
        &t.path().join("ws"),
        "CF Approver.Approve",
        "writes-table:CF Log",
        slice,
    );
    assert_conditional(&v, "writes-table --op Insert");
}

/// F3: `commit-between` from `CF Between.BetweenRoot`'s insert to its modify, around its call of
/// the dispatcher whose arm commits: the code walk finds no commit between them (never a
/// code `yes`), and the conditional commit blocks the `no`.
#[test]
fn commit_between_keeps_rule_a() {
    let t = ws();
    let after = format!("Callers.al:{}", line_of(t.path(), "// SITE-A"));
    let before = format!("Callers.al:{}", line_of(t.path(), "// SITE-B"));
    let slice = SliceRequest::commit_between(Some(&after), Some(&before), false, None).unwrap();
    let v = prove(
        &t.path().join("ws"),
        "CF Between.BetweenRoot",
        "commit-between",
        Some(slice),
    );
    assert_conditional(&v, "commit-between");
}

/// Filtered questions asked together read one tree through one set of walks
/// (`prove_slice::SliceWalks`), and each answers as it does alone, byte for byte: whatever root,
/// kind and filters came before it, with and without `--closed-world` and
/// `--assume-no-dependents`, first forward and then backward.
///
/// Break: the walk over every edge given out as the code walk once it is built fails it.
#[test]
fn filtered_questions_asked_together_answer_as_alone() {
    const WRITES: &str = "writes-table:CF Log";
    let t = ws();
    let after = format!("Callers.al:{}", line_of(t.path(), "// SITE-A"));
    let before = format!("Callers.al:{}", line_of(t.path(), "// SITE-B"));
    let between = SliceRequest::commit_between(Some(&after), Some(&before), false, None).unwrap();
    let of = |question: &str, text: Option<&str>, op: Option<&str>, routes: Option<usize>| {
        let s = SliceRequest::of(question, text, None, op, None, routes);
        s.unwrap().expect("a filter")
    };
    // (root, question, filters, closed world, no dependents). `CF Both.Direct` crosses no
    // configured dispatch, the others do.
    let asked = [
        (
            "CF Both.Direct",
            WRITES,
            of(WRITES, None, Some("Insert"), None),
            false,
            false,
        ),
        (
            "CF Approver.Approve",
            WRITES,
            of(WRITES, None, Some("Insert"), None),
            false,
            false,
        ),
        (
            "CF Between.BetweenRoot",
            "commit-between",
            between,
            false,
            false,
        ),
        (
            "CF Approver.Approve",
            "throws-error",
            of("throws-error", Some("arm"), None, None),
            true,
            false,
        ),
        (
            "CF Between.BetweenRoot",
            WRITES,
            of(WRITES, None, Some("Modify"), Some(3)),
            false,
            true,
        ),
        (
            "CF Mixed2.Mixed2Root",
            WRITES,
            of(WRITES, None, Some("Modify"), None),
            true,
            true,
        ),
        (
            "CF Both.Direct",
            WRITES,
            of(WRITES, None, Some("Delete"), None),
            false,
            false,
        ),
    ];
    let inputs = inputs(&t.path().join("ws"));
    let jobs: Vec<_> = asked
        .iter()
        .map(|(root, question, slice, closed_world, no_dependents)| {
            crate::engine::l5::prove::ProveJob {
                detectors: crate::engine::l5::detectors::default_detectors(),
                inputs: &inputs,
                routine_selector: root,
                question_text: question,
                alsem_ver: "test",
                deterministic: true,
                single_app: false,
                closed_world: *closed_world,
                assume_no_dependents: *no_dependents,
                human: false,
                detail: true,
                out: None,
                slice: Some(slice.clone()),
                surface: Default::default(),
            }
        })
        .collect();
    type Ran = Result<crate::engine::l5::prove::ProveRunResult, String>;
    let text = |doc: crate::engine::batch::job::Doc| {
        let r = doc.one::<Ran>().unwrap().expect("an answer");
        assert_eq!(r.exit_code, 0, "{}", r.json_text);
        (r.json_text, r.human_text)
    };
    let alone: Vec<_> = jobs
        .iter()
        .map(|j| text(crate::engine::batch::run_doc(j)))
        .collect();
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    for _ in 0..2 {
        let batch: Vec<&dyn crate::engine::batch::job::Job> = order
            .iter()
            .map(|&i| &jobs[i] as &dyn crate::engine::batch::job::Job)
            .collect();
        let mut answered = 0;
        crate::engine::batch::drive(&batch, &mut |j, doc, _| {
            let i = order[j];
            assert_eq!(text(doc), alone[i], "{} {}", asked[i].0, asked[i].1);
            answered += 1;
            0
        });
        assert_eq!(answered, jobs.len());
        order.reverse();
    }
}

/// Part 1: an error and a message reached only through the arm (in `PostIt`) are conditional
/// rows of `Approve`'s digest entry, never code rows, and they block `throws-error`'s and
/// `reaches-ui`'s `no`.
#[test]
fn an_error_and_ui_only_through_an_arm_block_no() {
    let t = ws();
    let w = t.path().join("ws");
    let (base, entries) = digest(&w, &["Approve"]);
    let e = entry(&base, &entries, "Approve");
    for ty in ["ERROR_THROW", "UI_MESSAGE"] {
        assert!(
            e.effects.iter().all(|f| f.effect_type != ty),
            "{ty}: no code row"
        );
        let rows = cond(e, ty);
        assert_eq!(rows.len(), 1, "{ty}: {:?}", e.conditional);
        assert!(
            rows[0].configured_hop.is_some(),
            "{ty}: witnessed through the arm"
        );
    }
    let v = prove(&w, "CF Approver.Approve", "throws-error", None);
    assert_conditional(&v, "throws-error");
    let v = prove(&w, "CF Approver.Approve", "reaches-ui", None);
    assert_conditional(&v, "reaches-ui");
}

/// `PostIt` raises `OnAfterPostIt`, and only the arm calls it: `publishes-event` is not `no`.
#[test]
fn an_event_published_only_through_an_arm_blocks_no() {
    let t = ws();
    let v = prove(
        &t.path().join("ws"),
        "CF Approver.Approve",
        "publishes-event:OnAfterPostIt",
        None,
    );
    assert_conditional(&v, "publishes-event");
}

/// `WF Arm Log` is inserted only in the `DoNothingCode()` arm body, one routine into the
/// dependency, where query's index sees it: `touches` down is no code positive and no
/// absence (`unknown`, reason `configured-dispatch`), and `query effects` lists the insert
/// apart from its code rows.
#[test]
fn query_an_arm_only_table_is_neither_a_code_positive_nor_an_absence() {
    use crate::engine::l4::effect_query_cli::{
        Direction, run_query_effects_pipeline, run_query_touches_pipeline,
    };
    let t = ws();
    let i = inputs(&t.path().join("ws"));
    let r = run_query_touches_pipeline(
        &i,
        "WF Arm Log",
        Some("CF Approver.Approve"),
        Direction::Down,
        false,
        "test",
        true,
        false,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
    let down = &v["payload"]["down"];
    assert_eq!(down["touches"], false, "{down}");
    assert_ne!(down["absence"]["answer"], "no", "{down}");
    assert!(
        down["absence"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "configured-dispatch"),
        "{down}"
    );
    let r = run_query_effects_pipeline(&i, "CF Approver.Approve", "test", true, false).unwrap();
    let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
    let p = &v["payload"];
    let names = |rows: &serde_json::Value| -> Vec<String> {
        rows.as_array()
            .into_iter()
            .flatten()
            .map(|r| r.to_string())
            .filter(|s| s.contains("WF Arm Log"))
            .collect()
    };
    assert!(
        names(&p["effects"]).is_empty(),
        "no code row: {}",
        p["effects"]
    );
    assert_eq!(names(&p["conditional"]).len(), 1, "{}", p["conditional"]);
}

/// `query touches --table "Workflow Step Instance" --from "CF Approver.Approve" --direction
/// down`'s `down`: a table nothing touches and no conditional row names.
fn step_instance_down() -> serde_json::Value {
    step_instance_down_in(&ws())
}

/// [`step_instance_down`] in another edit of the fixture.
fn step_instance_down_in(t: &tempfile::TempDir) -> serde_json::Value {
    use crate::engine::l4::effect_query_cli::{Direction, run_query_touches_pipeline};
    let i = inputs(&t.path().join("ws"));
    let r = run_query_touches_pipeline(
        &i,
        "Workflow Step Instance",
        Some("CF Approver.Approve"),
        Direction::Down,
        false,
        "test",
        true,
        false,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
    v["payload"]["down"].clone()
}

/// Gap 2: `dependency-depth`'s `dependencyOperations` counts code operations: the
/// dispatcher's `WorkflowResponse.Get` (outside every arm), never its arm's two inserts.
#[test]
fn query_the_dependency_operations_count_leaves_out_an_arms_operations() {
    let down = step_instance_down();
    let depth: Vec<&serde_json::Value> = down["absence"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"] == "dependency-depth")
        .collect();
    assert_eq!(depth.len(), 1, "{down}");
    assert_eq!(depth[0]["dependencyOperations"], 1, "{down}");
}

/// Gap 2: the arm's `RecordRef` insert (a table not resolved) "may be" any table, but only
/// through the dispatch: for `Workflow Step Instance` it is no code count
/// (`tableNotResolved` 0) and it is the configured-dispatch reason, never a `no`.
#[test]
fn query_an_arm_only_unresolved_table_op_is_no_code_count() {
    let down = step_instance_down();
    assert_eq!(down["touches"], false, "{down}");
    assert_eq!(down["counts"]["tableNotResolved"], 0, "{down}");
    let reasons = down["absence"]["reasons"].as_array().unwrap();
    assert!(
        reasons.iter().all(|r| r["kind"] != "table-not-resolved"),
        "{down}"
    );
    assert!(
        reasons
            .iter()
            .any(|r| r["kind"] == "configured-dispatch" && r["operations"] == 1),
        "{down}"
    );
}

/// The same for a READ on a table not resolved in an arm: the rule does not look at the op.
#[test]
fn query_an_arms_read_on_an_unresolved_table_is_the_configured_reason() {
    let down = step_instance_down_in(&ws_with(&[(
        "dep/src/Workflow.al",
        "                    ArmRef.Insert();\n",
        "                    if ArmRef.FindFirst() then;\n",
    )]));
    assert_eq!(down["touches"], false, "{down}");
    assert_ne!(down["absence"]["answer"], "no", "{down}");
    let reasons = down["absence"]["reasons"].as_array().unwrap();
    assert!(
        reasons.iter().all(|r| r["kind"] != "table-not-resolved"),
        "{down}"
    );
    assert!(
        reasons
            .iter()
            .any(|r| r["kind"] == "configured-dispatch" && r["operations"] == 1),
        "{down}"
    );
}

/// Gap 2: `touches --field --from R --direction down` searches a routine R reaches only
/// through an arm, but its sites are `conditional`, never `down` (a code consumer of R's).
/// The control: `CF Both.Direct` calls `Target` by code, so the same site is `down`.
#[test]
fn query_field_a_consumer_only_through_an_arm_is_conditional() {
    use crate::engine::l4::effect_query_cli::{Direction, QueryJob};
    let t = ws();
    let i = inputs(&t.path().join("ws"));
    let scope_of_target = |from: &str| -> String {
        let job = QueryJob::touches(
            &i,
            "CF Log",
            Some(from),
            Direction::Down,
            false,
            "test",
            true,
            false,
        )
        .field(Some("Entry No."));
        let r = crate::engine::batch::run_doc(&job)
            .one::<Result<crate::engine::l4::effect_query_cli::QueryRunResult, String>>()
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
        let sites: Vec<&serde_json::Value> = v["payload"]["fieldTouches"]
            .as_array()
            .unwrap_or_else(|| panic!("{v}"))
            .iter()
            .filter(|s| s["routine"].to_string().contains("Target"))
            .collect();
        assert_eq!(sites.len(), 1, "{from}: {v}");
        sites[0]["scope"].as_str().unwrap().to_string()
    };
    assert_eq!(scope_of_target("CF Both.Direct"), "down");
    assert_eq!(scope_of_target("CF Approver.Approve"), "conditional");
}

/// The scopes of `ExecuteResponse`'s own uses of `field` of `table`, asked from `Approve` down.
fn dispatcher_field_scopes(ws: &Path, table: &str, field: &str) -> BTreeSet<String> {
    use crate::engine::l4::effect_query_cli::{Direction, QueryJob};
    let i = inputs(ws);
    let job = QueryJob::touches(
        &i,
        table,
        Some("CF Approver.Approve"),
        Direction::Down,
        false,
        "test",
        true,
        false,
    )
    .field(Some(field));
    let r = crate::engine::batch::run_doc(&job)
        .one::<Result<crate::engine::l4::effect_query_cli::QueryRunResult, String>>()
        .unwrap()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
    v["payload"]["fieldTouches"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .filter(|s| s["routine"].to_string().contains("ExecuteResponse"))
        .map(|s| s["scope"].as_str().unwrap().to_string())
        .collect()
}

/// The dispatcher's own field uses: one in an arm body is `conditional`, the one the `case`
/// itself reads on every dispatch stays `down`.
#[test]
fn query_field_the_dispatchers_own_use_in_an_arm_is_conditional() {
    let t = ws_with(&[(
        "dep/src/Workflow.al",
        "                    ArmLog.Insert();\n",
        "                    ArmLog.\"No.\" := 1;\n                    ArmLog.Insert();\n",
    )]);
    let scopes = |table, field| dispatcher_field_scopes(&t.path().join("ws"), table, field);
    let one = |s: &str| BTreeSet::from([s.to_string()]);
    assert_eq!(scopes("WF Arm Log", "No."), one("conditional"));
    assert_eq!(scopes("Workflow Response", "Function Name"), one("down"));
}

/// One row holds a field use in an arm's label and one in its body: the label's is code
/// (`down`), the body's `conditional`.
#[test]
fn query_field_a_label_and_its_body_on_one_row_are_told_apart() {
    let t = ws_with(&[(
        "dep/src/Workflow.al",
        "            DoNothingCode():\n",
        "            Format(ArmLog.\"No.\"): ArmLog.\"No.\" := 1;\n            DoNothingCode():\n",
    )]);
    assert_eq!(
        dispatcher_field_scopes(&t.path().join("ws"), "WF Arm Log", "No."),
        BTreeSet::from(["conditional".to_string(), "down".to_string()])
    );
}

/// [`ws`] with the dead-literal roots ([`LITERAL`], [`DEP_LITERAL`]).
fn literal_ws() -> tempfile::TempDir {
    ws_with(&[
        ("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", LITERAL),
        (
            "dep/src/Workflow.al",
            "table 52905 \"WF Arm Log\"",
            DEP_LITERAL,
        ),
    ])
}

/// D1 (a): `LitRoot`'s only code commit cannot run (a literal `false`), and the arm commits:
/// the commit is conditional. Never `yes` (the arm is no code route that keeps the dead row
/// alive) and never `no` (the dead row does not hide the arm's commit). `LitOnly`, without
/// the dispatcher: `no`.
#[test]
fn a_dead_code_row_hides_no_conditional_effect() {
    let t = literal_ws();
    let w = t.path().join("ws");
    let v = prove(&w, "CF Literal.LitOnly", "may-commit", None);
    assert_eq!(answer(&v), "no", "precondition: {:?}", blocker_kinds(&v));
    let v = prove(&w, "CF Literal.LitRoot", "may-commit", None);
    assert_conditional(&v, "may-commit");
    let (base, entries) = digest(&w, &["LitRoot"]);
    let e = entry(&base, &entries, "LitRoot");
    let rows = cond(e, "COMMIT");
    assert_eq!(rows.len(), 1, "{:?}", e.conditional);
    assert!(rows[0].dispatcher.is_some(), "witnessed: {rows:?}");
}

/// D1 (b): a hole that no code route can run, but the arm can, keeps its own blocker, and the
/// configured dispatch that leads to it is named beside it (rule A). No conditional effect
/// matches the question, so only the hole blocks the `no`.
#[test]
fn a_hole_behind_an_arm_keeps_its_blocker() {
    let t = ws_with(&[("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", HOLE)]);
    let w = t.path().join("ws");
    let question = "publishes-event:OnNever";
    let v = prove(&w, "CF Hole.HoleOnly", question, None);
    assert_eq!(answer(&v), "no", "precondition: {}", v["payload"]["result"]);
    let v = prove(&w, "CF Hole.HoleRoot", question, None);
    assert_eq!(answer(&v), "unknown");
    let blockers = v["payload"]["result"]["blockedBy"].as_array().unwrap();
    let line = line_of(t.path(), "// HOLE");
    let at_the_hole = |by_arm: bool| {
        blockers
            .iter()
            .filter(|b| {
                (b["kind"] == "configured-dispatch") == by_arm
                    && b["anchor"]["file"]
                        .as_str()
                        .is_some_and(|f| f.ends_with("Callers.al"))
                    && b["anchor"]["line"] == line
            })
            .count()
    };
    assert!(at_the_hole(false) > 0, "line {line}: {blockers:?}");
    assert_eq!(at_the_hole(true), 1, "line {line}: {blockers:?}");
}

/// `--closed-world` lifts the blockers of code that is not loaded, never the arm's: the routes
/// of a configured dispatch are loaded, and only the setup says which one runs.
#[test]
fn closed_world_keeps_rule_a() {
    let t = ws();
    let w = t.path().join("ws");
    for question in ["writes-table:CF Log", "may-commit"] {
        let v = prove_world(&w, "CF Approver.Approve", question, None, false, true);
        assert_conditional(&v, question);
    }
}

/// A `Codeunit.Run` of a variable in what an arm calls: the hole may hide any effect, so the
/// answer is not `no`, and both the hole and the dispatch that leads to it are named, with a
/// filter too. The control, the same root without it, is `no`; the same run by code names no
/// dispatch.
#[test]
fn a_dynamic_run_in_an_arm_blocks_no() {
    let question = "writes-table:Workflow Step Instance";
    let ask = |edits: &[(&str, &str, &str)], op: Option<&str>| {
        let t = edited(edits);
        let slice = SliceRequest::of(question, None, None, op, None, None).unwrap();
        prove(&t.path().join("ws"), "CF Approver.Approve", question, slice)
    };
    let in_the_arm = (
        "dep/src/Workflow.al",
        "    local procedure PostIt(var Variant: Variant)\n    begin\n",
        "    local procedure PostIt(var Variant: Variant)\n    var\n        Id: Integer;\n    begin\n        Codeunit.Run(Id);\n",
    );
    let by_code = (
        "dep/src/Workflow.al",
        "        WorkflowResponse: Record \"Workflow Response\";\n    begin\n",
        "        WorkflowResponse: Record \"Workflow Response\";\n        Id: Integer;\n    begin\n        Codeunit.Run(Id);\n",
    );
    for op in [None, Some("Insert")] {
        let v = ask(&[], op);
        assert_eq!(answer(&v), "no", "{op:?}: {:?}", blocker_kinds(&v));
        let v = ask(&[in_the_arm], op);
        assert_conditional(&v, "a dynamic run in an arm");
        let hole = |v: &serde_json::Value| {
            let kinds = blocker_kinds(v);
            assert!(
                kinds.iter().any(|k| k == "unresolved-callsite"),
                "{kinds:?}"
            );
        };
        hole(&v);
        let v = ask(&[by_code], op);
        assert_eq!(answer(&v), "unknown", "{op:?}");
        hole(&v);
        let kinds = blocker_kinds(&v);
        assert!(
            kinds.iter().all(|k| k != "configured-dispatch"),
            "{op:?}: {kinds:?}"
        );
    }
}

/// The unedited fixture with `arm` run in the `DoNothingCode()` arm (which holds no effect
/// there), and "WF Arm Log", a `RecordRef` and an empty codeunit for it to use.
fn arm_does(arm: &str) -> tempfile::TempDir {
    let arm = format!("                begin\n                    {arm}\n                end;\n");
    let more = format!(
        "codeunit 52913 \"WF Empty\"\n{{\n    trigger OnRun()\n    begin\n    end;\n}}\n\n{ARM_TABLE}"
    );
    edited(&[
        (
            "dep/src/Workflow.al",
            "codeunit 52904 \"Workflow Response Handling\"",
            &more,
        ),
        (
            "dep/src/Workflow.al",
            "        WorkflowResponse: Record \"Workflow Response\";\n",
            "        WorkflowResponse: Record \"Workflow Response\";\n        ArmLog: Record \"WF Arm Log\";\n        ArmRef: RecordRef;\n",
        ),
        (
            "dep/src/Workflow.al",
            "                DoNothing();\n",
            &arm,
        ),
    ])
}

/// What the code side of the cone knows apart, the arms' side has to know too (review r1): a
/// rename is a write of its table, on one not resolved too, and a checked run commits. The
/// controls: the same arm with a read, or an unchecked run, in its place.
#[test]
fn a_rename_and_a_checked_run_only_in_an_arm_block_no() {
    for (question, held, control) in [
        (
            "writes-table:WF Arm Log",
            "ArmLog.Rename(1);",
            "if ArmLog.Get(1) then;",
        ),
        (
            "writes-table:Workflow Step Instance",
            "ArmRef.Rename(1);",
            "if ArmRef.FindFirst() then;",
        ),
        (
            "may-commit",
            "if Codeunit.Run(Codeunit::\"WF Empty\") then;",
            "Codeunit.Run(Codeunit::\"WF Empty\");",
        ),
    ] {
        let ask = |arm: &str| {
            let t = arm_does(arm);
            prove(&t.path().join("ws"), "CF Approver.Approve", question, None)
        };
        let v = ask(control);
        assert_eq!(answer(&v), "no", "{control}: {:?}", blocker_kinds(&v));
        assert_conditional(&ask(held), held);
    }
}

/// The two as digest's conditional rows, named as their code rows are.
#[test]
fn a_rename_and_a_checked_run_only_in_an_arm_are_conditional_rows() {
    let rows = |arm: &str, ty: &str| -> Vec<(Option<String>, bool)> {
        let t = arm_does(arm);
        let (base, entries) = digest(&t.path().join("ws"), &["Approve"]);
        cond(entry(&base, &entries, "Approve"), ty)
            .iter()
            .map(|c| (c.resource_id.clone(), c.dispatcher.is_some()))
            .collect()
    };
    let renamed = rows("ArmLog.Rename(1);", "DB_MODIFY");
    assert_eq!(renamed.len(), 1, "{renamed:?}");
    assert!(renamed[0].1, "witnessed: {renamed:?}");
    assert_eq!(
        rows("if Codeunit.Run(Codeunit::\"WF Empty\") then;", "COMMIT"),
        [(Some("checked-run".to_string()), true)]
    );
}

/// ENG-345: an arm's only error is one a platform call raises for some values: the conditional
/// row says so. With an error known to be raised in the arm too, the row is that one's, though
/// the facts of a routine list the other first.
#[test]
fn an_error_for_some_values_only_in_an_arm_is_marked() {
    let row = |arm: &str| {
        let t = code_and_arm("", arm);
        let (base, entries) = digest(&t.path().join("ws"), &["Approve"]);
        let rows = cond(entry(&base, &entries, "Approve"), "ERROR_IMPLICIT");
        assert_eq!(rows.len(), 1, "{arm}: {rows:?}");
        (
            rows[0].resource_id.clone(),
            rows[0].resource_display.clone(),
        )
    };
    let (open, get) = ("ArmRef.Open(ArmLog.\"No.\");", "ArmLog.Get(1);");
    let some = |s: &str| Some(s.to_string());
    assert_eq!(row(open), (some("call-may-raise"), some("for some values")));
    assert_eq!(row(&format!("{open} {get}")), (None, None));
    assert_eq!(row(&format!("{get} {open}")), (None, None));

    // The code has only the uncertain one: the arm's known error is a row of its own, the arm's
    // uncertain one is not, and with a known one in the code neither is. `fingerprint` too.
    let both = |code: &str, arm: &str| {
        let t = code_and_arm(code, arm);
        let ws = t.path().join("ws");
        let (base, entries) = digest(&ws, &["Approve"]);
        let e = entry(&base, &entries, "Approve");
        let by_digest = cond(e, "ERROR_IMPLICIT")
            .iter()
            .map(|c| c.resource_id.clone())
            .collect::<Vec<_>>();
        let rid = e.routine_id.as_str();
        let by_fingerprint = super::configured_tree_tests::of_tree(&base, |tree| {
            let rows = crate::engine::l5::digest::conditional_by_root(tree, [rid].into_iter());
            let rows = rows.get(rid).into_iter().flatten();
            rows.filter(|c| c.effect_type == "ERROR_IMPLICIT")
                .map(|c| c.resource_id.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(by_digest, by_fingerprint, "{code} / {arm}");
        by_digest
    };
    assert_eq!(both(open, get), [None]);
    assert_eq!(both(open, open), [] as [Option<String>; 0]);
    assert_eq!(both(get, get), [] as [Option<String>; 0]);
}

/// sol r2 #1: an arm's `Commit()` under `[CommitBehavior(CommitBehavior::Error)]` is an error
/// there, as a code commit's row splits into a commit and an implicit error. Only in the arm,
/// `throws-error` is never `no`: `unknown` by the dispatch. The controls: the same routine
/// without the attribute (`no`), and run by code (an answer of its own, no dispatch).
#[test]
fn a_commit_under_commit_behavior_error_only_in_an_arm_blocks_no_on_throws_error() {
    let with = |attribute: &str| {
        format!(
            "{attribute}    procedure ErrCommit()\n    begin\n        Commit();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnKind()"
        )
    };
    let ask = |code: &str, arm: &str, attribute: &str| {
        let more = with(attribute);
        let t = code_and_arm_with(
            code,
            arm,
            &[(
                DEP,
                "    [IntegrationEvent(false, false)]\n    procedure OnKind()",
                &more,
            )],
        );
        let v = prove(
            &t.path().join("ws"),
            "CF Approver.Approve",
            "throws-error",
            None,
        );
        let by_dispatch = blocker_kinds(&v).iter().any(|k| k == "configured-dispatch");
        (answer(&v).to_string(), by_dispatch)
    };
    const ERROR: &str = "    [CommitBehavior(CommitBehavior::Error)]\n";
    assert_eq!(
        ask("", "Empty.ErrCommit();", ERROR),
        ("unknown".to_string(), true)
    );
    assert_eq!(
        ask("", "Empty.ErrCommit();", ""),
        ("no".to_string(), false),
        "no attribute"
    );
    let (by_code, by_dispatch) = ask("Empty.ErrCommit();", "DoNothing();", ERROR);
    assert_ne!(by_code, "no", "by code");
    assert!(!by_dispatch, "by code");
    // ENG-1323: an ordinary commit in the code says nothing of the arm's error.
    assert_eq!(
        ask("Commit();", "Empty.ErrCommit();", ERROR),
        ("unknown".to_string(), true),
        "the code commits too"
    );
    for (arm, attribute) in [("Empty.ErrCommit();", ""), ("DoNothing();", ERROR)] {
        assert_eq!(
            ask("Commit();", arm, attribute),
            ("no".to_string(), false),
            "the code commits too: {arm} {attribute}"
        );
    }
}

/// ENG-1323: a call reaches one of a procedure's `#if` copies. Copies that return different types
/// have different ids, so the other copy's `CommitBehavior::Error` counts by the name.
#[test]
fn a_commit_behavior_of_another_builds_copy_may_be_an_error() {
    const ERROR: &str = "    [CommitBehavior(CommitBehavior::Error)]\n";
    const IGNORE: &str = "    [CommitBehavior(CommitBehavior::Ignore)]\n";
    for (one, other, want) in [
        (ERROR, "", "unknown"),
        (ERROR, IGNORE, "unknown"),
        (
            "    [CommitBehavior(CommitBehavior::\"Error\")]\n",
            "",
            "unknown",
        ),
        (
            "    [CommitBehavior(commitbehavior::ERROR)]\n",
            "",
            "unknown",
        ),
        (
            "    [CommitBehavior(\"CommitBehavior\"::Error)]\n",
            "",
            "unknown",
        ),
        ("", IGNORE, "no"),
        ("", "", "no"),
    ] {
        let copies = format!(
            "#if NIGHT\n{one}    procedure Twice(): Boolean\n    begin\n        Commit();\n    end;\n#else\n{other}    procedure Twice()\n    begin\n        Commit();\n    end;\n#endif\n\n    [IntegrationEvent(false, false)]\n    procedure OnKind()"
        );
        for code in ["", "Commit();"] {
            let t = code_and_arm_with(
                code,
                "Empty.Twice();",
                &[(
                    DEP,
                    "    [IntegrationEvent(false, false)]\n    procedure OnKind()",
                    &copies,
                )],
            );
            let v = prove(
                &t.path().join("ws"),
                "CF Approver.Approve",
                "throws-error",
                None,
            );
            let kinds = blocker_kinds(&v);
            assert_eq!(answer(&v), want, "{one}/{other}/{code}: {kinds:?}");
        }
    }
}

/// ENG-1323: `CommitBehavior::Ignore` raises no error, so an arm's commit that is ignored in every
/// build is no way to one. Any other declaration on the way keeps `unknown`, whichever is the
/// outer one; so does an error that is none of the commit's. An `Error` elsewhere counts nowhere.
#[test]
fn an_ignored_commit_in_an_arm_is_no_error() {
    const IGNORE: &str = "    [CommitBehavior(CommitBehavior::Ignore)]\n";
    const ERROR: &str = "    [CommitBehavior(CommitBehavior::Error)]\n";
    let build = |then: &str, other: &str| format!("#if NIGHT\n{then}#else\n{other}#endif\n");
    let elsewhere = format!(
        "codeunit 52805 \"CF Direct\"\n{{\n{ERROR}    procedure Elsewhere()\n    begin\n        Commit();\n    end;\n\n"
    );
    let run = "Empty.Outer();";
    let mut wrong = Vec::new();
    for (name, outer, inner, arm, want) in [
        ("ignored", "", IGNORE, run, "no"),
        ("ignored twice", IGNORE, IGNORE, run, "no"),
        ("error outside", ERROR, IGNORE, run, "unknown"),
        ("error inside", IGNORE, ERROR, run, "unknown"),
        ("one build ignores", "", &build(IGNORE, ""), run, "unknown"),
        (
            "a value per build",
            "",
            &build(ERROR, IGNORE),
            run,
            "unknown",
        ),
        (
            "another error behind it",
            "",
            IGNORE,
            "Empty.Shut();",
            "unknown",
        ),
        (
            "a write, no run",
            "",
            IGNORE,
            "if ArmLog.Insert() then; Empty.Outer();",
            "no",
        ),
        (
            "a checked run",
            "",
            IGNORE,
            "if ArmLog.Insert() then; Empty.Outer(); if Codeunit.Run(Codeunit::\"WF Empty\") then;",
            "unknown",
        ),
    ] {
        let procedures = format!(
            "{outer}    procedure Outer()\n    begin\n        Inner();\n    end;\n\n{inner}    procedure Inner()\n    begin\n        Commit();\n    end;\n\n{IGNORE}    procedure Shut()\n    begin\n        Commit();\n        Error('Shut');\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnKind()"
        );
        for code in ["", "Commit();"] {
            let t = code_and_arm_with(
                code,
                arm,
                &[
                    (
                        DEP,
                        "    [IntegrationEvent(false, false)]\n    procedure OnKind()",
                        &procedures,
                    ),
                    (
                        "ws/src/Callers.al",
                        "codeunit 52805 \"CF Direct\"\n{\n",
                        &elsewhere,
                    ),
                ],
            );
            let v = prove(
                &t.path().join("ws"),
                "CF Approver.Approve",
                "throws-error",
                None,
            );
            if answer(&v) != want {
                wrong.push(format!(
                    "{name}, code {code:?}: {} {:?}",
                    answer(&v),
                    blocker_kinds(&v)
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-1323: an arm's ignored commit is no error, but a procedure without a body in the same arm
/// (its app has symbols only) may raise one.
#[test]
fn a_procedure_without_a_body_beside_an_ignored_commit_may_raise() {
    use crate::engine::l5::test_support::write_fixture_symbol_only_dep;
    use crate::program::model::calls::CallTarget;
    for (call, want) in [("", "no"), ("Lib.Write();", "unknown")] {
        let subscriber = format!(
            "codeunit 52805 \"CF Direct\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"WF Empty\", 'OnKind', '', false, false)]\n    local procedure HandleKind()\n    var\n        Lib: Codeunit \"Dep Rec Lib\";\n    begin\n        {call}\n    end;\n\n    [CommitBehavior(CommitBehavior::Error)]\n    procedure Elsewhere()\n    begin\n        Commit();\n    end;\n\n"
        );
        let t = code_and_arm_with(
            "",
            "Empty.Ignored();",
            &[
                (
                    DEP,
                    "    [IntegrationEvent(false, false)]\n    procedure OnKind()",
                    "    [CommitBehavior(CommitBehavior::Ignore)]\n    procedure Ignored()\n    begin\n        Commit();\n        OnKind();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnKind()",
                ),
                (
                    "ws/src/Callers.al",
                    "codeunit 52805 \"CF Direct\"\n{\n",
                    &subscriber,
                ),
                (
                    "ws/app.json",
                    "\"dependencies\": [",
                    "\"dependencies\": [{\"id\": \"bbbb1604-0000-0000-0000-000000000160\", \"name\": \"XRec\", \"publisher\": \"probe\", \"version\": \"1.0.0.0\"},",
                ),
            ],
        );
        let ws = t.path().join("ws");
        let other = tempfile::tempdir().unwrap();
        write_fixture_symbol_only_dep(other.path());
        let package = ".alpackages/probe_XRec_1.0.0.0.app";
        std::fs::create_dir_all(ws.join(".alpackages")).unwrap();
        std::fs::copy(other.path().join(package), ws.join(package)).unwrap();
        let v = prove(&ws, "CF Approver.Approve", "throws-error", None);
        let kinds = blocker_kinds(&v);
        assert_eq!(answer(&v), want, "{call}: {kinds:?}");
        // The called procedure is known, only its body is not: else this would test a lost call.
        let base = super::build_cross_app_base(&WorkspaceInputs::read(&ws, &Default::default()))
            .unwrap_or_else(|_| panic!("cross-app base"));
        let model = &base.resolved;
        let write = (model.workspace.routines.iter()).find(|r| r.name == "Write");
        let write = write.expect("Write is a row of the model");
        assert!(!write.body_available);
        let to = CallTarget::One(write.id.clone());
        let calls = model.calls.kept_edges();
        let calls = calls.iter().filter(|e| e.target == to).count();
        assert_eq!(calls, usize::from(!call.is_empty()), "{call}");
    }
}

/// ENG-1323: the arm's commit that `[CommitBehavior(CommitBehavior::Error)]` turns into an error
/// is one conditional row, whether the code does not commit, commits, or commits where it is
/// ignored. `fingerprint` too. The arm's other error has its own row where code has none.
#[test]
fn the_error_of_an_arms_commit_is_one_row_whatever_the_code_commits() {
    const PROCEDURES: &str = "    [CommitBehavior(CommitBehavior::Error)]\n    procedure ErrCommit()\n    begin\n        Commit();\n    end;\n\n    [CommitBehavior(CommitBehavior::Ignore)]\n    procedure Ignored()\n    begin\n        Commit();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnKind()";
    for (arm, want) in [
        ("Empty.ErrCommit();", 1),
        ("Empty.ErrCommit(); ArmLog.Get(1);", 2),
    ] {
        for code in ["", "Commit();", "Empty.Ignored();"] {
            let t = code_and_arm_with(
                code,
                arm,
                &[(
                    DEP,
                    "    [IntegrationEvent(false, false)]\n    procedure OnKind()",
                    PROCEDURES,
                )],
            );
            let (base, entries) = digest(&t.path().join("ws"), &["Approve"]);
            let e = entry(&base, &entries, "Approve");
            assert_eq!(cond(e, "ERROR_IMPLICIT").len(), want, "{code} / {arm}");
            let rid = e.routine_id.as_str();
            let by_fingerprint = super::configured_tree_tests::of_tree(&base, |tree| {
                let rows = crate::engine::l5::digest::conditional_by_root(tree, [rid].into_iter());
                let rows = rows.get(rid).into_iter().flatten();
                rows.filter(|c| c.effect_type == "ERROR_IMPLICIT").count()
            });
            assert_eq!(by_fingerprint, want, "fingerprint: {code} / {arm}");
        }
    }
}

/// The unedited fixture with `code` run by the dispatcher before its `case`, and `arm` in its
/// `DoNothingCode()` arm; `PostIt` raises nothing, so no other arm holds an effect of a table,
/// a commit, an error or UI.
fn code_and_arm(code: &str, arm: &str) -> tempfile::TempDir {
    code_and_arm_with(code, arm, &[])
}

const DEP: &str = "dep/src/Workflow.al";

/// [`code_and_arm`] with more edits, applied last.
fn code_and_arm_with(code: &str, arm: &str, more: &[(&str, &str, &str)]) -> tempfile::TempDir {
    let arm = format!("                begin\n                    {arm}\n                end;\n");
    let before = format!("        OnBeforeExecuteResponse(Variant);\n        {code}\n");
    let empty = format!(
        "codeunit 52913 \"WF Empty\"\n{{\n    trigger OnRun()\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnKind()\n    begin\n    end;\n}}\n\n{ARM_TABLE}"
    );
    let mut edits = vec![
        (
            DEP,
            "codeunit 52904 \"Workflow Response Handling\"",
            empty.as_str(),
        ),
        (
            DEP,
            "        WorkflowResponse: Record \"Workflow Response\";\n",
            "        WorkflowResponse: Record \"Workflow Response\";\n        ArmLog: Record \"WF Arm Log\";\n        ArmRef: RecordRef;\n        Empty: Codeunit \"WF Empty\";\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n        ArmFile: File;\n        Dlg: Dialog;\n        Txt: Text;\n",
        ),
        (
            DEP,
            "        OnBeforeExecuteResponse(Variant);\n",
            before.as_str(),
        ),
        (DEP, "                DoNothing();\n", arm.as_str()),
        (DEP, "        OnAfterPostIt();\n", ""),
    ];
    edits.extend_from_slice(more);
    edited(&edits)
}

/// [`code_and_arm`] where row `i` of [`KINDS`] is the procedure `WF Kinds.K{i}` of the
/// dependency, run by the dispatcher's code for each of `code` and in its arm for each of
/// `arm`. In every variant the workspace's `CF Kinds.R{i}` calls `K{i}` by code (each row's
/// code answer, and what keeps `WF Kinds` and the event it raises in the program).
fn kinds_ws(code: &[usize], arm: &[usize]) -> tempfile::TempDir {
    let calls = |rows: &[usize], none: &str| {
        if rows.is_empty() {
            return none.to_string();
        }
        let calls: Vec<String> = rows.iter().map(|i| format!("Kinds.K{i}();")).collect();
        calls.join(" ")
    };
    let procs: String = KINDS
        .iter()
        .enumerate()
        .map(|(i, k)| {
            format!(
                "\n    procedure K{i}()\n    begin\n        {}\n    end;\n",
                k.does
            )
        })
        .collect();
    let dep = format!(
        "codeunit 52914 \"WF Kinds\"\n{{\n    var\n        ArmLog: Record \"WF Arm Log\";\n        ArmRef: RecordRef;\n        Empty: Codeunit \"WF Empty\";\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n        ArmFile: File;\n        Dlg: Dialog;\n        Txt: Text;\n{procs}}}\n\ncodeunit 52913 \"WF Empty\""
    );
    let roots: String = (0..KINDS.len())
        .map(|i| format!("\n    procedure R{i}()\n    var\n        Kinds: Codeunit \"WF Kinds\";\n    begin\n        Kinds.K{i}();\n    end;\n"))
        .collect();
    let ws = format!("codeunit 52896 \"CF Kinds\"\n{{{roots}}}\n\ncodeunit 52808 \"CF Outer\"");
    code_and_arm_with(
        &calls(code, ""),
        &calls(arm, "DoNothing();"),
        &[
            // Before `WF Kinds` comes in: its globals have the same line.
            (
                DEP,
                "        ArmLog: Record \"WF Arm Log\";\n",
                "        ArmLog: Record \"WF Arm Log\";\n        Kinds: Codeunit \"WF Kinds\";\n",
            ),
            (DEP, "codeunit 52913 \"WF Empty\"", &dep),
            ("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", &ws),
        ],
    )
}

/// One row of [`KINDS`].
struct Kind {
    op: &'static str,
    kind: &'static str,
    /// A statement that does it.
    does: &'static str,
    /// The prove question that asks about it, and the answer when code does it (a write on a
    /// table not resolved may be any table: `unknown`). `None`: no question asks about the kind,
    /// so its digest row is all there is to check.
    question: Option<Question>,
    /// The other effect types the statement makes.
    also: &'static [&'static str],
}

/// A prove question and its answer by code.
#[derive(Clone, Copy)]
struct Question {
    text: &'static str,
    by_code: &'static str,
}

const fn row(op: &'static str, kind: &'static str, does: &'static str) -> Kind {
    Kind {
        op,
        kind,
        does,
        question: None,
        also: &[],
    }
}

impl Kind {
    const fn asks(self, text: &'static str, by_code: &'static str) -> Self {
        Self {
            question: Some(Question { text, by_code }),
            ..self
        }
    }

    const fn also(self, also: &'static [&'static str]) -> Self {
        Self { also, ..self }
    }

    /// Its effect type. A read has no type of its own: it is an effect only under
    /// `--include-reads`.
    fn ty(&self) -> &'static str {
        crate::engine::l5::digest::effect_type_of_op(self.op, self.kind).unwrap_or("DB_READ")
    }
}

const WRITES: &str = "writes-table:WF Arm Log";

/// Every effect kind the extractor emits, as (op, resource kind).
#[rustfmt::skip]
const KINDS: &[Kind] = &[
    row("insert", "table", "if ArmLog.Insert() then;").asks(WRITES, "yes"),
    row("modify", "table", "if ArmLog.Modify() then;").asks(WRITES, "yes"),
    row("delete", "table", "if ArmLog.Delete() then;").asks(WRITES, "yes"),
    row("rename", "table", "if ArmLog.Rename(1) then;").asks(WRITES, "yes"),
    row("insert", "table", "if ArmRef.Insert() then;").asks(WRITES, "unknown"),
    row("modify", "table", "if ArmRef.Modify() then;").asks(WRITES, "unknown"),
    row("delete", "table", "if ArmRef.Delete() then;").asks(WRITES, "unknown"),
    row("rename", "table", "if ArmRef.Rename(1) then;").asks(WRITES, "unknown"),
    row("read", "table", "if ArmLog.FindFirst() then;"),
    row("read", "table", "if ArmRef.FindFirst() then;"),
    row("commit", "transaction", "Commit();").asks("may-commit", "yes"),
    row("commit", "transaction", "if Codeunit.Run(Codeunit::\"WF Empty\") then;").asks("may-commit", "yes"),
    row("publish", "event", "Empty.OnKind();").asks("publishes-event:OnKind", "yes"),
    row("send", "http", "Client.Get('https://example.com', Response);"),
    row("write-blob", "file", "ArmFile.Create('x');"),
    row("start", "background", "TaskScheduler.CreateTask(Codeunit::\"WF Empty\", 0);"),
    row("log", "telemetry", "Session.LogMessage('X1', 'x', Verbosity::Normal, DataClassification::SystemMetadata, TelemetryScope::All, 'a', 'b');"),
    row("store-read", "isolated-storage", "if IsolatedStorage.Contains('k') then;"),
    row("store-write", "isolated-storage", "if IsolatedStorage.Set('k', 'v') then;"),
    row("store-delete", "isolated-storage", "if IsolatedStorage.Delete('k') then;"),
    row("error-throw", "error", "Error('e');").asks("throws-error", "yes").also(&["UI_ERROR"]),
    row("error-implicit", "error", "ArmLog.Get(1);").asks("throws-error", "yes").also(&["DB_READ"]),
    // `reaches-ui` leaves an `Error` to `throws-error`.
    row("ui-error", "ui", "Error('e');").asks("throws-error", "yes").also(&["ERROR_THROW"]),
    row("ui-message", "ui", "Message('m');").asks("reaches-ui", "yes"),
    row("ui-confirm", "ui", "if Confirm('c') then;").asks("reaches-ui", "yes"),
    row("ui-window-open", "ui", "if StrMenu('a,b') = 1 then;").asks("reaches-ui", "yes"),
    row("ui-file-dialog", "ui", "if Upload('a', 'b', 'c', 'd', Txt) then;").asks("reaches-ui", "yes"),
    row("ui-progress", "ui", "Dlg.Open('x');").asks("reaches-ui", "yes"),
    row("open", "ui", "Hyperlink('https://example.com');").asks("reaches-ui", "yes"),
];

/// [`KINDS`]' row numbers in groups that can share one arm: no two rows of a group make an
/// effect of one type or answer one question, so each row's row and answer are its own.
fn arm_groups() -> Vec<Vec<usize>> {
    let types = |k: &Kind| std::iter::once(k.ty()).chain(k.also.iter().copied());
    let clash = |a: &Kind, b: &Kind| {
        types(a).any(|t| types(b).any(|u| t == u))
            || matches!((a.question, b.question), (Some(p), Some(q)) if p.text == q.text)
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, k) in KINDS.iter().enumerate() {
        match groups
            .iter_mut()
            .find(|g| !g.iter().any(|&j| clash(k, &KINDS[j])))
        {
            Some(g) => g.push(i),
            None => groups.push(vec![i]),
        }
    }
    groups
}

/// Every row of [`KINDS`], done only in an arm: one conditional digest row more than without
/// it, and its question answers `unknown` by the configured dispatch, never `no`. The controls:
/// without it the question answers `no`, and done by code it is a code row and no conditional one.
#[test]
fn every_effect_kind_only_in_an_arm_is_a_conditional_row_and_blocks_no() {
    use crate::engine::l4::capability_cone::FACT_KINDS;
    use crate::engine::l5::digest::effect_type_of_op;
    use std::collections::BTreeMap;

    // The table has a row for exactly the extractor's kinds that have an effect row.
    let rows_of: BTreeSet<(&str, &str)> = KINDS.iter().map(|r| (r.op, r.kind)).collect();
    let listed: BTreeSet<(&str, &str)> = FACT_KINDS
        .iter()
        .filter(|k| k.2.is_none())
        .map(|k| (k.0, k.1))
        .collect();
    let missing: Vec<_> = listed.difference(&rows_of).collect();
    assert!(missing.is_empty(), "FACT_KINDS without a row: {missing:?}");
    let unlisted: Vec<_> = rows_of.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "a row, but no effect in FACT_KINDS: {unlisted:?}"
    );
    let wrong: Vec<_> = FACT_KINDS
        .iter()
        .filter(|k| k.2.is_some() && effect_type_of_op(k.0, k.1).is_some())
        .collect();
    assert!(
        wrong.is_empty(),
        "FACT_KINDS says no effect row, digest has one: {wrong:?}"
    );

    // Per effect type of the table: (conditional rows, whether there is a code row) at `Approve`.
    type Rows = BTreeMap<&'static str, (Vec<(Option<String>, bool)>, bool)>;
    let rows = |t: &tempfile::TempDir| -> Rows {
        let (base, entries) = digest(&t.path().join("ws"), &["Approve"]);
        let e = entry(&base, &entries, "Approve");
        KINDS
            .iter()
            .map(|k| {
                let ty = k.ty();
                let conditional = cond(e, ty)
                    .iter()
                    .map(|c| (c.resource_display.clone(), c.dispatcher.is_some()))
                    .collect();
                (
                    ty,
                    (conditional, e.effects.iter().any(|f| f.effect_type == ty)),
                )
            })
            .collect()
    };
    let ask = |t: &tempfile::TempDir, routine: &str, question: &str| {
        let v = prove(&t.path().join("ws"), routine, question, None);
        let by_dispatch = blocker_kinds(&v).iter().any(|k| k == "configured-dispatch");
        (answer(&v).to_string(), by_dispatch)
    };
    const ROOT: &str = "CF Approver.Approve";
    let all: Vec<usize> = (0..KINDS.len()).collect();
    let plain = kinds_ws(&[], &[]);
    let before = rows(&plain);
    let code = rows(&kinds_ws(&all, &[]));
    let mut without: BTreeMap<&str, (String, bool)> = BTreeMap::new();
    let mut wrong: Vec<String> = Vec::new();
    for group in arm_groups() {
        let in_arm = kinds_ws(&[], &group);
        let arm = rows(&in_arm);
        for i in group {
            let k = &KINDS[i];
            let ty = k.ty();
            let mut check = |ok: bool, what: String| {
                if !ok {
                    wrong.push(format!("{}/{} `{}`: {what}", k.op, k.kind, k.does));
                }
            };
            let before = &before[ty].0;
            let arm = &arm[ty].0;
            let new: Vec<_> = arm.iter().filter(|r| !before.contains(r)).collect();
            check(
                new.len() == 1 && new[0].1,
                format!("the arm's row: {arm:?}, without it {before:?}"),
            );
            let (by_code, has_code_row) = &code[ty];
            check(
                by_code == before,
                format!("conditional by code: {by_code:?}"),
            );
            // `digest` here runs without `--include-reads`.
            check(*has_code_row || ty == "DB_READ", "no code row".to_string());

            if let Some(q) = k.question {
                let got = without
                    .entry(q.text)
                    .or_insert_with(|| ask(&plain, ROOT, q.text))
                    .clone();
                check(
                    got == ("no".to_string(), false),
                    format!("without it {got:?}"),
                );
                let got = ask(&in_arm, ROOT, q.text);
                check(
                    got == ("unknown".to_string(), true),
                    format!("in the arm {got:?}"),
                );
                let got = ask(&plain, &format!("CF Kinds.R{i}"), q.text);
                check(
                    got == (q.by_code.to_string(), false),
                    format!("by code {got:?}"),
                );
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A filter that cannot decide an arm's own site (an error whose text is computed): the code
/// says `no`, and the answer names the dispatch beside the site's own blocker. No hole and no
/// conditional row is read by a filtered question, so `over_arms` alone names it. The same
/// error by code names no dispatch.
#[test]
fn a_site_only_an_arm_reaches_and_no_filter_decides_names_the_dispatch() {
    let ask = |code: &str, arm: &str| {
        let t = code_and_arm(code, arm);
        let slice =
            SliceRequest::of("throws-error", Some("needle"), None, None, None, None).unwrap();
        let v = prove(
            &t.path().join("ws"),
            "CF Approver.Approve",
            "throws-error",
            slice,
        );
        (answer(&v).to_string(), blocker_kinds(&v))
    };
    let none = "DoNothing();";
    assert_eq!(ask("", none), ("no".to_string(), vec![]));
    let (got, kinds) = ask("", "Error(Txt);");
    assert_eq!(got, "unknown", "{kinds:?}");
    for kind in ["configured-dispatch", "message-unknown"] {
        assert!(kinds.iter().any(|k| k == kind), "{kind}: {kinds:?}");
    }
    let by_code = ask("Error(Txt);", none);
    let want = ("unknown".to_string(), vec!["message-unknown".to_string()]);
    assert_eq!(by_code, want);
}

/// A read on a table not resolved, only in an arm, is a conditional row (nothing is dropped
/// silently) and in the totals; the same read by code is neither.
#[test]
fn an_arms_read_on_an_unresolved_table_is_a_conditional_row() {
    use crate::engine::l4::effect_query_cli::run_query_effects_pipeline;
    let read = "if ArmRef.FindFirst() then;";
    let of = |code: &str, arm: &str| {
        let t = code_and_arm(code, arm);
        let w = t.path().join("ws");
        let (base, entries) = digest(&w, &["Approve"]);
        let rows: Vec<Option<String>> = cond(entry(&base, &entries, "Approve"), "DB_READ")
            .iter()
            .map(|c| c.resource_id.clone())
            .collect();
        let r = run_query_effects_pipeline(&inputs(&w), "CF Approver.Approve", "test", true, false)
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
        let totals = &v["payload"]["summary"]["conditional"]["wholeCone"];
        (rows, totals["unresolvedTableReads"] == true)
    };
    assert_eq!(of("", read), (vec![None], true));
    assert_eq!(of(read, "DoNothing();"), (vec![], false));
}

/// `query effects`' scope: a family that leaves out what only an arm does is not `exhaustive`
/// and says why; the control, code that reaches no dispatch, is.
#[test]
fn query_effects_calls_no_inventory_exhaustive_that_leaves_an_arm_out() {
    use crate::engine::l4::effect_query_cli::run_query_effects_pipeline;
    let family = |ws: &Path, root: &str, name: &str| -> (String, bool) {
        let r = run_query_effects_pipeline(&inputs(ws), root, "test", true, false).unwrap();
        let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
        let f = &v["payload"]["result"]["scope"]["families"][name];
        (
            f["inventory"].as_str().unwrap_or("-").to_string(),
            f["reasons"].to_string().contains("configured dispatch"),
        )
    };
    let not = ("notExhaustive".to_string(), true);
    let all = ("exhaustive".to_string(), false);
    // The dispatcher in the workspace: the solve's own families.
    let t = dispatcher_ws();
    let dep = t.path().join("dep");
    assert_eq!(family(&dep, "WF Roots.ArmRoot", "writes"), not);
    assert_eq!(family(&dep, "WF Roots.ArmRoot", "validate"), all);
    assert_eq!(family(&dep, "WF Deep.Work", "writes"), all);
    // In a dependency: the writes past its first routine.
    let t = edited(&[]);
    let w = t.path().join("ws");
    assert_eq!(
        family(&w, "CF Approver.Approve", "beyondDependencyCalls"),
        not
    );
    let start = family(&w, "CF Caller.Start", "beyondDependencyCalls");
    assert_eq!(start, all);
}

/// D1 (c): `LitLive` has a dead commit and a live one beside the arm's: the live code row
/// answers, so the commit is listed as code and not as conditional too.
#[test]
fn a_surviving_code_row_is_listed_once() {
    let t = literal_ws();
    let w = t.path().join("ws");
    let (base, entries) = digest(&w, &["LitLive"]);
    let e = entry(&base, &entries, "LitLive");
    let live = |dead: bool| {
        e.effects
            .iter()
            .filter(|f| f.effect_type == "COMMIT" && f.literal_unreachable == dead)
            .count()
    };
    assert_eq!(live(false), 1, "one live code commit");
    assert!(cond(e, "COMMIT").is_empty(), "{:?}", e.conditional);
    let v = prove(&w, "CF Literal.LitLive", "may-commit", None);
    assert_eq!(answer(&v), "yes", "{:?}", blocker_kinds(&v));
    let evidence = v["payload"]["result"]["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 1, "{evidence:?}");
}

/// D1 (d): the same rule for one resource of a boundary group: `WF Literal.Enter`'s group
/// writes `WF Other Log`, and `WF Arm Log` only under a dead literal. The group lives; its
/// dead resource is conditional, because the arm writes it.
#[test]
fn a_dead_group_resource_hides_no_conditional_effect() {
    let t = literal_ws();
    let w = t.path().join("ws");
    let question = "writes-table:WF Arm Log";
    let v = prove(&w, "CF Literal.GroupOnly", question, None);
    assert_eq!(answer(&v), "no", "precondition: {}", v["payload"]["result"]);
    let v = prove(&w, "CF Literal.GroupRoot", question, None);
    assert_conditional(&v, question);
    let v = prove(
        &w,
        "CF Literal.GroupRoot",
        "writes-table:WF Other Log",
        None,
    );
    assert_eq!(answer(&v), "yes", "the live resource");
}

/// `dep/` itself as the workspace (the dispatcher in the workspace: the solve follows its
/// arms), with two roots: `ArmRoot` reaches `WF Deep.Work`'s insert only through the
/// `PostCode()` arm, `BothRoot` also by code.
pub(super) fn dispatcher_ws() -> tempfile::TempDir {
    edited(&[
        (
            "dep/src/Workflow.al",
            "        OnAfterPostIt();\n",
            "        Deep.Work();\n        OnAfterPostIt();\n",
        ),
        (
            "dep/src/Workflow.al",
            "    local procedure PostIt(var Variant: Variant)\n    begin\n",
            "    local procedure PostIt(var Variant: Variant)\n    var\n        Deep: Codeunit \"WF Deep\";\n    begin\n",
        ),
        (
            "dep/src/Workflow.al",
            "codeunit 52904 \"Workflow Response Handling\"",
            "table 52908 \"WF Deep Log\"
{
    fields
    {
        field(1; \"No.\"; Integer)
        {
        }
    }
}

codeunit 52909 \"WF Deep\"
{
    procedure Work()
    var
        DeepLog: Record \"WF Deep Log\";
    begin
        DeepLog.Insert();
    end;
}

codeunit 52910 \"WF Roots\"
{
    procedure ArmRoot()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    procedure BothRoot()
    var
        Deep: Codeunit \"WF Deep\";
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
        Deep.Work();
    end;
}

codeunit 52904 \"Workflow Response Handling\"",
        ),
    ])
}

/// D2: with the dispatcher in the workspace, query classifies a touch on read: `ArmRoot`'s is
/// conditional, `BothRoot`'s is code, in `touches` down, `effects`, the callers and the
/// workspace-wide list, with their counts.
#[test]
fn query_separates_an_arms_touch_where_the_dispatcher_is_in_the_workspace() {
    use crate::engine::l4::effect_query_cli::{
        Direction, run_query_effects_pipeline, run_query_touches_pipeline,
    };
    let t = dispatcher_ws();
    let i = inputs(&t.path().join("dep"));
    let touches = |from: Option<&str>, direction: Direction| -> serde_json::Value {
        let r = run_query_touches_pipeline(
            &i,
            "WF Deep Log",
            from,
            direction,
            false,
            "test",
            true,
            true,
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
        v["payload"].clone()
    };
    let effects = |root: &str, list: &str| -> usize {
        let r = run_query_effects_pipeline(&i, root, "test", true, true).unwrap();
        let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
        v["payload"][list]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r.to_string().contains("WF Deep Log"))
            .count()
    };

    let arm = &touches(Some("WF Roots.ArmRoot"), Direction::Down)["down"];
    assert_eq!(arm["touches"], false, "{arm}");
    assert_eq!(arm["witnessCount"], 0, "{arm}");
    assert_ne!(arm["absence"]["answer"], "no", "{arm}");
    assert!(
        arm["absence"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "configured-dispatch" && r["operations"] == 1),
        "{arm}"
    );
    let both = &touches(Some("WF Roots.BothRoot"), Direction::Down)["down"];
    assert_eq!(both["touches"], true, "{both}");
    assert_eq!(both["witnessCount"], 1, "{both}");

    assert_eq!(effects("WF Roots.ArmRoot", "effects"), 0);
    assert_eq!(effects("WF Roots.ArmRoot", "conditional"), 1);
    assert_eq!(effects("WF Roots.BothRoot", "effects"), 1);
    assert_eq!(effects("WF Roots.BothRoot", "conditional"), 0);

    let up = &touches(Some("WF Deep.Work"), Direction::Up)["up"];
    let gaps = |name: &str| -> Option<String> {
        up["unknown"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["routine"].to_string().contains(name))
            .map(|c| c["blockedBy"].to_string())
    };
    assert!(
        gaps("ArmRoot").is_some_and(|g| g.contains("configured-dispatch")),
        "{up}"
    );
    assert_eq!(gaps("BothRoot"), None, "{up}");
    // `PostIt` and `BothRoot` by code; `ArmRoot` and `ExecuteResponse` only through the arm.
    assert_eq!(up["transitiveCallers"], 4, "{up}");
    assert_eq!(up["callersTouching"], 2, "{up}");

    let all = touches(None, Direction::Both)["up"]["routines"].to_string();
    for (name, listed) in [
        ("ArmRoot", false),
        ("ExecuteResponse", false),
        ("BothRoot", true),
        ("PostIt", true),
        ("Work", true),
    ] {
        assert_eq!(all.contains(name), listed, "{name}: {all}");
    }
}

/// P1: an error the code catches, and the arm's error nobody catches: not `no` (rule A). The
/// controls: without the dispatcher `no`; an error the code lets out `yes`.
#[test]
fn a_caught_code_error_hides_no_conditional_error() {
    let t = ws_with(&[(
        "ws/src/Callers.al",
        "codeunit 52808 \"CF Outer\"",
        "codeunit 52895 \"CF Caught\"
{
    procedure CaughtRoot()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        if TryIt() then;
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    procedure CaughtOnly()
    begin
        if TryIt() then;
    end;

    procedure LetOut()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
        Error('out');
    end;

    [TryFunction]
    local procedure TryIt()
    begin
        Error('caught');
    end;
}

codeunit 52808 \"CF Outer\"",
    )]);
    let w = t.path().join("ws");
    let v = prove(&w, "CF Caught.CaughtRoot", "throws-error", None);
    assert_conditional(&v, "throws-error");
    let v = prove(&w, "CF Caught.CaughtOnly", "throws-error", None);
    assert_eq!(answer(&v), "no", "{:?}", blocker_kinds(&v));
    let v = prove(&w, "CF Caught.LetOut", "throws-error", None);
    assert_eq!(answer(&v), "yes", "{:?}", blocker_kinds(&v));
}

/// The slice filters of one question, each with its only match behind the arm (stage5-filters.md):
/// a filter may drop every code row, and the answer is still no `no`. `BetweenRoot` inserts and
/// modifies `CF Log` by code, so each row also has code matches its filter takes away (P2: the
/// asked site is judged itself, not by type and table).
#[test]
fn every_slice_filter_keeps_rule_a() {
    const ERRORS: &str = "throws-error";
    const WRITES: &str = "writes-table:CF Log";
    let t = ws_with(&[(
        "ws/src/Callers.al",
        "codeunit 52808 \"CF Outer\"",
        "codeunit 52897 \"CF Own\"
{
    procedure OwnRoot()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        Message('own');
        Commit();
        Handling.ExecuteResponse(V, StepInstance, V);
        Error('own');
    end;
}

codeunit 52808 \"CF Outer\"",
    )]);
    let w = t.path().join("ws");
    let callers = |mark: &str, after: usize| {
        format!(
            "Callers.al:{}",
            line_in(t.path(), "ws/src/Callers.al", mark) + after
        )
    };
    let arm = |mark: &str, after: usize| {
        format!(
            "Workflow.al:{}",
            line_in(t.path(), "dep/src/Workflow.al", mark) + after
        )
    };
    let insert = callers("Log.\"Entry No.\" := 1;", 1);
    let commit = arm("PostIt(Variant);", 1);
    let message = arm("Message('arm');", 0);
    let error = arm("Error('arm');", 0);
    // (name, root, question, --match, --site, --op, --table, --routes)
    let between = "CF Between.BetweenRoot";
    let own = "CF Own.OwnRoot";
    let rows = [
        (
            "site",
            between,
            WRITES,
            None,
            Some(&insert),
            None,
            None,
            None,
        ),
        (
            "site+op",
            between,
            WRITES,
            None,
            Some(&insert),
            Some("Insert"),
            None,
            None,
        ),
        (
            "site+routes",
            between,
            WRITES,
            None,
            Some(&insert),
            None,
            None,
            Some(3),
        ),
        (
            "op",
            "CF Mixed2.Mixed2Root",
            WRITES,
            None,
            None,
            Some("Insert"),
            None,
            None,
        ),
        (
            "commit site",
            own,
            "may-commit",
            None,
            Some(&commit),
            None,
            None,
            None,
        ),
        (
            "ui site",
            own,
            "reaches-ui",
            None,
            Some(&message),
            None,
            None,
            None,
        ),
        (
            "error site",
            own,
            ERRORS,
            None,
            Some(&error),
            None,
            None,
            None,
        ),
        ("match", own, ERRORS, Some("arm"), None, None, None, None),
        (
            "error table",
            own,
            ERRORS,
            None,
            None,
            None,
            Some("WF Arm Log"),
            None,
        ),
        (
            "error op",
            own,
            ERRORS,
            None,
            None,
            Some("Insert"),
            None,
            None,
        ),
    ];
    let ask = |root: &str,
               question: &str,
               text: Option<&str>,
               site: Option<&String>,
               op: Option<&str>,
               table: Option<&str>,
               routes: Option<usize>| {
        let s = SliceRequest::of(question, text, site.map(String::as_str), op, table, routes);
        prove(&w, root, question, s.unwrap())
    };
    let mut wrong: Vec<String> = Vec::new();
    for (name, root, question, text, site, op, table, routes) in rows {
        let v = ask(root, question, text, site, op, table, routes);
        let kinds = blocker_kinds(&v);
        if answer(&v) != "unknown" || !kinds.iter().any(|k| k == "configured-dispatch") {
            wrong.push(format!("{name}: {} {kinds:?}", answer(&v)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The controls: code reaches the matching site, and nothing at all matches.
    let direct = "CF Both.Direct";
    let v = ask(direct, WRITES, None, Some(&insert), None, None, None);
    assert_eq!(answer(&v), "yes", "{:?}", blocker_kinds(&v));
    let v = ask(direct, WRITES, None, None, Some("Delete"), None, None);
    assert_eq!(answer(&v), "no", "{:?}", blocker_kinds(&v));
}

/// A write on a table not resolved, only in an arm (`ArmRef.Insert()`): it may be any table, so
/// `writes-table` of a table no row names is not `no`.
#[test]
fn an_arms_write_on_an_unresolved_table_blocks_no() {
    let t = ws();
    let w = t.path().join("ws");
    let v = prove(
        &w,
        "CF Approver.Approve",
        "writes-table:Workflow Step Instance",
        None,
    );
    assert_conditional(&v, "an unresolved table");
}

/// What a root may do by code, and through the arm, with the code half ruled out by a rule of
/// its own: a field guard (G36), `[CommitBehavior]` (B4), a temporary record (G17). `<X>Only`
/// is the control without the dispatcher.
const OWN_RULES: &str = "table 52899 \"CF Unwritten\"
{
    fields
    {
        field(1; \"No.\"; Integer)
        {
        }
    }
}

codeunit 52900 \"CF Rules\"
{
    procedure GuardOnly(var Ref: RecordRef)
    begin
        if not Ref.FieldExist(77) then
            exit;
        Ref.Insert();
    end;

    procedure GuardRoot(var Ref: RecordRef)
    begin
        GuardOnly(Ref);
        Dispatch();
    end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure QuietOnly()
    begin
        Commit();
    end;

    procedure QuietRoot()
    begin
        QuietOnly();
        Dispatch();
    end;

    procedure TempOnly()
    var
        TempLog: Record \"CF Log\" temporary;
    begin
        TempLog.Insert();
    end;

    procedure TempRoot()
    begin
        TempOnly();
        Dispatch();
    end;

    local procedure Dispatch()
    var
        Handling: Codeunit \"Workflow Response Handling\";
        StepInstance: Record \"Workflow Step Instance\";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
    end;
}

codeunit 52808 \"CF Outer\"";

/// A code effect that another rule of prove leaves out hides no conditional one of the same
/// kind: the control says `no`, the root that also reaches the arm does not.
#[test]
fn a_code_effect_another_rule_leaves_out_hides_no_conditional_effect() {
    let t = ws_with(&[(
        "ws/src/Callers.al",
        "codeunit 52808 \"CF Outer\"",
        OWN_RULES,
    )]);
    let w = t.path().join("ws");
    for (name, question) in [
        ("Guard", "writes-table:CF Unwritten"),
        ("Quiet", "may-commit"),
        ("Temp", "writes-table:CF Log"),
    ] {
        let v = prove(&w, &format!("CF Rules.{name}Only"), question, None);
        assert_eq!(
            answer(&v),
            "no",
            "{name} precondition: {}",
            v["payload"]["result"]
        );
        let v = prove(&w, &format!("CF Rules.{name}Root"), question, None);
        assert_conditional(&v, name);
    }
}

/// `commit-between` from a point only the arm reaches: the root does reach it, so the question
/// is answered, not refused as a usage error.
#[test]
fn commit_between_takes_a_point_only_an_arm_reaches() {
    let t = ws_with(&[(
        "dep/src/Workflow.al",
        "                    ArmRef.Insert();\n",
        "",
    )]);
    let after = format!(
        "Workflow.al:{}",
        line_in(t.path(), "dep/src/Workflow.al", "ArmLog.Insert();")
    );
    let before = format!("Callers.al:{}", line_of(t.path(), "// SITE-B"));
    let slice = SliceRequest::commit_between(Some(&after), Some(&before), false, None).unwrap();
    let v = prove(
        &t.path().join("ws"),
        "CF Between.BetweenRoot",
        "commit-between",
        Some(slice),
    );
    // Answered, not refused ([`prove`] panics on a refusal). The one blocker is the dispatcher's
    // `case` labels' own calls, whose order is not known; no arm commits after the point.
    assert_eq!(answer(&v), "unknown", "{}", v["payload"]["result"]);
    assert_eq!(blocker_kinds(&v), ["site-outside-control-flow"]);
}

/// Callers of a target that write before they call it: by code, only through an arm, not at
/// all; and a sibling subscriber of the target's event that writes only through an arm.
const PENDING: &str = "codeunit 52898 \"CF Pending\"
{
    procedure ArmCaller()
    var
        Approver: Codeunit \"CF Approver\";
    begin
        Approver.Approve();
        AskArm();
    end;

    procedure CodeCaller()
    var
        T: Codeunit \"CF Target\";
    begin
        T.Target();
        AskCode();
    end;

    procedure QuietCaller()
    begin
        AskNone();
    end;

    procedure Raise()
    begin
        OnAsk();
    end;

    procedure RaiseQuiet()
    begin
        OnAskQuiet();
    end;

    local procedure AskArm()
    begin
    end;

    local procedure AskCode()
    begin
    end;

    local procedure AskNone()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnAsk()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnAskQuiet()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"CF Pending\", 'OnAsk', '', false, false)]
    local procedure AskSubscriber()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"CF Pending\", 'OnAsk', '', false, false)]
    local procedure SiblingArm()
    var
        Approver: Codeunit \"CF Approver\";
    begin
        Approver.Approve();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"CF Pending\", 'OnAskQuiet', '', false, false)]
    local procedure QuietSubscriber()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"CF Pending\", 'OnAskQuiet', '', false, false)]
    local procedure SiblingQuiet()
    begin
    end;
}

codeunit 52808 \"CF Outer\"";

/// `callers-have-pending-writes`: a write before the site, or a sibling subscriber's, that runs
/// only through an arm is no `yes` and no `no` (rule A). The controls: a code write `yes`,
/// nothing written `no`.
#[test]
fn callers_pending_writes_keep_rule_a() {
    let t = edited(&[("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", PENDING)]);
    let w = t.path().join("ws");
    let ask = |target: &str| {
        prove_with(
            &w,
            &format!("CF Pending.{target}"),
            "callers-have-pending-writes",
            None,
            true,
        )
    };
    let got: Vec<(&str, String, bool)> = [
        "AskArm",
        "AskSubscriber",
        "AskCode",
        "AskNone",
        "QuietSubscriber",
    ]
    .into_iter()
    .map(|target| {
        let v = ask(target);
        let by_arm = blocker_kinds(&v).iter().any(|k| k == "configured-dispatch");
        (target, answer(&v).to_string(), by_arm)
    })
    .collect();
    let want = [
        ("AskArm", "unknown", true),
        ("AskSubscriber", "unknown", true),
        ("AskCode", "yes", false),
        ("AskNone", "no", false),
        ("QuietSubscriber", "no", false),
    ]
    .map(|(t, a, b)| (t, a.to_string(), b));
    assert_eq!(got, want);
}

/// Routines that write a temporary record their caller hands over, then run the workflow, whose
/// arm writes a stored `CF Log`: the same table (`SaveSame`, `SaveDeep` one call further down,
/// `SaveBoth` with a stored write by code), another (`SaveOther`), and no workflow (`SaveAlone`).
pub(super) const BUFFERS: &str = "codeunit 52896 \"CF Buffers\"
{
    procedure Same()
    var
        TempLog: Record \"CF Log\" temporary;
    begin
        SaveSame(TempLog);
        AskSame();
    end;

    procedure Other()
    var
        TempResponse: Record \"Workflow Response\" temporary;
    begin
        SaveOther(TempResponse);
        AskOther();
    end;

    procedure Alone()
    var
        TempLog: Record \"CF Log\" temporary;
    begin
        SaveAlone(TempLog);
        AskAlone();
    end;

    procedure Deep()
    var
        TempLog: Record \"CF Log\" temporary;
    begin
        SaveDeep(TempLog);
        AskDeep();
    end;

    procedure Both()
    var
        TempLog: Record \"CF Log\" temporary;
    begin
        SaveBoth(TempLog);
        AskBoth();
    end;

    local procedure SaveDeep(var TempLog: Record \"CF Log\" temporary)
    begin
        SaveSame(TempLog);
    end;

    local procedure SaveBoth(var TempLog: Record \"CF Log\" temporary)
    var
        StepInstance: Record \"Workflow Step Instance\";
    begin
        StepInstance.Insert();
        SaveSame(TempLog);
    end;

    local procedure AskDeep()
    begin
    end;

    local procedure AskBoth()
    begin
    end;

    local procedure SaveSame(var TempLog: Record \"CF Log\" temporary)
    var
        Approver: Codeunit \"CF Approver\";
    begin
        TempLog.Insert();
        Approver.Approve();
    end;

    local procedure SaveOther(var TempResponse: Record \"Workflow Response\" temporary)
    var
        Approver: Codeunit \"CF Approver\";
    begin
        TempResponse.Insert();
        Approver.Approve();
    end;

    local procedure SaveAlone(var TempLog: Record \"CF Log\" temporary)
    begin
        TempLog.Insert();
    end;

    local procedure AskSame()
    begin
    end;

    local procedure AskOther()
    begin
    end;

    local procedure AskAlone()
    begin
    end;
}

codeunit 52808 \"CF Outer\"";

/// ENG-1026: a routine that writes only a temporary record it was handed, and runs a workflow,
/// may leave the arm's stored write pending: no `no`.
#[test]
fn an_arms_write_beside_a_temporary_one_is_no_absence() {
    let t = edited(&[("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", BUFFERS)]);
    let ask = |target: &str| {
        let routine = format!("CF Buffers.{target}");
        let ws = t.path().join("ws");
        prove_with(&ws, &routine, "callers-have-pending-writes", None, true)
    };
    let targets = ["AskSame", "AskOther", "AskDeep", "AskAlone", "AskBoth"];
    let got = targets.map(|target| {
        let v = ask(target);
        let by_arm = blocker_kinds(&v).iter().any(|k| k == "configured-dispatch");
        (target, answer(&v).to_string(), by_arm)
    });
    let want = [
        ("AskSame", "unknown", true),
        ("AskOther", "unknown", true),
        ("AskDeep", "unknown", true),
        ("AskAlone", "no", false),
        ("AskBoth", "yes", false),
    ]
    .map(|(t, a, b)| (t, a.to_string(), b));
    assert_eq!(got, want);
    let evidence = ask("AskBoth")["payload"]["result"]["evidence"].to_string();
    assert!(evidence.contains("Workflow Step Instance"), "{evidence}");

    // And for what the routine itself writes: its one caller hands over a temporary record.
    let writes = ["SaveSame", "SaveDeep", "SaveAlone"].map(|routine| {
        let ws = t.path().join("ws");
        let routine = format!("CF Buffers.{routine}");
        answer(&prove_with(
            &ws,
            &routine,
            "writes-table:CF Log",
            None,
            true,
        ))
        .to_string()
    });
    assert_ne!(writes[0], "no", "{writes:?}");
    assert_ne!(writes[1], "no", "{writes:?}");
}

/// Routines that write the temporary record their one caller hands over, beside a dependency's
/// insert of the same table that a literal argument rules out ([`DEP_LITERAL`]: a row of its own),
/// a workflow, or both.
const DEAD_BESIDE_TEMPORARY: &str = "codeunit 52897 \"CF Hidden\"
{
    procedure Start()
    var
        TempLog: Record \"WF Arm Log\" temporary;
    begin
        SaveBoth(TempLog);
        SaveArm(TempLog);
        SaveDead(TempLog);
        SaveLive(TempLog);
    end;

    local procedure SaveLive(var TempLog: Record \"WF Arm Log\" temporary)
    var
        Lit: Codeunit \"WF Literal\";
    begin
        PutHere(TempLog);
        Lit.Enter(true);
    end;

    local procedure PutHere(var R: Record \"WF Arm Log\")
    begin
        R.Insert();
    end;

    local procedure SaveBoth(var TempLog: Record \"WF Arm Log\" temporary)
    var
        Approver: Codeunit \"CF Approver\";
        Lit: Codeunit \"WF Literal\";
    begin
        TempLog.Insert();
        Lit.Enter(false);
        Approver.Approve();
    end;

    local procedure SaveArm(var TempLog: Record \"WF Arm Log\" temporary)
    var
        Approver: Codeunit \"CF Approver\";
    begin
        TempLog.Insert();
        Approver.Approve();
    end;

    local procedure SaveDead(var TempLog: Record \"WF Arm Log\" temporary)
    var
        Lit: Codeunit \"WF Literal\";
    begin
        TempLog.Insert();
        Lit.Enter(false);
    end;
}

codeunit 52808 \"CF Outer\"";

/// ENG-1104: neither a temporary record nor a dead write hides what a workflow's arm writes, with
/// or without `--op`; and an arm that writes only a temporary record is no doubt in a `no`. In a
/// recursive pair the cone keeps the dead write (G23), so its row must not hide the arm's.
#[test]
fn an_arms_write_beside_a_settled_one_blocks_no() {
    const TARGET: &str =
        "        Log: Record \"CF Log\";\n    begin\n        Log.Insert();\n    end;\n";
    const DEAD: &str = "        if DoLog then\n            WriteArm();\n";
    const RECURSIVE: &str = "        Again();\n        if DoLog then\n            WriteArm();\n    end;\n\n    local procedure Again()\n    var\n        Other: Record \"WF Other Log\";\n    begin\n        if Other.IsEmpty() then\n            Enter(false);\n";
    let put = |temporary: &str| {
        format!(
            "        Log: Record \"WF Arm Log\"{temporary};\n    begin\n        Put(Log);\n    end;\n\n    local procedure Put(var R: Record \"WF Arm Log\")\n    begin\n        R.Insert();\n    end;\n"
        )
    };
    let arms = [
        ("direct", TARGET.replace("CF Log", "WF Arm Log"), "unknown"),
        ("through a parameter", put(""), "unknown"),
        ("temporary", put(" temporary"), "no"),
    ];
    let mut wrong = Vec::new();
    for ((arm, target, by_arm), dead) in arms.iter().flat_map(|a| [(a, DEAD), (a, RECURSIVE)]) {
        let t = edited(&[
            (
                "ws/src/Callers.al",
                "codeunit 52808 \"CF Outer\"",
                DEAD_BESIDE_TEMPORARY,
            ),
            (
                "dep/src/Workflow.al",
                "codeunit 52904 \"Workflow Response Handling\"",
                ARM_TABLE,
            ),
            (
                "dep/src/Workflow.al",
                "table 52905 \"WF Arm Log\"",
                DEP_LITERAL,
            ),
            ("dep/src/Workflow.al", DEAD, dead),
            ("ws/src/Callers.al", TARGET, target),
        ]);
        for (routine, want) in [
            ("SaveBoth", *by_arm),
            ("SaveArm", *by_arm),
            ("SaveDead", "no"),
            // The dependency's stored insert runs; the row it shares names the caller's record.
            ("SaveLive", "yes"),
        ] {
            for op in [None, Some("Insert")] {
                let live = routine == "SaveLive";
                let want = if live && op.is_none() {
                    "unknown"
                } else {
                    want
                };
                let q = WRITES;
                let slice = SliceRequest::of(q, None, None, op, None, None).unwrap();
                let v = prove(
                    &t.path().join("ws"),
                    &format!("CF Hidden.{routine}"),
                    q,
                    slice,
                );
                let doubt = &v["payload"]["slice"]["armSites"]["mayMatch"];
                let kinds = blocker_kinds(&v);
                let named = kinds.iter().any(|k| k == "configured-dispatch");
                if answer(&v) != want
                    || op.is_none() && named != (want == "unknown" && !live)
                    || want == "no" && doubt.as_u64().unwrap_or(0) != 0
                {
                    let recursive = dead == RECURSIVE;
                    wrong.push(format!(
                        "{arm}, recursive {recursive}, {routine}, {op:?}: {}, not {want}; {kinds:?}; mayMatch {doubt}",
                        answer(&v)
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Routines that write their caller's record and run an arm that writes the table: `WriteBoth` also
/// writes a stored record further down, in the same effect row.
const STORED_BEHIND: &str = "codeunit 52897 \"CF Behind\"
{
    procedure Start()
    var
        TempLog: Record \"WF Arm Log\" temporary;
    begin
        WriteBoth(TempLog);
        WriteArm(TempLog);
    end;

    local procedure WriteBoth(var TempLog: Record \"WF Arm Log\" temporary)
    var
        Approver: Codeunit \"CF Approver\";
    begin
        PutHere(TempLog);
        Further();
        Approver.Approve();
    end;

    local procedure PutHere(var R: Record \"WF Arm Log\")
    begin
        R.Insert();
    end;

    local procedure Further()
    begin
        PutStored();
    end;

    local procedure PutStored()
    var
        Stored: Record \"WF Arm Log\";
    begin
        Stored.Insert();
    end;

    local procedure WriteArm(var TempLog: Record \"WF Arm Log\" temporary)
    var
        Approver: Codeunit \"CF Approver\";
    begin
        PutHere(TempLog);
        Approver.Approve();
    end;
}

codeunit 52808 \"CF Outer\"";

/// ENG-1104: a write that code makes on a stored record is not said to be only an arm's because its
/// row names the caller's record; without that write it is.
#[test]
fn a_stored_write_behind_a_callers_record_is_not_only_the_arms() {
    let t = edited(&[
        (
            "ws/src/Callers.al",
            "codeunit 52808 \"CF Outer\"",
            STORED_BEHIND,
        ),
        (
            "dep/src/Workflow.al",
            "codeunit 52904 \"Workflow Response Handling\"",
            ARM_TABLE,
        ),
        (
            "ws/src/Callers.al",
            "        Log: Record \"CF Log\";\n    begin\n        Log.Insert();\n",
            "        Log: Record \"WF Arm Log\";\n    begin\n        Log.Insert();\n",
        ),
    ]);
    let w = t.path().join("ws");
    let (base, entries) = digest(&w, &["WriteBoth", "WriteArm"]);
    let rows = |routine: &str| cond(entry(&base, &entries, routine), "DB_INSERT").len();
    assert_eq!([rows("WriteBoth"), rows("WriteArm")], [0, 1]);
    let v = prove(&w, "CF Behind.WriteBoth", WRITES, None);
    assert_eq!(answer(&v), "unknown", "{:?}", blocker_kinds(&v));
}

/// Commits after a write that runs only through an arm (in the routine, in its caller, in a
/// sibling subscriber), by code, by both, and after none.
const COMMITS: &str = "codeunit 52899 \"CF Commits\"
{
    procedure CommitAfterArm()
    var
        Approver: Codeunit \"CF Approver\";
    begin
        Approver.Approve();
        Commit();
    end;

    procedure OuterArm()
    var
        Approver: Codeunit \"CF Approver\";
    begin
        Approver.Approve();
        InnerCommit();
    end;

    local procedure InnerCommit()
    begin
        Commit();
    end;

    procedure CommitAfterCode()
    var
        T: Codeunit \"CF Target\";
    begin
        T.Target();
        Commit();
    end;

    procedure CommitAfterBoth()
    var
        Approver: Codeunit \"CF Approver\";
        T: Codeunit \"CF Target\";
    begin
        Approver.Approve();
        T.Target();
        Commit();
    end;

    procedure CommitAlone()
    begin
        Commit();
    end;

    procedure CommitBeforeArm()
    var
        Approver: Codeunit \"CF Approver\";
    begin
        Commit();
        Approver.Approve();
    end;

    procedure RaiseCommitting()
    begin
        OnCommitting();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnCommitting()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"CF Commits\", 'OnCommitting', '', false, false)]
    local procedure CommitBesideArm()
    begin
        Commit();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"CF Commits\", 'OnCommitting', '', false, false)]
    local procedure SiblingApproves()
    var
        Approver: Codeunit \"CF Approver\";
    begin
        Approver.Approve();
    end;
}

codeunit 52808 \"CF Outer\"";

/// What each Commit of [`COMMITS`] says about its transaction, with the reason beside it.
const COMMIT_CONTEXTS: [(&str, &str, &str); 7] = [
    ("CommitAfterArm", "unknown", "configured-dispatch"),
    ("CommitAfterBoth", "span-has-known-writes", "-"),
    ("CommitAfterCode", "span-has-known-writes", "-"),
    ("CommitAlone", "span-has-no-known-writes", "-"),
    ("CommitBeforeArm", "span-has-no-known-writes", "-"),
    ("CommitBesideArm", "unknown", "configured-dispatch"),
    ("InnerCommit", "unknown", "configured-dispatch"),
];

/// `(transactionContext, transactionContextReason)` of each COMMIT row of `rows`; `-` where the
/// reason field is left out.
fn commit_contexts(rows: &serde_json::Value, what: &str) -> Vec<(String, String)> {
    rows.as_array()
        .unwrap_or_else(|| panic!("{what}: rows: {rows}"))
        .iter()
        .filter(|e| e["type"] == "COMMIT")
        .map(|c| {
            let reason = c
                .get("transactionContextReason")
                .map_or("-", |r| r.as_str().expect("a string"));
            (
                c["transactionContext"].as_str().unwrap().to_string(),
                reason.to_string(),
            )
        })
        .collect()
}

/// [`commit_contexts`] of the one COMMIT row.
fn commit_context(rows: &serde_json::Value, what: &str) -> (String, String) {
    let mut all = commit_contexts(rows, what);
    assert_eq!(all.len(), 1, "{what}: one COMMIT row: {rows}");
    all.remove(0)
}

/// [`commit_contexts`] of `alsem prove <routine> may-commit`'s evidence.
pub(super) fn prove_commit_contexts(ws: &Path, routine: &str) -> Vec<(String, String)> {
    let v = prove(ws, routine, "may-commit", None);
    commit_contexts(&v["payload"]["result"]["evidence"], routine)
}

/// `alsem digest`: a Commit before which only an arm may have written is in a transaction of
/// unknown content, never one with "no known writes"; the reason is named only then.
#[test]
fn digest_a_commit_after_an_arms_write_has_an_unknown_transaction() {
    let t = edited(&[("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", COMMITS)]);
    let r = crate::engine::l5::digest_cli::run_digest_pipeline_render(
        &inputs(&t.path().join("ws")),
        None,
        Some(
            COMMIT_CONTEXTS
                .iter()
                .map(|(r, _, _)| format!("CF Commits.{r}"))
                .collect(),
        ),
        None,
        "test",
        true,
        false,
        Default::default(),
    )
    .unwrap();
    // The default document, with its shared effects put back in each entry.
    let doc = crate::engine::l5::digest_v4::document_to_v3(
        crate::engine::l5::digest_v5::document_to_v4(serde_json::from_str(&r.json_text).unwrap()),
    );
    let entries = doc["payload"]["entries"].as_array().unwrap();
    for (routine, value, reason) in COMMIT_CONTEXTS {
        let entry = entries
            .iter()
            .find(|e| e["routine"]["display"].as_str().unwrap().ends_with(routine))
            .unwrap_or_else(|| panic!("an entry for {routine}: {doc}"));
        assert_eq!(
            commit_context(&entry["effects"], routine),
            (value.to_string(), reason.to_string()),
            "{routine}"
        );
    }
}

/// `alsem prove <routine> may-commit`: the evidence row says the same as digest's.
#[test]
fn prove_a_commit_after_an_arms_write_has_an_unknown_transaction() {
    let t = edited(&[("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", COMMITS)]);
    let w = t.path().join("ws");
    for (routine, value, reason) in COMMIT_CONTEXTS {
        let v = prove(&w, &format!("CF Commits.{routine}"), "may-commit", None);
        assert_eq!(answer(&v), "yes", "{routine}");
        assert_eq!(
            commit_context(&v["payload"]["result"]["evidence"], routine),
            (value.to_string(), reason.to_string()),
            "{routine}"
        );
    }
}
