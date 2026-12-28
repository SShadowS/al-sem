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
table 50903 "SC Log A" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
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

    // The builtin shapes of the spans' two frame sites and the cross-call rules: Message
    // takes B by value, so the caller's `false` still prunes.
    procedure RootSB()
    begin
        MidSB(false);
    end;

    local procedure MidSB(B: Boolean)
    begin
        Message('%1', B);
        if B then
            Commit();
    end;

    procedure TopSB()
    begin
        OuterSB(false);
    end;

    local procedure OuterSB(B: Boolean)
    begin
        Message('%1', B);
        SeedSB(B);
    end;

    local procedure SeedSB(X: Boolean)
    begin
        if X then
            Commit();
    end;

    procedure RootRB()
    begin
        CheckRB(false);
    end;

    local procedure CheckRB(B: Boolean)
    begin
        Message('%1', B);
        if B then
            Error('Boom');
    end;

    // Cross-call rules, a Variant parameter's type test: passed to a target-less `GetTable`
    // (an interface method) it may be rebound, so the caller's Boolean does not decide it.
    procedure RootV(G: Interface "SC Getter")
    var
        Flag: Boolean;
    begin
        CheckV(Flag, G);
    end;

    local procedure CheckV(V: Variant; G: Interface "SC Getter")
    begin
        G.GetTable(V);
        if V.IsRecord() then
            Error('Rec');
    end;

    // The builtin shape: RecordRef.GetTable keeps V.
    procedure RootVB()
    var
        Flag: Boolean;
    begin
        CheckVB(Flag);
    end;

    local procedure CheckVB(V: Variant)
    var
        RecRef: RecordRef;
    begin
        RecRef.GetTable(V);
        if V.IsRecord() then
            Error('Rec');
    end;
}
interface "SC Getter"
{
    procedure GetTable(var V: Variant);
}
codeunit 50905 "SC Arms"
{
    // Literal pruning, the guard frame alone: MidA is two `#if` rows and only the second
    // holds the insert. E2's flow program is built for a routine's first row only, so the
    // second row's insert is decided by the guard frame (B usable in both rows) or by nothing.
    procedure RootA()
    begin
        MidA(false);
    end;

#if SC_ARM_ONE
    local procedure MidA(B: Boolean)
    begin
        Message('%1', B);
    end;
#else
    local procedure MidA(B: Boolean)
    var
        T: Record "SC Log A";
    begin
        Message('%1', B);
        if B then
            T.Insert();
    end;
#endif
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
                .kept_edges()
                .iter()
                .filter(|e| e.callsite_id == site)
                .all(|e| e.one().is_none() && e.resolution != Resolution::Builtin),
            "precondition: {routine}'s {method} has no target and no builtin edge"
        );
    }
    let site = site_of("MidB", "Message");
    assert!(
        m.calls
            .kept_edges()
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
    let code = ctx.cone_derived.code_only();
    let writes = |root: &str| code.writes_tables_of(&routine_id(&m, root));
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
    assert!(
        !span_has(&m, "MidSB", "RootSB"),
        "builtin shape keeps its guard: RootSB's false keeps it out of MidSB's span"
    );
}

/// The spans' caller frame (`transaction_spans::backward_cone`): OuterS forwards B to SeedS
/// after the interface call may have set it, so TopS's `false` does not keep TopS out.
#[test]
fn spans_caller_frame_reads_a_targetless_site_as_unknown() {
    let m = model();
    assert_preconditions(&m);
    assert!(span_has(&m, "SeedS", "TopS"), "TopS is in SeedS's span");
    assert!(
        span_has(&m, "SeedSB", "OuterSB"),
        "precondition: OuterSB is in SeedSB's span"
    );
    assert!(
        !span_has(&m, "SeedSB", "TopSB"),
        "builtin shape keeps its guard: TopSB's false keeps it out of SeedSB's span"
    );
}

fn rules_model() -> Model {
    crate::program::model::program_calls::assemble_and_resolve_inline_program_with(
        &[("src/Work.al".to_string(), SOURCE.to_string())],
        GUID,
        crate::program::model::workspace::AssemblyNeeds::RULES,
    )
}

/// Whether `root` runs a rule `check` owns, with the precondition that `check` has one.
fn runs_rule_of(m: &Model, root: &str, check: &str) -> bool {
    let ix = CrossRulesIndex::new(m);
    let rules = CrossRules::over(m, &ix);
    let (root, owner) = (
        rules.row_of(&routine_id(m, root)).unwrap(),
        rules.row_of(&routine_id(m, check)).unwrap(),
    );
    assert!(
        rules.rules_run_by(owner).iter().any(|i| i.owner == owner),
        "precondition: {check} has its own rule"
    );
    rules.rules_run_by(root).iter().any(|i| i.owner == owner)
}

