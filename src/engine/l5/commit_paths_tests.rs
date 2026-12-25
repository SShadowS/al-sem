//! ENG-756 part A: d35's route to the Commit, through the production detector context on
//! inline AL. Every test states its preconditions on the model first; each guard's break is
//! recorded on its test.

use crate::engine::l5::detector_context::build_detector_context;
use crate::engine::l5::detectors::d35::detect_d35;
use crate::engine::l5::finding::Finding;
use crate::engine::l5::registry::substrate;
use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;
use crate::program::model::workspace::{Model, ModelRoutine};

const APP: &str = "11111111-0000-0000-0000-000000075600";

const SUB: &str =
    "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"C756 Pub\", 'OnStep', '', false, false)]";

fn src() -> String {
    r#"table 50756 "T756 Log"
{
    fields
    {
        field(1; "No."; Integer) { }
    }

    trigger OnInsert()
    begin
        Commit();
    end;
}

codeunit 50756 "C756 Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnStep()
    begin
    end;
}

codeunit 50757 "C756 Subs"
{
    SUB
    local procedure SubShort()
    begin
        Long1();
        Short1();
    end;

    SUB
    local procedure SubTie()
    begin
        TieB();
        TieA();
    end;

    SUB
    local procedure SubDead()
    begin
        Mid();
        exit;
        DoCommit();
    end;

    SUB
    local procedure SubGuard()
    begin
        MaybeCommit(false);
        Via1();
    end;

    SUB
    local procedure SubGuardOnly()
    begin
        MaybeCommit(false);
    end;

    SUB
    local procedure SubTrig()
    var
        Log: Record "T756 Log";
    begin
        Log.Insert(true);
    end;

    SUB
    local procedure SubDirect()
    begin
        Commit();
    end;

    local procedure Short1()
    begin
        DoCommit();
    end;

    local procedure Long1()
    begin
        Long2();
    end;

    local procedure Long2()
    begin
        Long3();
    end;

    local procedure Long3()
    begin
        DoCommit();
    end;

    local procedure TieA()
    begin
        DoCommit();
    end;

    local procedure TieB()
    begin
        DoCommit();
    end;

    local procedure Mid()
    begin
        DoCommit();
    end;

    local procedure MaybeCommit(DoIt: Boolean)
    begin
        if DoIt then
            Commit();
    end;

    local procedure Via1()
    begin
        MaybeCommit(true);
    end;

    local procedure DoCommit()
    begin
        Commit();
    end;
}
"#
    .replace("SUB", SUB)
}

fn build() -> Model {
    assemble_and_resolve_inline_program_default(&[("src/C756.al".to_string(), src())], APP)
}

fn row<'m>(m: &'m Model, name: &str) -> &'m ModelRoutine {
    let rows: Vec<&ModelRoutine> = m
        .workspace
        .routines
        .iter()
        .filter(|r| r.name == name)
        .collect();
    assert_eq!(rows.len(), 1, "precondition: one routine {name}");
    rows[0]
}

fn name_of<'m>(m: &'m Model, id: &str) -> &'m str {
    m.workspace
        .routines
        .iter()
        .find(|r| r.id == id)
        .map_or("?", |r| r.name.as_str())
}

/// d35's findings on `m`, through the production detector context.
fn d35(m: &Model) -> Vec<Finding> {
    let owned = build_detector_context(m, substrate::ALL);
    let ctx = owned.ctx();
    detect_d35(m, &ctx).unwrap().findings
}

fn finding_of<'f>(m: &Model, findings: &'f [Finding], name: &str) -> Option<&'f Finding> {
    let prefix = format!("d35/{}/", row(m, name).id);
    let mut it = findings.iter().filter(|f| f.id.starts_with(&prefix));
    let f = it.next();
    assert!(it.next().is_none(), "one d35 finding for {name}");
    f
}

