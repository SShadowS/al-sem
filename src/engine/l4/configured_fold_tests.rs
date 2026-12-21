//! ENG-762 stage (c): the fold over `G'` (the `configured` edges cut) and the conditional
//! class beside it, on `tests/fixtures/dependency-callers` (its README states the paths) and
//! on hand graphs. Each fixture test folds the production cross-app base the way the
//! detectors do (`detector_context::compose_capabilities`), so the call site that hands the
//! fold the model's configured sites is in every test.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use al_syntax::IdentifierFoldExt;

use super::{R3a5CrossAppBase, build_cross_app_base, compose_cone_over_graph};
use crate::engine::l4::cone_derived::scope_of::derived_only;
use crate::engine::l4::cone_derived::test_facts::{call_edge, fact};
use crate::engine::l4::cone_derived::{CodeAndArms, ConeScope, MAY_COMMIT, WitnessScope};
use crate::engine::l5::detector_context::{
    CapabilityAnalysis, compose_capabilities, det_cone_inputs,
};
use crate::program::impact_graph::configured_dispatch::CONDITION;
use crate::program::inputs::WorkspaceInputs;
use crate::program::model::program_calls::configured_sites_tests::{copy_dir, fixture};

/// A copy of the fixture with each `(file, from, to)` applied (asserted to apply once).
pub(super) fn edited(edits: &[(&str, &str, &str)]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    copy_dir(&fixture(), t.path());
    for (file, from, to) in edits {
        let p = t.path().join(file);
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(
            text.matches(from).count(),
            1,
            "{file}: {from:?} applies once"
        );
        std::fs::write(&p, text.replacen(from, to, 1)).unwrap();
    }
    t
}

/// The cross-app base over `ws` and its detector fold (derived rows, no raw facts).
fn fold(ws: &Path) -> (R3a5CrossAppBase, CapabilityAnalysis) {
    let inputs = Arc::new(WorkspaceInputs::read(ws, &Default::default()));
    let base = build_cross_app_base(&inputs).unwrap_or_else(|_| panic!("cross-app base"));
    let scope = ConeScope {
        derived: true,
        raw: WitnessScope::None,
    };
    let rel = base.rel();
    let (caps, _) = compose_capabilities(
        &base.resolved,
        rel,
        det_cone_inputs(&base.resolved, rel),
        scope,
        1,
    );
    (base, caps)
}

/// The id of the one routine named `name`.
pub(super) fn id(base: &R3a5CrossAppBase, name: &str) -> String {
    let mut ids: Vec<&str> = base
        .resolved
        .workspace
        .routines
        .iter()
        .filter(|r| r.name.eq_fold_identifier(name))
        .map(|r| r.id.as_str())
        .collect();
    ids.dedup();
    assert_eq!(ids.len(), 1, "one routine named {name}: {ids:?}");
    ids[0].to_string()
}

/// `CF Log`'s table id: the one table `CF Target.Target` writes.
fn log_table(base: &R3a5CrossAppBase, caps: &CapabilityAnalysis) -> String {
    let code = caps.derived.code_only();
    let w = code.writes_physical_tables_of(&id(base, "Target"));
    assert_eq!(w.len(), 1, "Target writes CF Log only: {w:?}");
    w[0].clone()
}

fn inserts(table: &str) -> BTreeMap<String, Vec<&'static str>> {
    BTreeMap::from([(table.to_string(), vec!["insert"])])
}

/// `CF Approver.Approve` reaches `CF Log` only through the `PostCode()` arm (README): the
/// write is conditional, never code. `CF Direct.CallTarget` reaches no dispatcher.
#[test]
fn a_write_reached_only_through_an_arm_is_conditional_not_code() {
    let (base, caps) = fold(&fixture().join("ws"));
    let CodeAndArms { code: d, arms } = caps.derived.code_and_arms();
    let log = log_table(&base, &caps);
    let (approve, er, direct) = (
        id(&base, "Approve"),
        id(&base, "ExecuteResponse"),
        id(&base, "CallTarget"),
    );
    assert!(
        !d.writes_tables_of(&approve).contains(&log),
        "no code write, temporary or not"
    );
    assert_eq!(arms.conditional_physical_writes_of(&approve), inserts(&log));
    assert_eq!(arms.conditional_physical_writes_of(&er), inserts(&log));
    assert_eq!(arms.configured_dispatchers_of(&approve), vec![er.as_str()]);
    // The arms publish `OnAfterPostIt` (and the else arm's event); the code publishes
    // `OnBeforeExecuteResponse`: two disjoint non-empty sets.
    let (code_ev, cond_ev) = (
        d.publishes_events_of(&approve),
        arms.conditional_events_of(&approve),
    );
    assert!(
        !code_ev.is_empty() && !cond_ev.is_empty(),
        "{code_ev:?} {cond_ev:?}"
    );
    assert!(cond_ev.iter().all(|e| !code_ev.contains(e)), "{cond_ev:?}");
    // Every target's coverage is complete, so the overlay adds nothing.
    let cov = &caps.coverage[&approve];
    assert_eq!(cov.inherited_status.as_str(), "complete", "{cov:?}");
    // Control: a routine that reaches no dispatcher has no conditional class.
    assert!(!arms.reaches_configured_dispatch(&direct));
    assert!(arms.conditional_physical_writes_of(&direct).is_empty());
    assert!(arms.conditional_events_of(&direct).is_empty());
    assert_eq!(arms.conditional_flags_of(&direct), 0);
}

