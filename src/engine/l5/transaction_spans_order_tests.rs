//! Statement order in transaction spans: a `Commit()` ends the transaction it
//! closes and the next one starts after it. Each test builds a small inline AL
//! fixture through the real pipeline (parse, resolve, detector context) and
//! states its preconditions before the rule it pins.
//!
//! The rules (see `transaction_spans.rs`'s module doc, "Statement order"):
//! - a span's coverage reads only what may run before the Commit (a callee
//!   called after it is not in the transaction);
//! - a routine whose call toward the Commit follows a `Commit()` of its own
//!   closes the span there: its callers are not in it;
//! - a routine that commits only after (or beside) its call toward the Commit
//!   does not close the span: its callers' earlier writes are pending.

use std::collections::BTreeSet;

use crate::engine::l5::detector_context::build_detector_context;
use crate::engine::l5::detectors::d9::detect_d9;
use crate::engine::l5::registry::substrate;
use crate::engine::l5::transaction_spans::{SeedKind, TransactionSpan};
use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;
use crate::program::model::workspace::{Model, ModelRoutine};

const APP: &str = "55555555-0000-0000-0000-0000000d9001";

/// Five physical tables, `TO A` .. `TO E` (50100 .. 50104), and the
/// ambiguous-overload pair that makes a routine's coverage partial (as in
/// `detector_context_step5_tests.rs`'s fixture A).
const COMMON: &str = r#"table 50100 "TO A"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
table 50101 "TO B"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
table 50102 "TO C"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
table 50103 "TO D"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
table 50104 "TO E"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}

interface "TO ILog"
{
    procedure Touch();
}

codeunit 50100 "TO Target"
{
    procedure O(X: Interface "TO ILog"): Integer
    begin
        exit(0);
    end;

    procedure O(X: Text): Integer
    begin
        exit(1);
    end;
}
"#;

fn build(work: &str) -> Model {
    let src = format!("{COMMON}\n{work}");
    assemble_and_resolve_inline_program_default(&[("src/TO.al".to_string(), src)], APP)
}

fn id_in(routines: &[ModelRoutine], name: &str) -> String {
    let ids: BTreeSet<&str> = routines
        .iter()
        .filter(|r| r.name == name)
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(
        ids.len(),
        1,
        "precondition: one routine {name}, got {ids:?}"
    );
    ids.into_iter().next().unwrap().to_string()
}

/// The explicit-Commit spans of routine `rid`, in source order of their Commit.
fn spans_of<'s>(spans: &'s [TransactionSpan], m: &Model, rid: &str) -> Vec<&'s TransactionSpan> {
    let r = m
        .workspace
        .routines
        .iter()
        .find(|r| r.id == rid)
        .expect("routine");
    let line_of = |op: &str| {
        r.operation_sites
            .iter()
            .find(|o| o.id == op)
            .map(|o| (o.source_anchor.start_line, o.source_anchor.start_column))
            .expect("commit op")
    };
    let mut out: Vec<&TransactionSpan> = spans
        .iter()
        .filter(|s| s.seed_kind == SeedKind::ExplicitCommit && s.commit_routine_id == rid)
        .collect();
    out.sort_by_key(|s| line_of(&s.commit_operation_id));
    out
}

/// Table display names (`TO A` ..) of a span's table ids, sorted.
fn table_names(ids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = ids
        .iter()
        .map(|id| {
            let n: u32 = id
                .rsplit(|c: char| !c.is_ascii_digit())
                .find(|s| !s.is_empty())
                .and_then(|s| s.parse().ok())
                .unwrap_or_else(|| panic!("a table number in {id}"));
            assert!((50100..=50105).contains(&n), "a fixture table: {id}");
            format!("TO {}", (b'A' + (n - 50100) as u8) as char)
        })
        .collect();
    out.sort();
    out
}

fn sorted(ids: &[&String]) -> Vec<String> {
    let mut v: Vec<String> = ids.iter().map(|s| (*s).clone()).collect();
    v.sort();
    v
}

/// `Root`: write A; Commit; `Helper()` (writes B). `Helper` is not in the span
/// ending at the Commit. Whether what it does after the Commit counts depends on
/// whether the Commit may fire again in the same transaction (ENG-830): with a gap
/// in `Helper` (code nobody read) it may, so B and the gap count; without one it
/// cannot, so the span holds A only and is complete, and d9 says nothing.
#[test]
fn a_callee_after_the_commit_is_not_in_the_span_it_closes() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Helper()
    var
        L: Codeunit "TO Target";
        T: Codeunit "TO Target";
        R: Record "TO B";
    begin
        T.O(L);
        R.Modify();
    end;

    procedure Root()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
        Helper();
    end;

    procedure Entry()
    begin
        Root();
    end;
}
"#,
    );
    let [helper, root, entry] =
        ["Helper", "Root", "Entry"].map(|n| id_in(&m.workspace.routines, n));
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    // Preconditions: Helper's coverage is partial, so Root's whole cone is.
    let status = |id: &str| ctx.summaries[id].inherited_status().to_string();
    assert_eq!(
        status(&helper),
        "partial",
        "precondition: Helper is partial"
    );
    assert_eq!(
        status(&root),
        "partial",
        "precondition: Root's cone is partial"
    );
    assert_eq!(
        status(&entry),
        "partial",
        "precondition: Entry's cone is partial"
    );

    let spans = spans_of(&ctx.transaction_spans, &m, &root);
    assert_eq!(spans.len(), 1, "precondition: one Commit in Root");
    let s = spans[0];
    assert_eq!(s.routines_in_span, sorted(&[&entry, &root]));
    assert!(
        !s.routines_in_span.contains(&helper),
        "Helper runs after the Commit"
    );
    // ENG-830: Helper's gap is code nobody read, which may call `Entry` again: then `Root`
    // runs again, and Helper's write and gap fall before its second Commit. The span is not
    // proven to fire once, so it reads `Root` over its whole body.
    assert_eq!(table_names(&s.pending_physical_tables), ["TO A", "TO B"]);
    assert!(!s.coverage_complete, "Helper's gap may run before a Commit");

    // Without the gap (Helper only writes B) the Commit fires once per transaction: Helper runs
    // after it, so neither B nor anything of Helper is in the span, and d9 says nothing
    // (2 routines, 1 table, complete).
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Helper()
    var
        R: Record "TO B";
    begin
        R.Modify();
    end;

    procedure Root()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
        Helper();
    end;

    procedure Entry()
    begin
        Root();
    end;
}
"#,
    );
    let root = id_in(&m.workspace.routines, "Root");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &root);
    assert_eq!(spans.len(), 1, "precondition: one Commit in Root");
    assert_eq!(table_names(&spans[0].pending_physical_tables), ["TO A"]);
    assert!(spans[0].coverage_complete, "Helper runs after the Commit");
    let d9 = detect_d9(&m, &ctx).expect("d9 runs");
    assert!(
        d9.findings.is_empty(),
        "1 pending table and complete coverage: no d9 finding: {:?}",
        d9.findings
            .iter()
            .map(|f| &f.root_cause)
            .collect::<Vec<_>>()
    );
}