/// The route of `name`'s finding: (step routine name, note) after the header.
fn route(m: &Model, findings: &[Finding], name: &str) -> Vec<(String, String)> {
    let f = finding_of(m, findings, name).unwrap_or_else(|| panic!("{name}: a d35 finding"));
    assert_eq!(
        &*f.title, "Commit reachable from event subscriber (via callee)",
        "{name}: the yes arm"
    );
    f.evidence_path[1..]
        .iter()
        .map(|s| (name_of(m, &s.routine_id).to_string(), s.note.clone()))
        .collect()
}

fn steps(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// Row 1, an invariant over real output: every yes finding's route starts at its subscriber,
/// each hop is an edge of the cone from that step's site to the next step's routine, and it
/// ends at a `commit` operation of its routine; the direct arm keeps its two steps.
/// Break (2026-12-21): drop the final Commit step in `CommitRoutes::steps` -> fails at "ends at
/// a Commit". Restored: passes.
#[test]
fn every_yes_route_is_a_chain_of_cone_edges_ending_at_a_commit() {
    let m = build();
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let findings = detect_d35(&m, &ctx).unwrap().findings;
    let yes: Vec<&Finding> = findings
        .iter()
        .filter(|f| &*f.title == "Commit reachable from event subscriber (via callee)")
        .collect();
    assert_eq!(
        yes.len(),
        5,
        "precondition: five yes subscribers: {findings:#?}"
    );
    for f in yes {
        // A routine id holds `/`: strip the id's known ends.
        let sub =
            f.id.strip_prefix("d35/")
                .and_then(|s| s.strip_suffix("/transitive"))
                .unwrap();
        let path = &f.evidence_path;
        assert_eq!(
            path[1].routine_id, sub,
            "{}: starts at the subscriber",
            f.id
        );
        for w in path[1..].windows(2) {
            let site = w[0].callsite_id.as_deref().or(w[0].operation_id.as_deref());
            assert!(
                ctx.cone.iter().any(|e| e.from == w[0].routine_id
                    && e.to.as_deref() == Some(w[1].routine_id.as_str())
                    && e.callsite_id.as_deref().or(e.operation_id.as_deref()) == site),
                "{}: {:?} -> {} is a cone edge",
                f.id,
                site,
                w[1].routine_id
            );
        }
        let last = path.last().unwrap();
        let commit_routine = m
            .workspace
            .routines
            .iter()
            .find(|r| r.id == last.routine_id);
        assert!(
            last.note == "Commit"
                && commit_routine.is_some_and(|r| r.operation_sites.iter().any(|o| {
                    Some(o.id.as_str()) == last.operation_id.as_deref() && o.kind == "commit"
                })),
            "{}: ends at a Commit: {last:?}",
            f.id
        );
    }
    let direct = finding_of(&m, &findings, "SubDirect").expect("SubDirect: a finding");
    assert_eq!(direct.evidence_path.len(), 2, "the direct arm is unchanged");
}

/// Row 2: two routes, 4 hops (Long1, first in the source) and 2 (Short1): the short one.
/// Break (2026-12-21): `queue.pop_back()` for `pop_front()` (depth first) -> the Long route.
/// Restored: passes.
#[test]
fn the_shortest_route_is_shown() {
    let m = build();
    let f = d35(&m);
    assert_eq!(
        route(&m, &f, "SubShort"),
        steps(&[
            ("SubShort", "calls Short1"),
            ("Short1", "calls DoCommit"),
            ("DoCommit", "Commit"),
        ])
    );
}

/// Row 3: two equal routes (TieB first in the source, TieA second). The search meets the
/// callers of `DoCommit` in call-site order, so the route is through the Tie whose call to
/// `DoCommit` has the smaller site id, under 1 and under 8 threads alike.
/// Break (2026-12-21): reverse the callers' sort in `CommitRoutes::search` -> the other Tie.
/// Restored: passes.
#[test]
fn a_tie_goes_by_call_site_order_under_any_thread_count() {
    let run = |threads: usize| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                let m = build();
                let f = d35(&m);
                let site = |n: &str| {
                    row(&m, n)
                        .call_sites
                        .iter()
                        .find(|c| c.callee_text.contains("DoCommit"))
                        .map(|c| c.id.clone())
                        .expect("precondition: a call to DoCommit")
                };
                let first = if site("TieA") < site("TieB") {
                    "TieA"
                } else {
                    "TieB"
                };
                (route(&m, &f, "SubTie"), first)
            })
    };
    let (one, first) = run(1);
    assert_eq!(
        one,
        steps(&[
            ("SubTie", &format!("calls {first}")),
            (first, "calls DoCommit"),
            ("DoCommit", "Commit"),
        ])
    );
    assert_eq!(run(8).0, one, "8 threads: the same route");
}

