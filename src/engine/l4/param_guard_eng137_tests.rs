//! ENG-137: every guard-frame reader classifies a call site through [`SiteCallees`]: a site with
//! no target is a platform method (whose name the compiler's table may decide) only when the
//! resolver gave it a `Builtin` edge; any other target-less site may write every argument.
//! Before, a target-less site was read by its NAME, and the table lists `Update` as writing
//! nothing, so a user `Update(var Done: Boolean)` behind an open interface (or an unresolved
//! `Update(B)`) kept `B` usable and a caller's `false` pruned code that runs.
//!
//! One fixture, one test per reader (the cone, the transaction spans' two frame sites, the
//! cross-call rules, literal pruning). Each states its precondition by the source: the
//! interface has no implementer (no target), `Update` is a name the table lists as writing no
//! argument, and the builtin shape (`Message('%1', B)`, a `Builtin` edge) must keep its guard.

use super::SiteCallees;
use crate::engine::l5::cross_rules::{CrossRules, CrossRulesIndex};
use crate::engine::l5::detector_context::build_detector_context;
use crate::engine::l5::registry::substrate;
use crate::program::model::workspace::Model;
use al_syntax::IdentifierFoldExt;

const SOURCE: &str = r#"table 50900 "SC Log I" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50901 "SC Log U" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50902 "SC Log B" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
interface "SC Updater"
{
    procedure Update(var Done: Boolean);
}
codeunit 50904 "SC Work"
{
    // Interface shape: no implementer, so the call has no target.
    procedure RootI(D: Interface "SC Updater")
    begin
        MidI(D, false);
    end;

    local procedure MidI(D: Interface "SC Updater"; B: Boolean)
    var
        T: Record "SC Log I";
    begin
        D.Update(B);
        if B then
            T.Insert();
    end;

    // Unresolved shape: no `Update` procedure exists.
    procedure RootU()
    begin
        MidU(false);
    end;

    local procedure MidU(B: Boolean)
    var
        T: Record "SC Log U";
    begin
        Update(B);
        if B then
            T.Insert();
    end;

    // Builtin shape: Message takes B by value; the guard stays.
    procedure RootB()
    begin
        MidB(false);
    end;

    local procedure MidB(B: Boolean)
    var
        T: Record "SC Log B";
    begin
        Message('%1', B);
        if B then
            T.Insert();
    end;

    // Spans, the seed's own frame (`seed_reqs`).
    procedure RootS(D: Interface "SC Updater")
    begin
        MidS(D, false);
    end;

    local procedure MidS(D: Interface "SC Updater"; B: Boolean)
    begin
        D.Update(B);
        if B then
            Commit();
    end;

    // Spans, a caller's frame (`backward_cone`).
    procedure TopS(D: Interface "SC Updater")
    begin
        OuterS(D, false);
    end;

    local procedure OuterS(D: Interface "SC Updater"; B: Boolean)
    begin
        D.Update(B);
        SeedS(B);
    end;

    local procedure SeedS(X: Boolean)
    begin
        if X then
            Commit();
    end;

    // Cross-call rules.
    procedure RootR(D: Interface "SC Updater")
    begin
        CheckR(D, false);
    end;

    local procedure CheckR(D: Interface "SC Updater"; B: Boolean)
    begin
        D.Update(B);
        if B then
            Error('Boom');
    end;
}
"#;

const GUID: &str = "e2e2e2e2-0000-4000-8000-000000013701";

fn model() -> Model {
    crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
        &[("src/Work.al".to_string(), SOURCE.to_string())],
        GUID,
    )
}

fn routine_id(m: &Model, name: &str) -> String {
    m.workspace
        .routines
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("routine {name}"))
        .id
        .clone()
}

fn table_id(m: &Model, name: &str) -> String {
    m.workspace
        .tables
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("table {name}"))
        .id
        .clone()
}

