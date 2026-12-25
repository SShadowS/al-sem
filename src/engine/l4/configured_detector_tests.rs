//! ENG-762 stage (e): the detectors over the code-only cone, on
//! `tests/fixtures/configured-detectors` (the dispatcher is in the workspace; `Deep.Work`,
//! `CommitIt`, `Send` and `Look` run only through its arm, except where a root calls them).
//! What a detector needs to HAPPEN is judged on code, and a finding dropped for it is counted
//! (`CONFIGURED_ONLY`); what it needs NOT to happen is judged on code plus arms, and a finding
//! held back for it is counted apart (`CONFIGURED_COVER`). Every test runs the cross-app
//! runner `alsem analyze` uses.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use super::build_cross_app_base_from;
use crate::engine::l5::registry::{
    CONFIGURED_COVER, CONFIGURED_ONLY, RunOutput, assembly_needs, run_detectors_cross_app,
};
use crate::program::inputs::WorkspaceInputs;
use crate::program::model::program_calls::configured_sites_tests::copy_dir;
use crate::program::resolved::{ProgramScope, ResolvedProgram};

const WORKFLOW: &str = "ws/src/Workflow.al";

/// Takes the dispatcher's own table read away, so a caller touches a table only through the arm.
const NO_GET: (&str, &str, &str) = (
    WORKFLOW,
    "        if not WorkflowResponse.Get(ResponseWorkflowStepInstance.\"Function Name\") then\n            exit;\n",
    "",
);

/// The arm's HTTP call and table write moved into the dependency `lib/`.
const IN_LIB: [(&str, &str, &str); 2] = [
    (
        WORKFLOW,
        "        Client: HttpClient;\n        Response: HttpResponseMessage;\n    begin\n        Client.Get('https://example.com', Response);\n",
        "        Lib: Codeunit \"WF Lib\";\n    begin\n        Lib.Fetch();\n",
    ),
    (
        WORKFLOW,
        "        DeepLog: Record \"WF Deep Log\";\n    begin\n        DeepLog.Insert();\n",
        "        Lib: Codeunit \"WF Lib\";\n    begin\n        Lib.Store();\n",
    ),
];

/// Every registered detector over the fixture with `edits` (each applies once), with
/// `events/Events.al` when `events`.
fn run(edits: &[(&str, &str, &str)], events: bool) -> Run {
    run_files(edits, events, &[])
}

/// [`run`] with more files, as (path, text).
fn run_files(edits: &[(&str, &str, &str)], events: bool, files: &[(&str, &str)]) -> Run {
    run_ws(&workspace(edits, events, files).path().join("ws"))
}

/// A reader of code rows alone asks for no conditional row. The ordering cell and the R4-F
/// projections read trees composed without them, where asking is a panic, which would end a
/// release build. The root writes, shows a message (so the ordering cell keeps it) and reaches
/// the dispatcher.
#[test]
fn the_readers_of_code_rows_alone_ask_for_no_conditional_row() {
    use crate::engine::l5::digest::{project_r4f_digest_effects, project_r4f_scoped_guarantees};
    let root = r#"codeunit 52945 "WF Order"
{
    procedure OrderRoot()
    var
        SideLog: Record "WF Side Log";
        Roots: Codeunit "WF Roots";
    begin
        SideLog.Insert();
        Message('written');
        Roots.ArmRoot();
    end;
}
"#;
    let t = workspace(&[], false, &[("ws/src/Order.al", root)]);
    let model = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
        &WorkspaceInputs::read(&t.path().join("ws"), &Default::default()),
        false,
        crate::program::model::workspace::AssemblyNeeds::BASE,
    )
    .expect("a model");
    assert!(
        !model.calls.configured.sites.is_empty(),
        "precondition: the program has configured sites"
    );
    let id = &model
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "OrderRoot")
        .expect("OrderRoot")
        .stable_routine_id;
    let facts = crate::engine::l5::ordering_facts::compute_ordering_facts(&model);
    assert!(facts.contains_key(id), "the cell kept the root: {facts:?}");
    for text in [
        project_r4f_digest_effects(&model, "ws"),
        project_r4f_scoped_guarantees(&model, "ws"),
    ] {
        assert!(text.contains(id.as_str()), "{text}");
    }
}

/// The fixture as [`run_files`] runs it; the workspace is its `ws` folder.
fn workspace(
    edits: &[(&str, &str, &str)],
    events: bool,
    files: &[(&str, &str)],
) -> tempfile::TempDir {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/configured-detectors");
    let t = tempfile::tempdir().unwrap();
    copy_dir(&fixture, t.path());
    if events {
        std::fs::copy(
            fixture.join("events/Events.al"),
            t.path().join("ws/src/Events.al"),
        )
        .unwrap();
    }
    for (file, from, to) in edits {
        let p = t.path().join(file);
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.matches(from).count(), 1, "{from:?} applies once");
        std::fs::write(&p, text.replacen(from, to, 1)).unwrap();
    }
    for (file, text) in files {
        let p = t.path().join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    t
}

/// A run, with the routines' names by id.
struct Run {
    out: RunOutput,
    names: HashMap<String, String>,
}

fn run_ws(ws: &Path) -> Run {
    run_ws_at(ws, true)
}

/// [`run_ws`] at `--scope primary`, or at `--scope all`.
fn run_ws_at(ws: &Path, primary: bool) -> Run {
    let inputs = Arc::new(WorkspaceInputs::read(ws, &Default::default()));
    let detectors = crate::engine::l5::detectors::registered_detectors();
    let base = build_cross_app_base_from(
        ResolvedProgram::build(&inputs, ProgramScope::CrossApp),
        &inputs,
        false,
        assembly_needs(&detectors),
    )
    .unwrap_or_else(|_| panic!("cross-app base"));
    let out = run_detectors_cross_app(&base, &detectors, primary);
    let names = base
        .resolved
        .workspace
        .routines
        .iter()
        .map(|r| (r.id.clone(), r.name.clone()))
        .collect();
    Run { out, names }
}

fn stats<'a>(run: &'a Run, detector: &str) -> &'a crate::engine::l5::registry::DetectorStats {
    let mut all = run.out.detector_stats.iter();
    all.find(|s| s.detector == detector)
        .unwrap_or_else(|| panic!("{detector} ran"))
}

/// ENG-994: the number in d34's "not reported" line is what `--detector d34-commit-in-callee`
/// lists. DISCRIMINATION: leaving a call out before it is known to be suppressed, or an arm's.
fn d34_leaves_out_what_the_callee_id_lists(run: &Run, what: &str) {
    let left_out = stats(run, D34).skipped.get("calleeOptIn").copied();
    let listed = stats(run, D34_CALLEE).findings_emitted as u64;
    assert_eq!(left_out.unwrap_or(0), listed, "{what}");
}

/// `detector`'s (`CONFIGURED_ONLY`, `CONFIGURED_COVER`) counts; 0 = not emitted.
fn counts(run: &Run, detector: &str) -> (u64, u64) {
    let s = stats(run, detector);
    let of = |k: &str| s.skipped.get(k).copied().unwrap_or(0);
    assert!(s.skipped.values().all(|&n| n > 0), "only above zero: {s:?}");
    (of(CONFIGURED_ONLY), of(CONFIGURED_COVER))
}

const D1: &str = "d1-db-op-in-loop";
const D2: &str = "d2-event-fanout-in-loop";
const D34: &str = "d34-commit-in-loop";
/// ENG-994: a call in a loop to a routine that commits.
const D34_CALLEE: &str = "d34-commit-in-callee";
const D35: &str = "d35-commit-in-event-subscriber";
const D43: &str = "d43-event-ishandled-skip";
const D44: &str = "d44-event-multi-subscriber-overlap";
const D45: &str = "d45-event-transitive-table-exposure";
const D48: &str = "d48-io-in-loop";

fn findings<'a>(run: &'a Run, detector: &str) -> Vec<&'a crate::engine::l5::finding::Finding> {
    run.out
        .findings
        .iter()
        .filter(|f| f.detector == detector)
        .collect()
}

/// `LoopArm`, `LoopBoth` and `LoopEvent` commit only through the arm (d34's callee id: 3, its
/// default id none: a call is counted under one id), so does the
/// subscriber `HandleStep` (d35: 1), and the first two reach its HTTP call (d48: 2, not 3:
/// d48's own walk follows no subscriber, so master reported nothing at `LoopEvent`).
/// `HandleStep` writes "WF Deep Log" only through the arm (d45: 1). d1 reports the dispatcher's
/// own read by code, and loses at `LoopArm` and `LoopBoth` what only the arm adds there (2):
/// `Look`'s read. This test once pinned (0, 0) for d1 with that read reported: its walk asked
/// each routine "do you touch a table by code?" and so still went through the arm's call.
#[test]
fn a_finding_that_happens_only_through_an_arm_is_dropped_and_counted_once_per_site() {
    let out = run(&[], false);
    for (d, n) in [(D34_CALLEE, 3), (D34, 0), (D35, 1), (D48, 2), (D45, 1)] {
        assert!(findings(&out, d).is_empty(), "{d}: {:?}", findings(&out, d));
        assert_eq!(counts(&out, d), (n, 0), "{d}");
    }
    d34_leaves_out_what_the_callee_id_lists(&out, "only through the arm");
    // d1 and d2 see the dispatcher's own code read. d2's finding is one per raise: kept.
    assert!(!findings(&out, D1).is_empty());
    assert_eq!(d1_at(&out, "Look"), 0, "{:?}", findings(&out, D1));
    assert_eq!(counts(&out, D1), (2, 0));
    assert!(!findings(&out, D2).is_empty());
    assert_eq!(counts(&out, D2), (0, 0));
}