/// `CF Both.Mixed` calls `ExecuteResponse` AND reaches `Target` by code (`Engine.Process`):
/// the write stays code, and is not also conditional.
#[test]
fn the_same_write_also_reached_by_code_stays_code() {
    let (base, caps) = fold(&fixture().join("ws"));
    let CodeAndArms { code: d, arms } = caps.derived.code_and_arms();
    let log = log_table(&base, &caps);
    let mixed = id(&base, "Mixed");
    assert!(arms.reaches_configured_dispatch(&mixed));
    assert!(d.writes_physical_tables_of(&mixed).contains(&log));
    assert!(
        !arms
            .conditional_physical_writes_of(&mixed)
            .contains_key(&log),
        "{:?}",
        arms.conditional_physical_writes_of(&mixed)
    );
}

/// A code insert into a TEMPORARY `CF Log` does not hide the conditional PHYSICAL insert
/// (effect identity: op + table + temp class).
#[test]
fn a_code_temp_insert_hides_no_conditional_physical_write() {
    let t = edited(&[(
        "ws/src/Callers.al",
        "        V: Variant;\n    begin\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;",
        "        V: Variant;\n        TempLog: Record \"CF Log\" temporary;\n    begin\n        TempLog.Insert();\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;",
    )]);
    let (base, caps) = fold(&t.path().join("ws"));
    let CodeAndArms { code: d, arms } = caps.derived.code_and_arms();
    let log = log_table(&base, &caps);
    let approve = id(&base, "Approve");
    assert!(
        d.writes_tables_of(&approve).contains(&log),
        "precondition: the code writes CF Log, temporarily"
    );
    assert!(!d.writes_physical_tables_of(&approve).contains(&log));
    assert_eq!(arms.conditional_physical_writes_of(&approve), inserts(&log));
}

/// A `Commit()` in an arm body is the dispatcher's own configured fact: conditional for
/// `may_commit`, at the dispatcher and above it, and still in its direct facts.
#[test]
fn a_commit_in_an_arm_is_conditional_for_may_commit() {
    let t = edited(&[(
        "dep/src/Workflow.al",
        "                PostIt(Variant);\n",
        "                begin\n                    PostIt(Variant);\n                    Commit();\n                end;\n",
    )]);
    let (base, caps) = fold(&t.path().join("ws"));
    let CodeAndArms { code: d, arms } = caps.derived.code_and_arms();
    for name in ["ExecuteResponse", "Approve"] {
        let r = id(&base, name);
        assert!(!d.may_commit_flag(&r), "{name}: no code commit");
        assert_ne!(
            arms.conditional_flags_of(&r) & MAY_COMMIT,
            0,
            "{name}: a conditional commit"
        );
    }
    assert_eq!(arms.conditional_flags_of(&id(&base, "CallTarget")), 0);
    let er = id(&base, "ExecuteResponse");
    assert!(
        caps.direct_full[&er].iter().any(|f| f.op == "commit"),
        "nothing dropped: the commit stays a direct fact of ExecuteResponse"
    );
}

/// `FR.CalcField()` alone on its row in an arm reads `Workflow Step Instance`: the read is
/// conditional, and the only code read stays the `case`'s own `Workflow Response`.
#[test]
fn a_field_ref_operation_alone_in_an_arm_is_a_conditional_read() {
    let t = edited(&[
        (
            "dep/src/Workflow.al",
            "        WorkflowResponse: Record \"Workflow Response\";\n",
            "        WorkflowResponse: Record \"Workflow Response\";\n        RR: RecordRef;\n        FR: FieldRef;\n",
        ),
        (
            "dep/src/Workflow.al",
            "                DoNothing();\n",
            "                begin\n                    RR.Open(Database::\"Workflow Step Instance\");\n                    FR := RR.Field(1);\n                    FR.CalcField();\n                end;\n",
        ),
    ]);
    let (base, caps) = fold(&t.path().join("ws"));
    let CodeAndArms { code: d, arms } = caps.derived.code_and_arms();
    for name in ["ExecuteResponse", "Approve"] {
        let r = id(&base, name);
        let code = d.physical_table_reads_of(&r);
        assert_eq!(code.len(), 1, "{name}: Workflow Response only: {code:?}");
        let by_arm = arms.conditional_physical_reads_of(&r);
        assert_eq!(by_arm.len(), 1, "{name}: {by_arm:?}");
        assert_ne!(by_arm, code, "{name}");
    }
}