/// A gap BEFORE the Commit still makes the span incomplete (the guard above
/// must not drop it): `Root`: `Helper()`; write A; Commit.
#[test]
fn a_callee_before_the_commit_keeps_its_coverage_gap() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Helper()
    var
        L: Codeunit "TO Target";
        T: Codeunit "TO Target";
    begin
        T.O(L);
    end;

    procedure Root()
    var
        R: Record "TO A";
    begin
        Helper();
        R.Modify();
        Commit();
    end;

    procedure Entry()
    begin
        Root();
    end;
}
"#,
    );
    let root = id_in(&m.workspace.routines, "Root");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &root);
    assert_eq!(spans.len(), 1);
    assert!(
        !spans[0].coverage_complete,
        "Helper's gap runs before the Commit"
    );
}

/// `Twice`: write A; Commit (c1); `X()` (writes B); Commit (c2). `Caller`:
/// write C; `Twice()`. The span ending at c1 holds `Caller` and `Twice` with
/// A and C pending. The span ending at c2 starts after c1: it holds `Twice`
/// alone, with only B pending.
#[test]
fn a_second_commit_starts_a_new_span_after_the_first() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure X()
    var
        R: Record "TO B";
    begin
        R.Modify();
    end;

    procedure Twice()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
        X();
        Commit();
    end;

    procedure Caller()
    var
        R: Record "TO C";
    begin
        R.Modify();
        Twice();
    end;
}
"#,
    );
    let [x, twice, caller] = ["X", "Twice", "Caller"].map(|n| id_in(&m.workspace.routines, n));
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &twice);
    assert_eq!(spans.len(), 2, "precondition: two Commits in Twice");
    let (c1, c2) = (spans[0], spans[1]);
    assert_eq!(c1.routines_in_span, sorted(&[&caller, &twice]));
    assert_eq!(table_names(&c1.pending_physical_tables), ["TO A", "TO C"]);
    assert!(!c1.routines_in_span.contains(&x));
    assert_eq!(
        c2.routines_in_span,
        vec![twice.clone()],
        "Caller's call reaches c2 only through c1: it is not in c2's span"
    );
    assert_eq!(table_names(&c2.pending_physical_tables), ["TO B"]);
    assert_eq!(
        c2.span_roots,
        vec![twice.clone()],
        "the span starts in Twice, after c1"
    );
}

/// `Inner`: write A; Commit. `Mid`: `Inner()`; Commit. `Top`: write T;
/// `Mid()`. `Mid` commits only AFTER its call to `Inner`, so `Top`'s write is
/// pending at `Inner`'s Commit: `Top` is in that span.
#[test]
fn a_caller_that_commits_after_its_call_does_not_close_the_span() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Inner()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;

    procedure Mid()
    begin
        Inner();
        Commit();
    end;

    procedure Top()
    var
        R: Record "TO D";
    begin
        R.Modify();
        Mid();
    end;
}
"#,
    );
    let [inner, mid, top] = ["Inner", "Mid", "Top"].map(|n| id_in(&m.workspace.routines, n));
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &inner);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].routines_in_span, sorted(&[&inner, &mid, &top]));
    assert_eq!(
        table_names(&spans[0].pending_physical_tables),
        ["TO A", "TO D"]
    );
    assert_eq!(spans[0].span_roots, vec![top.clone()]);
}

/// `Inner2`: write A; Commit. `Mid2`: write E; Commit; `Inner2()`. `Top2`:
/// write D; `Mid2()`. `Mid2`'s Commit runs before its call to `Inner2`, so
/// the span ending at `Inner2`'s Commit stops at `Mid2`: `Top2` and its write
/// are not in it, and neither is `Mid2`'s write E.
#[test]
fn a_caller_that_commits_before_its_call_closes_the_span() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Inner2()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;

    procedure Mid2()
    var
        R: Record "TO E";
    begin
        R.Modify();
        Commit();
        Inner2();
    end;

    procedure Top2()
    var
        R: Record "TO D";
    begin
        R.Modify();
        Mid2();
    end;
}
"#,
    );
    let [inner, mid, top] = ["Inner2", "Mid2", "Top2"].map(|n| id_in(&m.workspace.routines, n));
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &inner);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].routines_in_span, sorted(&[&inner, &mid]));
    assert!(!spans[0].routines_in_span.contains(&top));
    assert_eq!(table_names(&spans[0].pending_physical_tables), ["TO A"]);
}

/// A Commit inside a branch does not close the span: `Mid3`: `if B then
/// Commit;` `Inner3()`. `Top3`'s write may be pending at `Inner3`'s Commit
/// (when `B` is false), so `Top3` is in the span.
#[test]
fn a_conditional_commit_before_the_call_does_not_close_the_span() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Inner3()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;

    procedure Mid3(B: Boolean)
    begin
        if B then
            Commit();
        Inner3();
    end;

    procedure Top3(B: Boolean)
    var
        R: Record "TO D";
    begin
        R.Modify();
        Mid3(B);
    end;
}
"#,
    );
    let [inner, mid, top] = ["Inner3", "Mid3", "Top3"].map(|n| id_in(&m.workspace.routines, n));
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &inner);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].routines_in_span, sorted(&[&inner, &mid, &top]));
    assert_eq!(
        table_names(&spans[0].pending_physical_tables),
        ["TO A", "TO D"]
    );
}