/// The operations d1's findings stand for, with the routine of the loop.
fn d1_operations(run: &Run) -> Vec<(&str, &crate::engine::l5::finding::D1Operation)> {
    let loops = &run.out.d1_cohort_index.as_ref().expect("d1 ran").loops;
    loops
        .values()
        .flat_map(|l| {
            let routine = run.names[&l.anchor.enclosing_routine_id].as_str();
            l.operations.iter().map(move |o| (routine, o))
        })
        .collect()
}

/// How many operations of `routine` d1 reports.
fn d1_at(run: &Run, routine: &str) -> usize {
    let of = |o: &crate::engine::l5::finding::D1Operation| {
        run.names[&o.finding.primary_location.enclosing_routine_id] == routine
    };
    d1_operations(run).iter().filter(|(_, o)| of(o)).count()
}

/// Without the dispatcher's own read the table is touched only through the arm: d1 counts
/// `LoopArm` and `LoopBoth` (it writes by code, and reads "WF Side Log" only through the arm;
/// `LoopEvent` is d2's), d2 the raise of `OnStep`.
#[test]
fn a_table_touched_only_through_an_arm_is_counted_by_d1_and_d2() {
    let out = run(&[NO_GET], false);
    assert_eq!(counts(&out, D1), (2, 0));
    assert_eq!(counts(&out, D2), (1, 0));
    assert!(findings(&out, D2).is_empty(), "{:?}", findings(&out, D2));
}

/// Cross-app: the arm's HTTP call and write are a dependency's (`WF Lib`), one call beyond the
/// workspace: the same sites, each counted once.
#[test]
fn an_arm_into_a_dependency_is_counted_at_the_same_sites() {
    let out = run(&[NO_GET, IN_LIB[0], IN_LIB[1]], false);
    assert_eq!(counts(&out, D1), (2, 0));
    assert_eq!(counts(&out, D48), (2, 0));
}

// ---------------------------------------------------------------------------
// The rule of `ConfiguredSites::only_an_arm_joins`, on the dispatcher's own loops and arms: a
// cause and its effect in the same arm (or both outside every arm) are code; else only the
// configured dispatch joins them.
// ---------------------------------------------------------------------------

/// The dispatcher with its `PostCode()` arm's body and what follows the `case` replaced, in a
/// loop around the `case` when `around`. It may use a loop variable, an HTTP client, a Boolean
/// `IsHandled` and "WF Deep", and raise two events of its own.
fn dispatcher(around: bool, case: &str, after: &str) -> Run {
    const VARS: &str = "        WorkflowResponse: Record \"Workflow Response\";\n";
    const CASE: &str = "        case WorkflowResponse.\"Function Name\" of\n            PostCode():\n                PostIt(Variant);\n        end;\n";
    const POST_CODE: &str = "    procedure PostCode(): Code[128]\n";
    let vars = format!(
        "{VARS}        Deep: Codeunit \"WF Deep\";\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n        I: Integer;\n        IsHandled: Boolean;\n"
    );
    let case = format!("        case WorkflowResponse.\"Function Name\" of\n{case}        end;\n");
    let body = if around {
        format!("        for I := 1 to 10 do begin\n{case}{after}        end;\n")
    } else {
        format!("{case}{after}")
    };
    let events = format!(
        "    [IntegrationEvent(false, false)]\n    procedure OnArm()\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnBeforeArm(var IsHandled: Boolean)\n    begin\n    end;\n\n{POST_CODE}"
    );
    let subscribers = r#"codeunit 52946 "WF Arm Events"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Workflow Response Handling", 'OnArm', '', false, false)]
    local procedure HandleArm()
    var
        SideLog: Record "WF Side Log";
    begin
        if SideLog.FindFirst() then;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Workflow Response Handling", 'OnBeforeArm', '', false, false)]
    local procedure SetArm(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;
}
"#;
    run_files(
        &[
            (WORKFLOW, VARS, &vars),
            (WORKFLOW, CASE, &body),
            (WORKFLOW, POST_CODE, &events),
        ],
        false,
        &[("ws/src/ArmEvents.al", subscribers)],
    )
}

/// `body` as the `PostCode()` arm.
fn post_arm(body: &str) -> String {
    format!("            PostCode():\n                begin\n{body}                end;\n")
}

/// `detector`'s findings whose loop is in `routine` (d1's finding names no one loop:
/// [`d1_at`]).
fn in_loop_of(run: &Run, detector: &str, routine: &str) -> usize {
    findings(run, detector)
        .iter()
        .filter(|f| run.names[&f.evidence_path[0].routine_id] == routine)
        .count()
}

/// What an arm calls, with the loop in the same arm (kept), round the `case` (dropped, counted
/// once), and round the `case` with the same calls by code beside it (the code's kept, the
/// arm's counted). `Deep.Look`'s read (d1), `CommitIt` (d34) and `Send` (d48) run through
/// `PostIt`, and `OnArm` is raised (d2). The loop in a caller is [`run`]'s `LoopArm`.
#[test]
fn a_loop_and_what_an_arm_calls_are_code_only_in_the_same_arm() {
    const CALLS: &str = "                    PostIt(Variant);\n                    OnArm();\n";
    let in_a_loop =
        format!("                    for I := 1 to 10 do begin\n{CALLS}                    end;\n");
    let kept = |run: &Run, d: &str| match d {
        D1 => d1_at(run, "Look"),
        _ => in_loop_of(run, d, "ExecuteResponse"),
    };
    let plain = dispatcher(false, &post_arm(CALLS), "");
    let same = dispatcher(false, &post_arm(&in_a_loop), "");
    let around = dispatcher(true, &post_arm(CALLS), "");
    let beside = dispatcher(true, &post_arm(CALLS), CALLS);
    for d in [D1, D2, D34_CALLEE, D48] {
        assert_eq!(kept(&plain, d), 0, "{d}: no loop");
        let (no_loop, _) = counts(&plain, d);

        assert_eq!(kept(&same, d), 1, "{d}: the same arm");
        assert_eq!(counts(&same, d), (no_loop, 0), "{d}: the same arm");

        assert_eq!(kept(&around, d), 0, "{d}: round the case");
        assert_eq!(counts(&around, d), (no_loop + 1, 0), "{d}: round the case");

        // The callers reach all of it by code now: only the arm's own site is counted.
        assert_eq!(kept(&beside, d), 1, "{d}: code beside it");
        assert_eq!(counts(&beside, d), (1, 0), "{d}: code beside it");
    }
    // ENG-994: an arm's call is counted under the callee id alone. DISCRIMINATION: count it
    // under both.
    for (what, run) in [
        ("the same arm", &same),
        ("round the case", &around),
        ("code beside it", &beside),
    ] {
        assert_eq!(
            (kept(run, D34), counts(run, D34)),
            (0, (0, 0)),
            "{D34}: {what}"
        );
    }
}

/// The same for an arm's own table write, `Commit` and HTTP call.
#[test]
fn a_loop_and_an_arms_own_operation_are_code_only_in_the_same_arm() {
    const OWN: &str = "                    WorkflowResponse.Modify();\n                    Commit();\n                    Client.Get('https://example.com', Response);\n";
    let in_a_loop =
        format!("                    for I := 1 to 10 do begin\n{OWN}                    end;\n");
    let kept = |run: &Run, d: &str| match d {
        D1 => findings(run, d)
            .iter()
            .filter(|f| f.root_cause.contains("Modify on"))
            .count(),
        _ => in_loop_of(run, d, "ExecuteResponse"),
    };
    let plain = dispatcher(false, &post_arm(OWN), "");
    let same = dispatcher(false, &post_arm(&in_a_loop), "");
    let around = dispatcher(true, &post_arm(OWN), "");
    for d in [D1, D34, D48] {
        assert_eq!(kept(&plain, d), 0, "{d}: no loop");
        let (no_loop, _) = counts(&plain, d);
        assert_eq!(kept(&same, d), 1, "{d}: the same arm");
        assert_eq!(counts(&same, d), (no_loop, 0), "{d}: the same arm");
        assert_eq!(kept(&around, d), 0, "{d}: round the case");
        assert_eq!(counts(&around, d), (no_loop + 1, 0), "{d}: round the case");
    }
}