/// Row 5: the 1-hop call after `exit;` never runs; the route is the live 2-hop one.
/// Break (2026-12-21): build the graph with no dead sites in `CommitRoutes::build` -> the
/// route `calls DoCommit` from SubDead. Restored: passes.
#[test]
fn a_route_through_a_dead_site_is_not_shown() {
    let m = build();
    assert!(
        row(&m, "SubDead")
            .call_sites
            .iter()
            .any(|c| c.callee_text.contains("DoCommit")
                && c.control_context.as_deref() == Some("unreachable")),
        "precondition: the call after exit; is unreachable"
    );
    let f = d35(&m);
    assert_eq!(
        route(&m, &f, "SubDead"),
        steps(&[
            ("SubDead", "calls Mid"),
            ("Mid", "calls DoCommit"),
            ("DoCommit", "Commit"),
        ])
    );
}

/// Row 6: `MaybeCommit(false)` rules its Commit out, so SubGuard's route is through Via1's
/// `MaybeCommit(true)`; SubGuardOnly, which has only the ruled-out call, is no yes finding
/// (the verdict and the search agree).
/// Break (2026-12-21): `search(targets, false)` for the guarded first pass -> SubGuard's route
/// `calls MaybeCommit` from SubGuard. Restored: passes.
#[test]
fn a_commit_a_literal_rules_out_is_no_route_end() {
    let m = build();
    let f = d35(&m);
    assert_eq!(
        route(&m, &f, "SubGuard"),
        steps(&[
            ("SubGuard", "calls Via1"),
            ("Via1", "calls MaybeCommit"),
            ("MaybeCommit", "Commit"),
        ])
    );
    assert!(
        finding_of(&m, &f, "SubGuardOnly").is_none(),
        "SubGuardOnly: the literal rules its only Commit out"
    );
}

/// Row 7: a route through a table trigger names the trigger, at the firing record operation.
#[test]
fn a_route_through_a_trigger_names_it() {
    let m = build();
    let f = d35(&m);
    let r = route(&m, &f, "SubTrig");
    assert_eq!(
        r,
        steps(&[
            ("SubTrig", "fires trigger OnInsert"),
            ("OnInsert", "Commit")
        ])
    );
    let fnd = finding_of(&m, &f, "SubTrig").unwrap();
    assert!(
        fnd.evidence_path[1].operation_id.is_some() && fnd.evidence_path[1].callsite_id.is_none(),
        "the hop sits at the Insert: {:?}",
        fnd.evidence_path[1]
    );
}

/// Row 8: a finding's fingerprint is its anchor and root cause key, not its evidence, so a
/// route changes no fingerprint (baselines and suppressions keep matching).
/// Break (2026-12-21): hash `evidence_path.len()` into `FingerprintIndex::fingerprint_of` ->
/// fails. Restored: passes.
#[test]
fn a_route_changes_no_fingerprint() {
    let m = build();
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let findings = detect_d35(&m, &ctx).unwrap().findings;
    let f = finding_of(&m, &findings, "SubShort").unwrap();
    assert!(f.evidence_path.len() > 1, "precondition: a route");
    let mut bare = f.clone();
    bare.evidence_path.truncate(1);
    assert_eq!(
        Some(ctx.fingerprint_index.fingerprint_of(&bare)),
        f.fingerprint,
        "the header alone gives the same fingerprint"
    );
}