/// A caller reached FIRST through a call a Commit of its own precedes, and
/// only later (deeper in the walk) through one no Commit precedes, still has
/// its callers walked. `C`: `M1()`; Commit; `Inner4()`. The direct call to
/// `Inner4` (depth 1) follows `C`'s Commit; the call to `M1` (depth 3, through
/// `M1` -> `M2` -> `Inner4`) does not. `Top4`: write D; `C()`: D is pending at
/// `Inner4`'s Commit.
#[test]
fn a_caller_opened_late_in_the_walk_still_has_its_callers_walked() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Inner4()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;

    procedure M2()
    begin
        Inner4();
    end;

    procedure M1()
    begin
        M2();
    end;

    procedure C()
    begin
        M1();
        Commit();
        Inner4();
    end;

    procedure Top4()
    var
        R: Record "TO D";
    begin
        R.Modify();
        C();
    end;
}
"#,
    );
    let [inner, m2, m1, c, top] =
        ["Inner4", "M2", "M1", "C", "Top4"].map(|n| id_in(&m.workspace.routines, n));
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &inner);
    assert_eq!(spans.len(), 1);
    assert_eq!(
        spans[0].routines_in_span,
        sorted(&[&inner, &m2, &m1, &c, &top])
    );
    assert_eq!(
        table_names(&spans[0].pending_physical_tables),
        ["TO A", "TO D"]
    );
}

// ---------------------------------------------------------------------------
// Engine limits B2 (per-arm ids): a span member declared in two `#if` arms is
// two rows of one id, each holding its own call sites. Every walk reads the
// row (the arm) that holds the site.
// ---------------------------------------------------------------------------

/// The rows of `name`: asserts they are two rows of one id, each with its
/// own first call site.
fn two_arms<'m>(m: &'m Model, name: &str) -> (String, Vec<&'m ModelRoutine>) {
    let rows: Vec<&ModelRoutine> = m
        .workspace
        .routines
        .iter()
        .filter(|r| r.name == name)
        .collect();
    assert_eq!(rows.len(), 2, "precondition: {name} is two rows");
    assert_eq!(rows[0].id, rows[1].id, "precondition: one id");
    assert_ne!(
        rows[0].call_sites[0].id, rows[1].call_sites[0].id,
        "precondition: each arm has its own call site"
    );
    (rows[0].id.clone(), rows)
}

/// `Work`'s arms each write a table, then call `DoCommit`: arm A writes
/// `TO A`, arm B `TO B`. Whichever arm a build compiles, its write is pending
/// at the Commit, so the span holds both. Break: read only the id's last row
/// (`rows_before` over `[last]`) -> arm A's call is not in it, the walk falls
/// back to arm B's whole body, and `TO A` is lost.
#[test]
fn a_two_arm_member_has_every_arms_writes_pending() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure DoCommit()
    begin
        Commit();
    end;

#if A
    procedure Work()
    var
        R: Record "TO A";
    begin
        R.Modify();
        DoCommit();
    end;
#else
    procedure Work()
    var
        R: Record "TO B";
    begin
        R.Modify();
        DoCommit();
    end;
#endif

    procedure Entry()
    begin
        Work();
    end;
}
"#,
    );
    two_arms(&m, "Work");
    let commit = id_in(&m.workspace.routines, "DoCommit");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &commit);
    assert_eq!(spans.len(), 1, "precondition: one Commit");
    assert_eq!(
        table_names(&spans[0].pending_physical_tables),
        ["TO A", "TO B"],
        "both arms' writes are pending at the Commit"
    );
}

/// `Work`'s arm B commits before its call to `DoCommit`, arm A does not. In a
/// build of arm A, `Entry`'s write is pending at `DoCommit`'s Commit, so
/// `Entry` is in the span and `TO C` pending. Break: `closes_span` reads the
/// id's last row (arm B) for arm A's call -> the call is not in it, the order
/// is unknown, and the span closes at `Work`.
#[test]
fn a_two_arm_caller_closes_the_span_only_in_the_arm_that_commits() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure DoCommit()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;

#if A
    procedure Work()
    begin
        DoCommit();
    end;
#else
    procedure Work()
    begin
        Commit();
        DoCommit();
    end;
#endif

    procedure Entry()
    var
        R: Record "TO C";
    begin
        R.Modify();
        Work();
    end;
}
"#,
    );
    let (work, _) = two_arms(&m, "Work");
    let [commit, entry] = ["DoCommit", "Entry"].map(|n| id_in(&m.workspace.routines, n));
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &commit);
    assert_eq!(spans.len(), 1, "precondition: one Commit in DoCommit");
    assert_eq!(
        spans[0].routines_in_span,
        sorted(&[&commit, &entry, &work]),
        "arm A keeps the transaction open up to Entry"
    );
    assert_eq!(
        table_names(&spans[0].pending_physical_tables),
        ["TO A", "TO C"]
    );
}

/// d9 places a span at the row (the arm) that holds its Commit: `Work`'s
/// Commit is in arm A, so the finding's location is arm A's declaration, not
/// arm B's (the id's last row). Break: d9 reads `routine_by_id` -> arm B's
/// line.
#[test]
fn d9_locates_a_two_arm_commit_in_its_own_arm() {
    let src = r#"codeunit 50101 "TO Work"
{
    local procedure Touch()
    begin
    end;

#if A
    procedure Work()
    var
        R: Record "TO A";
        S: Record "TO B";
    begin
        R.Modify();
        S.Modify();
        Touch();
        Commit();
    end;
#else
    procedure Work()
    var
        R: Record "TO A";
    begin
        Touch();
        R.Modify();
    end;
#endif

    procedure Entry()
    begin
        Work();
    end;
}
"#;
    let m = build(src);
    let (work, rows) = two_arms(&m, "Work");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let d9 = detect_d9(&m, &ctx).expect("d9 runs");
    let mine: Vec<u32> = d9
        .findings
        .iter()
        .filter(|f| f.evidence_path[0].routine_id == work)
        .map(|f| f.primary_location.start_line)
        .collect();
    assert_eq!(
        mine,
        vec![rows[0].source_anchor.start_line],
        "the finding sits at arm A's declaration (arm B: line {})",
        rows[1].source_anchor.start_line
    );
}