/// An arm's own `Commit` is no finding, but it still suppresses a code call that commits in the
/// same loop, as on master: that finding would be a new fingerprint (ENG-757 may lift this). It
/// is counted as covered. Without the arm's commit the call is the finding; beside a commit by
/// code it is suppressed as ever. ENG-994: the call's finding and its three counters are the
/// callee id's, the commit's are the default id's.
/// DISCRIMINATION: counting `suppressedByDirect`, or the covered call, under both ids fails here.
#[test]
fn d34_an_arms_commit_still_suppresses_a_code_call_in_its_loop() {
    const CALL: &str = "            Deep.CommitIt();\n";
    let none = post_arm("                    Deep.Look();\n");
    let arm = post_arm("                    Commit();\n");
    let commit_and_call = format!("            Commit();\n{CALL}");
    let suppressed = |run: &Run, d: &str| {
        let skipped = &stats(run, d).skipped;
        skipped.get("suppressedByDirect").copied().unwrap_or(0)
    };
    // Per id: (findings in the loop, the configured counts, `suppressedByDirect`).
    for (what, out, own, callee) in [
        (
            "an arm's commit",
            dispatcher(true, &arm, CALL),
            (0, (1, 0), 0),
            (0, (0, 1), 0),
        ),
        (
            "no commit",
            dispatcher(true, &none, CALL),
            (0, (0, 0), 0),
            (1, (0, 0), 0),
        ),
        (
            "a code commit",
            dispatcher(true, &none, &commit_and_call),
            (1, (0, 0), 0),
            (0, (0, 0), 1),
        ),
    ] {
        d34_leaves_out_what_the_callee_id_lists(&out, what);
        for (d, want) in [(D34, own), (D34_CALLEE, callee)] {
            let kept = in_loop_of(&out, d, "ExecuteResponse");
            let got = (kept, counts(&out, d), suppressed(&out, d));
            assert_eq!(got, want, "{what}: {d}");
        }
    }
}

/// The dispatcher also does by code what its arm does, so the walks from further up enter it:
/// d48 reports its own code call (from `LoopArm` and `LoopBoth`), never the arm's own call or
/// `Send`, and counts those at the two sites.
#[test]
fn d48_enters_a_dispatcher_by_code_and_skips_its_arm() {
    const GET: &str = "Client.Get('https://example.com', Response);\n";
    let arm = format!("                    PostIt(Variant);\n                    {GET}");
    let out = dispatcher(false, &post_arm(&arm), &format!("        {GET}"));
    let found = findings(&out, D48);
    let mut ends: Vec<(&str, u32)> = found
        .iter()
        .map(|f| {
            let end = f.evidence_path.last().expect("a path");
            (
                out.names[&end.routine_id].as_str(),
                end.source_anchor.start_line,
            )
        })
        .collect();
    assert_eq!(ends.len(), 2, "LoopArm and LoopBoth: {found:?}");
    ends.dedup();
    assert_eq!(ends.len(), 1, "one code call: {found:?}");
    assert_eq!(ends[0].0, "ExecuteResponse");
    assert_eq!(counts(&out, D48), (2, 0));
}

/// d2 shows the first database operation its walk finds. With the code call before and after
/// the `case` (the walk's order follows the call sites), it is never the arm's.
#[test]
fn d2_shows_no_path_through_an_arm() {
    const VARS: &str = "        WorkflowResponse: Record \"Workflow Response\";\n";
    const CASE: &str = "        case WorkflowResponse.\"Function Name\" of\n            PostCode():\n                PostIt(Variant);\n        end;\n";
    // The arm writes a table itself and calls `PostIt`.
    const ARM: &str = "        case WorkflowResponse.\"Function Name\" of\n            PostCode():\n                begin\n                    WorkflowResponse.Modify();\n                    PostIt(Variant);\n                end;\n        end;\n";
    let vars = format!("{VARS}        Deep: Codeunit \"WF Deep\";\n");
    for body in [
        format!("{ARM}        Deep.Look();\n"),
        format!("        Deep.Look();\n{ARM}"),
    ] {
        let out = run(
            &[NO_GET, (WORKFLOW, VARS, &vars), (WORKFLOW, CASE, &body)],
            false,
        );
        let found = findings(&out, D2);
        assert_eq!(found.len(), 1, "{found:?}");
        let path: Vec<&str> = found[0]
            .evidence_path
            .iter()
            .map(|s| out.names[&s.routine_id].as_str())
            .collect();
        assert_eq!(path.last(), Some(&"Look"), "{path:?}");
        assert!(!path.contains(&"PostIt"), "{path:?}");
    }
}

/// Rule E for d2 (sol r2 #6): in a loop round the `case`, the arm raises `OnArm` and code raises
/// it again after the `case`. The finding stays, at master's location: the first raise, the
/// arm's (first-wins), while its evidence is the code raise. The control: with no raise in the
/// arm, the location is the code raise.
#[test]
fn d2_keeps_the_first_raise_as_its_location_when_an_arm_raises_first() {
    const RAISE: &str = "            OnArm();\n";
    for (what, arm, first_is_the_arms) in [
        ("an arm's raise", "                    OnArm();\n", true),
        (
            "no raise in the arm",
            "                    Deep.Look();\n",
            false,
        ),
    ] {
        let out = dispatcher(true, &post_arm(arm), RAISE);
        let found: Vec<_> = findings(&out, D2)
            .into_iter()
            .filter(|f| out.names[&f.evidence_path[0].routine_id] == "ExecuteResponse")
            .collect();
        assert_eq!(found.len(), 1, "{what}: {found:?}");
        let (shown, raise) = (
            found[0].primary_location.start_line,
            found[0].evidence_path[0].source_anchor.start_line,
        );
        assert_eq!(
            shown < raise,
            first_is_the_arms,
            "{what}: {shown} / {raise}"
        );
        assert!(shown <= raise, "{what}: {shown} / {raise}");
    }
}

/// A checked run commits by itself; d34 and d35 read `Commit()` statements only, in an arm as in
/// code, so neither counts a finding it would never have reported.
#[test]
fn a_checked_run_in_an_arm_is_no_commit_for_d34_and_d35() {
    let arm = post_arm("                    if Codeunit.Run(Codeunit::\"WF Deep\") then;\n");
    let out = dispatcher(true, &arm, "");
    for d in [D34, D34_CALLEE, D35] {
        assert!(findings(&out, d).is_empty(), "{d}: {:?}", findings(&out, d));
        assert_eq!(counts(&out, d), (0, 0), "{d}");
    }
}

/// ENG-754: d1 leaves out an operation on a `var ... temporary` parameter when its callers pass
/// temporary records. A call in an arm proves nothing of the kind, but a physical record it passes
/// counts. (An arm that forwards a parameter: `closed_world_temp`'s own tests, as the one
/// catalogued dispatcher has no record parameter to forward by reference.)
#[test]
fn an_arm_does_not_prove_a_parameter_temporary() {
    const VARS: &str = "        WorkflowResponse: Record \"Workflow Response\";\n";
    const CASE: &str = "        case WorkflowResponse.\"Function Name\" of\n            PostCode():\n                PostIt(Variant);\n        end;\n";
    let vars = format!(
        "{VARS}        TempLog: Record \"WF Deep Log\" temporary;\n        PhysicalLog: Record \"WF Deep Log\";\n        Filler: Codeunit \"WF Filler\";\n"
    );
    let filler = r#"codeunit 52947 "WF Filler"
{
    procedure Fill(var TempLog: Record "WF Deep Log" temporary)
    var
        I: Integer;
    begin
        for I := 1 to 10 do
            TempLog.Insert();
    end;
}
"#;
    let kept = |arm: &str, code: &str| {
        let body = format!(
            "        case WorkflowResponse.\"Function Name\" of\n{}        end;\n{code}",
            post_arm(arm)
        );
        let out = run_files(
            &[(WORKFLOW, VARS, &vars), (WORKFLOW, CASE, &body)],
            false,
            &[("ws/src/Filler.al", filler)],
        );
        d1_at(&out, "Fill")
    };
    const TEMP: &str = "        Filler.Fill(TempLog);\n";
    const PHYSICAL: &str = "        Filler.Fill(PhysicalLog);\n";
    for (arm, code, want) in [
        ("", TEMP, 0),
        (TEMP, "", 1),
        (TEMP, TEMP, 0),
        (PHYSICAL, TEMP, 1),
    ] {
        assert_eq!(kept(arm, code), want, "arm {arm:?}, code {code:?}");
    }
}