/// `PostIt` (behind the `PostCode()` arm) writes `Workflow Step Instance` and calls
/// `ExecuteResponse` again: uncut, the two are one SCC and `ExecuteResponse` folds the
/// write as code. Cut, the SCC dissolves: the write is conditional at `ExecuteResponse`, and
/// code at `PostIt`, whose own code reaches it.
#[test]
fn the_cut_dissolves_the_dispatch_cycle() {
    let t = edited(&[(
        "dep/src/Workflow.al",
        "    local procedure PostIt(var Variant: Variant)\n    begin\n        OnAfterPostIt();\n    end;",
        "    local procedure PostIt(var Variant: Variant)\n    var\n        Inst: Record \"Workflow Step Instance\";\n    begin\n        Inst.Insert();\n        OnAfterPostIt();\n        ExecuteResponse(Variant, Inst, Variant);\n    end;",
    )]);
    let (base, caps) = fold(&t.path().join("ws"));
    let CodeAndArms { code: d, arms } = caps.derived.code_and_arms();
    let log = log_table(&base, &caps);
    let (er, post) = (id(&base, "ExecuteResponse"), id(&base, "PostIt"));
    let post_writes = d.writes_physical_tables_of(&post);
    assert_eq!(post_writes.len(), 2, "WSI and CF Log: {post_writes:?}");
    let wsi = post_writes.iter().find(|t| **t != log).unwrap().clone();
    let er_code = d.writes_physical_tables_of(&er);
    assert!(
        !er_code.contains(&wsi) && !er_code.contains(&log),
        "{er_code:?}"
    );
    assert_eq!(
        arms.conditional_physical_writes_of(&er),
        BTreeMap::from([(log, vec!["insert"]), (wsi, vec!["insert"])])
    );
    // PostIt reaches the dispatcher by code, and its own code holds all of X.
    assert!(arms.reaches_configured_dispatch(&post));
    assert!(arms.conditional_physical_writes_of(&post).is_empty());
    // X now holds ExecuteResponse's own code too (PostIt calls it): its read and its
    // `OnBeforeExecuteResponse`, which Approve's code holds, so neither is conditional there.
    let approve = id(&base, "Approve");
    let (reads, events) = (
        d.physical_table_reads_of(&approve),
        d.publishes_events_of(&approve),
    );
    assert!(!reads.is_empty() && !events.is_empty(), "precondition");
    assert!(arms.conditional_physical_reads_of(&approve).is_empty());
    let cond_ev = arms.conditional_events_of(&approve);
    assert!(
        !cond_ev.is_empty() && cond_ev.iter().all(|e| !events.contains(e)),
        "{cond_ev:?} {events:?}"
    );
}

/// An unresolved object run in a TARGET (`DoNothing`, behind the `DoNothingCode()` arm):
/// the dispatcher's callers stay partial, tagged `configuredDispatch` (F2), though the hole
/// is behind the cut.
#[test]
fn a_hole_behind_a_target_keeps_the_callers_partial() {
    let t = edited(&[(
        "dep/src/Workflow.al",
        "    local procedure DoNothing()\n    begin\n    end;",
        "    local procedure DoNothing()\n    var\n        RunId: Integer;\n    begin\n        Codeunit.Run(RunId);\n    end;",
    )]);
    let (base, caps) = fold(&t.path().join("ws"));
    assert_eq!(
        caps.coverage[&id(&base, "DoNothing")]
            .inherited_status
            .as_str(),
        "partial",
        "precondition: the target is a hole"
    );
    for name in ["ExecuteResponse", "Approve"] {
        let c = &caps.coverage[&id(&base, name)];
        assert_eq!(c.inherited_status.as_str(), "partial", "{name}: {c:?}");
        assert!(
            c.reasons.iter().any(|r| r.as_str() == CONDITION),
            "{name}: {c:?}"
        );
    }
    let c = &caps.coverage[&id(&base, "CallTarget")];
    assert_eq!(c.inherited_status.as_str(), "complete", "control: {c:?}");
}