/// `Work`'s arms each reach the committing `OnRun` only through a CHECKED
/// `Codeunit.Run` (its own transaction), so `Work` is not in that span. The
/// backward walk reads each call in the arm that holds it. Break: it looks
/// the call up in the id's last row -> arm A's call is not found, is not
/// seen as a checked run, and `Work` joins the span.
#[test]
fn a_two_arm_checked_run_is_read_in_its_own_arm() {
    let m = build(
        r#"codeunit 50102 "TO Runner"
{
    trigger OnRun()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;
}

codeunit 50101 "TO Work"
{
    local procedure Touch()
    begin
    end;

#if A
    procedure Work()
    begin
        if Codeunit.Run(Codeunit::"TO Runner") then;
    end;
#else
    procedure Work()
    begin
        Touch();
        if Codeunit.Run(Codeunit::"TO Runner") then;
    end;
#endif
}
"#,
    );
    let (work, _) = two_arms(&m, "Work");
    let run = id_in(&m.workspace.routines, "OnRun");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &run);
    assert_eq!(spans.len(), 1, "precondition: one Commit in OnRun");
    assert!(
        !spans[0].routines_in_span.contains(&work),
        "a checked run is its own transaction: {:?}",
        spans[0].routines_in_span
    );
}

/// ENG-830: `Mid`: `Root()` (writes A, commits); write C. Read up to its call, `Mid` leaves
/// nothing pending: its write runs after the Commit. That reading rests on the assumption "an
/// entry point runs once per transaction", and it holds only for an entry point: with no
/// caller, `Mid` is the span's root and C is not pending. Once workspace code reaches `Mid` a
/// second time (`Entry` calls it twice), `Mid` is no root but a member called at two sites: its
/// C, written after the first Commit, is pending at the second.
///
/// Discrimination (2026-12-21): skipping the `member-multi-site` clause in
/// `transaction_spans_once::template` fails it (the second variant's pending tables are
/// `["TO A"]`); restored, it passes.
#[test]
fn a_root_reached_again_through_workspace_code_is_not_trusted_to_run_once() {
    let fixture = |entry: &str| {
        format!(
            r#"codeunit 50101 "TO Work"
{{
    procedure Root()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;

    procedure Mid()
    var
        R: Record "TO C";
    begin
        Root();
        R.Modify();
    end;
{entry}}}
"#
        )
    };
    let pending = |entry: &str| {
        let m = build(&fixture(entry));
        let [root, mid] = ["Root", "Mid"].map(|n| id_in(&m.workspace.routines, n));
        let owned = build_detector_context(&m, substrate::ALL);
        let ctx = owned.ctx();
        let spans = spans_of(&ctx.transaction_spans, &m, &root);
        assert_eq!(spans.len(), 1, "precondition: one Commit in Root");
        assert!(spans[0].routines_in_span.contains(&mid), "precondition");
        // d8 reads each member's own pending count (review r1, sol P1).
        let mid_count = spans[0]
            .pending_physical_by_routine
            .get(&mid)
            .copied()
            .unwrap_or(0);
        (
            spans[0].span_roots.contains(&mid),
            table_names(&spans[0].pending_physical_tables),
            mid_count,
        )
    };
    assert_eq!(pending(""), (true, vec!["TO A".to_string()], 0));
    let twice = "
    procedure Entry()
    begin
        Mid();
        Mid();
    end;
";
    assert_eq!(
        pending(twice),
        (false, vec!["TO A".to_string(), "TO C".to_string()], 1)
    );
}

/// ENG-830 review r2 (sol P1-4, Opus P1-2): a target record operation that fires again leaves
/// its own first write pending at the second firing, and so does every other callee of its
/// dispatch. `Entry` runs `Mid`'s `F.Modify(true)` twice; `F`'s `OnModify` calls `Root` (writes
/// A, commits). The first run's write to F, and its `OnAfterModifyEvent` subscriber's write to D
/// (after the trigger), are pending at `Root`'s second Commit.
///
/// Discrimination (2026-12-21, break set 5): an empty `written` in `wide_others` fails it (no
/// F); `every_phase` false there fails it too (no D); each restored, it passes.
#[test]
fn a_wide_read_keeps_what_the_target_did() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Root()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;

    procedure Mid()
    var
        F: Record "TO F";
    begin
        F.Modify(true);
    end;

    procedure Entry()
    begin
        Mid();
        Mid();
    end;
}

table 50105 "TO F"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
    trigger OnModify()
    var
        W: Codeunit "TO Work";
    begin
        W.Root();
    end;
}

codeunit 50191 "TO Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"TO F", 'OnAfterModifyEvent', '', false, false)]
    local procedure AfterModify(var Rec: Record "TO F")
    var
        D: Record "TO D";
    begin
        D.Modify();
    end;
}
"#,
    );
    let root = id_in(&m.workspace.routines, "Root");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &root);
    assert_eq!(spans.len(), 1, "precondition: one Commit in Root");
    assert_eq!(
        table_names(&spans[0].pending_physical_tables),
        ["TO A", "TO D", "TO F"]
    );
}

/// ENG-830 review r1 (sol P1, Opus P1): a report dataitem's `OnAfterGetRecord` runs once per
/// row. It calls `Root` (write A, Commit) and then writes C, so C written for row 1 is pending at
/// row 2's Commit. Run from the UI it is a root (no edge into it), and the entry-point trust does
/// not cover it; run through a report variable (`Rep.Run()`) the edge into it is not a run edge
/// by kind, and still per row. A codeunit procedure in the same place leaves C after the Commit.
///
/// Discrimination (2026-12-21): `per_row_trigger` returning `false` fails both report cases;
/// restored, it passes.
#[test]
fn a_trigger_that_runs_once_per_row_is_not_trusted_to_fire_once() {
    let report = r#"
report 50193 "TO Rep"
{
    dataset
    {
        dataitem(A; "TO A")
        {
            trigger OnAfterGetRecord()
            var
                W: Codeunit "TO Work";
                C: Record "TO C";
            begin
                W.Root();
                C.Modify();
            end;
        }
    }
}
"#;
    let pending = |extra: &str| {
        let m = build(&format!(
            r#"codeunit 50101 "TO Work"
{{
    procedure Root()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;
}}
{extra}"#
        ));
        let root = id_in(&m.workspace.routines, "Root");
        let owned = build_detector_context(&m, substrate::ALL);
        let ctx = owned.ctx();
        let spans = spans_of(&ctx.transaction_spans, &m, &root);
        assert_eq!(spans.len(), 1, "precondition: one Commit in Root");
        table_names(&spans[0].pending_physical_tables)
    };
    let a_c = vec!["TO A".to_string(), "TO C".to_string()];
    assert_eq!(pending(report), a_c, "the dataitem trigger is a root");
    let run = r#"
codeunit 50194 "TO Runner"
{
    procedure Go()
    var
        Rep: Report "TO Rep";
    begin
        Rep.Run();
    end;
}
"#;
    assert_eq!(
        pending(&format!("{report}{run}")),
        a_c,
        "the trigger runs through a report variable"
    );
    let procedure = r#"
codeunit 50195 "TO Proc"
{
    procedure Each()
    var
        W: Codeunit "TO Work";
        C: Record "TO C";
    begin
        W.Root();
        C.Modify();
    end;
}
"#;
    assert_eq!(
        pending(procedure),
        vec!["TO A".to_string()],
        "precondition: an entry-point procedure runs once"
    );
}

