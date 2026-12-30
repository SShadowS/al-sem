//! The two caller relations agree where they are defined to
//! (`tests/fixtures/caller-relations`, its README states each case).
//!
//! The solve graph (`query touches` up, `DbEffectQuery::ancestors`, the
//! detectors' caller walks) holds the code-call relation; R0's reverse walk
//! holds the may-execute relation. On local code the first is R0 restricted to
//! code-call sites ([`super::CodeCalls`]); the second adds the routines that
//! open a page whose user-started triggers (an action) reach the root; a part
//! runs with its page, in both (ENG-828).
//! Measured on a large workspace (2026-11-05): R0 finds a few more local callers
//! than solve does, R0 over code-call sites the same set as solve.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use super::{CodeCalls, ConeVisitor, Tier, Via, WalkOptions, WalkScratch, WalkState, walk_one};
use crate::engine::l4::effect_query_cli::{QuerySubstrate, query_view};
use crate::program::inputs::WorkspaceInputs;

/// Every routine a walk reaches by a `Local` path, by stable id.
#[derive(Default)]
struct LocalNodes(BTreeSet<u32>);

impl ConeVisitor for LocalNodes {
    fn reach(&mut self, _: u32, s: WalkState, _: u32, _: Via, _: Option<WalkState>) {
        if s.tier == Tier::Local {
            self.0.insert(s.node);
        }
    }
}

/// `Object::Routine` per stable id, from the model.
fn names(model: &crate::program::model::workspace::Model) -> HashMap<String, String> {
    let obj: HashMap<&str, &str> = model
        .workspace
        .objects
        .iter()
        .map(|o| (o.id.as_str(), o.name.as_str()))
        .collect();
    model
        .workspace
        .routines
        .iter()
        .map(|r| {
            (
                r.stable_routine_id.clone(),
                format!(
                    "{}::{}",
                    obj.get(r.object_id.as_str()).unwrap_or(&"?"),
                    r.name
                ),
            )
        })
        .collect()
}

#[test]
fn solve_callers_equal_the_reverse_walk_over_code_call_sites() {
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/caller-relations/ws");
    let inputs = Arc::new(WorkspaceInputs::read(&ws, &Default::default()));

    // The solve graph's transitive callers, as `query touches` up reads them.
    let view = query_view(&inputs, false).expect("view");
    let substrate = QuerySubstrate::of(&view);
    let model = substrate.resolved();
    let query = substrate.query();
    let name_of = names(model);
    let target = model
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "Target")
        .expect("CR Target.Target");
    let rix = query.routine_ix(&target.id).expect("a solve row");
    let solve: BTreeSet<String> = query
        .ancestors(rix)
        .into_iter()
        .map(|(_, a)| {
            let id = query.bundle().routine_id(a);
            let r = model
                .workspace
                .routines
                .iter()
                .find(|r| r.id == id)
                .expect("a model row");
            name_of[&r.stable_routine_id].clone()
        })
        .collect();

    // R0 over the sited graph of the same workspace.
    let program = crate::program::resolved::ResolvedProgram::build(
        &inputs,
        crate::program::resolved::ProgramScope::CrossApp,
    )
    .expect("program");
    let g = super::super::sited_from_program(&program, &|| false)
        .unwrap_or_else(|_| panic!("the sited graph build was cancelled"));
    let root = g.nodes_with_stable_id(&target.stable_routine_id)[0];
    let local_names = |set: &BTreeSet<u32>| -> BTreeSet<String> {
        set.iter()
            .filter(|&&n| n != root)
            .filter_map(|&n| g.stable_id(n))
            .map(|sid| name_of[&sid].clone())
            .collect()
    };
    let mut code = LocalNodes::default();
    walk_one(
        &g,
        root,
        &WalkOptions::known_calls(),
        &mut WalkScratch::default(),
        &mut CodeCalls(&mut code),
    );
    let mut all = LocalNodes::default();
    walk_one(
        &g,
        root,
        &WalkOptions::known_calls(),
        &mut WalkScratch::default(),
        &mut all,
    );
    let code = local_names(&code.0);
    let all = local_names(&all.0);

    // The solve's set, stated by hand (README): every code-call caller.
    let expected: BTreeSet<String> = [
        "CR Direct::CallIt",
        "CR Runnable::OnRun",
        "CR Runner::RunIt",
        "CR Publisher::OnSomething",
        "CR Subscriber::HandleSomething",
        "CR Raiser::RaiseIt",
        "CR Entry::OnModify",
        "CR Modifier::ModifyIt",
        "CR Lifecycle Page::OnOpenPage",
        "CR Openers::OpenLifecycle",
        "CR Extension::OnOpenPage",
        "CR Extension::OnAction",
        "CR Openers::OpenExtended",
        "CR Action Page::OnAction",
        "CR Part Page::OnOpenPage",
        // ENG-828: a part runs with its page, a lookup page's too.
        "CR Openers::OpenWithPart",
        "CR Openers::OpenLookup",
        // ENG-837: a page run raises the page's `OnOpenPageEvent`, in every run form.
        "CR Event Subs::HandleOpen",
        "CR Event Openers::OpenStatic",
        "CR Event Openers::OpenTyped",
        "CR Event Openers::OpenEventLookup",
        "CR Event Openers::OpenEventPart",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(solve, expected, "the solve graph's callers");
    // The defined relation: on local code, solve == R0 over code-call sites.
    assert_eq!(
        code, solve,
        "R0 over code-call sites against the solve graph"
    );
    // The may-execute relation adds exactly the openers of pages whose
    // user-started triggers reach the root.
    let extra: BTreeSet<&str> = all.difference(&solve).map(String::as_str).collect();
    assert_eq!(
        extra,
        BTreeSet::from(["CR Openers::OpenAction"]),
        "R0's may-execute callers beyond the code-call relation"
    );
    assert!(solve.is_subset(&all));
}