/// ENG-398: d1 places a dependency's operation on the workspace call that reaches it from the loop.
/// An arm's call is no such place: alone it gives no finding, and beside the same call by code the
/// finding is on the code's, though the arm's comes first.
#[test]
fn an_arms_call_gives_a_dependencys_operation_no_place() {
    const VARS: &str = "        WorkflowResponse: Record \"Workflow Response\";\n";
    const CASE: &str = "        case WorkflowResponse.\"Function Name\" of\n            PostCode():\n                PostIt(Variant);\n        end;\n";
    const STORE: &str = "        Lib.Store();\n";
    let vars = format!("{VARS}        Lib: Codeunit \"WF Lib\";\n        I: Integer;\n");
    let places = |arm: &str, code: &str| {
        let body = format!(
            "        for I := 1 to 10 do begin\n        case WorkflowResponse.\"Function Name\" of\n{}        end;\n        I := I;\n{code}        end;\n",
            post_arm(arm)
        );
        // Without the fixture's own loops around the dispatcher: d1 would pick one of them.
        let once = |root: &str| {
            let call = format!("            {root}();\n");
            (format!("        for I := 1 to 10 do\n{call}"), call)
        };
        let (arm_root, both_root) = (once("ArmRoot"), once("BothRoot"));
        let t = workspace(
            &[
                (WORKFLOW, VARS, &vars),
                (WORKFLOW, CASE, &body),
                (WORKFLOW, &arm_root.0, &arm_root.1),
                (WORKFLOW, &both_root.0, &both_root.1),
            ],
            false,
            &[],
        );
        let text = std::fs::read_to_string(t.path().join(WORKFLOW)).unwrap();
        let out = run_ws(&t.path().join("ws"));
        d1_operations(&out)
            .into_iter()
            .filter(|(routine, o)| {
                *routine == "ExecuteResponse"
                    && o.finding
                        .affected_tables
                        .iter()
                        .any(|t| t.contains("52700"))
            })
            .map(|(_, o)| {
                let line = o.in_loop().source_anchor.start_line as usize;
                // The line before the call says which of the two it is.
                text.lines().nth(line - 1).unwrap().trim().to_string()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(places("", STORE), ["I := I;"], "by code");
    assert_eq!(places(STORE, ""), Vec::<String>::new(), "by the arm");
    assert_eq!(places(STORE, STORE), ["I := I;"], "both");
}

/// A loop in a routine the arm calls is code of that routine: it stays, and nothing more is
/// counted.
#[test]
fn a_loop_in_a_routine_an_arm_calls_stays() {
    const WORK: &str = "        Deep.Work();\n        Deep.CommitIt();\n        Deep.Send();\n        Deep.Look();\n";
    let vars = "    local procedure PostIt(var Variant: Variant)\n    var\n";
    let with_loop = format!("{vars}        I: Integer;\n");
    let looped = format!("        for I := 1 to 10 do begin\n{WORK}        end;\n");
    let plain = run(&[], false);
    let out = run(
        &[(WORKFLOW, vars, &with_loop), (WORKFLOW, WORK, &looped)],
        false,
    );
    assert_eq!((d1_at(&plain, "Look"), d1_at(&out, "Look")), (0, 1));
    for d in [D34_CALLEE, D48] {
        assert_eq!(in_loop_of(&out, d, "PostIt"), 1, "{d}");
    }
    for d in [D1, D34, D34_CALLEE, D48] {
        assert_eq!(counts(&out, d), counts(&plain, d), "{d}");
    }
}

/// d43 on the dispatcher's own raise and guarded write: two arms of one `case`, and an arm and
/// the `else`, are not the same arm, so only the same arm, or both by code, gives the finding.
#[test]
fn d43_a_raise_and_its_guarded_write_are_code_only_in_the_same_arm() {
    const RAISE: &str = "                    OnBeforeArm(IsHandled);\n";
    const WRITE: &str =
        "                    if not IsHandled then\n                        Deep.Work();\n";
    let raise_arm =
        format!("            'RAISE':\n                begin\n{RAISE}                end;\n");
    let write_else = format!("            else begin\n{WRITE}            end;\n");
    let by_arm = |case: String, after: &str| dispatcher(false, &case, after);
    for (what, out, kept) in [
        (
            "the same arm",
            by_arm(post_arm(&format!("{RAISE}{WRITE}")), ""),
            true,
        ),
        (
            "two arms",
            by_arm(format!("{raise_arm}{}", post_arm(WRITE)), ""),
            false,
        ),
        (
            "an arm and the else",
            by_arm(format!("{raise_arm}{write_else}"), ""),
            false,
        ),
        (
            "a raise in an arm, a write after the case",
            by_arm(raise_arm.clone(), WRITE),
            false,
        ),
        (
            "both by code",
            by_arm(
                post_arm("                    Deep.Look();\n"),
                &format!("{RAISE}{WRITE}"),
            ),
            true,
        ),
    ] {
        let found = findings(&out, D43);
        assert_eq!(found.len(), usize::from(kept), "{what}: {found:?}");
        assert_eq!(counts(&out, D43), (u64::from(!kept), 0), "{what}");
    }
}

/// d35 and d45 read what a subscriber's cone holds; the subscriber is further up than every
/// arm, so an arm's commit and write are dropped and counted, and the same made by code beside
/// it stay. (d44: the twins below.)
#[test]
fn d35_and_d45_keep_what_a_subscriber_does_by_code_beside_an_arm() {
    let handle = "    local procedure HandleStep()\n    begin\n        ArmRoot();\n";
    let beside = "    local procedure HandleStep()\n    var\n        Deep: Codeunit \"WF Deep\";\n    begin\n        ArmRoot();\n        Deep.CommitIt();\n        Deep.Work();\n";
    let (arm, code) = (run(&[], false), run(&[(WORKFLOW, handle, beside)], false));
    for d in [D35, D45] {
        assert!(findings(&arm, d).is_empty(), "{d}");
        assert_eq!(counts(&arm, d), (1, 0), "{d}");
        assert_eq!(findings(&code, d).len(), 1, "{d}: {:?}", findings(&code, d));
        assert_eq!(counts(&code, d), (0, 0), "{d}");
    }
}

/// The event shapes (`events/Events.al` says what each one is for).
#[test]
fn the_two_counters_tell_a_dropped_finding_from_a_covered_one() {
    let out = run(&[], true);
    // RunOnly and RunSmaller guard a write only an arm makes; RunCover's setter may write it.
    assert_eq!(counts(&out, D43), (2, 1));
    // OnPair and OnReadBoth lose a second writer, OnLook its reader; OnReadBoth's reader may
    // write the table itself.
    assert_eq!(counts(&out, D44), (3, 1));
    assert!(findings(&out, D44).is_empty(), "{:?}", findings(&out, D44));
}

/// d43: "the setter does not write it" and "nobody else writes it" count the arms, so no
/// finding appears and no other writer is lost because an arm left the code cone (d43 grades by
/// the coverage; a report shows at most `medium`).
#[test]
fn d43_judges_what_must_not_happen_with_the_arms() {
    let out = run(&[], true);
    let mut got: Vec<(&str, &str)> = findings(&out, D43)
        .iter()
        .map(|f| {
            let setter = f.evidence_path[1].routine_id.as_str();
            let coverage = f.root_cause.rsplit("coverage=").next().unwrap();
            (out.names[setter].as_str(), coverage)
        })
        .collect();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            ("SetOthers", "candidate-coverage"),
            ("SetQuiet", "no-other-writers"),
            ("SetSmaller", "candidate-coverage"),
        ]
    );
}

/// d44: an arm's ordinary write makes a group of fresh-key inserts collide: it happens only
/// through the arm, so it is counted and not reported.
#[test]
fn d44_an_arms_ordinary_write_beside_fresh_key_inserts_is_counted() {
    let media = (
        WORKFLOW,
        "        Deep: Codeunit \"WF Deep\";\n    begin\n        Deep.Work();\n        Deep.CommitIt();\n",
        "        Deep: Codeunit \"WF Deep\";\n        Tenant: Record \"Tenant Media\";\n    begin\n        Tenant.DeleteAll();\n        Deep.Work();\n        Deep.CommitIt();\n",
    );
    // The System app, so that "Tenant Media" is the table a Media import inserts into.
    let system = "{\n  \"id\": \"8874ed3a-0643-4247-9ced-7a7002f7135d\",\n  \"name\": \"System\",\n  \"publisher\": \"Microsoft\",\n  \"version\": \"1.0.0.0\",\n  \"runtime\": \"13.0\",\n  \"dependencies\": []\n}\n";
    let table = "table 2000000184 \"Tenant Media\"\n{\n    fields\n    {\n        field(1; ID; Guid) { }\n    }\n}\n";
    let out = run_files(
        &[
            media,
            (
                "ws/app.json",
                "  \"dependencies\": [\n",
                "  \"dependencies\": [\n    { \"id\": \"8874ed3a-0643-4247-9ced-7a7002f7135d\", \"name\": \"System\", \"publisher\": \"Microsoft\", \"version\": \"1.0.0.0\" },\n",
            ),
            (
                "ws/al-sem.dependencies.json",
                "\"../lib\"",
                "\"../lib\", \"../system\"",
            ),
        ],
        true,
        &[("system/app.json", system), ("system/src/Media.al", table)],
    );
    assert_eq!(counts(&out, D44), (4, 1));
    assert!(findings(&out, D44).is_empty(), "{:?}", findings(&out, D44));
}

// ---------------------------------------------------------------------------
// A finding that stays keeps its location and fingerprint, and one that a cap or a budget hid
// with the arms followed does not come in as new. Each test has a TWIN: the same AL with the
// arm-only write made by code ([`twin`]), which reports what the arms gave before.
// ---------------------------------------------------------------------------

/// The call that writes "WF Deep Log" only through the arm, and its twin by code (same lines).
const BY_ARM: &str = "        Roots.ArmRoot();\n";
const BY_CODE: &str = "        Deep.Work();\n";

fn twin(al: &str) -> String {
    assert!(al.contains(BY_ARM), "an arm-only write to replace");
    al.replace(BY_ARM, BY_CODE)
}

/// `OnTrio`: A, B and C write "WF Deep Log" (write/write). `OnTrioRead`: A and B write it, C
/// reads it (read/write). d44 has a finding at each of them; the test puts the arm at each in
/// turn.
const TRIO: &str = r#"codeunit 52930 "WF Trio"
{
    procedure Raise()
    begin
        OnTrio();
        OnTrioRead();
    end;

    [IntegrationEvent(false, false)]
    procedure OnTrio()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnTrioRead()
    begin
    end;
}
"#;
const SUBSCRIBERS: [&str; 3] = ["A", "B", "C"];

/// The event and its three subscribers, one file each; the subscriber `by_arm` writes only
/// through the arm, the others by code.
fn trio(by_arm: Option<&str>) -> Vec<(String, String)> {
    let mut files = vec![("ws/src/Trio.al".to_string(), TRIO.to_string())];
    for (n, s) in SUBSCRIBERS.iter().enumerate() {
        let write = if by_arm == Some(*s) { BY_ARM } else { BY_CODE };
        let read = if *s == "C" {
            "        if DeepLog.FindFirst() then;\n"
        } else {
            write
        };
        let sub = |event: &str, name: &str, body: &str| {
            format!(
                "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"WF Trio\", '{event}', '', false, false)]\n    local procedure {name}{s}()\n    var\n        Deep: Codeunit \"WF Deep\";\n        Roots: Codeunit \"WF Roots\";\n        DeepLog: Record \"WF Deep Log\";\n    begin\n{body}    end;\n"
            )
        };
        files.push((
            format!("ws/src/Trio{s}.al"),
            format!(
                "codeunit {} \"WF Trio {s}\"\n{{\n{}\n{}}}\n",
                52931 + n,
                sub("OnTrio", "Trio", write),
                sub("OnTrioRead", "Read", read),
            ),
        ));
    }
    files
}

fn trio_workspace(files: &[(String, String)]) -> tempfile::TempDir {
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(f, t)| (f.as_str(), t.as_str()))
        .collect();
    workspace(&[], false, &files)
}