/// A page whose field calls code (ENG-312: running it is a coverage gap on the run's site, and
/// not code nobody read: the run has a target), and the codeunit it calls.
const GAP_PAGE: &str = r#"
codeunit 50190 "TO Help"
{
    procedure Name(): Text
    begin
        exit('x');
    end;
}

page 50190 "TO Card"
{
    SourceTable = "TO A";
    layout { area(Content) { field(Shown; Help.Name()) { } } }
    var Help: Codeunit "TO Help";
}
"#;

/// The statement that runs [`GAP_PAGE`]: a gap on its own site.
const GAP: &str = "Page.RunModal(Page::\"TO Card\");";

/// The coverage of `Root`'s span, `Root` being `write A; Commit; {root_tail}`, `Entry` being
/// `{caller}`, and `Mid` calling `Root`; `{GAP}` in either stands for [`GAP`].
fn root_span_coverage(root_tail: &str, caller: &str, extra: &str) -> bool {
    let fill = |s: &str| s.replace("{GAP}", GAP);
    let m = build(&format!(
        r#"{GAP_PAGE}
codeunit 50101 "TO Work"
{{
    procedure Root()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
        {}
    end;

    procedure Entry()
    var
        F: Record "TO F";
    begin
        {}
    end;

    procedure Mid()
    begin
        Root();
    end;
}}
{extra}"#,
        fill(root_tail),
        fill(caller),
    ));
    let root = id_in(&m.workspace.routines, "Root");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &root);
    assert_eq!(spans.len(), 1, "{root_tail} / {caller}");
    spans[0].coverage_complete
}

/// The table `Entry`'s `F` names (row 3 adds its trigger and a subscriber).
const TABLE_F: &str = r#"
table 50105 "TO F"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
"#;

/// ENG-830 with ENG-827: in a span proven to fire each target once, a member's OWN gap on a
/// site that provably runs after its call toward the Commit is not the span's; whenever a
/// target may fire again (two calls, a loop, recursion), the gap counts. The precondition, a
/// gap of the page run's own: the caller running it before its call is incomplete.
///
/// Discrimination (2026-12-21): `own_part_complete` returning `false` at its `own_after` check
/// fails the two `true` cases with a gap; `Judged::once` always true fails "two calls", "a
/// continue arm in a loop", "recursion" and "mutual recursion" ("in a loop" stays green: a
/// `repeat` body is no `block`, so `sites_after_all` also refuses the gap; two guards); restored,
/// it passes.
#[test]
fn a_members_own_gap_after_its_target_counts_only_when_the_target_may_fire_again() {
    let cases: &[(&str, &str, bool, &str)] = &[
        ("", "Root();", true, "no gap"),
        (
            "",
            "{GAP} Root();",
            false,
            "the caller's gap before its call",
        ),
        ("", "Root(); {GAP}", true, "the caller's gap after its call"),
        ("{GAP}", "Root();", true, "the seed's gap after its Commit"),
        ("{GAP}", "Root(); Root();", false, "two calls"),
        (
            "",
            "repeat Root(); {GAP} until F.IsEmpty();",
            false,
            "in a loop",
        ),
        (
            "",
            "while F.IsEmpty() do begin if F.IsEmpty() then begin Root(); {GAP} if F.IsEmpty() then continue; Error(''); end; end;",
            false,
            "a continue arm in a loop",
        ),
        ("{GAP} Root();", "Root();", false, "recursion"),
        ("{GAP} Mid();", "Mid();", false, "mutual recursion"),
        (
            "",
            "if F.IsEmpty() then Root() else {GAP}",
            false,
            "the other arm of the call's statement",
        ),
        (
            "",
            "if F.IsEmpty() then begin Root(); {GAP} end else Mid();",
            false,
            "after one target only",
        ),
    ];
    let wrong: Vec<&str> = cases
        .iter()
        .filter(|(tail, caller, want, _)| root_span_coverage(tail, caller, TABLE_F) != *want)
        .map(|c| c.3)
        .collect();
    assert!(wrong.is_empty(), "wrong: {wrong:?}");
}

/// Card row 3: ONE `Modify(true)` that runs both the table's `OnModify` and an
/// `OnAfterModifyEvent` subscriber, each calling `Root`: one operation, two runs of `Root`, so
/// `Entry`'s gap after it falls before the second Commit. With the trigger alone the gap is
/// after the only run.
///
/// Discrimination (2026-12-21): skipping the `site-multi-edge` clause in
/// `transaction_spans_once::template` fails it (both variants complete); restored, it passes.
#[test]
fn one_operation_that_runs_the_target_twice_is_not_trusted_to_fire_once() {
    let table = |subscriber: &str| {
        format!(
            r#"
table 50105 "TO F"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ Clustered = true; }} }}
    trigger OnModify()
    var
        W: Codeunit "TO Work";
    begin
        W.Root();
    end;
}}
{subscriber}"#
        )
    };
    let subscriber = r#"
codeunit 50191 "TO Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"TO F", 'OnAfterModifyEvent', '', false, false)]
    local procedure AfterModify(var Rec: Record "TO F")
    var
        W: Codeunit "TO Work";
    begin
        W.Root();
    end;
}
"#;
    let caller = "F.Modify(true); {GAP}";
    assert!(
        root_span_coverage("", caller, &table("")),
        "the trigger alone runs Root once: the gap after it is not the span's"
    );
    assert!(
        !root_span_coverage("", caller, &table(subscriber)),
        "the trigger and the subscriber each run Root: the gap may fall before a Commit"
    );
}