/// The cross-call rules (`cross_rules::CrossRules::usable`): CheckR's `if B then Error` may
/// fire through RootR's `CheckR(D, false)`, so RootR runs it; CheckRB's cannot fire through
/// RootRB's `false` (Message takes B by value).
#[test]
fn cross_rules_read_a_targetless_site_as_unknown() {
    let m = rules_model();
    assert_preconditions(&m);
    assert!(
        runs_rule_of(&m, "RootR", "CheckR"),
        "RootR runs CheckR's rule"
    );
    assert!(
        !runs_rule_of(&m, "RootRB", "CheckRB"),
        "builtin shape keeps its guard: RootRB's false drops CheckRB's rule"
    );
}

/// The cross-call rules' Variant type test (`cross_rules::CrossRules::variant_usable`): a
/// Variant passed to a target-less `GetTable` (an interface method) may be rebound, so RootV's
/// Boolean does not decide `V.IsRecord()` and RootV runs CheckV's rule; passed to the
/// platform's `RecordRef.GetTable` it is kept, and RootVB's Boolean drops CheckVB's rule.
#[test]
fn cross_rules_variant_reads_a_targetless_gettable_as_unknown() {
    use crate::program::model::taxonomy::Resolution;
    let m = rules_model();
    let edges_at = |routine: &str| {
        let r = m
            .workspace
            .routines
            .iter()
            .find(|r| r.name == routine)
            .unwrap();
        let site = &r
            .call_sites
            .iter()
            .find(|c| c.callee_text.ends_with("GetTable"))
            .unwrap_or_else(|| panic!("{routine}'s GetTable call"))
            .id;
        m.calls
            .kept_edges()
            .iter()
            .filter(|e| &e.callsite_id == site)
            .collect::<Vec<_>>()
    };
    assert!(
        edges_at("CheckV")
            .iter()
            .all(|e| e.one().is_none() && e.resolution != Resolution::Builtin),
        "precondition: CheckV's G.GetTable has no target and no builtin edge"
    );
    assert!(
        edges_at("CheckVB")
            .iter()
            .any(|e| e.resolution == Resolution::Builtin),
        "precondition: CheckVB's RecRef.GetTable has a builtin edge"
    );
    assert!(
        runs_rule_of(&m, "RootV", "CheckV"),
        "interface GetTable: RootV runs CheckV's rule"
    );
    assert!(
        !runs_rule_of(&m, "RootVB", "CheckVB"),
        "platform GetTable keeps V: RootVB's Boolean drops CheckVB's rule"
    );
}

/// The fixture as a workspace on disk: its cross-app base and digest's tree over it.
fn literal_ws() -> (
    tempfile::TempDir,
    crate::engine::l4::capability_cone::R3a5CrossAppBase,
    crate::engine::l5::snapshot::CapabilitySnapshot,
) {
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
    (dir, base, tree)
}

/// Whether `owner`'s insert into `table` (in whichever of its rows holds it) is live from
/// `root` under literal pruning.
fn insert_live(
    reach: &crate::engine::l5::literal_reach::LiteralReach<'_>,
    m: &Model,
    root: &str,
    owner: &str,
    table: &str,
) -> bool {
    let t = table_id(m, table);
    let op = m
        .workspace
        .routines
        .iter()
        .filter(|r| r.name == owner)
        .flat_map(|r| &r.record_operations)
        .find(|o| o.op.eq_fold_identifier("insert") && o.table_id.as_deref() == Some(&*t))
        .unwrap_or_else(|| panic!("precondition: {owner}'s insert into {table}"))
        .id
        .clone();
    let root_row = m
        .workspace
        .routines
        .iter()
        .find(|r| r.name == root)
        .unwrap_or_else(|| panic!("routine {root}"));
    let tree = reach
        .live_tree_of(&root_row.stable_routine_id)
        .expect("a live tree");
    reach.tree_witness(&tree, &[op]).is_some()
}