/// The second fixture: recursion, a checked run, and sites that are no plain call.
fn src2() -> String {
    r#"table 50760 "T760"
{
    fields
    {
        field(1; "No."; Integer) { }
        field(2; Amt; Integer)
        {
            trigger OnValidate()
            begin
                Commit();
            end;
        }
    }
}

page 50760 "P760"
{
    PageType = Card;
}

codeunit 50764 "C760 Quiet"
{
    trigger OnRun()
    begin
    end;
}

codeunit 50760 "C760 Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnStep()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnAsk(DoIt: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnInner()
    begin
    end;

    procedure RaiseInner()
    begin
        OnInner();
    end;
}

codeunit 50763 "C760 Handlers"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"C760 Pub", 'OnInner', '', false, false)]
    local procedure HandleInner()
    begin
        Commit();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P760", 'OnOpenPageEvent', '', false, false)]
    local procedure HandleOpen()
    begin
        Commit();
    end;
}

codeunit 50761 "C760 Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"C760 Pub", 'OnStep', '', false, false)]
    local procedure SubRec()
    begin
        MaybeCommit(false);
        Deep();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"C760 Pub", 'OnStep', '', false, false)]
    local procedure SubRun()
    begin
        CheckedRun();
        Far();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"C760 Pub", 'OnStep', '', false, false)]
    local procedure SubEvent()
    var
        Pub: Codeunit "C760 Pub";
    begin
        Pub.RaiseInner();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"C760 Pub", 'OnStep', '', false, false)]
    local procedure SubPage()
    begin
        Page.RunModal(Page::"P760");
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"C760 Pub", 'OnStep', '', false, false)]
    local procedure SubField()
    var
        RR: RecordRef;
        FR: FieldRef;
    begin
        RR.Open(Database::"T760");
        FR := RR.Field(2);
        FR.Validate(1);
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"C760 Pub", 'OnAsk', '', false, false)]
    local procedure SubOwn(DoIt: Boolean)
    begin
        if not DoIt then
            MaybeCommit(DoIt);
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"C760 Pub", 'OnStep', '', false, false)]
    local procedure SubLoop()
    begin
        MaybeCommit(false);
        Loop1(3);
    end;

    local procedure Loop1(N: Integer)
    begin
        if N > 0 then
            Loop1(N - 1);
        Last(false);
    end;

    local procedure Last(DoIt: Boolean)
    begin
        if DoIt then
            Commit();
    end;

    local procedure MaybeCommit(DoIt: Boolean)
    begin
        if DoIt then
            Commit();
    end;

    local procedure Deep()
    begin
        Rec1(false);
    end;

    local procedure Rec1(DoIt: Boolean)
    begin
        if DoIt then
            Commit();
        Rec1(DoIt);
    end;

    local procedure CheckedRun()
    begin
        if Codeunit.Run(Codeunit::"C760 Quiet") then
            exit;
    end;

    local procedure Far()
    begin
        Farther();
    end;

    local procedure Farther()
    begin
        Commit();
    end;
}
"#
    .to_string()
}

fn build2() -> Model {
    assemble_and_resolve_inline_program_default(&[("src/C760.al".to_string(), src2())], APP)
}

/// Row 9: the fold keeps no guard inside a recursion, so `Rec1`'s Commit counts although
/// `Deep` passes false. Outside it a literal still rules a Commit out: `MaybeCommit(false)`,
/// the nearer one, is not the route.
/// Breaks (2026-12-22): pass every routine as recursive in `CommitRoutes::routes` -> fails
/// (shows `calls MaybeCommit`); give `tarjan_scc` the graph's own (empty) node list -> fails.
/// Restored: passes.
#[test]
fn a_recursion_drops_only_its_own_guards() {
    let m = build2();
    let f = d35(&m);
    assert_eq!(
        route(&m, &f, "SubRec"),
        steps(&[
            ("SubRec", "calls Deep"),
            ("Deep", "calls Rec1"),
            ("Rec1", "Commit")
        ])
    );
}

