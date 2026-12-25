//! ENG-762 stage (d): the digest tree over `rel.cone()` on `tests/fixtures/dependency-callers`
//! (its README states the paths). Code rows are composed over `G'` and witnessed by code
//! walks only (`TreeConfigured::edges` and `facts` left out); what a root reaches only
//! through a configured dispatch is a conditional row of its digest entry
//! (`DigestEntryFull::conditional`), never a code row, with a witness through the
//! dispatcher and the configured edge (F4). Each test builds the tree the way digest's one-shot
//! route does (`compose_capabilities`, then `compose_tree` over `rel.cone()`), and the full
//! entries the way explain does (`run_digest_query_full_from_entries` after the L4 join).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use super::configured_fold_tests::{edited, id};
use super::{R3a5CrossAppBase, build_cross_app_base};
use crate::engine::l4::cone_derived::{ConeScope, WitnessScope};
use crate::engine::l5::detector_context::{compose_capabilities, det_cone_inputs};
use crate::engine::l5::digest::ConditionalEffect;
use crate::engine::l5::digest_cli::DigestEntryFull;
use crate::engine::l5::snapshot::{TreeApps, TreeRaw, compose_tree, source_less_apps};
use crate::program::inputs::WorkspaceInputs;
use crate::program::model::program_calls::configured_sites_tests::fixture;

/// What `read` gives of the whole tree over `base`.
pub(super) fn of_tree<T>(
    base: &R3a5CrossAppBase,
    read: impl FnOnce(&crate::engine::l5::snapshot::CapabilitySnapshot) -> T,
) -> T {
    let model = &base.resolved;
    let rel = base.rel();
    let (mut caps, raw) = compose_capabilities(
        model,
        rel,
        det_cone_inputs(model, rel),
        ConeScope {
            derived: true,
            raw: WitnessScope::All,
        },
        1,
    );
    let pd = std::borrow::Cow::Owned(caps.pd.take().unwrap_or_default());
    let tree = compose_tree(
        model,
        rel.cone(),
        base.dependency_calls_or_empty(),
        &caps,
        TreeRaw::Drain(raw),
        pd,
        &TreeApps {
            names: Default::default(),
            source_less: source_less_apps(&base.dependency_apps),
        },
    );
    read(&tree)
}

/// The cross-app base over `ws` and the full digest entries of the routines named `roots`.
pub(super) fn digest(ws: &Path, roots: &[&str]) -> (R3a5CrossAppBase, Vec<DigestEntryFull>) {
    let inputs = Arc::new(WorkspaceInputs::read(ws, &Default::default()));
    let base = build_cross_app_base(&inputs).unwrap_or_else(|_| panic!("cross-app base"));
    let entries = {
        let model = &base.resolved;
        let rel = base.rel();
        let mut roots: Vec<String> = roots.iter().map(|n| stable(&base, n)).collect();
        roots.sort();
        let mut effects = of_tree(&base, |tree| {
            crate::engine::l5::digest_cli::digest_effects(tree, model, &roots, false, false, false)
        });
        let (l4, _) = crate::engine::l4::analysis::build_l4(
            model,
            rel,
            crate::engine::l4::analysis::L4Request {
                extra_diagnostics: Vec::new(),
                control: None,
            },
            None,
        );
        let temp_states = crate::engine::l5::digest_cli::DbTempStates::new(model, &l4.bundle);
        let changed = crate::engine::l5::digest_cli::ChangedRootsResult {
            roots: roots.clone(),
            diagnostics: Vec::new(),
            touched: HashMap::new(),
            spans: Default::default(),
        };
        crate::engine::l5::digest_cli::run_digest_query_full_from_entries(
            &mut effects,
            &roots,
            &HashMap::new(),
            &temp_states,
            &changed,
            &crate::engine::l4::effect_query_cli::OwnerIndex::build(model),
        )
        .entries
    };
    (base, entries)
}

/// The stable id of the one routine named `name`.
fn stable(base: &R3a5CrossAppBase, name: &str) -> String {
    let internal = id(base, name);
    base.resolved
        .workspace
        .routines
        .iter()
        .find(|r| r.id == internal)
        .map(|r| r.stable_routine_id.clone())
        .unwrap()
}