/// Literal pruning (`LiteralReach`'s frames): the inserts behind `if B` stay live from RootI
/// and RootU; MidB's stays dead from RootB, and so does MidA's from RootA. RootB alone does
/// not pin the guard frame's `Platform` class (read as unknown, the flow frame E2 binds B
/// across `Message` and still proves the insert dead). RootA does: MidA's insert sits in its
/// second `#if` row, and E2 builds a program for a routine's first row only, so only the
/// guard frame (B usable in both rows) can prove it dead. Hand-stated by the source, checked
/// below.
#[test]
fn literal_reach_reads_a_targetless_site_as_unknown() {
    use crate::engine::l5::literal_reach::LiteralReach;
    let (_dir, base, tree) = literal_ws();
    let m = &base.resolved;
    assert_preconditions(m);
    let mid_a: Vec<_> = m
        .workspace
        .routines
        .iter()
        .filter(|r| r.name == "MidA")
        .collect();
    assert_eq!(mid_a.len(), 2, "precondition: MidA is two `#if` rows");
    assert_eq!(
        mid_a[0].stable_routine_id, mid_a[1].stable_routine_id,
        "precondition: MidA's rows are one routine"
    );
    assert!(
        mid_a[0].record_operations.is_empty() && !mid_a[1].record_operations.is_empty(),
        "precondition: only MidA's second row (no flow program) holds the insert"
    );
    for row in &mid_a {
        let message = row
            .call_sites
            .iter()
            .find(|c| c.callee_text.eq_fold_identifier("Message"))
            .expect("precondition: each MidA row calls Message");
        assert!(
            m.calls.platform_sites.contains(&message.id),
            "precondition: each MidA row's Message is a platform site"
        );
    }
    let reach = LiteralReach::new(&tree, m);
    let live = |root: &str, owner: &str, table: &str| insert_live(&reach, m, root, owner, table);
    assert!(live("RootI", "MidI", "SC Log I"), "interface shape: live");
    assert!(live("RootU", "MidU", "SC Log U"), "unresolved shape: live");
    assert!(
        !live("RootB", "MidB", "SC Log B"),
        "builtin shape keeps its guard: dead"
    );
    assert!(
        !live("RootA", "MidA", "SC Log A"),
        "guard frame only: RootA's false keeps MidA's second-row insert dead"
    );
}