/// A record write and an unresolved object run IN an arm body: their typed edges (an
/// implicit trigger, an unresolved run) are marked `configured` and cut; the write and what
/// its trigger reaches are conditional; the targetless run is a conditional hole (F2).
#[test]
fn an_arm_write_and_run_are_cut_and_conditional() {
    let t = edited(&[
        (
            "dep/src/Workflow.al",
            "        WorkflowResponse: Record \"Workflow Response\";\n    begin\n",
            "        WorkflowResponse: Record \"Workflow Response\";\n        Entry: Record \"CF Dep Entry\";\n        RunId: Integer;\n    begin\n",
        ),
        (
            "dep/src/Workflow.al",
            "            DoNothingCode():\n                DoNothing();\n",
            "            DoNothingCode():\n                begin\n                    Entry.Insert(true);\n                    Codeunit.Run(RunId);\n                end;\n",
        ),
    ]);
    let (base, caps) = fold(&t.path().join("ws"));
    let er = id(&base, "ExecuteResponse");
    let mut marks: Vec<(String, bool)> = base
        .rel()
        .cone()
        .iter()
        .filter(|e| e.from == er)
        .map(|e| (e.kind.clone(), e.configured))
        .collect();
    marks.sort();
    marks.dedup();
    for kind in ["implicit-trigger", "object-run-unresolved"] {
        assert!(
            marks.contains(&(kind.to_string(), true))
                && !marks.contains(&(kind.to_string(), false)),
            "{kind}: {marks:?}"
        );
    }

    let CodeAndArms { code: d, arms } = caps.derived.code_and_arms();
    let log = log_table(&base, &caps);
    // `CF Toucher.Touch` inserts `CF Dep Entry` by code (its trigger reaches CF Log).
    let touch = d.writes_physical_tables_of(&id(&base, "Touch"));
    let entry = touch
        .iter()
        .find(|t| **t != log)
        .expect("CF Dep Entry")
        .clone();
    assert!(
        d.writes_tables_of(&er).is_empty(),
        "{:?}",
        d.writes_tables_of(&er)
    );
    assert_eq!(
        arms.conditional_physical_writes_of(&er),
        BTreeMap::from([(entry, vec!["insert"]), (log, vec!["insert"])])
    );
    let c = &caps.coverage[&id(&base, "Approve")];
    for reason in [CONDITION, "object-run-unresolved"] {
        assert!(
            c.reasons.iter().any(|r| r.as_str() == reason),
            "{reason}: {c:?}"
        );
    }
}

/// Two dispatchers (a hand graph; the catalog has one entry): `T1`, behind `D1`'s arm, calls
/// `D2` by code, and `T2`, behind `D2`'s arm, inserts `t/T`. `R` reaches only `D1`, so `X_D1`
/// must hold `X_D2` (the least fixpoint, sol P2). `R`'s own code MODIFIES `t/T` (through
/// `W`): the subtraction is per op, so the insert stays conditional.
#[test]
fn two_dispatchers_close_to_the_least_fixpoint() {
    let mut d1 = call_edge("r/D1", "r/T1", "cs/1");
    d1.configured = true;
    let mut d2 = call_edge("r/D2", "r/T2", "cs/3");
    d2.configured = true;
    let typed = vec![
        call_edge("r/R", "r/D1", "cs/4"),
        call_edge("r/R", "r/W", "cs/5"),
        d1,
        call_edge("r/T1", "r/D2", "cs/2"),
        d2,
    ];
    let nodes: Vec<String> = ["r/R", "r/W", "r/D1", "r/T1", "r/D2", "r/T2"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let direct: HashMap<String, Vec<crate::engine::l4::capability_cone::CapabilityFact>> = [
        ("r/T2", fact("r/T2", "insert", "table", Some("t/T"))),
        ("r/W", fact("r/W", "modify", "table", Some("t/T"))),
    ]
    .into_iter()
    .map(|(id, f)| (id.to_string(), vec![f]))
    .collect();
    let out = compose_cone_over_graph(
        &typed,
        &Default::default(),
        &nodes,
        &direct,
        &HashMap::new(),
        &[],
        derived_only(),
    );
    let CodeAndArms { code: d, arms } = out.derived.code_and_arms();
    assert_eq!(d.writes_physical_tables_of("r/D1"), Vec::<String>::new());
    assert_eq!(arms.configured_dispatchers_of("r/R"), vec!["r/D1"]);
    assert_eq!(arms.configured_dispatchers_of("r/T1"), vec!["r/D2"]);
    assert_eq!(d.physical_table_write_ops_of("r/R")["t/T"], vec!["modify"]);
    assert_eq!(arms.conditional_physical_writes_of("r/R"), inserts("t/T"));
    assert_eq!(arms.conditional_physical_writes_of("r/D1"), inserts("t/T"));
}