/// Row 9a: the same where the recursive routine is not the one that commits: the fold tests
/// no literal of a call it makes (`Last(false)`).
#[test]
fn a_call_out_of_a_recursion_drops_its_guard() {
    let m = build2();
    let f = d35(&m);
    assert_eq!(
        route(&m, &f, "SubLoop"),
        steps(&[
            ("SubLoop", "calls Loop1"),
            ("Loop1", "calls Last"),
            ("Last", "Commit")
        ])
    );
}

/// Row 9b: the fold does not read the condition a subscriber's own call stands under, so it
/// says yes for `SubOwn`; the route follows the verdict.
/// Break (2026-12-22): retry with `edge_reqs` instead of `&[]` in `search` -> fails (no route).
/// Restored: passes.
#[test]
fn a_subscribers_own_condition_does_not_hide_its_route() {
    let m = build2();
    let f = d35(&m);
    assert_eq!(
        route(&m, &f, "SubOwn"),
        steps(&[("SubOwn", "calls MaybeCommit"), ("MaybeCommit", "Commit")])
    );
}

/// Row 10: a checked run's own commit is no Commit the verdict counts, so a route goes on to
/// the farther real one.
/// Break (2026-12-22): drop the `RUN_COMMIT` test in `is_may_commit_fact` -> fails. Restored:
/// passes.
#[test]
fn a_checked_run_is_no_commit() {
    let m = build2();
    let f = d35(&m);
    assert_eq!(
        route(&m, &f, "SubRun"),
        steps(&[
            ("SubRun", "calls Far"),
            ("Far", "calls Farther"),
            ("Farther", "Commit")
        ])
    );
}

/// Row 11: a hop raised by a call, or fired by `FieldRef.Validate`, sits at that line, not at
/// the routine's header.
/// Breaks (2026-12-22), each in `CommitRoutes::steps`: look the call up by `e.callsite` only;
/// leave out `effect_operations`; keep a call site's id as the operation id -> each fails.
/// Restored: passes.
#[test]
fn an_event_and_a_field_ref_hop_sit_at_their_line() {
    let m = build2();
    let f = d35(&m);
    let last_hop = |name: &str| {
        let f = finding_of(&m, &f, name).unwrap_or_else(|| panic!("{name}: a d35 finding"));
        f.evidence_path[f.evidence_path.len() - 2].clone()
    };
    let line_of = |needle: &str| {
        let hits: Vec<usize> = src2()
            .lines()
            .enumerate()
            .filter(|(_, l)| l.trim() == needle)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(hits.len(), 1, "precondition: one line {needle}");
        hits[0] as u32
    };
    assert_eq!(
        route(&m, &f, "SubEvent").last().unwrap().0,
        "HandleInner",
        "{:?}",
        route(&m, &f, "SubEvent")
    );
    assert_eq!(
        last_hop("SubEvent").note,
        "raises an event handled by HandleInner"
    );

    let page = last_hop("SubPage");
    assert_eq!(page.note, "raises an event handled by HandleOpen");
    assert_eq!(
        page.source_anchor.start_line,
        line_of("Page.RunModal(Page::\"P760\");")
    );
    assert!(
        page.callsite_id.is_some() && page.operation_id.is_none(),
        "a call site is no operation: {page:?}"
    );

    let field = last_hop("SubField");
    assert_eq!(field.note, "fires trigger OnValidate");
    assert_eq!(field.source_anchor.start_line, line_of("FR.Validate(1);"));
}