/// sol r1 P3-2: literal pruning reads a platform method from the one shared set
/// (`ResolvedCalls::platform_sites`), never from its own builtin sites. Hand-stated: MidB's
/// `Message` site gets, in the set's input, a `Builtin` edge AND a targeted edge (to MidB;
/// its parameters are never read, as no edge the pruning sees carries it), while the
/// model's edges keep only the builtin one: a cross-app
/// model's cut edges hold no dependency caller's edge, so its own reads see no target. The
/// set drops the site, so the call may write B and RootB's `false` decides nothing, though
/// the tree still marks the site builtin.
#[test]
fn literal_reach_reads_a_mixed_site_from_the_shared_platform_set() {
    use crate::engine::l5::literal_reach::LiteralReach;
    use crate::program::model::calls::PlatformSites;
    use crate::program::model::taxonomy::Resolution;
    let (_dir, mut base, tree) = literal_ws();
    assert_preconditions(&base.resolved);
    let site = base
        .resolved
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "MidB")
        .unwrap()
        .call_sites
        .iter()
        .find(|c| c.callee_text.eq_fold_identifier("Message"))
        .expect("precondition: MidB's Message call")
        .id
        .clone();
    let builtin = base
        .resolved
        .calls
        .kept_edges()
        .iter()
        .find(|e| e.callsite_id == site && e.resolution == Resolution::Builtin)
        .expect("precondition: MidB's Message has a builtin edge")
        .clone();
    let mut targeted = builtin.clone();
    targeted.set_one(routine_id(&base.resolved, "MidB"));
    targeted.resolution = Resolution::Maybe;
    let calls = std::sync::Arc::make_mut(&mut base.resolved.calls);
    calls.platform_sites = std::sync::Arc::new(PlatformSites::of(
        calls.kept_edges().iter().chain(std::iter::once(&targeted)),
    ));
    let m = &base.resolved;
    assert!(
        !m.calls.platform_sites.contains(&site)
            && m.calls
                .kept_edges()
                .iter()
                .all(|e| e.callsite_id != site || e.one().is_none()),
        "precondition: the shared set drops the site; the model's edges give it no target"
    );
    assert!(
        tree.builtin_callsites().any(|s| s == site),
        "precondition: the tree still marks MidB's Message builtin"
    );
    let reach = LiteralReach::new(&tree, m);
    assert!(
        insert_live(&reach, m, "RootB", "MidB", "SC Log B"),
        "mixed site: RootB's false does not prune MidB's insert"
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

/// `PlatformSites::of`: a site with a `Builtin` edge AND an edge with a target is not a
/// platform method (the targeted routine may run). Hand-stated: no resolver shape emits both
/// today (ENG-173's table procedure beside a platform op puts its `Maybe` trigger edge on the
/// op's id, not the call's), so the pair is built by assignment from MidB's real edge.
#[test]
fn platform_sites_drop_a_site_that_also_has_a_target() {
    use crate::program::model::calls::PlatformSites;
    use crate::program::model::taxonomy::Resolution;
    let m = model();
    assert_preconditions(&m);
    let builtin = m
        .calls
        .kept_edges()
        .iter()
        .find(|e| e.resolution == Resolution::Builtin)
        .expect("precondition: a builtin edge")
        .clone();
    let mut targeted = builtin.clone();
    targeted.set_one(routine_id(&m, "MidB"));
    targeted.resolution = Resolution::Maybe;
    assert!(
        PlatformSites::of([&builtin]).contains(&builtin.callsite_id),
        "a builtin edge alone is a platform site"
    );
    assert!(
        !PlatformSites::of([&builtin, &targeted]).contains(&builtin.callsite_id),
        "a builtin edge beside a targeted one is not"
    );
}

/// Cross-app: a DEPENDENCY routine's frame. `Check` (dependency source) passes its guard to
/// Message, then writes Customer and errors behind `if B`; the workspace's `Go` calls it with
/// `false`. A cross-app model's calls keep only the workspace callers' edges, so Check's
/// Message site is a platform method only if the platform set keeps the dependency half: the
/// cone (Go writes no Customer) and the cross-call rules (Go does not run Check's rule) both
/// read it.
#[test]
fn cross_app_dependency_frame_keeps_its_builtin_guard() {
    use crate::program::model::taxonomy::Resolution;
    let dir = tempfile::tempdir().unwrap();
    let lib = r#"codeunit 12 "Dep Rec Lib"
{
    procedure Check(B: Boolean)
    var
        C: Record Customer;
    begin
        Message('%1', B);
        if B then
            C.Insert();
        if B then
            Error('Boom');
    end;
}
"#;
    let ws_al = r#"codeunit 50181 "Ws Call"
{
    procedure Go()
    var
        Lib: Codeunit "Dep Rec Lib";
    begin
        Lib.Check(false);
    end;
}
"#;
    crate::engine::l5::test_support::write_ws_with_dep(
        dir.path(),
        ws_al,
        r#"[{"Name":"Check","Parameters":[{"Name":"B","TypeDefinition":{"Name":"Boolean"}}]}]"#,
        lib,
    );
    let inputs = crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default());
    let base = crate::engine::l4::capability_cone::build_cross_app_base_from(
        crate::program::resolved::ResolvedProgram::build(
            &inputs,
            crate::program::resolved::ProgramScope::CrossApp,
        ),
        &inputs,
        false,
        crate::program::model::workspace::AssemblyNeeds::RULES,
    )
    .unwrap_or_else(|_| panic!("cross-app base"));
    let m = &base.resolved;
    let check = m
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "Check")
        .expect("precondition: the dependency's Check is in the model");
    let message = &check
        .call_sites
        .iter()
        .find(|c| c.callee_text.eq_fold_identifier("Message"))
        .expect("precondition: Check's Message call")
        .id;
    assert!(
        !m.calls
            .kept_edges()
            .iter()
            .any(|e| &e.callsite_id == message),
        "precondition: the cut model's edges hold none of Check's sites"
    );
    assert!(
        base.dependency_calls_or_empty()
            .iter()
            .any(|e| &e.callsite_id == message && e.resolution == Resolution::Builtin),
        "precondition: Check's Message has a builtin edge in the dependency half"
    );
    let owned = crate::engine::l5::detector_context::build_detector_context_with(
        m,
        substrate::SUMMARIES,
        Some(&base),
    );
    let ctx = owned.ctx();
    let customer = table_id(m, "Customer");
    assert!(
        ctx.cone_derived
            .code_only()
            .writes_tables_of(&check.id)
            .contains(&customer),
        "precondition: Check itself writes Customer"
    );
    assert!(
        !ctx.cone_derived
            .code_only()
            .writes_tables_of(&routine_id(m, "Go"))
            .contains(&customer),
        "cone: Go's false prunes Check's Customer insert"
    );
    assert!(
        !runs_rule_of(m, "Go", "Check"),
        "cross-call rules: Go's false drops Check's rule"
    );
}