/// d44, both kinds: the subscriber that writes only through the arm has no finding and is named in
/// none; the others keep theirs, with the same location and fingerprint, which is what a baseline
/// and an ignore match on. The tables that lost a subscriber are counted, also when their
/// collision stays (break: `held_back` leaves the subscriber out of a place -> 0 for "C").
#[test]
fn d44_drops_the_finding_of_an_arm_only_writer_and_keeps_the_others() {
    let code = run_ws(&trio_workspace(&trio(None)).path().join("ws"));
    let before = findings(&code, D44);
    // `OnTrio`: A, B, C. `OnTrioRead`: write/write at A and B, read/write at all three.
    assert_eq!(before.len(), 8, "{before:?}");
    assert_eq!(counts(&code, D44), (0, 0));
    for (by_arm, kept, only) in [("A", 4, 2), ("B", 4, 2), ("C", 7, 1)] {
        let arm = run_ws(&trio_workspace(&trio(Some(by_arm))).path().join("ws"));
        let got = findings(&arm, D44);
        assert_eq!(got.len(), kept, "{by_arm}: {got:?}");
        assert_eq!(counts(&arm, D44), (only, 0), "{by_arm}");
        for f in got {
            let before = before
                .iter()
                .find(|b| b.id == f.id)
                .unwrap_or_else(|| panic!("{} is the twin's too", f.id));
            assert_eq!(f.fingerprint, before.fingerprint, "{}", f.id);
            assert_eq!(f.primary_location, before.primary_location, "{}", f.id);
            // `ReadC` reads by code, whatever the arm is.
            if by_arm == "C" && f.id.contains("/ontrioread|") {
                continue;
            }
            let codeunit = format!("\"WF Trio {by_arm}\"");
            assert!(
                before.root_cause.contains(&codeunit),
                "{}",
                before.root_cause
            );
            assert!(!f.root_cause.contains(&codeunit), "{}", f.root_cause);
            for s in &f.evidence_path {
                assert!(!s.note.contains(&codeunit), "{}", s.note);
            }
        }
    }
}

/// `alsem analyze --detector d44` on `ws`, from the command's arguments to its JSON findings.
fn analyze_d44(ws: &Path, baseline: Option<&Path>) -> Vec<serde_json::Value> {
    use crate::engine::gate::run::{AnalyzeArgs, OutputFormat, run_analyze_with_exit};
    let args = AnalyzeArgs {
        workspace: ws.to_str().unwrap().to_string(),
        min_severity: None,
        detector: Some(D44.to_string()),
        preset: None,
        scope: crate::engine::gate::filter::Scope::Primary,
        limit: None,
        format: OutputFormat::Json,
        sarif_version_override: None,
        fail_on: None,
        require_dependencies: false,
        baseline: baseline.map(|p| p.to_str().unwrap().to_string()),
        update_baseline: false,
        disable_inline_suppression: false,
        group_by: None,
        deterministic: true,
        with_evidence: false,
        single_app: false,
        focus: None,
    };
    let (out, _, _, _) =
        run_analyze_with_exit(&args.read_inputs(), &args.read_request(), &args, "0.0.0")
            .unwrap_or_else(|e| panic!("analyze: {e}"));
    let doc: serde_json::Value = serde_json::from_str(&out).expect("json");
    let found = doc["payload"]["findings"].as_array().expect("findings");
    found.clone()
}

/// What a user wrote before ENG-762 still silences the findings d44 keeps: a baseline, and an
/// `al-sem-ignore`. The fingerprints and the lines are those the alsem of ENG-757 (e81439a11,
/// without ENG-762) gave for these very files, the arm's write counted as code.
#[test]
fn d44_an_old_baseline_and_an_old_ignore_still_silence_what_stays() {
    // `TrioB` and `TrioC`: `OnTrio` at line 4, `OnTrioRead` at line 14.
    const STAYS: [&str; 4] = [
        "68849aa3b77b5902",
        "7db5a27d6ecc2bc1",
        "ee7998feb95f8a10",
        "fba8cf53e96abbea",
    ];
    // At `TrioA`, the arm-only writer, and the write/write of `OnTrioRead` it made at `TrioB`.
    const GOES: [&str; 4] = [
        "113aca8cf646fadd",
        "1b9a369f9bba4a86",
        "6f46fb528f542d7a",
        "9304029e672c0286",
    ];
    let mut files = trio(Some("A"));
    let t = trio_workspace(&files);
    let ws = t.path().join("ws");

    let mut shown: Vec<String> = analyze_d44(&ws, None)
        .iter()
        .map(|f| f["fingerprint"].as_str().unwrap().to_string())
        .collect();
    shown.sort_unstable();
    assert_eq!(shown, STAYS, "without a baseline or a comment");

    let old: std::collections::BTreeSet<&str> = STAYS.into_iter().chain(GOES).collect();
    let entries: Vec<_> = old
        .iter()
        .map(|f| serde_json::json!({ "fingerprint": f, "detector": D44, "scope": "primary" }))
        .collect();
    let lib = "dc0dc0dc-0000-4000-8000-0000000000dd";
    let baseline = t.path().join("baseline.json");
    let text = serde_json::json!({
        "schemaVersion": "3",
        "fingerprintScheme": "al-sem/v2",
        "generatedAt": "1970-01-01T00:00:00.000Z",
        "universe": "cross-app",
        "primaryApp": "437dbf0e-84ff-417a-965d-ed2bb9650972",
        "bodiedApps": [lib],
        "loadedApps": [lib],
        "fingerprints": old,
        "entries": entries,
    });
    std::fs::write(&baseline, text.to_string()).unwrap();
    let left = analyze_d44(&ws, Some(&baseline));
    assert!(left.is_empty(), "the old baseline: {left:?}");

    for (path, text) in &mut files {
        if path.ends_with("TrioB.al") || path.ends_with("TrioC.al") {
            let mut al: Vec<String> = text.lines().map(str::to_string).collect();
            for line in [14, 4] {
                al.insert(line - 1, format!("    // al-sem-ignore {D44}: wanted"));
            }
            *text = al.join("\n");
        }
    }
    let left = analyze_d44(&trio_workspace(&files).path().join("ws"), None);
    assert!(left.is_empty(), "the old comments: {left:?}");
}