/// The fixture's preconditions, as the resolver and the table see them: `Update` is a name the
/// table lists as writing no argument, the interface and unresolved `Update` sites have no
/// target and no builtin edge, and `Message('%1', B)` has a builtin edge and passes B.
fn assert_preconditions(m: &Model) {
    use crate::program::model::taxonomy::Resolution;
    assert!(
        !crate::program::resolve::platform_writes::may_write_arg("Update", 0),
        "precondition: the table lists `Update` as writing no argument"
    );
    let site_of = |routine: &str, method: &str| {
        let r = m
            .workspace
            .routines
            .iter()
            .find(|r| r.name == routine)
            .unwrap();
        r.call_sites
            .iter()
            .find(|c| c.callee_text.eq_fold_identifier(method))
            .unwrap_or_else(|| panic!("{routine}'s {method} call"))
            .id
            .clone()
    };
    for (routine, method) in [("MidI", "D.Update"), ("MidU", "Update")] {
        let site = site_of(routine, method);
        assert!(
            m.calls
                .edges
                .iter()
                .filter(|e| e.callsite_id == site)
                .all(|e| e.to.is_none() && e.resolution != Resolution::Builtin),
            "precondition: {routine}'s {method} has no target and no builtin edge"
        );
    }
    let site = site_of("MidB", "Message");
    assert!(
        m.calls
            .edges
            .iter()
            .any(|e| e.callsite_id == site && e.resolution == Resolution::Builtin),
        "precondition: MidB's Message has a builtin edge"
    );
    assert!(
        !crate::program::resolve::platform_writes::may_write_arg("Message", 1),
        "precondition: the table says Message takes its argument 1 by value"
    );
}

/// The cone (`capability_cone::guard_frames`): RootI's and RootU's `false` must not prune the
/// insert behind `if B` (the call may set B); RootB's `false` still does (the builtin takes B
/// by value).
#[test]
fn cone_reads_a_targetless_non_builtin_site_as_unknown() {
    let m = model();
    assert_preconditions(&m);
    let owned = build_detector_context(&m, substrate::SUMMARIES);
    let ctx = owned.ctx();
    let writes = |root: &str| ctx.cone_derived.writes_tables_of(&routine_id(&m, root));
    assert!(
        writes("RootI").contains(&table_id(&m, "SC Log I")),
        "interface shape: RootI's cone writes SC Log I"
    );
    assert!(
        writes("RootU").contains(&table_id(&m, "SC Log U")),
        "unresolved shape: RootU's cone writes SC Log U"
    );
    assert!(
        writes("MidB").contains(&table_id(&m, "SC Log B")),
        "precondition: MidB itself writes SC Log B"
    );
    assert!(
        !writes("RootB").contains(&table_id(&m, "SC Log B")),
        "builtin shape keeps its guard: RootB's false prunes SC Log B"
    );
}

/// The span seeded at `commit_routine`'s Commit lists `member` among its routines.
fn span_has(m: &Model, commit_routine: &str, member: &str) -> bool {
    let owned = build_detector_context(m, substrate::TRANSACTION_SPANS);
    let ctx = owned.ctx();
    let (seed, member) = (routine_id(m, commit_routine), routine_id(m, member));
    let span = ctx
        .transaction_spans
        .iter()
        .find(|s| s.commit_routine_id == seed)
        .unwrap_or_else(|| panic!("precondition: a span seeded in {commit_routine}"));
    span.routines_in_span.contains(&member)
}

/// The spans' seed frame (`transaction_spans::seed_reqs`): MidS's Commit runs when B is true
/// after the interface call, so RootS's `false` does not keep RootS out of the span.
#[test]
fn spans_seed_frame_reads_a_targetless_site_as_unknown() {
    let m = model();
    assert_preconditions(&m);
    assert!(span_has(&m, "MidS", "RootS"), "RootS is in MidS's span");
}