/// ENG-762: the subscriber calls the workflow dispatcher, whose arms commit (one directly, one
/// through a call), and later commits by code, further away. Only the code route is shown.
/// Breaks, each in `CommitRoutes::build`: the uncut graph -> `calls ArmCommit`; no
/// `configured_fact_test` -> the route ends in `ExecuteResponse`.
#[test]
fn a_configured_arm_is_no_part_of_a_route() {
    let src = r#"table 50761 "Workflow Step Instance"
{
    fields { field(1; ID; Guid) { } }
}
table 50762 "Workflow Response"
{
    fields { field(1; "Function Name"; Code[128]) { } }
}
codeunit 50763 "Workflow Response Handling"
{
    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
    begin
        case WorkflowResponse."Function Name" of
            PostCode():
                Commit();
            OtherCode():
                ArmCommit();
        end;
    end;

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;

    procedure OtherCode(): Code[128]
    begin
        exit('OTHER');
    end;

    local procedure ArmCommit()
    begin
        Commit();
    end;
}
codeunit 50756 "C756 Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnStep()
    begin
    end;
}
codeunit 50764 "C764 Subs"
{
    SUB
    local procedure SubArm()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
        Code1();
    end;

    local procedure Code1()
    begin
        Code2();
    end;

    local procedure Code2()
    begin
        Code3();
    end;

    local procedure Code3()
    begin
        Commit();
    end;
}
"#
    .replace("SUB", SUB);
    // The dispatcher is Base App's: its app id is part of the catalog entry.
    let m = assemble_and_resolve_inline_program_default(
        &[("src/C764.al".to_string(), src)],
        "437dbf0e-84ff-417a-965d-ed2bb9650972",
    );
    let sites = &m.calls.configured.sites;
    assert!(
        sites.contains_key(&row(&m, "ExecuteResponse").id),
        "precondition: the dispatcher has configured sites"
    );
    assert_eq!(
        route(&m, &d35(&m), "SubArm"),
        steps(&[
            ("SubArm", "calls Code1"),
            ("Code1", "calls Code2"),
            ("Code2", "calls Code3"),
            ("Code3", "Commit"),
        ])
    );
}

/// ENG-1026: when d35 asks again without the events that run nothing, unread code in a configured
/// arm keeps the answer open, as in the fold.
/// Breaks (2026-12-24) in `reaching_a_gap`: no partial arms -> the first row; no own gaps -> the
/// second.
#[test]
fn unread_code_in_a_configured_arm_stays_open_beside_an_idle_event() {
    let src = r#"table 50761 "Workflow Step Instance"
{
    fields { field(1; ID; Guid) { } }
}
table 50762 "Workflow Response"
{
    fields { field(1; "Function Name"; Code[128]) { } }
}
table 50765 "T765 Row"
{
    fields { field(1; "No."; Integer) { } }
}
codeunit 50763 "Workflow Response Handling"
{
    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
        Id: Integer;
    begin
        case WorkflowResponse."Function Name" of
            PostCode():
                ARM
        end;
    end;

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;

    local procedure RunArm()
    var
        Id: Integer;
    begin
        Evaluate(Id, 'x');
        Codeunit.Run(Id);
    end;
}
codeunit 50756 "C756 Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnStep()
    begin
    end;
}
codeunit 50764 "C764 Subs"
{
    SUB
    local procedure SubArm()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        TempRow: Record "T765 Row" temporary;
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
        Fill(TempRow);
    end;

    local procedure Fill(var TempRow: Record "T765 Row" temporary)
    begin
        TempRow.Insert();
    end;

    [EventSubscriber(ObjectType::Table, Database::"T765 Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure HandleInsert(var Rec: Record "T765 Row"; RunTrigger: Boolean)
    begin
        if Rec.IsTemporary() then
            exit;
        Commit();
    end;
}
"#
    .replace("SUB", SUB);
    for (arm, open) in [
        ("RunArm();", true),
        ("begin Evaluate(Id, 'x'); Codeunit.Run(Id); end;", true),
        ("Commit();", false),
    ] {
        let m = assemble_and_resolve_inline_program_default(
            &[("src/C764.al".to_string(), src.replace("ARM", arm))],
            "437dbf0e-84ff-417a-965d-ed2bb9650972",
        );
        assert!(
            m.calls
                .configured
                .sites
                .contains_key(&row(&m, "ExecuteResponse").id),
            "precondition: the dispatcher has configured sites"
        );
        let findings = d35(&m);
        let title = finding_of(&m, &findings, "SubArm").map(|f| f.title.to_string());
        let want = "Commit may be reachable from event subscriber (incomplete call coverage)";
        assert_eq!(title.as_deref(), open.then_some(want), "{arm}");
    }
}