/// d44 on an event and a table of the library: two of its own subscribers collide by code, an own
/// one joins only through the arm. The finding at the publisher stays and does not name it, and
/// the table is counted (break: `held_back` leaves the subscriber out of a place -> (0, 0) for
/// the reader).
#[test]
fn d44_counts_an_arm_only_subscriber_of_a_dependency_only_finding() {
    let lib = |two: &str| {
        format!(
            "codeunit 52710 \"WF Lib Pub\"\n{{\n    procedure Raise()\n    begin\n        OnLib();\n    end;\n\n    procedure Peek()\n    var\n        LibLog: Record \"WF Lib Log\";\n    begin\n        if LibLog.FindFirst() then;\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnLib()\n    begin\n    end;\n}}\n\ncodeunit 52711 \"WF Lib Subs\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"WF Lib Pub\", 'OnLib', '', false, false)]\n    local procedure LibOne()\n    var\n        Lib: Codeunit \"WF Lib\";\n    begin\n        Lib.Store();\n    end;\n\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"WF Lib Pub\", 'OnLib', '', false, false)]\n    local procedure LibTwo()\n    var\n        Lib: Codeunit \"WF Lib\";\n        Pub: Codeunit \"WF Lib Pub\";\n    begin\n        {two}\n    end;\n}}\n"
        )
    };
    let own = "codeunit 52938 \"WF Own\"\n{\n    procedure Raise()\n    var\n        Pub: Codeunit \"WF Lib Pub\";\n    begin\n        Pub.Raise();\n    end;\n\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"WF Lib Pub\", 'OnLib', '', false, false)]\n    local procedure OwnArm()\n    var\n        Roots: Codeunit \"WF Roots\";\n    begin\n        Roots.ArmRoot();\n    end;\n}\n";
    // The arm's read of "WF Side Log" becomes one of the library's table.
    let peek = (
        WORKFLOW,
        "        SideLog: Record \"WF Side Log\";\n    begin\n        if SideLog.FindFirst() then;\n",
        "        Pub: Codeunit \"WF Lib Pub\";\n    begin\n        Pub.Peek();\n",
    );
    for (what, edit, two, prefix) in [
        ("an arm's read", peek, "Pub.Peek();", "d44-rw/"),
        ("an arm's write", IN_LIB[1], "Lib.Store();", "d44/"),
    ] {
        let t = workspace(
            &[edit],
            false,
            &[("lib/src/Pub.al", &lib(two)), ("ws/src/Own.al", own)],
        );
        // The publisher is the library's, so only `--scope all` shows the finding.
        let out = run_ws_at(&t.path().join("ws"), false);
        let found = findings(&out, D44);
        assert_eq!(found.len(), 1, "{what}: {found:?}");
        let f = found[0];
        assert!(
            f.id.starts_with(prefix) && f.id.ends_with('|'),
            "{what}: {}",
            f.id
        );
        assert!(f.root_cause.contains("LibTwo"), "{what}: {}", f.root_cause);
        assert!(!f.root_cause.contains("OwnArm"), "{what}: {}", f.root_cause);
        assert_eq!(counts(&out, D44), (1, 0), "{what}");
    }
}

/// The calls d44 shows are the code's. The dispatcher writes the table by code four calls down,
/// and in its arm two calls down or itself: both are shorter, and neither is shown (breaks: the
/// uncut graph in `table_paths` -> `PostIt`; its operations in an arm kept -> the way ends at
/// `ExecuteResponse`).
#[test]
fn d44_shows_the_way_by_code_through_a_dispatcher() {
    let chain = "codeunit 52937 \"WF Chain\"\n{\n    procedure L1()\n    begin\n        L2();\n    end;\n\n    local procedure L2()\n    begin\n        L3();\n    end;\n\n    local procedure L3()\n    var\n        Deep: Codeunit \"WF Deep\";\n    begin\n        Deep.Work();\n    end;\n}\n";
    let vars = "        WorkflowResponse: Record \"Workflow Response\";\n    begin\n";
    let more_vars = "        WorkflowResponse: Record \"Workflow Response\";\n        DeepLog: Record \"WF Deep Log\";\n        Chain: Codeunit \"WF Chain\";\n    begin\n";
    let end = "                PostIt(Variant);\n        end;\n";
    for arm in ["PostIt(Variant);", "DeepLog.Insert();"] {
        let body = format!("                {arm}\n        end;\n        Chain.L1();\n");
        // `PairArm` calls the dispatcher, `PairCode` writes the table.
        let out = run_files(
            &[(WORKFLOW, vars, more_vars), (WORKFLOW, end, &body)],
            true,
            &[("ws/src/Chain.al", chain)],
        );
        let at = |f: &&crate::engine::l5::finding::Finding| {
            f.id.starts_with("d44/")
                && out.names[&f.primary_location.enclosing_routine_id] == "PairArm"
        };
        let found: Vec<_> = findings(&out, D44).into_iter().filter(at).collect();
        assert_eq!(found.len(), 1, "{arm}: {found:?}");
        let way: Vec<&str> = found[0]
            .evidence_path
            .iter()
            .filter(|s| s.note.starts_with("PairArm in "))
            .map(|s| out.names[&s.routine_id].as_str())
            .collect();
        assert_eq!(
            way,
            [
                "PairArm",
                "PairArm",
                "ArmRoot",
                "ExecuteResponse",
                "L1",
                "L2",
                "L3",
                "Work"
            ],
            "{arm}"
        );
    }
}

/// One event whose subscriber `ManyA` writes "WF Deep Log" only through the arm and `n` tables,
/// numbered from `first`, by code.
fn many(first: u32, n: u32) -> String {
    let mut al = String::new();
    let (mut vars, mut writes) = (String::new(), String::new());
    for t in first..first + n {
        al += &format!(
            "table {t} \"WF Many {t}\"\n{{\n    fields\n    {{\n        field(1; \"No.\"; Integer) {{ }}\n    }}\n}}\n\n"
        );
        vars += &format!("        T{t}: Record \"WF Many {t}\";\n");
        writes += &format!("        T{t}.Insert();\n");
    }
    al += "codeunit 52934 \"WF Many\"\n{\n    procedure Raise()\n    begin\n        OnMany();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnMany()\n    begin\n    end;\n}\n";
    al += &format!(
        "\ncodeunit 52935 \"WF ManyA\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"WF Many\", 'OnMany', '', false, false)]\n    local procedure ManyA()\n    var\n        Deep: Codeunit \"WF Deep\";\n        Roots: Codeunit \"WF Roots\";\n{vars}    begin\n{BY_ARM}{writes}    end;\n}}\n"
    );
    al
}

fn output_capped(run: &Run, detector: &str) -> u64 {
    run.out
        .detector_stats
        .iter()
        .find(|s| s.detector == detector)
        .and_then(|s| s.skipped.get("outputCapped").copied())
        .unwrap_or(0)
}

/// One table more than the cap. "WF Deep Log" (52908) first in id order: its finding goes away,
/// and the last table, which the cap hid, stays hidden and is counted. Last in id order: the cap
/// hid only a finding that code does not back, so nothing is counted.
#[test]
fn d45_a_dropped_finding_makes_no_room_under_the_cap() {
    let (detector, cap) = (D45, 16);
    for (first, want, capped) in [(52940, cap - 1, 1), (52860, cap, 0)] {
        let al = many(first, cap);
        let code = run_files(&[], false, &[("ws/src/Many.al", &twin(&al))]);
        let arm = run_files(&[], false, &[("ws/src/Many.al", &al)]);
        let prints = |r: &Run| -> std::collections::BTreeSet<String> {
            findings(r, detector)
                .iter()
                .map(|f| f.fingerprint.clone().expect("a fingerprint"))
                .collect()
        };
        let (before, after) = (prints(&code), prints(&arm));
        assert_eq!(before.len(), cap as usize, "the twin fills the cap");
        assert_eq!(output_capped(&code, detector), 1, "{first}: the twin");
        let new: Vec<_> = after.difference(&before).collect();
        assert!(new.is_empty(), "{first}: {new:?}");
        assert_eq!(after.len(), want as usize, "{first}");
        assert_eq!(output_capped(&arm, detector), capped, "{first}");
    }
}

/// d2 lists the tables its subscribers write by code; the root cause ends with how many more
/// an arm may write. `HandleStep` writes "WF Deep Log" only through the arm; its twin by code.
#[test]
fn d2_says_how_many_arm_tables_its_list_leaves_out() {
    const PLAIN: &str =
        "LoopEvent raises OnStep inside a loop; subscribers touch the database every iteration.";
    let of = |out: &Run| {
        let got = findings(out, D2);
        assert_eq!(got.len(), 1, "{got:?}");
        (
            got[0].root_cause.clone(),
            // "WF Deep Log".
            got[0].affected_tables.iter().any(|t| t.ends_with("/52908")),
            got[0].fingerprint.clone(),
        )
    };
    let arm = of(&run(&[], false));
    let code = of(&run(
        &[(
            WORKFLOW,
            "    local procedure HandleStep()\n    begin\n        ArmRoot();\n",
            "    local procedure HandleStep()\n    begin\n        BothRoot();\n",
        )],
        false,
    ));
    assert_eq!(
        arm.0,
        format!(
            "{PLAIN} Through a configured workflow (Workflow Response Handling) the subscribers \
             may write up to 1 more table, not listed."
        )
    );
    assert_eq!(code.0, PLAIN);
    assert_eq!((arm.1, code.1), (false, true), "the list is by code");
    assert_eq!(arm.2, code.2, "the fingerprint");
}