/// The spans' caller frame (`transaction_spans::backward_cone`): OuterS forwards B to SeedS
/// after the interface call may have set it, so TopS's `false` does not keep TopS out.
#[test]
fn spans_caller_frame_reads_a_targetless_site_as_unknown() {
    let m = model();
    assert_preconditions(&m);
    assert!(span_has(&m, "SeedS", "TopS"), "TopS is in SeedS's span");
}

/// The cross-call rules (`cross_rules::CrossRules::usable`): CheckR's `if B then Error` may
/// fire through RootR's `CheckR(D, false)`, so RootR runs it.
#[test]
fn cross_rules_read_a_targetless_site_as_unknown() {
    let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_with(
        &[("src/Work.al".to_string(), SOURCE.to_string())],
        GUID,
        crate::program::model::workspace::AssemblyNeeds::RULES,
    );
    assert_preconditions(&m);
    let ix = CrossRulesIndex::new(&m);
    let rules = CrossRules::over(&m, &ix);
    let (root, check) = (
        rules.row_of(&routine_id(&m, "RootR")).unwrap(),
        rules.row_of(&routine_id(&m, "CheckR")).unwrap(),
    );
    assert!(
        rules.rules_run_by(check).iter().any(|i| i.owner == check),
        "precondition: CheckR has its own rule"
    );
    assert!(
        rules.rules_run_by(root).iter().any(|i| i.owner == check),
        "RootR runs CheckR's rule: {:?}",
        rules.rules_run_by(root)
    );
}

/// Literal pruning (`LiteralReach`'s frames): the inserts behind `if B` stay live from RootI
/// and RootU; MidB's stays dead from RootB. Limit: that last one does not pin the guard frame's
/// `Platform` class (a `Platform` read as unknown stays green: the flow frame, E2, also binds B
/// across `Message` and proves the insert dead); the cone test pins it.
#[test]
fn literal_reach_reads_a_targetless_site_as_unknown() {
    use crate::engine::l5::literal_reach::LiteralReach;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        format!(r#"{{"id":"{GUID}","name":"SC","publisher":"t","version":"1.0.0.0"}}"#),
    )
    .unwrap();
    std::fs::write(dir.path().join("src/Work.al"), SOURCE).unwrap();
    let (base, tree) = crate::engine::l5::digest::wave2_index_tests::tree_over(
        dir.path(),
        crate::engine::l4::cone_derived::WitnessScope::All,
    );
    let m = &base.resolved;
    assert_preconditions(m);
    let reach = LiteralReach::new(&tree, m);
    let row = |name: &str| {
        m.workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap()
    };
    let live = |root: &str, owner: &str, table: &str| {
        let t = table_id(m, table);
        let op = row(owner)
            .record_operations
            .iter()
            .find(|o| o.op.eq_fold_identifier("insert") && o.table_id.as_deref() == Some(&*t))
            .unwrap_or_else(|| panic!("precondition: {owner}'s insert into {table}"))
            .id
            .clone();
        let tree = reach
            .live_tree_of(&row(root).stable_routine_id)
            .expect("a live tree");
        reach.tree_witness(&tree, &[op]).is_some()
    };
    assert!(live("RootI", "MidI", "SC Log I"), "interface shape: live");
    assert!(live("RootU", "MidU", "SC Log U"), "unresolved shape: live");
    assert!(
        !live("RootB", "MidB", "SC Log B"),
        "builtin shape keeps its guard: dead"
    );
}

/// The classification itself: targets win, then the resolver's builtin class; nothing else is
/// a platform method.
#[test]
fn site_callees_platform_only_by_the_resolver() {
    assert!(matches!(
        SiteCallees::of(vec!["x"], true),
        SiteCallees::Routines(_)
    ));
    assert!(matches!(
        SiteCallees::of(vec![], true),
        SiteCallees::Platform
    ));
    assert!(matches!(
        SiteCallees::of(vec![], false),
        SiteCallees::Unknown
    ));
}