/// ENG-1074: a subscriber that may exit at its own guard runs the target once or not at all, so
/// the span is read as narrowly as without the guard; one that may be bound manually may run it
/// once per instance.
#[test]
fn only_a_manual_binding_makes_a_subscriber_fire_more_than_once() {
    let subscriber = |instance: &str| {
        format!(
            r#"{TABLE_F}
codeunit 50191 "TO Sub"
{{
    {instance}
    [EventSubscriber(ObjectType::Table, Database::"TO F", 'OnAfterModifyEvent', '', false, false)]
    local procedure AfterModify(var Rec: Record "TO F"; RunTrigger: Boolean)
    var
        W: Codeunit "TO Work";
    begin
        if not RunTrigger then
            exit;
        W.Root();
    end;
}}
"#
        )
    };
    let (automatic, manual) = (
        subscriber(""),
        subscriber("EventSubscriberInstance = Manual;"),
    );
    // Whether RunTrigger is true is not known at the raise.
    let caller = "F.Modify(F.IsEmpty()); {GAP}";
    assert!(root_span_coverage("", caller, &automatic), "a guard");
    assert!(!root_span_coverage("", caller, &manual), "a binding");
    let in_loop = "repeat F.Modify(F.IsEmpty()); {GAP} until F.IsEmpty();";
    assert!(!root_span_coverage("", in_loop, &automatic), "a loop");
}

/// ENG-1074: an XmlPort import inserts one record per row, so its table's subscriber runs the
/// target once per row; one written-out `Insert` runs it once.
#[test]
fn an_import_makes_a_subscriber_fire_once_per_row() {
    let extra = format!(
        r#"{TABLE_F}
codeunit 50191 "TO Sub"
{{
    [EventSubscriber(ObjectType::Table, Database::"TO F", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsert(var Rec: Record "TO F")
    var
        W: Codeunit "TO Work";
    begin
        W.Root();
    end;
}}
xmlport 50190 "TO Imp"
{{
    Direction = Import;
    schema {{ textelement(Root) {{ tableelement(FEl; "TO F") {{ fieldelement(No; FEl."No.") {{ }} }} }} }}
}}
"#
    );
    assert!(root_span_coverage("", "F.Insert(); {GAP}", &extra), "once");
    let import = "Xmlport.Import(Xmlport::\"TO Imp\", InS); {GAP}";
    assert!(!root_span_coverage("", import, &extra), "once per row");
}

/// Card row 5: a reverse walk cut at `MAX_DEPTH` may have missed a caller that runs the
/// target again, so a span whose walk was cut is not trusted to fire once.
///
/// Discrimination (2026-12-21): dropping `scratch.truncated = true` in `backward_cone` fails
/// it (the deep chain is complete); restored, it passes.
#[test]
fn a_walk_cut_at_the_depth_cap_is_not_trusted_to_fire_once() {
    let chain = |n: usize| {
        let mut s = String::from("codeunit 50192 \"TO Chain\"\n{\n");
        s.push_str(&format!(
            "    procedure C1()\n    var\n        W: Codeunit \"TO Work\";\n    begin\n        W.Root();\n        {GAP}\n    end;\n"
        ));
        for i in 2..=n {
            s.push_str(&format!(
                "    procedure C{i}()\n    begin\n        C{}();\n    end;\n",
                i - 1
            ));
        }
        s.push_str("}\n");
        format!("{TABLE_F}{s}")
    };
    assert!(
        root_span_coverage("", "Root();", &chain(3)),
        "precondition: a short chain fires Root once, C1's gap after it is not the span's"
    );
    assert!(
        !root_span_coverage("", "Root();", &chain(super::MAX_DEPTH + 5)),
        "the walk is cut short: C1's gap counts"
    );
}

/// ENG-762 with ENG-830: a wide read counts a member's arm-only tables, as the narrow read does.
/// The member is the catalogued dispatcher (`Workflow Response Handling::ExecuteResponse`, in an
/// app with the Base Application's id). Before its target (`Root`) it writes B by code and C in
/// the target's own arm (so C is certain where the target runs: no arm-only table); after it, D
/// in that arm, which the wide read keeps as arm-only. `Entry` calls it twice, so the target may
/// fire again and the span reads wide: the member's own count is B, C and D, 3, which d8's rule
/// (>= 3 physical tables) needs.
///
/// Discrimination (2026-12-21): the wide count back to `tables.len()` in `wide_others` fails it
/// (the member's count is 2); restored, it passes.
#[test]
fn a_wide_read_counts_a_members_arm_only_tables() {
    let src = format!(
        r#"{COMMON}
table 52902 "Workflow Step Instance"
{{
    fields {{ field(1; ID; Guid) {{ }} field(2; "Function Name"; Code[128]) {{ }} }}
}}
table 52903 "Workflow Response"
{{
    fields {{ field(1; "Function Name"; Code[128]) {{ }} }}
}}
codeunit 50101 "TO Work"
{{
    procedure Root()
    var
        R: Record "TO A";
    begin
        R.Modify();
        Commit();
    end;

    procedure Entry()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
        Handling.ExecuteResponse(V, StepInstance, V);
    end;
}}
codeunit 52904 "Workflow Response Handling"
{{
    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
        B: Record "TO B";
        C: Record "TO C";
        D: Record "TO D";
        W: Codeunit "TO Work";
    begin
        B.Modify();
        case WorkflowResponse."Function Name" of
            PostCode():
                begin
                    C.Modify();
                    W.Root();
                    D.Modify();
                end;
        end;
    end;

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;
}}
"#
    );
    let m = assemble_and_resolve_inline_program_default(
        &[("src/TO.al".to_string(), src)],
        "437dbf0e-84ff-417a-965d-ed2bb9650972",
    );
    let [root, member] = ["Root", "ExecuteResponse"].map(|n| id_in(&m.workspace.routines, n));
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &root);
    assert_eq!(spans.len(), 1, "precondition: one Commit in Root");
    let s = spans[0];
    assert!(s.routines_in_span.contains(&member), "precondition: {s:#?}");
    assert!(
        table_names(&s.pending_arm_tables) == ["TO D"],
        "precondition: only D is arm-only: {s:#?}"
    );
    assert_eq!(
        s.pending_physical_by_routine.get(&member).copied(),
        Some(3),
        "{:?}",
        s.pending_physical_by_routine
    );
    let d8 = crate::engine::l5::detectors::d8::detect_d8(&m, &ctx)
        .expect("d8 runs")
        .findings
        .len();
    assert_eq!(d8, 1, "d8 reads the member's count of 3");
}

/// ENG-852: a target may fire again, but when a `Commit()` surely runs between any earlier write
/// and each firing, nothing of it is pending there. `Fin` commits and then writes E; `Root`'s body
/// (and the `Other` routine) decide what is pending at `Fin`'s Commit.
#[test]
fn a_commit_before_every_firing_ends_what_an_earlier_pass_wrote() {
    let pending = |root: &str, other: &str| {
        let m = build(&format!(
            r#"codeunit 50101 "TO Work"
{{
    procedure Root(N: Integer)
    var
        A: Record "TO A";
        I: Integer;
    begin
{root}
    end;

{other}

    local procedure Fin()
    var
        E: Record "TO E";
    begin
        Commit();
        E.Modify();
    end;
}}
"#
        ));
        let fin = id_in(&m.workspace.routines, "Fin");
        let owned = build_detector_context(&m, substrate::ALL);
        let ctx = owned.ctx();
        let spans = spans_of(&ctx.transaction_spans, &m, &fin);
        assert_eq!(spans.len(), 1, "precondition: one Commit in Fin");
        table_names(&spans[0].pending_physical_tables)
    };
    let nothing: Vec<String> = Vec::new();
    let in_loop = "for I := 1 to N do begin A.Modify(); Commit(); Fin(); end;";
    assert_eq!(pending(in_loop, ""), nothing, "each pass commits");
    let two_calls = "A.Modify(); Commit(); Fin(); A.Modify(); Commit(); Fin();";
    assert_eq!(pending(two_calls, ""), nothing, "each call");

    let both = vec!["TO A".to_string(), "TO E".to_string()];
    let dirty = "for I := 1 to N do begin A.Modify(); Fin(); end;";
    assert_eq!(pending(dirty, ""), both, "no Commit");
    let maybe = "for I := 1 to N do begin A.Modify(); if N > 3 then Commit(); Fin(); end;";
    assert_eq!(pending(maybe, ""), both, "a Commit in a branch");
    let one_of_two = "A.Modify(); Commit(); Fin(); A.Modify(); Fin();";
    assert_eq!(pending(one_of_two, ""), both, "one call without");
    // Code nobody read may run `Fin` itself, whatever is committed on the way here.
    let unread = "for I := 1 to N do begin Codeunit.Run(N); Commit(); Fin(); end;";
    assert!(
        pending(unread, "").contains(&"TO E".to_string()),
        "unread code in the loop"
    );
    // `Fin`'s own write after its Commit is pending at the next pass.
    let before_loop = "A.Modify(); Commit(); for I := 1 to N do Fin();";
    assert!(
        pending(before_loop, "").contains(&"TO E".to_string()),
        "a Commit before the loop only"
    );
    // `Other` commits before its own call, but writes after it, and `Root` then calls `Fin`
    // without a Commit.
    let other = r#"    local procedure Other()
    var
        B: Record "TO B";
    begin
        Commit();
        Fin();
        B.Modify();
    end;"#;
    assert!(
        pending("Other(); Fin();", other).contains(&"TO B".to_string()),
        "a second way in without a Commit"
    );
}

/// ENG-852 in one routine: the second Commit of a loop's pass has only what was written since the
/// first one pending.
#[test]
fn a_commit_before_the_seeds_own_ends_the_pass_before() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Root(N: Integer)
    var
        A: Record "TO A";
        B: Record "TO B";
        C: Record "TO C";
        I: Integer;
    begin
        for I := 1 to N do begin
            A.Modify();
            Commit();
            B.Modify();
            Commit();
            C.Modify();
        end;
    end;
}
"#,
    );
    let root = id_in(&m.workspace.routines, "Root");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &root);
    let got: Vec<Vec<String>> = spans
        .iter()
        .map(|s| table_names(&s.pending_physical_tables))
        .collect();
    // The first Commit is reached with C from the pass before and no Commit on the way from the
    // routine's start, so it stays wide (and lists B too, which the second Commit ended).
    assert!(got[0].contains(&"TO A".to_string()) && got[0].contains(&"TO C".to_string()));
    assert_eq!(got[1], ["TO B".to_string()]);
}