/// d50 the same: `Checked` writes "WF Side Log" by code and "WF Deep Log" only through the arm
/// before its checked run; its twin writes both by code.
#[test]
fn d50_says_how_many_arm_tables_its_list_leaves_out() {
    let checked = r#"codeunit 52943 "WF Checked"
{
    procedure Checked()
    var
        SideLog: Record "WF Side Log";
        Deep: Codeunit "WF Deep";
        Roots: Codeunit "WF Roots";
    begin
        SideLog.Insert();
        Roots.ArmRoot();
        if Codeunit.Run(Codeunit::"WF Nothing") then;
    end;
}

codeunit 52944 "WF Nothing"
{
    trigger OnRun()
    begin
    end;
}
"#;
    let of = |al: &str| {
        let work = (WORKFLOW, WORK_AND_COMMIT, "        Deep.Work();\n");
        let out = run_files(&[work], false, &[("ws/src/Checked.al", al)]);
        let f = findings(&out, "d50-checked-run-implicit-commit")
            .into_iter()
            .find(|f| out.names[&f.primary_location.enclosing_routine_id] == "Checked")
            .expect("a pending write at the checked run")
            .clone();
        (f.root_cause, f.affected_tables.len(), f.fingerprint)
    };
    let (arm, code) = (of(checked), of(&twin(checked)));
    let says = " Through a configured workflow (Workflow Response Handling) up to 1 more table \
                may be pending, not listed.";
    assert!(arm.0.contains("(WF Side Log)"), "{}", arm.0);
    assert!(arm.0.ends_with(says), "{}", arm.0);
    assert!(!code.0.contains("configured workflow"), "{}", code.0);
    assert_eq!((arm.1, code.1), (1, 2), "the list is by code");
    assert_eq!(arm.2, code.2, "the fingerprint");
}

/// ENG-1026: a routine writes the temporary record it is handed, and an arm writes a stored one of
/// the same table: d50 counts the arm's table, and does not list it. The routine is read from its
/// row, or walked (it has a checked run of its own); called, with a record known to be temporary
/// or not, or a sibling subscriber.
#[test]
fn d50_counts_an_arms_table_beside_a_temporary_record_of_it() {
    const CALLS: &str = r#"
    procedure Checked()
    var
        SideLog: Record "WF Side Log";
        TempDeep: Record "WF Deep Log" temporary;
    begin
        SideLog.Insert();
        Save(TempDeep);
        if Codeunit.Run(Codeunit::"WF Nothing") then;
    end;
"#;
    // Nobody is seen to call it, so nothing says what `Deep` is.
    const HANDS_ON: &str = r#"
    procedure Checked(var Deep: Record "WF Deep Log")
    var
        SideLog: Record "WF Side Log";
    begin
        SideLog.Insert();
        Save(Deep);
        if Codeunit.Run(Codeunit::"WF Nothing") then;
    end;
"#;
    const RAISES: &str = r#"
    procedure Raise()
    var
        TempDeep: Record "WF Deep Log" temporary;
    begin
        OnSave(TempDeep);
    end;

    [IntegrationEvent(false, false)]
    internal procedure OnSave(var TempDeep: Record "WF Deep Log" temporary)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Buffered", 'OnSave', '', false, false)]
    local procedure Checked(var TempDeep: Record "WF Deep Log" temporary)
    var
        SideLog: Record "WF Side Log";
    begin
        SideLog.Insert();
        if Codeunit.Run(Codeunit::"WF Nothing") then;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Buffered", 'OnSave', '', false, false)]"#;
    const WALKED: &str = "        if Codeunit.Run(Codeunit::\"WF Nothing\") then;\n";
    const STARTS: &str = "        Roots.ArmRoot();\n";
    // The arm's write is in that run's own transaction: "up to" may count it, no list may name it.
    const STARTS_IN_A_RUN: &str = "        if Codeunit.Run(Codeunit::\"WF Starts\") then;\n";
    for (case, checked, first, start) in [
        ("read from its row", CALLS, "", STARTS),
        ("walked", CALLS, WALKED, STARTS),
        ("started in a checked run", CALLS, "", STARTS_IN_A_RUN),
        ("record not known", HANDS_ON, WALKED, STARTS),
        ("sibling, read from its row", RAISES, "", STARTS),
        ("sibling, walked", RAISES, WALKED, STARTS),
    ] {
        let al = format!(
            r#"codeunit 52943 "WF Buffered"
{{{checked}
    local procedure Save(var TempDeep: Record "WF Deep Log" temporary)
    var
        Roots: Codeunit "WF Roots";
    begin
{first}        TempDeep.Insert();
{start}    end;
}}

codeunit 52944 "WF Nothing"
{{
    trigger OnRun()
    begin
    end;
}}

codeunit 52946 "WF Starts"
{{
    trigger OnRun()
    var
        Roots: Codeunit "WF Roots";
    begin
        Roots.ArmRoot();
    end;
}}
"#
        );
        let work = (WORKFLOW, WORK_AND_COMMIT, "        Deep.Work();\n");
        let out = run_files(&[work], false, &[("ws/src/Buffered.al", &al)]);
        let f = findings(&out, "d50-checked-run-implicit-commit")
            .into_iter()
            .find(|f| out.names[&f.primary_location.enclosing_routine_id] == "Checked")
            .unwrap_or_else(|| panic!("{case}: no pending write at the checked run"))
            .clone();
        let counted = f.root_cause.contains("up to 1 more table");
        assert_eq!(
            (counted, f.affected_tables.len()),
            (true, 1),
            "{case}: {}",
            f.root_cause
        );
    }
}

const GET: &str = "        if not WorkflowResponse.Get(";
const ARM: &str = "            PostCode():\n                PostIt(Variant);\n        end;\n";
const WORK_AND_COMMIT: &str = "        Deep.Work();\n        Deep.CommitIt();\n";

/// The dispatcher itself in the workspace: what one of its arms wrote before a Commit need not
/// have run, so the Commit's `transactionContext` is `unknown` with the reason; a write by code,
/// and one in the Commit's own arm, are certain. d9 still counts every pending table (ENG-778).
#[test]
fn a_commit_in_the_dispatcher_tells_its_arms_writes_from_code() {
    use super::configured_answer_tests::prove_commit_contexts;
    // A code write after the call would be pending from a loop's earlier pass.
    let no_both = (
        WORKFLOW,
        "        Handling.ExecuteResponse(V, StepInstance, V);\n        Deep.Work();\n",
        "        Handling.ExecuteResponse(V, StepInstance, V);\n",
    );
    let commit_after = format!("{ARM}        Commit();\n");
    let insert_then_commit_after = commit_after.replace(
        "                PostIt(Variant);\n",
        "                begin\n                    WorkflowResponse.Insert();\n                    PostIt(Variant);\n                end;\n",
    );
    let insert_then_commit_in = ARM.replace(
        "                PostIt(Variant);\n",
        "                begin\n                    WorkflowResponse.Insert();\n                    PostIt(Variant);\n                end;\n",
    );
    let code_write = format!("        WorkflowResponse.Insert();\n{GET}");
    let work = (WORKFLOW, WORK_AND_COMMIT, "        Deep.Work();\n");
    let nothing = (WORKFLOW, WORK_AND_COMMIT, "");
    let contexts = |edits: &[(&str, &str, &str)], routine: &str| {
        let t = workspace(edits, false, &[]);
        prove_commit_contexts(
            &t.path().join("ws"),
            &format!("Workflow Response Handling.{routine}"),
        )
    };
    let is = |value: &str, reason: &str| vec![(value.to_string(), reason.to_string())];
    let after = (WORKFLOW, ARM, commit_after.as_str());

    // The arm's callee writes; the arm writes itself.
    let by_arm = is("unknown", "configured-dispatch");
    assert_eq!(contexts(&[no_both, after, work], "ExecuteResponse"), by_arm);
    let own = (WORKFLOW, ARM, insert_then_commit_after.as_str());
    assert_eq!(
        contexts(&[no_both, own, nothing], "ExecuteResponse"),
        by_arm
    );

    // Code writes too; nothing writes.
    let by_code = is("span-has-known-writes", "-");
    let code = (WORKFLOW, GET, code_write.as_str());
    assert_eq!(
        contexts(&[no_both, after, work, code], "ExecuteResponse"),
        by_code
    );
    assert_eq!(
        contexts(&[no_both, after, nothing], "ExecuteResponse"),
        is("span-has-no-known-writes", "-")
    );

    // The write and the call that commits are in one arm.
    let commit_only = (WORKFLOW, WORK_AND_COMMIT, "        Commit();\n");
    let same_arm = (WORKFLOW, ARM, insert_then_commit_in.as_str());
    assert_eq!(
        contexts(&[no_both, same_arm, commit_only], "PostIt"),
        by_code
    );

    // d9 as before: both tables the arm writes.
    let d9 = run(&[no_both, own, work], false);
    let after_case = findings(&d9, "d9-transaction-span-summary")
        .into_iter()
        .find(|f| d9.names[&f.primary_location.enclosing_routine_id] == "ExecuteResponse")
        .expect("the span that ends in ExecuteResponse");
    assert_eq!(after_case.affected_tables.len(), 2, "{after_case:?}");
}