/// ENG-714 (was ENG-691's one known difference): a `[Test]` `T` whose handler `H` calls the
/// root. The solve graph follows the engine's `test-handler` edge and the code-call relation
/// follows the impact graph's `testHandler` edge, both bound by `member_catalog::
/// bound_test_handlers`, so both name `T` and the two relations agree exactly.
///
/// Discrimination (2026-12-19): `Boundary::TestHandler => false` in
/// `reverse::is_code_call_site` again fails it (`left: {"X Direct::CallIt", "X Test::H"}`,
/// `right` adds `"X Test::T"`); restored, it passes.
#[test]
fn a_test_handler_hop_is_in_both_relations() {
    const SRC: &str = r#"table 50190 "X Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

codeunit 50191 "X Target"
{
    procedure Target()
    var
        L: Record "X Log";
    begin
        L.Insert();
    end;
}

codeunit 50192 "X Direct"
{
    procedure CallIt()
    var
        C: Codeunit "X Target";
    begin
        C.Target();
    end;
}

codeunit 50193 "X Test"
{
    Subtype = Test;

    [Test]
    [HandlerFunctions('H')]
    procedure T()
    begin
        Message('x');
    end;

    [MessageHandler]
    procedure H(Msg: Text[1024])
    var
        C: Codeunit "X Target";
    begin
        C.Target();
    end;
}
"#;
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(
        tmp.path().join("app.json"),
        r#"{"id":"e6910714-0000-4000-8000-000000000714","name":"ENG714","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(tmp.path().join("src/X.al"), SRC).unwrap();
    let inputs = WorkspaceInputs::read(tmp.path(), &Default::default());

    let view = query_view(&inputs, false).expect("view");
    let substrate = QuerySubstrate::of(&view);
    let model = substrate.resolved();
    let query = substrate.query();
    let name_of = names(model);
    let target = model
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "Target")
        .expect("X Target.Target");
    let rix = query.routine_ix(&target.id).expect("a solve row");
    let solve: BTreeSet<String> = query
        .ancestors(rix)
        .into_iter()
        .map(|(_, a)| {
            let id = query.bundle().routine_id(a);
            let r = model
                .workspace
                .routines
                .iter()
                .find(|r| r.id == id)
                .expect("a model row");
            name_of[&r.stable_routine_id].clone()
        })
        .collect();

    let program = crate::program::resolved::ResolvedProgram::build(
        &inputs,
        crate::program::resolved::ProgramScope::CrossApp,
    )
    .expect("program");
    let g = super::super::sited_from_program(&program, &|| false)
        .unwrap_or_else(|_| panic!("the sited graph build was cancelled"));
    let root = g.nodes_with_stable_id(&target.stable_routine_id)[0];
    let mut code = LocalNodes::default();
    walk_one(
        &g,
        root,
        &WalkOptions::known_calls(),
        &mut WalkScratch::default(),
        &mut CodeCalls(&mut code),
    );
    let code: BTreeSet<String> = code
        .0
        .iter()
        .filter(|&&n| n != root)
        .filter_map(|&n| g.stable_id(n))
        .map(|sid| name_of[&sid].clone())
        .collect();

    assert!(
        solve.contains("X Direct::CallIt") && solve.contains("X Test::H"),
        "precondition: the ordinary callers: {solve:?}"
    );
    assert!(
        solve.contains("X Test::T"),
        "precondition: the solve graph follows the handler hop: {solve:?}"
    );
    assert_eq!(
        code, solve,
        "ENG-714: the code-call relation follows the bound handler hop too"
    );
}