/// ENG-852 at a checked run (d50's seed): the recommended "write, Commit, checked run" has nothing
/// pending in a loop either, in one routine or through a helper. Under an Ignore the Commit does
/// nothing, so the write is still open.
#[test]
fn a_commit_before_a_checked_run_in_a_loop_ends_the_write() {
    let pending = |attribute: &str, run: &str| {
        let m = build(&format!(
            r#"codeunit 50102 "TO Nothing"
{{
    trigger OnRun()
    begin
    end;
}}
codeunit 50101 "TO Work"
{{
    {attribute}
    procedure Root(N: Integer)
    var
        A: Record "TO A";
        I: Integer;
    begin
        for I := 1 to N do begin
            A.Modify();
            Commit();
            {run}
        end;
    end;

    local procedure Checked()
    begin
        if Codeunit.Run(Codeunit::"TO Nothing") then;
    end;
}}
"#
        ));
        let seed = id_in(
            &m.workspace.routines,
            if run == "Checked();" {
                "Checked"
            } else {
                "Root"
            },
        );
        let owned = build_detector_context(&m, substrate::ALL);
        let ctx = owned.ctx();
        let spans: Vec<_> = ctx
            .transaction_spans
            .iter()
            .filter(|s| s.seed_kind == SeedKind::CheckedRunImplicit && s.commit_routine_id == seed)
            .collect();
        assert_eq!(spans.len(), 1, "precondition: one checked run in {run}");
        table_names(&spans[0].pending_physical_tables)
    };
    let direct = r#"if Codeunit.Run(Codeunit::"TO Nothing") then;"#;
    for run in [direct, "Checked();"] {
        assert_eq!(pending("", run), Vec::<String>::new(), "{run}");
        assert_eq!(
            pending("[CommitBehavior(CommitBehavior::Ignore)]", run),
            ["TO A"],
            "{run}, the Commit ignored"
        );
    }
}