/// The entry of root `name`.
pub(super) fn entry<'e>(
    base: &R3a5CrossAppBase,
    entries: &'e [DigestEntryFull],
    name: &str,
) -> &'e DigestEntryFull {
    let rid = stable(base, name);
    entries
        .iter()
        .find(|e| e.routine_id == rid)
        .unwrap_or_else(|| panic!("an entry for {name}"))
}

/// Every routine id and detail value an entry's code rows of `ty` name (their witness hops'
/// ends, their boundary details).
fn code_rows_name(e: &DigestEntryFull, ty: &str) -> Vec<String> {
    e.effects
        .iter()
        .filter(|f| f.effect_type == ty)
        .flat_map(|f| {
            f.via_paths
                .iter()
                .flatten()
                .flat_map(|h| {
                    [
                        Some(h.inner.from_routine_id.clone()),
                        h.inner.to_routine_id.clone(),
                    ]
                })
                .flatten()
                .chain(f.detail.iter().map(|(_, v)| v.clone()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The conditional rows of `ty`.
pub(super) fn cond<'e>(e: &'e DigestEntryFull, ty: &str) -> Vec<&'e ConditionalEffect> {
    e.conditional
        .iter()
        .filter(|c| c.effect_type == ty)
        .collect()
}

/// `CF Approver.Approve` reaches `CF Log` only through the `PostCode()` arm: no code row
/// inserts it; one conditional row does, witnessed through `ExecuteResponse` and the
/// configured edge to `PostIt`, down to `Target`'s insert (F4).
#[test]
fn an_arm_only_write_is_a_conditional_row_with_a_witness_not_a_code_row() {
    let (base, entries) = digest(&fixture().join("ws"), &["Approve"]);
    let e = entry(&base, &entries, "Approve");
    assert!(
        e.effects.iter().all(|f| f.effect_type != "DB_INSERT"),
        "no code insert: {:?}",
        e.effects.iter().map(|f| &f.effect_type).collect::<Vec<_>>()
    );
    let rows = cond(e, "DB_INSERT");
    assert_eq!(rows.len(), 1, "{:?}", e.conditional);
    let c = rows[0];
    let (approve, er, post, target) = (
        stable(&base, "Approve"),
        stable(&base, "ExecuteResponse"),
        stable(&base, "PostIt"),
        stable(&base, "Target"),
    );
    assert_eq!(c.dispatcher.as_deref(), Some(er.as_str()));
    let i = c.configured_hop.expect("a configured edge on the witness");
    let hops: Vec<(&str, Option<&str>)> = c
        .via
        .iter()
        .map(|h| (h.from_routine_id.as_str(), h.to_routine_id.as_deref()))
        .collect();
    assert_eq!(hops[0].0, approve, "{hops:?}");
    assert_eq!(hops[i], (er.as_str(), Some(post.as_str())), "{hops:?}");
    assert_eq!(hops.last().unwrap().1, Some(target.as_str()), "{hops:?}");
    // The code path to the dispatcher: every hop before the configured one.
    assert_eq!(hops[i - 1].1, Some(er.as_str()), "{hops:?}");
    assert!(c.evidence.is_some(), "the insert's own anchor");
    // F1: no conditional row repeats a code row's type and resource.
    for c in &e.conditional {
        assert!(
            !e.effects.iter().any(|f| f.effect_type == c.effect_type
                && c.resource_id
                    .as_ref()
                    .is_none_or(|r| f.detail.iter().any(|(_, v)| v == r))),
            "{c:?}"
        );
    }
}

/// Several facts may match one conditional row: its witness is the first, by the walk's order
/// and then the routine's own. `Target` gets a second insert of the same table, and a call to
/// a routine with a third: the row's evidence and path stay what one insert gives.
#[test]
fn of_several_matching_facts_the_first_is_the_witness() {
    const ONE: &str = "    procedure Target()\n    var\n        Log: Record \"CF Log\";\n    \
                       begin\n        Log.Insert();\n    end;\n";
    const THREE: &str = "    procedure Target()\n    var\n        Log: Record \"CF Log\";\n    \
                         begin\n        Log.Insert();\n        Log.Insert();\n        Again();\n    \
                         end;\n\n    local procedure Again()\n    var\n        Log: Record \
                         \"CF Log\";\n    begin\n        Log.Insert();\n    end;\n";
    let witness = |to: &str| {
        let t = edited(&[("ws/src/Callers.al", ONE, to)]);
        let (base, entries) = digest(&t.path().join("ws"), &["Approve"]);
        let rows = cond(entry(&base, &entries, "Approve"), "DB_INSERT");
        assert_eq!(rows.len(), 1, "{rows:?}");
        let last = rows[0].via.last().and_then(|h| h.to_routine_id.clone());
        assert_eq!(last, Some(stable(&base, "Target")));
        format!("{:?}", rows[0].evidence.as_ref().expect("an anchor"))
    };
    assert_eq!(witness(THREE), witness(ONE));
}

/// ENG-762 presentation (V3-2, test d): a configured crossing never changes a code total, the
/// commit verdict or an entry-point line. `Approve`'s rollup is built twice from the same
/// entry, once as it is (one configured crossing) and once with every row's configured call
/// unmarked (no configured crossing, every other fact the same): the code crossings, totals,
/// summary, commit lines and entry-point lines are equal.
#[test]
fn a_configured_crossing_changes_no_code_line() {
    use crate::engine::l5::routine_rollup::{
        RenderOpts, RollupCx, RoutineRollup, beyond_lines, commit_lines, writes_summary,
    };
    let (base, mut entries) = digest(&fixture().join("ws"), &["Approve"]);
    let rid = stable(&base, "Approve");
    let at = entries.iter().position(|e| e.routine_id == rid).unwrap();
    let cx = RollupCx::new(&base.resolved, &[]);
    let built = RoutineRollup::build(&entries[at], &cx);
    assert!(
        !built.configured_crossings.is_empty(),
        "{:?}",
        entries[at].conditional
    );
    let code_ids: Vec<&str> = built.crossings.iter().map(|c| c.id.as_str()).collect();
    for c in &built.configured_crossings {
        assert!(
            !code_ids.contains(&c.id.as_str()),
            "{} is no code crossing",
            c.id
        );
    }
    let lines = |r: &RoutineRollup, e: &DigestEntryFull| {
        let mut out = vec![writes_summary(r, e), r.totals.human(&writes_summary(r, e))];
        for o in [RenderOpts::new(false, None), RenderOpts::new(true, None)] {
            out.extend(beyond_lines(r, e, &cx, o));
            out.extend(commit_lines(r, e, &cx, o));
        }
        out
    };
    let with = lines(&built, &entries[at]);
    let with_ids: Vec<String> = built.crossings.iter().map(|c| c.id.clone()).collect();
    let with_totals = built.totals.clone();
    for c in &mut entries[at].conditional {
        c.configured_hop = None;
    }
    let bare = RoutineRollup::build(&entries[at], &cx);
    assert!(bare.configured_crossings.is_empty());
    let bare_ids: Vec<String> = bare.crossings.iter().map(|c| c.id.clone()).collect();
    assert_eq!(with_ids, bare_ids);
    assert_eq!(with_totals, bare.totals);
    assert_eq!(with, lines(&bare, &entries[at]));
}

/// `CF Both.Mixed` calls `ExecuteResponse` AND reaches `Target` by code (`Engine.Process`):
/// the insert is a code row, witnessed by the code path only (never through
/// `ExecuteResponse`), and no conditional row repeats it.
#[test]
fn the_same_write_also_reached_by_code_stays_a_code_row() {
    let (base, entries) = digest(&fixture().join("ws"), &["Mixed"]);
    let e = entry(&base, &entries, "Mixed");
    let names = code_rows_name(e, "DB_INSERT");
    assert!(!names.is_empty(), "a code insert: {:?}", e.effects.len());
    let er = stable(&base, "ExecuteResponse");
    assert!(
        names
            .iter()
            .all(|n| *n != er && !n.contains("ExecuteResponse")),
        "the code row's witness avoids the configured dispatch: {names:?}"
    );
    assert!(cond(e, "DB_INSERT").is_empty(), "{:?}", e.conditional);
}

/// A `Commit()` in an arm body is the dispatcher's own configured fact: a conditional row at
/// the dispatcher's caller (no configured edge on its witness) and at the dispatcher itself,
/// and a code row of neither.
#[test]
fn a_commit_in_an_arm_is_a_conditional_row_of_the_dispatcher_and_its_callers() {
    an_arms_commit_is_a_conditional_row(
        "            PostCode():\n                begin\n                    PostIt(Variant);\n                    Commit();\n                end;\n",
    );
}

/// The same with the whole arm on its label's row, behind a label text whose letters take two
/// bytes: where the `Commit()` starts decides, not its row.
#[test]
fn a_commit_on_its_arms_label_row_is_a_conditional_row_too() {
    an_arms_commit_is_a_conditional_row(
        "            PostCode(), 'æøåæøåæøåæøåæøåæøå': begin PostIt(Variant); Commit(); end;\n",
    );
}

/// `arm` in place of the `PostCode()` arm, which holds the program's only `Commit()`.
fn an_arms_commit_is_a_conditional_row(arm: &str) {
    let t = edited(&[(
        "dep/src/Workflow.al",
        "            PostCode():\n                PostIt(Variant);\n",
        arm,
    )]);
    let (base, entries) = digest(&t.path().join("ws"), &["Approve", "ExecuteResponse"]);
    let er = stable(&base, "ExecuteResponse");
    for name in ["Approve", "ExecuteResponse"] {
        let e = entry(&base, &entries, name);
        assert!(
            e.effects.iter().all(|f| f.effect_type != "COMMIT"),
            "{name}: no code commit"
        );
        let rows = cond(e, "COMMIT");
        assert_eq!(rows.len(), 1, "{name}: {:?}", e.conditional);
        assert_eq!(rows[0].dispatcher.as_deref(), Some(er.as_str()), "{name}");
        assert_eq!(rows[0].configured_hop, None, "{name}: the arm's own fact");
        assert!(rows[0].evidence.is_some(), "{name}: the Commit's anchor");
    }
}

/// `CF Cb.CbRoot` reaches `CommitIt`'s `Commit()` by code only through `Quiet`, declared
/// `[CommitBehavior(CommitBehavior::Ignore)]`, and also behind the `PostCode()` arm
/// (`HandleAfterPostIt` calls `CommitIt`) under no declaration. A code COMMIT row is judged on
/// the code routes alone: the commit is ignored on every one, so it is suppressed, and no
/// code row; the arm's route never makes it run.
#[test]
fn a_commit_behavior_is_judged_on_code_routes_only() {
    let t = edited(&[
        (
            "ws/src/Callers.al",
            "codeunit 52808 \"CF Outer\"",
            "codeunit 52890 \"CF Cb\"\n{\n    procedure CbRoot()\n    var\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        Quiet();\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    [CommitBehavior(CommitBehavior::Ignore)]\n    local procedure Quiet()\n    begin\n        CommitIt();\n    end;\n\n    procedure CommitIt()\n    begin\n        Commit();\n    end;\n}\n\ncodeunit 52808 \"CF Outer\"",
        ),
        (
            "ws/src/Callers.al",
            "    local procedure HandleAfterPostIt()\n    var\n        T: Codeunit \"CF Target\";\n    begin\n        T.Target();\n",
            "    local procedure HandleAfterPostIt()\n    var\n        T: Codeunit \"CF Target\";\n        Cb: Codeunit \"CF Cb\";\n    begin\n        T.Target();\n        Cb.CommitIt();\n",
        ),
    ]);
    let (base, entries) = digest(&t.path().join("ws"), &["CbRoot"]);
    let e = entry(&base, &entries, "CbRoot");
    assert!(
        e.effects.iter().all(|f| f.effect_type != "COMMIT"),
        "no code commit row: {:?}",
        e.effects.iter().map(|f| &f.effect_type).collect::<Vec<_>>()
    );
    assert!(
        e.suppressed_commits.iter().any(|s| s.behavior == "Ignore"),
        "{:?}",
        e.suppressed_commits
    );
}

/// The digest entries of the routines `object`.`names` over `ws`, reads included, as the
/// literal pass leaves them.
fn passed(
    ws: &Path,
    roots: &[(&str, &str)],
) -> Vec<(String, crate::engine::l5::digest::DigestEntryResult)> {
    let find = |m: &crate::program::model::workspace::Model| -> Vec<(String, String)> {
        let ids: Vec<_> = roots
            .iter()
            .map(|(object, name)| {
                let mut found = m.workspace.routines.iter().filter(|r| {
                    r.name == *name
                        && m.workspace
                            .objects
                            .iter()
                            .any(|o| o.name == *object && o.id == r.object_id)
                });
                let r = found.next().unwrap_or_else(|| panic!("{object}::{name}"));
                (r.id.clone(), r.stable_routine_id.clone())
            })
            .collect();
        ids
    };
    let inputs = WorkspaceInputs::read(ws, &Default::default());
    let base = build_cross_app_base(&inputs).unwrap_or_else(|_| panic!("cross-app base"));
    let subjects = find(&base.resolved).into_iter().map(|(id, _)| id).collect();
    drop(base);
    let (base, tree) = crate::engine::l5::digest::wave2_index_tests::tree_over(
        ws,
        WitnessScope::Subjects(subjects),
    );
    let ids = find(&base.resolved);
    let mut stable: Vec<String> = ids.iter().map(|(_, s)| s.clone()).collect();
    stable.sort();
    let entries = crate::engine::l5::digest_cli::digest_effects(
        &tree,
        &base.resolved,
        &stable,
        false,
        false,
        true,
    )
    .entries;
    let name = |rid: &str| {
        let i = ids.iter().position(|(_, s)| s == rid).unwrap();
        roots[i].1.to_string()
    };
    entries
        .into_iter()
        .map(|e| (name(&e.routine_id), e))
        .collect()
}

/// `CF All`, whose `Work` does one effect of each family when its argument says so, and whose
/// `Dup` raises one event per branch and calls the dispatcher; `arm` runs in the `PostCode()`
/// arm.
pub(super) fn all_families(ty: &str, off: &str, on: &str, arm: &str) -> tempfile::TempDir {
    let vars = "        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n";
    let unit = format!(
        "codeunit 52890 \"CF All\"\n{{\n    procedure AllRoot()\n    var\n{vars}    begin\n        Work({off});\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    procedure Work(Mode: {ty})\n    var\n        Log: Record \"CF Log\";\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n    begin\n        if Mode = {on} then begin\n            if Log.FindFirst() then\n                Log.Modify();\n          Log.Insert();\n            Log.Delete();\n            OnWork();\n            Client.Get('https://example.com', Response);\n            Commit();\n            Message('m');\n            Error('e');\n        end;\n    end;\n\n    procedure DupRoot()\n    begin\n        Dup(true);\n    end;\n\n    procedure Dup(Posting: Boolean)\n    var\n{vars}    begin\n        if Posting then\n            OnPosting();\n        if not Posting then\n            OnNotPosting();\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnWork()\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnPosting()\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnNotPosting()\n    begin\n    end;\n}}\n\ncodeunit 52808 \"CF Outer\""
    );
    edited(&[
        ("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", &unit),
        (
            "ws/src/Callers.al",
            "    local procedure HandleAfterPostIt()\n    var\n        T: Codeunit \"CF Target\";\n    begin\n        T.Target();\n",
            &format!(
                "    local procedure HandleAfterPostIt()\n    var\n        All: Codeunit \"CF All\";\n    begin\n        All.{arm};\n"
            ),
        ),
    ])
}

/// An effect that the code cannot run under the literal arguments and an arm runs is in the
/// conditional list, whatever its family: what the walk over every edge runs is held against
/// both lists. By a boolean argument the fold itself rules the code out; by an integer one
/// only the literal pass does, and `promote_conditional` moves the effect.
///
/// Break: skip `promote_conditional`'s call -> the integer case has every family in no list.
#[test]
fn no_effect_an_arm_runs_is_in_neither_list() {
    for (ty, off, on) in [("Integer", "1", "2"), ("Boolean", "false", "true")] {
        let t = all_families(ty, off, on, &format!("Work({on})"));
        let all = passed(&t.path().join("ws"), &[("CF All", "AllRoot")]);
        let e = &all[0].1;
        assert!(!e.arm_places.cut_short, "{ty}");
        for family in [
            "DB_READ",
            "DB_INSERT",
            "DB_MODIFY",
            "DB_DELETE",
            "EVENT_PUBLISH",
            "COMMIT",
            "HTTP",
            "UI_MESSAGE",
            "ERROR_THROW",
        ] {
            assert!(
                e.arm_places.run.iter().any(|(t, _)| *t == family),
                "precondition, {ty}: the walk runs {family}"
            );
            // The literal pass judges no read: the code row still answers, and `unlisted` below
            // checks that one of the two lists names its table.
            if family == "DB_READ" {
                continue;
            }
            assert!(
                e.conditional.iter().any(|c| c.effect_type == family),
                "{ty}: {family} is conditional: {:?}",
                e.conditional
                    .iter()
                    .map(|c| (c.effect_type, &c.resource_id))
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(crate::engine::l5::arm_places::unlisted(e), vec![], "{ty}");
    }
}

/// A branch no caller takes is in neither list, also when the workflow closes a cycle through
/// its routine: `Dup(true)` from code and from the arm never raises `OnNotPosting`. (Before the
/// arms were cut from the code cone, the cycle lost the argument and the event was listed.)
/// When the arm does pass `false`, it is conditional.
#[test]
fn a_branch_nobody_takes_is_not_listed_behind_a_workflow_cycle() {
    for (arg, conditional) in [("true", false), ("false", true)] {
        let t = all_families("Boolean", "false", "true", &format!("Dup({arg})"));
        let all = passed(&t.path().join("ws"), &[("CF All", "DupRoot")]);
        let e = &all[0].1;
        let code = |event: &str| {
            e.effects
                .iter()
                .filter(|f| f.effect_type == "EVENT_PUBLISH" && !f.literal_unreachable)
                .flat_map(|f| {
                    let own = f.detail.iter().map(|(_, v)| v);
                    own.chain(f.group_resources.iter().map(|(id, _)| id))
                })
                .any(|id| id.ends_with(event))
        };
        assert!(code("/event/onposting"), "{arg}");
        assert!(!code("/event/onnotposting"), "{arg}");
        let listed = e.conditional.iter().any(|c| {
            c.resource_id
                .as_deref()
                .is_some_and(|id| id.ends_with("/event/onnotposting"))
        });
        assert_eq!(listed, conditional, "{arg}");
    }
}

/// An arm's write on its caller's record is left out only when every caller's record is known
/// to be temporary: a physical one, one of each, and one the engine cannot follow (an array
/// element) are all a possible write.
///
/// Break: `fact_is_known_temp` also true for an unknown state -> the `Logs[1]` row.
#[test]
fn an_arms_write_on_a_callers_record_is_left_out_only_when_known_temporary() {
    for (calls, listed) in [
        ("Put(TempLog);", false),
        ("Put(Log);", true),
        ("Put(TempLog);\n        Put(Log);", true),
        ("Put(Logs[1]);", true),
    ] {
        let unit = format!(
            "codeunit 52890 \"CF Put\"\n{{\n    procedure PutRoot()\n    var\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    procedure Arm()\n    var\n        Log: Record \"CF Log\";\n        TempLog: Record \"CF Log\" temporary;\n        Logs: array[2] of Record \"CF Log\";\n    begin\n        {calls}\n    end;\n\n    procedure Put(var Rec: Record \"CF Log\")\n    begin\n        Rec.Delete();\n    end;\n}}\n\ncodeunit 52808 \"CF Outer\""
        );
        let t = edited(&[
            ("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", &unit),
            (
                "ws/src/Callers.al",
                "    local procedure HandleAfterPostIt()\n    var\n        T: Codeunit \"CF Target\";\n    begin\n        T.Target();\n",
                "    local procedure HandleAfterPostIt()\n    var\n        P: Codeunit \"CF Put\";\n    begin\n        P.Arm();\n",
            ),
        ]);
        let all = passed(&t.path().join("ws"), &[("CF Put", "PutRoot")]);
        let e = &all[0].1;
        let has = e.conditional.iter().any(|c| c.effect_type == "DB_DELETE");
        assert_eq!(has, listed, "{calls}");
    }
}