/// `callers-have-pending-writes` where the caller is the dispatcher: a write in one of its arms
/// before the call is answered as a callee's arm-only write is, neither `yes` nor `no`. A write
/// by code is the witness (named, not the arm's earlier one), and one in the call's own arm is
/// certain. No loops: an earlier pass would bring the callee's case into every answer.
#[test]
fn an_arms_write_of_the_dispatcher_is_no_callers_pending_write_and_no_absence() {
    use super::configured_answer_tests::{answer, blocker_kinds, line_in, prove_with};
    const ASK: (&str, &str) = (
        "ws/src/Ask.al",
        "codeunit 52943 \"WF Ask\"\n{\n    procedure Ask()\n    begin\n    end;\n}\n",
    );
    const VARS: &str = "        WorkflowResponse: Record \"Workflow Response\";\n";
    const POST: &str = "                PostIt(Variant);\n";
    let vars = format!("{VARS}        AskIt: Codeunit \"WF Ask\";\n");
    let base = [
        (WORKFLOW, VARS, vars.as_str()),
        (
            WORKFLOW,
            "        Handling.ExecuteResponse(V, StepInstance, V);\n        Deep.Work();\n",
            "        Handling.ExecuteResponse(V, StepInstance, V);\n",
        ),
        (
            WORKFLOW,
            "        for I := 1 to 10 do\n            ArmRoot();\n",
            "        ArmRoot();\n",
        ),
        (
            WORKFLOW,
            "        for I := 1 to 10 do\n            BothRoot();\n",
            "        BothRoot();\n",
        ),
        (
            WORKFLOW,
            "        for I := 1 to 10 do\n            OnStep();\n",
            "        OnStep();\n",
        ),
    ];
    // The answer, whether an arm blocks it, and the witness lines. `post`: what `PostIt` does
    // first; `arm`: the arm's body; `after`: what follows the `case`.
    let ask = |post: &str, arm: &str, after: &str| {
        let arm = format!("                begin\n{arm}                end;\n");
        let case = ARM.replace(POST, &arm) + after;
        let edits = [
            &base[..],
            &[
                (WORKFLOW, WORK_AND_COMMIT, post),
                (WORKFLOW, ARM, case.as_str()),
            ][..],
        ]
        .concat();
        let t = workspace(&edits, false, &[ASK]);
        let ws = t.path().join("ws");
        let v = prove_with(&ws, "WF Ask.Ask", "callers-have-pending-writes", None, true);
        let by_arm = blocker_kinds(&v).iter().any(|k| k == "configured-dispatch");
        let lines: Vec<u64> = v["payload"]["result"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["evidence"]["line"].as_u64().unwrap())
            .collect();
        let code = after
            .contains("// CODE")
            .then(|| line_in(&ws, "src/Workflow.al", "// CODE") as u64);
        (answer(&v).to_string(), by_arm, lines, code)
    };
    let insert = "                    WorkflowResponse.Insert();\n";
    let own = format!("{insert}{POST}");
    let call = "        AskIt.Ask();\n";

    for (what, post, arm) in [
        ("the arm writes", "", own.as_str()),
        ("the arm's callee writes", "        Deep.Work();\n", POST),
    ] {
        let (a, by_arm, lines, _) = ask(post, arm, call);
        assert_eq!((a.as_str(), by_arm), ("unknown", true), "{what}");
        assert!(lines.is_empty(), "{what}: {lines:?}");
    }
    let (a, by_arm, ..) = ask("", POST, call);
    assert_eq!((a.as_str(), by_arm), ("no", false), "nothing writes");

    let by_code = format!("        WorkflowResponse.Insert(); // CODE\n{call}");
    let (a, _, lines, code) = ask("", &own, &by_code);
    assert_eq!(a, "yes", "code writes too");
    assert_eq!(lines, [code.unwrap()], "the witness is the code's write");

    let same = format!("{insert}                    AskIt.Ask();\n");
    let (a, by_arm, ..) = ask("", &same, "");
    assert_eq!((a.as_str(), by_arm), ("yes", false), "the call's own arm");
}

/// The dispatcher writes "WF Deep Log" by code only inside a checked `Codeunit.Run` (its own
/// transaction, so not pending after it) and in an arm: a caller's Commit after it is in an
/// unknown transaction, not one with known writes.
#[test]
fn an_arms_write_behind_a_callers_commit_is_not_made_certain_by_a_checked_run() {
    use super::configured_answer_tests::prove_commit_contexts;
    let run_first = format!("        if Codeunit.Run(Codeunit::\"WF Runner\") then;\n{GET}");
    let runner = r#"codeunit 52941 "WF Runner"
{
    trigger OnRun()
    var
        DeepLog: Record "WF Deep Log";
    begin
        DeepLog.Insert();
    end;
}

codeunit 52942 "WF After"
{
    procedure CommitAfter()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
        Commit();
    end;
}
"#;
    let t = workspace(
        &[
            (WORKFLOW, GET, run_first.as_str()),
            (WORKFLOW, WORK_AND_COMMIT, "        Deep.Work();\n"),
        ],
        false,
        &[("ws/src/Runner.al", runner)],
    );
    let got = prove_commit_contexts(&t.path().join("ws"), "WF After.CommitAfter");
    let has = |value: &str| got.iter().any(|(v, _)| v == value);
    assert!(
        got.contains(&("unknown".to_string(), "configured-dispatch".to_string())),
        "{got:?}"
    );
    assert!(!has("span-has-known-writes"), "{got:?}");
}

/// `Entry` runs the arm first, then an HTTP call and a write by code. The arm leads to a ladder
/// of calls; when each step calls the next twice, a walk that follows arms spends its 500 nodes
/// there and never gets to the code behind it, so d2 and d48 reported nothing. Leaving the arm
/// out must not bring those findings in. With a narrow ladder both walks find them: they stay.
#[test]
fn a_finding_the_node_budget_hid_behind_an_arm_stays_hidden() {
    let ladder_in_arm = (
        WORKFLOW,
        "        Deep: Codeunit \"WF Deep\";\n    begin\n        Deep.Work();\n        Deep.CommitIt();\n        Deep.Send();\n        Deep.Look();\n",
        "        Ladder: Codeunit \"WF Ladder\";\n    begin\n        Ladder.Step0();\n",
    );
    let budget = r#"codeunit 52937 "WF Budget"
{
    procedure LoopEntry()
    var
        I: Integer;
    begin
        for I := 1 to 10 do
            Entry();
    end;

    procedure LoopRaise()
    var
        I: Integer;
    begin
        for I := 1 to 10 do
            OnBudget();
    end;

    [IntegrationEvent(false, false)]
    procedure OnBudget()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Budget", 'OnBudget', '', false, false)]
    local procedure HandleBudget()
    begin
        Entry();
    end;

    procedure Entry()
    var
        Far: Codeunit "WF Far";
        Roots: Codeunit "WF Roots";
    begin
        Roots.ArmRoot();
        Far.Fetch();
        Far.Store();
    end;
}

codeunit 52938 "WF Far"
{
    procedure Fetch()
    var
        Client: HttpClient;
        Response: HttpResponseMessage;
    begin
        Client.Get('https://example.com', Response);
    end;

    procedure Store()
    var
        SideLog: Record "WF Side Log";
    begin
        SideLog.Insert();
    end;
}
"#;
    for (calls, want) in [(1, 1), (2, 0)] {
        let mut al = format!("{budget}\ncodeunit 52939 \"WF Ladder\"\n{{\n");
        for step in 0..9 {
            let next = format!("        Step{}();\n", step + 1).repeat(calls);
            al += &format!("    procedure Step{step}()\n    begin\n{next}    end;\n\n");
        }
        // The last step touches a table only by a loop's own `Next`, which d2 never reports.
        al += "    procedure Step9()\n    var\n        SideLog: Record \"WF Side Log\";\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n        I: Integer;\n    begin\n        repeat\n            I += 1;\n        until SideLog.Next() = 0;\n        Client.Get('https://example.com', Response);\n    end;\n}\n";
        let out = run_files(
            &[NO_GET, ladder_in_arm],
            false,
            &[("ws/src/Budget.al", &al)],
        );
        for d in [D2, D48] {
            let got = findings(&out, d);
            assert_eq!(got.len(), want, "{d}, {calls} call(s) a step: {got:?}");
        }
    }
}