/// ENG-852: an ignored `Commit()` ends nothing, but a codeunit run after it commits for real, with
/// everything the loop wrote.
#[test]
fn an_ignored_commit_before_a_run_that_commits_keeps_the_write_open() {
    let pending = |attribute: &str| {
        let m = build(&format!(
            r#"codeunit 50102 "TO Commits"
{{
    trigger OnRun()
    begin
        Commit();
    end;
}}
codeunit 50101 "TO Work"
{{
    {attribute}
    procedure Root(N: Integer)
    var
        A: Record "TO A";
        I: Integer;
    begin
        for I := 1 to N do begin
            A.Modify();
            Commit();
            Codeunit.Run(Codeunit::"TO Commits");
        end;
    end;
}}
"#
        ));
        let run = id_in(&m.workspace.routines, "OnRun");
        let owned = build_detector_context(&m, substrate::ALL);
        let ctx = owned.ctx();
        let spans = spans_of(&ctx.transaction_spans, &m, &run);
        assert_eq!(spans.len(), 1, "precondition: one Commit in OnRun");
        table_names(&spans[0].pending_physical_tables)
    };
    assert_eq!(pending(""), Vec::<String>::new());
    assert_eq!(
        pending("[CommitBehavior(CommitBehavior::Ignore)]"),
        ["TO A"]
    );
}

/// ENG-852: a caller's `Commit()` before the call ends nothing that the target's own loop writes:
/// the second pass of `Fin` finds its first pass's E open.
#[test]
fn a_callers_commit_does_not_end_the_targets_own_loop() {
    let m = build(
        r#"codeunit 50101 "TO Work"
{
    procedure Root()
    var
        A: Record "TO A";
    begin
        A.Modify();
        Commit();
        Fin(3);
    end;

    local procedure Fin(N: Integer)
    var
        E: Record "TO E";
        I: Integer;
    begin
        for I := 1 to N do begin
            Commit();
            E.Modify();
        end;
    end;
}
"#,
    );
    let fin = id_in(&m.workspace.routines, "Fin");
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans = spans_of(&ctx.transaction_spans, &m, &fin);
    assert_eq!(spans.len(), 1, "precondition: one Commit in Fin");
    let got = table_names(&spans[0].pending_physical_tables);
    assert!(got.contains(&"TO E".to_string()), "{got:?}");
}

/// The pending effects of the only checked run of the routine `seed`.
fn pending_at_checked_run(source: &str, seed: &str) -> (Vec<String>, Vec<String>) {
    let m = build(source);
    let seed = id_in(&m.workspace.routines, seed);
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let spans: Vec<_> = ctx
        .transaction_spans
        .iter()
        .filter(|s| s.seed_kind == SeedKind::CheckedRunImplicit && s.commit_routine_id == seed)
        .collect();
    assert_eq!(spans.len(), 1, "precondition: one checked run in {seed}");
    (
        table_names(&spans[0].pending_physical_tables),
        spans[0].pending_other.clone(),
    )
}

/// ENG-852: a routine that a CHECKED run under an Ignore starts may have its commits ignored too,
/// so its own `Commit()` surely ends nothing.
#[test]
fn a_commit_that_a_callers_ignore_may_reach_ends_no_earlier_pass() {
    let source = |attribute: &str| {
        format!(
            r#"codeunit 50102 "TO Nothing"
{{
    trigger OnRun()
    begin
    end;
}}
codeunit 50103 "TO Worker"
{{
    trigger OnRun()
    begin
        Pass();
    end;

    local procedure Pass()
    var
        A: Record "TO A";
        I: Integer;
    begin
        for I := 1 to 3 do begin
            A.Modify();
            Commit();
            if Codeunit.Run(Codeunit::"TO Nothing") then;
        end;
    end;
}}
codeunit 50101 "TO Work"
{{
    {attribute}
    procedure Root()
    begin
        if Codeunit.Run(Codeunit::"TO Worker") then;
    end;
}}
"#
        )
    };
    assert_eq!(
        pending_at_checked_run(&source(""), "Pass").0,
        Vec::<String>::new()
    );
    assert_eq!(
        pending_at_checked_run(&source("[CommitBehavior(CommitBehavior::Ignore)]"), "Pass").0,
        ["TO A"]
    );
}

/// ENG-852, ENG-480: `if IsInWriteTransaction() then Commit()` does not run with only a mark set, so
/// the mark of one pass is still there in the next one.
#[test]
fn a_guarded_commit_does_not_end_the_mark_of_an_earlier_pass() {
    let source = |commit: &str| {
        format!(
            r#"codeunit 50102 "TO Nothing"
{{
    trigger OnRun()
    begin
    end;
}}
codeunit 50101 "TO Work"
{{
    procedure Root(N: Integer)
    var
        I: Integer;
    begin
        for I := 1 to N do begin
            {commit}
            Checked();
        end;
    end;

    local procedure Checked()
    var
        A: Record "TO A";
    begin
        if Codeunit.Run(Codeunit::"TO Nothing") then;
        A.Consistent(false);
    end;
}}
"#
        )
    };
    let mark = |commit: &str| {
        !pending_at_checked_run(&source(commit), "Checked")
            .1
            .is_empty()
    };
    assert!(!mark("Commit();"));
    assert!(mark("if IsInWriteTransaction() then Commit();"));
}

/// ENG-852: `GetF().Modify(true)` is no statement under its own id, but the loop runs it again all
/// the same. `OnModify` writes E after its checked run, so from the second pass on E is open there,
/// unless each pass commits first.
#[test]
fn a_loops_operation_on_a_calls_result_comes_round_again() {
    let e_is_open = |root: &str| {
        let source = format!(
            r#"codeunit 50102 "TO Nothing"
{{
    trigger OnRun()
    begin
    end;
}}
table 50105 "TO F"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ Clustered = true; }} }}

    trigger OnModify()
    var
        E: Record "TO E";
    begin
        if Codeunit.Run(Codeunit::"TO Nothing") then;
        E.Modify();
    end;
}}
codeunit 50101 "TO Work"
{{
    procedure Root(N: Integer)
    var
        I: Integer;
    begin
        {root}
    end;

    local procedure GetF() F: Record "TO F"
    begin
        F.FindFirst();
    end;
}}
"#
        );
        pending_at_checked_run(&source, "OnModify")
            .0
            .contains(&"TO E".to_string())
    };
    let in_loop = "Commit(); for I := 1 to N do GetF().Modify(true);";
    assert!(e_is_open(in_loop), "a Commit before the loop only");
    let two_calls = "Commit(); GetF().Modify(true); GetF().Modify(true);";
    assert!(e_is_open(two_calls), "a Commit before the first only");
    let each_pass = "for I := 1 to N do begin Commit(); GetF().Modify(true); end;";
    assert!(!e_is_open(each_pass), "each pass commits");
}
