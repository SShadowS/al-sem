//! ENG-850: a checked `Codeunit.Run`'s span (d50's seed) under `[CommitBehavior]`.
//!
//! Probed on the BC 28.4 Linux sidecar (2026-12-21, not yet on a Windows Cronus; notes
//! `/work/.al-sem/engine-notes/eng850/probe/RESULTS.md`): under `Ignore`, on the routine or on a
//! caller, `Insert; Commit()` leaves the write open and a later checked run raises; under `Error`
//! the Commit itself raises; the Ignore reaches a Commit inside an unchecked run started under
//! it. So in a checked run's span a Commit an Ignore may suppress clears nothing, but only on
//! the routes the Ignore covers: a caller no Ignore declarer reaches is not in the span past a
//! Commit below it. An explicit Commit's span is unchanged: when that Commit commits, every
//! Commit on its stack does too.
//!
//! Each test builds an inline AL fixture through the real pipeline (parse, resolve, detector
//! context). Discrimination (2026-12-21) is recorded on each test.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::engine::l5::detector_context::build_detector_context;
use crate::engine::l5::pending_writes::PENDING_INCONSISTENT;
use crate::engine::l5::registry::substrate;
use crate::engine::l5::transaction_spans::{SeedKind, TransactionSpan};
use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;
use crate::program::model::workspace::Model;

const APP: &str = "55555555-0000-0000-0000-0000000e8501";

/// Four physical tables `CB A` .. `CB D` (50850 .. 50853) and an empty codeunit to run.
const COMMON: &str = r#"table 50850 "CB A"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
table 50851 "CB B"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
table 50852 "CB C"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
table 50853 "CB D"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
codeunit 50859 "CB Runner"
{
    trigger OnRun()
    begin
    end;
}
"#;

/// `M`: write A; Commit; `if Codeunit.Run(..)`, the seed of most rows. `attr` goes above it.
fn seed_m(attr: &str) -> String {
    format!(
        r#"    {attr}
    procedure M()
    var
        A: Record "CB A";
    begin
        A.Insert();
        Commit();
        if Codeunit.Run(Codeunit::"CB Runner") then;
    end;
"#
    )
}

/// One caller procedure: `attr`, write `table` (a letter), then call `callee`.
fn caller(name: &str, attr: &str, table: char, callee: &str) -> String {
    format!(
        r#"    {attr}
    procedure {name}()
    var
        R: Record "CB {table}";
    begin
        R.Insert();
        {callee}();
    end;
"#
    )
}

fn build(work: &str) -> Model {
    let src = format!("{COMMON}\n{work}");
    assemble_and_resolve_inline_program_default(&[("src/CB.al".to_string(), src)], APP)
}

/// What the checked run in routine `name` has pending: its tables (`CB A` ..), the names of
/// the routines in its span, and its other pending items.
struct Read {
    tables: Vec<String>,
    members: Vec<String>,
    roots: Vec<String>,
    other: Vec<String>,
}

fn run_span(m: &Model, name: &str) -> Read {
    spans_of(m, name, SeedKind::CheckedRunImplicit)
}

fn spans_of(m: &Model, name: &str, kind: SeedKind) -> Read {
    let owned = build_detector_context(m, substrate::ALL);
    read_in(m, &owned.ctx().transaction_spans, name, kind)
}

/// Routine `name`'s id in `m` (exactly one).
fn id_of(m: &Model, name: &str) -> String {
    let ids: BTreeSet<&str> = m
        .workspace
        .routines
        .iter()
        .filter(|r| r.name == name)
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(ids.len(), 1, "precondition: one routine {name}");
    ids.into_iter().next().unwrap().to_string()
}

fn read_in(m: &Model, all: &[TransactionSpan], name: &str, kind: SeedKind) -> Read {
    let rid = id_of(m, name);
    let mut spans: Vec<&TransactionSpan> = all
        .iter()
        .filter(|s| s.seed_kind == kind && s.commit_routine_id == rid)
        .collect();
    // The last one in source order (an explicit routine's second Commit).
    spans.sort_by_key(|s| s.commit_operation_id.clone());
    let s = *spans
        .last()
        .unwrap_or_else(|| panic!("precondition: a span of {name}"));
    let name_of = |id: &str| {
        m.workspace
            .routines
            .iter()
            .find(|r| r.id == id)
            .map_or(id.to_string(), |r| r.name.clone())
    };
    let mut members: Vec<String> = s.routines_in_span.iter().map(|id| name_of(id)).collect();
    members.sort();
    let table_name = |id: &String| {
        let n: u32 = id
            .rsplit(|c: char| !c.is_ascii_digit())
            .find(|s| !s.is_empty())
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("a table number in {id}"));
        assert!((50850..=50853).contains(&n), "a fixture table: {id}");
        format!("CB {}", (b'A' + (n - 50850) as u8) as char)
    };
    let mut tables: Vec<String> = s
        .pending_physical_tables
        .iter()
        .chain(&s.pending_order_unknown_tables)
        .map(table_name)
        .collect();
    tables.sort();
    tables.dedup();
    let mut roots: Vec<String> = s.span_roots.iter().map(|id| name_of(id)).collect();
    roots.sort();
    Read {
        tables,
        members,
        roots,
        other: s.pending_other.clone(),
    }
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Today's rule, pinned: with no `[CommitBehavior]`, `M`'s Commit ends A's transaction and its
/// caller's (`Entry` writes B first): nothing is pending at the run, and the span is `M` alone.
#[test]
fn a_normal_commit_before_the_run_clears_the_span() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}}}\n",
        seed_m(""),
        caller("Entry", "", 'B', "M")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.tables, Vec::<String>::new());
    assert_eq!(r.members, names(&["M"]));
}

/// `[CommitBehavior(Ignore)]` on `M`: its Commit does nothing, so A and `Entry`'s B are open at
/// the run (probe row "P1 Ignore").
///
/// Discrimination: `commit_declarers_of` returning no declarer fails it (no table pending);
/// reading the seed's own order with `commits_end` true fails it (`CB A` missing); restored,
/// it passes.
#[test]
fn an_ignore_on_the_seed_keeps_its_writes_open_at_the_run() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}}}\n",
        seed_m("[CommitBehavior(CommitBehavior::Ignore)]"),
        caller("Entry", "", 'B', "M")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.tables, names(&["CB A", "CB B"]));
    assert_eq!(r.members, names(&["Entry", "M"]));
}

/// The probe's inherited shape ("P1 Ignore above"): `Outer` declares Ignore and calls `M`, whose
/// own `Insert; Commit()` then runs under it. A and `Outer`'s D are open at the run.
///
/// Discrimination: an `IgnoreZone` holding only the declarers (no forward closure) fails it
/// (nothing pending: `M`'s Commit clears); restored, it passes.
#[test]
fn an_ignore_on_a_caller_keeps_the_seeds_writes_open() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}}}\n",
        seed_m(""),
        caller(
            "Outer",
            "[CommitBehavior(CommitBehavior::Ignore)]",
            'D',
            "M"
        )
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.tables, names(&["CB A", "CB D"]));
    assert_eq!(r.members, names(&["M", "Outer"]));
}

/// The shared helper: `M` is called by `Outer` (Ignore, writes D) and by `Plain` (no Ignore,
/// writes C). On `Plain`'s route `M`'s Commit commits, so C is never open at the run: only the
/// routes the Ignore covers are walked.
///
/// Discrimination: `walk_state` giving `Walk::Free` where it gives `Walk::NeedsIgnore` fails it
/// (`CB C` and `Plain` join the span); restored, it passes.
#[test]
fn a_caller_no_ignore_reaches_stays_out_past_the_commit() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}{}}}\n",
        seed_m(""),
        caller(
            "Outer",
            "[CommitBehavior(CommitBehavior::Ignore)]",
            'D',
            "M"
        ),
        caller("Plain", "", 'C', "M")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.tables, names(&["CB A", "CB D"]));
    assert_eq!(r.members, names(&["M", "Outer"]));
}

/// `[CommitBehavior(Error)]` on `M`: its Commit raises ("Commit is prohibited in the current
/// scope"), so the run is never reached with A open: today's reading.
///
/// Discrimination: `commit_declarers_of` filing `error` under `ignore` fails it (A and B
/// pending); restored, it passes.
#[test]
fn an_error_on_the_seed_ends_the_route_at_its_commit() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}}}\n",
        seed_m("[CommitBehavior(CommitBehavior::Error)]"),
        caller("Entry", "", 'B', "M")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.tables, Vec::<String>::new());
    assert_eq!(r.members, names(&["M"]));
}

/// `Outer` (Ignore) calls `Strict` (Error), which calls `M`: the strictest behavior holds, so
/// `M`'s Commit raises and nothing is open at the run.
///
/// Discrimination: `IgnoreZone::build` entering Error declarers alone passes it (2026-12-21):
/// `ignore_in_force` then still passes no Ignore through `Strict`. Removing that stop as well
/// fails it (A pending). The zone's stop alone is proved by
/// `a_dependency_route_through_an_error_puts_no_ignore_in_force`, `ignore_in_force`'s by
/// `an_ignore_passes_no_error_on_a_free_route`.
#[test]
fn an_error_below_an_ignore_keeps_the_error() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}{}}}\n",
        seed_m(""),
        caller(
            "Strict",
            "[CommitBehavior(CommitBehavior::Error)]",
            'C',
            "M"
        ),
        caller(
            "Outer",
            "[CommitBehavior(CommitBehavior::Ignore)]",
            'D',
            "Strict"
        )
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.tables, Vec::<String>::new());
    assert_eq!(r.members, names(&["M"]));
}

/// The object's `InherentCommitBehavior = Ignore` (no attribute on `M`) counts as `M`'s own.
///
/// Discrimination: `commit_declarers_of` calling `commit_scope::declared` without the declaring
/// object fails it (nothing pending); restored, it passes.
#[test]
fn an_inherent_ignore_counts_as_the_routines_own() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n    InherentCommitBehavior = Ignore;\n\n{}{}}}\n",
        seed_m(""),
        caller("Entry", "", 'B', "M")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.tables, names(&["CB A", "CB B"]));
}

/// A member's own Commit before its call toward the run: `Mid` writes B, commits, then calls
/// `Run` (the checked run, no Commit of its own). Under `Outer`'s Ignore, B and `Outer`'s D are
/// open at the run; `Plain` (no Ignore) stays out.
///
/// Discrimination: `rows_before` reading the member with `commits_end` true fails it (`CB B`
/// missing); restored, it passes.
#[test]
fn a_members_commit_under_an_ignore_keeps_its_writes_open() {
    let m = build(
        r#"codeunit 50850 "CB Work"
{
    procedure Run()
    begin
        if Codeunit.Run(Codeunit::"CB Runner") then;
    end;

    procedure Mid()
    var
        B: Record "CB B";
    begin
        B.Insert();
        Commit();
        Run();
    end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Outer()
    var
        D: Record "CB D";
    begin
        D.Insert();
        Mid();
    end;

    procedure Plain()
    var
        C: Record "CB C";
    begin
        C.Insert();
        Mid();
    end;
}
"#,
    );
    let r = run_span(&m, "Run");
    assert_eq!(r.tables, names(&["CB B", "CB D"]));
    assert_eq!(r.members, names(&["Mid", "Outer", "Run"]));
}

/// A routine reached first only on routes an Ignore must cover, then wider: `X` calls `M`
/// directly (`M`'s Commit closes unless an Ignore is above: `X` is in the zone through `Y`) and
/// through `D`, which declares Ignore. On `P -> X -> D -> M` the Ignore covers `M`, so `P`'s C
/// is open at the run.
///
/// Discrimination: dropping the upgrade to a wider state in `backward_cone` fails it (`P` and
/// `CB C` missing); restored, it passes.
#[test]
fn a_member_reached_in_a_wider_state_is_walked_again() {
    let m = build(&format!(
        r#"codeunit 50850 "CB Work"
{{
{}{}
    procedure X()
    begin
        M();
        D();
    end;
{}{}}}
"#,
        seed_m(""),
        caller("D", "[CommitBehavior(CommitBehavior::Ignore)]", 'D', "M"),
        caller("Y", "[CommitBehavior(CommitBehavior::Ignore)]", 'B', "X"),
        caller("P", "", 'C', "X")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.members, names(&["D", "M", "P", "X", "Y"]));
    assert_eq!(r.tables, names(&["CB A", "CB B", "CB C", "CB D"]));
}

/// A routine with no Commit passes the walk state up unchanged: `Outer` (Ignore) calls `K`,
/// which calls `M`; `Plain` (no Ignore) calls `K` too. `M`'s Commit closes unless an Ignore is
/// above, so `K`'s callers are walked only where an Ignore covers them: `Plain` stays out.
///
/// Discrimination: `walk_state` giving `Walk::Free` for a routine whose own Commit does not
/// precede its call fails it (`Plain` and `CB C` join); restored, it passes.
#[test]
fn a_routine_with_no_commit_passes_the_walk_state_up() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}{}{}}}\n",
        seed_m(""),
        caller("K", "", 'B', "M"),
        caller(
            "Outer",
            "[CommitBehavior(CommitBehavior::Ignore)]",
            'D',
            "K"
        ),
        caller("Plain", "", 'C', "K")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.members, names(&["K", "M", "Outer"]));
    assert_eq!(r.tables, names(&["CB A", "CB B", "CB D"]));
}

/// An Error declared above the Ignore that covers a Commit: `M` declares Ignore (its Commit is
/// ignored); `E` declares Error and calls `M`. On `E`'s route the Error holds (the strictest
/// behavior on the route), `M`'s Commit raises and the run is not reached, so `E`'s B is not
/// pending. `M`'s own A stays: `M` may be called on a route with no Error.
///
/// Discrimination: following an Error-declaring caller from `Walk::Ignored` fails it (`E` and
/// `CB B` join); restored, it passes.
#[test]
fn an_error_above_the_ignore_declarer_is_not_walked() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}}}\n",
        seed_m("[CommitBehavior(CommitBehavior::Ignore)]"),
        caller("E", "[CommitBehavior(CommitBehavior::Error)]", 'B', "M")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.members, names(&["M"]));
    assert_eq!(r.tables, names(&["CB A"]));
}

/// A declarer every route into which passes an Error (ENG-850 r2, sol): `Entry` (Error) calls
/// local `X`, which calls local `Inner` (Ignore), which calls `M`. Every route to `Inner` starts
/// under the Error, so `M`'s Commit raises, never ignored: nothing pending. The control makes
/// `Inner` public: a caller the workspace does not show may call it with no Error above, so the
/// Ignore may be in force and A is open; `X`, whose every route passes `Entry`, stays out.
///
/// Discrimination: `shadowed` answering no always fails the first half (`CB A` pending);
/// it treating a public routine as closed (no `closed` check) fails the control (nothing
/// pending); `IgnoreZone::under_error` reading direct Error declarers only fails the control
/// (`X` joins); restored, all pass.
#[test]
fn a_declarer_reached_only_under_an_error_counts_for_nothing() {
    let model = |access: &str| {
        build(&format!(
            r#"codeunit 50850 "CB Work"
{{
{}
    [CommitBehavior(CommitBehavior::Ignore)]
    {access}procedure Inner()
    begin
        M();
    end;

    local procedure X()
    begin
        Inner();
    end;

    [CommitBehavior(CommitBehavior::Error)]
    procedure Entry()
    begin
        X();
    end;
}}
"#,
            seed_m("")
        ))
    };
    let r = run_span(&model("local "), "M");
    assert_eq!(r.tables, Vec::<String>::new());
    assert_eq!(r.members, names(&["M"]));
    let r = run_span(&model(""), "M");
    assert_eq!(r.tables, names(&["CB A"]), "control");
    assert_eq!(r.members, names(&["Inner", "M"]), "control");
}

/// An Error declared in only some builds is never an Ignore: under it a Commit runs normally
/// or raises, so `M`'s Commit clears A as today.
///
/// Discrimination: filing a build-dependent Error under `ignore` (`states & (I | E) != 0`)
/// fails it (A and B pending); restored, it passes.
#[test]
fn a_build_dependent_error_is_not_an_ignore() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n#if X\n    [CommitBehavior(CommitBehavior::Error)]\n#endif\n{}{}}}\n",
        seed_m(""),
        caller("Entry", "", 'B', "M")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.tables, Vec::<String>::new());
    assert_eq!(r.members, names(&["M"]));
}

/// The only Ignore route cannot reach the run: `M(Flag)` writes A, commits, and runs only when
/// `Flag` is true; `IgnoreCaller` (Ignore) calls `M(false)`, `Plain` calls `M(true)`. On
/// `Plain`'s route `M`'s Commit commits; on `IgnoreCaller`'s the run does not happen. Nothing is
/// pending.
///
/// The seed then ends its transaction as a closed seed does: it is the span's root.
///
/// Discrimination: reading the seed's own Commit as ignored whenever the seed is in the zone
/// (not only on a route the walk took) fails it (`CB A` pending); `span_template` passing the
/// walk's start state (`seed_open`) to `span_roots_of` fails it (no root); restored, it passes.
#[test]
fn an_ignore_route_that_cannot_reach_the_run_counts_for_nothing() {
    let m = build(
        r#"codeunit 50850 "CB Work"
{
    procedure M(Flag: Boolean)
    var
        A: Record "CB A";
    begin
        A.Insert();
        Commit();
        if Flag then
            if Codeunit.Run(Codeunit::"CB Runner") then;
    end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure IgnoreCaller()
    begin
        M(false);
    end;

    procedure Plain()
    begin
        M(true);
    end;
}
"#,
    );
    let r = run_span(&m, "M");
    assert_eq!(r.tables, Vec::<String>::new());
    assert_eq!(r.members, names(&["M"]));
    assert_eq!(r.roots, names(&["M"]));
}

/// A caller taken on a route an Ignore must cover, when no Ignore turns out to be in force:
/// `Z(Flag)` writes B and calls `M` only when `Flag` is true; `Y` (Ignore) calls `Z(false)`,
/// `Plain` calls `Z(true)`. `Z` is in the zone (through `Y`), so the walk takes it, but `Y`'s
/// call cannot reach `M`: on every route to the run `M`'s Commit commits, and `Z` is not in the
/// span.
///
/// Discrimination: returning every member the walk reached (no pruning of callers no Ignore
/// covers) fails it (`Z` and `CB B` join); restored, it passes.
#[test]
fn a_caller_no_ignore_turns_out_to_cover_is_dropped() {
    let m = build(&format!(
        r#"codeunit 50850 "CB Work"
{{
{}
    procedure Z(Flag: Boolean)
    var
        B: Record "CB B";
    begin
        B.Insert();
        if Flag then
            M();
    end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Y()
    begin
        Z(false);
    end;

    procedure Plain()
    begin
        Z(true);
    end;
}}
"#,
        seed_m("")
    ));
    let r = run_span(&m, "M");
    assert_eq!(r.members, names(&["M"]));
    assert_eq!(r.tables, Vec::<String>::new());
}

/// An explicit Commit's span is not changed (the argument: when the seed Commit commits, every
/// Commit on its stack runs normally): `S` commits; `Mid` writes B, commits, calls `S`; `Outer`
/// (Ignore) writes D and calls `Mid`. `Mid`'s Commit closes `S`'s span as today: nothing is
/// pending, and the span is `Mid` and `S`. (A first version put both Commits in the seed, where
/// the zone is never read: the break below passed it.)
///
/// Discrimination: `span_template` reading the zone for every seed (no `checked` filter) fails
/// it (`CB B` and `CB D` pending, `Outer` in the span); restored, it passes.
#[test]
fn an_explicit_commits_span_is_unchanged_under_an_ignore() {
    let m = build(&format!(
        r#"codeunit 50850 "CB Work"
{{
    procedure S()
    begin
        Commit();
    end;

    procedure Mid()
    var
        B: Record "CB B";
    begin
        B.Insert();
        Commit();
        S();
    end;
{}}}
"#,
        caller(
            "Outer",
            "[CommitBehavior(CommitBehavior::Ignore)]",
            'D',
            "Mid"
        )
    ));
    let r = spans_of(&m, "S", SeedKind::ExplicitCommit);
    assert_eq!(r.tables, Vec::<String>::new());
    assert_eq!(r.members, names(&["Mid", "S"]));
}

/// A consistency mark set before an Ignore-suppressed Commit is still open at the run
/// (`pending_of_written`'s marks read with the same `commits_end`).
///
/// Discrimination: `pending_of_written` reading marks with `commits_end` true fails it (no
/// mark pending); restored, it passes.
#[test]
fn a_mark_before_an_ignored_commit_is_open_at_the_run() {
    let m = build(
        r#"codeunit 50850 "CB Work"
{
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure M()
    var
        A: Record "CB A";
    begin
        A.Consistent(false);
        Commit();
        if Codeunit.Run(Codeunit::"CB Runner") then;
    end;
}
"#,
    );
    let r = run_span(&m, "M");
    assert!(
        r.other.iter().any(|o| o == PENDING_INCONSISTENT),
        "{:?}",
        r.other
    );
}

/// An Ignore never passes through an Error on a free route (ENG-850 r2, Opus): `D` (Ignore)
/// calls `E` (Error), which calls `C`; `C` marks A inconsistent and commits inside a bare
/// block (the walk's order does not see a Commit there, so `C` is walked freely; the mark reader
/// does), then calls `M`, which runs checked. Under `E` `C`'s Commit raises: the run is never
/// reached with the mark open. So no open mark is pending, though an Ignore is declared above.
///
/// Discrimination: `ignore_in_force` passing an Ignore on through an Error declarer fails it
/// (`PENDING_INCONSISTENT` pending: `C`'s Commit read as ignored); restored, it passes.
#[test]
fn an_ignore_passes_no_error_on_a_free_route() {
    let m = build(
        r#"codeunit 50850 "CB Work"
{
    procedure M()
    begin
        if Codeunit.Run(Codeunit::"CB Runner") then;
    end;

    procedure C()
    var
        A: Record "CB A";
    begin
        begin
            A.Consistent(false);
            Commit();
        end;
        M();
    end;

    [CommitBehavior(CommitBehavior::Error)]
    procedure E()
    begin
        C();
    end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure D()
    begin
        E();
    end;
}
"#,
    );
    let r = run_span(&m, "M");
    assert_eq!(r.members, names(&["C", "D", "E", "M"]));
    assert!(
        !r.other.iter().any(|o| o == PENDING_INCONSISTENT),
        "{:?}",
        r.other
    );
}

/// `M`'s checked span in [`spans_hiding`].
fn run_span_hiding(m: &Model, hidden: &[&str], into: &str) -> Read {
    let spans = spans_hiding(m, hidden, into);
    read_in(m, &spans, "M", SeedKind::CheckedRunImplicit)
}

/// The spans computed from `m`'s own context inputs with every reverse-graph call from the
/// routines `hidden` into routine `into` removed: a caller only the typed cone edges hold, as
/// dependency code's calls are in a cross-app model (the reverse graph holds workspace callers
/// only).
fn spans_hiding(m: &Model, hidden: &[&str], into: &str) -> Vec<TransactionSpan> {
    let owned = build_detector_context(m, substrate::ALL);
    let ctx = owned.ctx();
    let hidden: BTreeSet<String> = hidden.iter().map(|n| id_of(m, n)).collect();
    let into = id_of(m, into);
    let mut reverse = ctx.reverse_call_graph.clone();
    let before = reverse.get(&into).map_or(0, Vec::len);
    reverse
        .entry(into.clone())
        .or_default()
        .retain(|e| !hidden.contains(&e.from));
    assert!(
        reverse.get(&into).map_or(0, Vec::len) < before,
        "precondition: a reverse-graph call into {into} was removed"
    );
    assert!(
        ctx.cone
            .iter()
            .any(|e| hidden.contains(&e.from) && e.to.as_deref() == Some(into.as_str())),
        "precondition: the typed edges still hold the call"
    );
    crate::engine::l5::transaction_spans::compute_transaction_spans_with_gaps(
        &m.workspace.routines,
        &ctx.dep_routine_ids,
        &reverse,
        &ctx.summaries,
        &ctx.cone_derived,
        &ctx.cone,
        None,
        None,
        &crate::engine::l5::transaction_spans::commit_declarers_of(
            m,
            &ctx.dep_routine_ids,
            &ctx.graph,
        ),
        &Default::default(),
        None,
    )
}

/// The premise of the rows below, pinned: a member with a caller only the typed edges hold
/// already fails the once proof (ENG-830: `caller_outside_graph`), and then the span reads every
/// member whole, past its Commits. So the seed's own A is pending with no Ignore at all. A
/// dependency Ignore route changes these spans only through WHICH callers stay in them (the
/// wide read covers members alone), which the rows below assert.
#[test]
fn a_hidden_caller_makes_the_seed_read_whole() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}}}\n",
        seed_m(""),
        caller("Entry", "", 'B', "M")
    ));
    let r = run_span_hiding(&m, &["Entry"], "M");
    assert_eq!(r.tables, names(&["CB A"]));
    assert_eq!(r.members, names(&["M"]));
}

/// A dependency caller in the zone puts an Ignore in force where no admitted route does: `M`'s
/// Commit closes unless an Ignore is above. `Z(Flag)` writes B and calls `M` only when `Flag` is
/// true. `Y` (Ignore) calls `Z(false)`: it puts `Z` and `M` in the zone, but its route is not
/// admitted. `Outer` (Ignore) calls `Z` too, a call only the typed edges hold: that puts the
/// Ignore in force at `Z`, which stays in the span with its B.
///
/// Discrimination: `ignore_in_force` without its typed-caller clause fails it (`Z` and `CB B`
/// dropped); restored, it passes.
#[test]
fn a_dependency_ignore_caller_keeps_its_callee_in_the_span() {
    let m = build(&format!(
        r#"codeunit 50850 "CB Work"
{{
{}
    procedure Z(Flag: Boolean)
    var
        B: Record "CB B";
    begin
        B.Insert();
        if Flag then
            M();
    end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Y()
    begin
        Z(false);
    end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Outer()
    begin
        Z(true);
    end;
}}
"#,
        seed_m("")
    ));
    let r = run_span_hiding(&m, &["Outer"], "Z");
    assert_eq!(r.members, names(&["M", "Z"]));
    assert_eq!(r.tables, names(&["CB A", "CB B"]));
}

/// The zone crosses dependency code: `Outer` (Ignore) calls `Mid`, a call only the typed edges
/// hold; `Mid` writes B and calls `M`. `M`'s Commit closes unless an Ignore is above, and it is:
/// the zone reaches `M` through `Mid`, so `Mid` stays in the span with its B.
///
/// Discrimination: `IgnoreZone::build` following `out_edges` only fails it (`M` out of the zone,
/// its Commit closes: `Mid` and `CB B` out of the span); restored, it passes.
#[test]
fn the_zone_follows_dependency_calls() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}{}}}\n",
        seed_m(""),
        caller("Mid", "", 'B', "M"),
        caller(
            "Outer",
            "[CommitBehavior(CommitBehavior::Ignore)]",
            'D',
            "Mid"
        )
    ));
    let r = run_span_hiding(&m, &["Outer"], "Mid");
    assert_eq!(r.members, names(&["M", "Mid"]));
    assert_eq!(r.tables, names(&["CB A", "CB B"]));
}

/// The same through an Error declarer: `Z` writes B and calls `M`; `Strict` (Error) calls `Z`, a
/// call only the typed edges hold; `Outer` (Ignore) calls `Strict`. The zone stops at `Strict`, so
/// `M`'s Commit closes and nothing is pending.
///
/// Discrimination: `IgnoreZone::build` entering Error declarers fails it (the zone then holds
/// `Strict`, a typed caller of `Z`: `Z` and `CB B` join); restored, it passes. (In the walk an
/// Error declarer never passes an Ignore on either (`ignore_in_force`), so only this typed-caller
/// path shows the zone's own stop.)
#[test]
fn a_dependency_route_through_an_error_puts_no_ignore_in_force() {
    let m = build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}{}{}{}}}\n",
        seed_m(""),
        caller("Z", "", 'B', "M"),
        caller(
            "Strict",
            "[CommitBehavior(CommitBehavior::Error)]",
            'C',
            "Z"
        ),
        caller(
            "Outer",
            "[CommitBehavior(CommitBehavior::Ignore)]",
            'D',
            "Strict"
        )
    ));
    let r = run_span_hiding(&m, &["Strict"], "Z");
    assert_eq!(r.members, names(&["M"]));
    assert_eq!(r.tables, Vec::<String>::new());
}

/// `ignore_in_force` over `admitted` (member, caller, member was NeedsIgnore), `reached`, a zone,
/// the Ignore and Error declarers, and the typed callers; no reverse-graph call.
fn in_force(
    reached: &[&str],
    admitted: &[(&str, &str, bool)],
    ignore: &[&str],
    error: &[&str],
    zone: &[&str],
    typed: &[(&str, &[&str])],
) -> Vec<String> {
    let errors: HashSet<String> = error.iter().map(|s| s.to_string()).collect();
    let z = super::IgnoreZone {
        declares: ignore.iter().copied().collect(),
        errors: &errors,
        zone: zone.iter().copied().collect(),
        shadow: None,
    };
    let reached: HashMap<String, Vec<_>> = reached
        .iter()
        .map(|r| (r.to_string(), Vec::new()))
        .collect();
    let admitted: Vec<(String, String, bool)> = admitted
        .iter()
        .map(|&(m, c, n)| (m.to_string(), c.to_string(), n))
        .collect();
    let typed: HashMap<&str, Vec<&str>> = typed.iter().map(|&(r, ts)| (r, ts.to_vec())).collect();
    let mut out: Vec<String> =
        super::ignore_in_force(&reached, &admitted, &z, &typed, &Default::default())
            .into_iter()
            .collect();
    out.sort();
    out
}

/// The Error stop of `ignore_in_force`, pinned on the function: no span decides it today (a
/// route through an Error to a covered Commit makes a member call toward the span twice, which
/// ENG-830 reads whole), so the walk is stated by hand. `Outer` (Ignore) was admitted above `E`
/// (Error), above `C`, above `D` (NeedsIgnore: its Commit closes unless an Ignore is in force).
/// Under `E` the Commit raises: the Ignore is in force at `Outer` only. The control (no Error)
/// passes it to every member, so the stop is what holds it.
///
/// Discrimination: `ignore_in_force` passing an Ignore on through an Error declarer fails it
/// (`C`, `D`, `E` in force); restored, it passes.
#[test]
fn ignore_in_force_passes_no_ignore_through_an_error() {
    let walk: &[(&str, &str, bool)] = &[("E", "Outer", false), ("C", "E", false), ("D", "C", true)];
    let reached = ["D", "C", "E", "Outer"];
    assert_eq!(
        in_force(&reached, walk, &["Outer"], &["E"], &["Outer"], &[]),
        names(&["Outer"])
    );
    assert_eq!(
        in_force(
            &reached,
            walk,
            &["Outer"],
            &[],
            &["Outer", "E", "C", "D"],
            &[]
        ),
        names(&["C", "D", "E", "Outer"]),
        "control"
    );
}

/// The other Error stop: an Error declarer with a dependency caller in the zone (a typed caller
/// the reverse graph lacks) is not where an Ignore is in force. The control (no Error) is.
///
/// Discrimination: dropping the `!z.errors.contains` filter on the start set fails it (`E` in
/// force); restored, it passes.
#[test]
fn ignore_in_force_starts_at_no_error_declarer() {
    let typed: &[(&str, &[&str])] = &[("E", &["Outer"])];
    assert_eq!(
        in_force(&["E"], &[], &["Outer"], &["E"], &["Outer"], typed),
        Vec::<String>::new()
    );
    assert_eq!(
        in_force(&["E"], &[], &["Outer"], &[], &["Outer"], typed),
        names(&["E"]),
        "control"
    );
}

// --- ENG-854: an explicit Commit that may itself be ignored or raise (d8, d9) ---

const IGNORE: &str = "[CommitBehavior(CommitBehavior::Ignore)]";
const ERROR: &str = "[CommitBehavior(CommitBehavior::Error)]";
const IF_IGNORE: &str = "#if X\n    [CommitBehavior(CommitBehavior::Ignore)]\n#endif\n";
const IF_ERROR: &str = "#if X\n    [CommitBehavior(CommitBehavior::Error)]\n#endif\n";

/// `S`, which only commits; `head` is what stands before `procedure`.
fn seed_s(head: &str) -> String {
    format!("    {head} procedure S()\n    begin\n        Commit();\n    end;\n")
}

/// A routine that writes A and B, then runs `call`: a posting manager for d8 when its name
/// starts with `Post`, and enough tables for d9.
fn poster(name: &str, attr: &str, call: &str) -> String {
    format!(
        r#"    {attr}
    procedure {name}()
    var
        A: Record "CB A";
        B: Record "CB B";
    begin
        A.Insert();
        B.Insert();
        {call};
    end;
"#
    )
}

/// `CB Work` with `members`, and `extra` objects.
fn work(members: &[String], extra: &str) -> Model {
    build(&format!(
        "codeunit 50850 \"CB Work\"\n{{\n{}}}\n{extra}",
        members.concat()
    ))
}

/// Per explicit Commit of `S`, in source order: its `seed_commit` bits, its span's members, and
/// d8's and d9's `(confidence, text)` for it.
type Said = Option<(String, String)>;
fn commits_of_s(m: &Model) -> Vec<(u8, Vec<String>, Said, Said)> {
    let owned = build_detector_context(m, substrate::ALL);
    let ctx = owned.ctx();
    let d8 = crate::engine::l5::detectors::d8::detect_d8(m, &ctx).expect("d8 runs");
    let d9 = crate::engine::l5::detectors::d9::detect_d9(m, &ctx).expect("d9 runs");
    let said = |out: &crate::engine::l5::registry::DetectorOutput, id: String| -> Said {
        let f = out.findings.iter().find(|f| f.id == id)?;
        Some((f.confidence.level.clone(), f.root_cause.clone()))
    };
    let s = id_of(m, "S");
    let mut spans: Vec<&TransactionSpan> = ctx
        .transaction_spans
        .iter()
        .filter(|t| t.seed_kind == SeedKind::ExplicitCommit && t.commit_routine_id == s)
        .collect();
    spans.sort_by_key(|t| t.commit_operation_id.clone());
    assert!(!spans.is_empty(), "precondition: S commits");
    spans
        .into_iter()
        .map(|t| {
            let op = &t.commit_operation_id;
            let mut members: Vec<String> = t
                .routines_in_span
                .iter()
                .map(|id| ctx.routine_by_id[id.as_str()].name.clone())
                .collect();
            members.sort();
            (
                t.seed_commit,
                members,
                said(&d8, format!("d8/{op}")),
                said(&d9, format!("d9/{op}")),
            )
        })
        .collect()
}

/// [`commits_of_s`] for one Commit.
fn commit_of_s(m: &Model) -> (u8, Vec<String>, Said, Said) {
    let mut all = commits_of_s(m);
    assert_eq!(all.len(), 1, "precondition: one Commit in S");
    all.remove(0)
}

/// What d8 and d9 say of a Commit that commits, with `doubt` for one that may not.
#[track_caller]
fn assert_kept(got: &(u8, Vec<String>, Said, Said), doubt: Option<&str>, row: &str) {
    let (_, _, Some((c8, t8)), Some((_, t9))) = got else {
        panic!("{row}: d8 and d9 report: {got:?}");
    };
    assert_eq!(
        c8,
        if doubt.is_some() {
            "possible"
        } else {
            "likely"
        },
        "{row}"
    );
    assert_eq!(
        t9.starts_with("Where this Commit commits,"),
        doubt.is_some(),
        "{row}: {t9}"
    );
    for t in [t8, t9] {
        match doubt {
            Some(d) => assert!(t.contains("cannot rule out") && t.contains(d), "{row}: {t}"),
            None => assert!(!t.contains("CommitBehavior"), "{row}: {t}"),
        }
    }
}

#[track_caller]
fn assert_silent(got: &(u8, Vec<String>, Said, Said), row: &str) {
    assert_eq!((&got.2, &got.3), (&None, &None), "{row}");
}

/// What the row that holds the Commit declares, with a plain posting caller `PostAll`.
///
/// Discrimination: `never_commits` returning false fails it (d8 on the first silent row);
/// `commit_doubt` returning `None` fails it (the `#if` row); `seed_commit` starting from `N`
/// instead of `commit_rows` fails it; restored, it passes.
#[test]
fn an_explicit_commit_reads_its_own_declaration() {
    use crate::engine::l5::commit_scope::{E, I, N};
    let of = |head: &str, object: &str| {
        commit_of_s(&work(
            &[
                object.to_string(),
                seed_s(head),
                poster("PostAll", "", "S()"),
            ],
            "",
        ))
    };
    let plain = of("", "");
    assert_eq!(plain.0, N);
    assert_kept(&plain, None, "plain");
    for (head, bits) in [(IGNORE, I), (ERROR, E)] {
        let got = of(head, "");
        assert_eq!(got.0, bits, "{head}");
        assert_silent(&got, head);
    }
    let got = of(IF_IGNORE, "");
    assert_eq!(got.0, N | I);
    assert_kept(&got, Some("CommitBehavior::Ignore"), "#if Ignore");
    let got = of("", "    InherentCommitBehavior = Error;\n");
    assert_eq!(got.0, N | E);
    assert_kept(&got, Some("CommitBehavior::Error"), "inherent Error");
}

/// The routes into the Commit. `S` is `local` unless said, so its callers are all known.
///
/// Discrimination: `seed_commit` without the `shadow.covers` drop fails it (`N` kept in "every
/// caller ignored"); the shadow's base holding only the Error declarers fails it (the same
/// row); `error_zone` started from `d.error` fails it ("a caller with an #if Error");
/// `error_zone` left empty fails it ("one ignored, one raising"); `backward_cone` without the
/// surely-abnormal `continue` fails it (`PostAll` in the span of "one Error route");
/// restored, it passes.
#[test]
fn an_explicit_commit_reads_its_callers_declarations() {
    use crate::engine::l5::commit_scope::{E, I, N};
    let of = |head: &str, a: &str, b: Option<&str>| {
        let mut parts = vec![seed_s(head), poster("PostAll", a, "S()")];
        parts.extend(b.map(|b| poster("PostOther", b, "S()")));
        commit_of_s(&work(&parts, ""))
    };
    let got = of("local", IGNORE, None);
    assert_eq!(got.0, I, "every caller ignored");
    assert_silent(&got, "every caller ignored");

    let got = of("local", IGNORE, Some(ERROR));
    assert_eq!(got.0, I | E, "one ignored, one raising");
    assert_silent(&got, "one ignored, one raising");

    let got = of("local", ERROR, Some(""));
    assert_eq!(got.0, N | E, "one Error route");
    assert_eq!(got.1, names(&["PostOther", "S"]), "one Error route");
    assert_kept(&got, Some("CommitBehavior::Error"), "one Error route");

    let got = of("local", IF_ERROR, None);
    assert_eq!(got.0, N | E, "a caller with an #if Error");
    assert_eq!(got.1, names(&["PostAll", "S"]));
    assert_kept(
        &got,
        Some("CommitBehavior::Error"),
        "a caller with an #if Error",
    );

    // Public: code nobody loaded may call `S` with no Ignore, but `PostAll`'s writes are not
    // what that Commit commits.
    let got = of("", IGNORE, None);
    assert_eq!(got.0, N | I, "public");
    assert_eq!(got.1, names(&["S"]), "public");
    assert_silent(&got, "public");
}

/// Two `#if` arms of `S`, one declaring Ignore: a build runs one arm, so each Commit reads its
/// own arm's declaration.
///
/// Discrimination: `entered` answering `zone.contains(routine)` fails it (the plain arm in
/// doubt); restored, it passes.
#[test]
fn each_arms_commit_reads_its_own_arm() {
    use crate::engine::l5::commit_scope::{I, N};
    let m = work(
        &[
            format!("#if X\n{}#else\n{}#endif\n", seed_s(IGNORE), seed_s("")),
            poster("PostAll", "", "S()"),
        ],
        "",
    );
    let got = commits_of_s(&m);
    assert_eq!(got.iter().map(|c| c.0).collect::<Vec<_>>(), [I, N]);
    assert_silent(&got[0], "the Ignore arm");
    assert_kept(&got[1], None, "the plain arm");
}

/// Into a started object the scope only MAY follow, so an Ignore caller above a run stays in
/// the span. `Mid` reaches `S` both ways, first directly: the wider read wins.
///
/// Discrimination: `crosses` returning false fails it (`PostAll` left out); the `open`
/// re-queue without its `over_run` part fails the second; restored, it passes.
#[test]
fn an_ignore_caller_above_an_object_run_stays() {
    use crate::engine::l5::commit_scope::{I, N};
    let runner = r#"codeunit 50851 "CB Inner"
{
    trigger OnRun()
    var
        W: Codeunit "CB Work";
    begin
        W.S();
    end;
}
"#;
    const RUN: &str = "Codeunit.Run(Codeunit::\"CB Inner\")";
    let got = commit_of_s(&work(&[seed_s(""), poster("PostAll", IGNORE, RUN)], runner));
    assert_eq!(got.0, N | I);
    assert_eq!(got.1, names(&["OnRun", "PostAll", "S"]));
    assert_kept(&got, Some("CommitBehavior::Ignore"), "above a run");

    let mid = format!("    procedure Mid()\n    begin\n        S();\n        {RUN};\n    end;\n");
    let got = commit_of_s(&work(
        &[seed_s(""), mid, poster("PostAll", IGNORE, "Mid()")],
        runner,
    ));
    assert_eq!(got.1, names(&["Mid", "OnRun", "PostAll", "S"]), "both ways");
}

/// A call al-sem cannot resolve may be the normal route: `PostAll` calls an `S` on a receiver
/// nobody declares, so the known callers of the `local` `S` (all ignored) may not be all of
/// them, and the Commit stays in doubt.
///
/// Discrimination: `commit_declarers_of` without `unresolved.may_call` fails it (`I` alone);
/// restored, it passes.
#[test]
fn an_unresolved_call_may_be_the_normal_route() {
    use crate::engine::l5::commit_scope::{I, N};
    let m = work(
        &[
            seed_s("local"),
            "    procedure PostAll()\n    begin\n        CurrentThing.S();\n    end;\n".to_string(),
            poster("Quiet", IGNORE, "S()"),
        ],
        "",
    );
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let post = id_of(&m, "PostAll");
    let r = ctx.routine_by_id[post.as_str()];
    assert_eq!(r.call_sites.len(), 1, "precondition: one call");
    assert!(
        ctx.graph.edges_by_from.get(&post).is_none_or(|es| es
            .iter()
            .all(|e| e.callsite_id.as_ref() != Some(&r.call_sites[0].id))),
        "precondition: the call has no edge"
    );
    assert_eq!(commit_of_s(&m).0, N | I);

    // d50's side of the same rule: `M` (Ignore) has one known caller, under an Error; the
    // unresolved call may reach it with none, and then A is open at the run.
    let m = work(
        &[
            seed_m(&format!("{IGNORE} local")),
            "    procedure Other()\n    begin\n        CurrentThing.M();\n    end;\n".to_string(),
            caller("Loud", ERROR, 'B', "M"),
        ],
        "",
    );
    assert_eq!(run_span(&m, "M").tables, names(&["CB A"]));
}

/// An event's subscribers run under the publisher's behavior and under that of the code that
/// raises it: a plain step, not an object run. So `PostAll`'s writes are not what `S` commits,
/// whichever of the two declares Ignore.
///
/// Discrimination: `crosses` answering true for an edge with no site fails it (`PostAll` and
/// `OnBeforeX` in the span); restored, it passes.
#[test]
fn an_ignore_above_an_event_leaves_its_callers_out() {
    use crate::engine::l5::commit_scope::{I, N};
    for (on_poster, on_event, members) in [
        (IGNORE, "", &["OnBeforeX", "S"][..]),
        ("", IGNORE, &["S"][..]),
    ] {
        let m = work(
            &[
                poster("PostAll", on_poster, "OnBeforeX()"),
                format!(
                    "    {on_event}\n    [IntegrationEvent(false, false)]\n    local procedure \
                     OnBeforeX()\n    begin\n    end;\n"
                ),
            ],
            r#"codeunit 50851 "CB Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"CB Work", 'OnBeforeX', '', false, false)]
    local procedure S()
    begin
        Commit();
    end;
}
"#,
        );
        let got = commit_of_s(&m);
        assert_eq!(got.0, N | I);
        assert_eq!(got.1, names(members));
        assert_silent(&got, "above an event");
    }
}

/// Callers only the typed edges hold (dependency code's) count both ways: one under an Ignore
/// puts the Commit in doubt, and a plain one keeps `N` though every caller the reverse graph
/// shows is ignored.
///
/// Discrimination: `entered` without its typed callers fails the first row (`N` alone);
/// `shadowed` without its `hidden` check fails the second (`I` alone); restored, it passes.
#[test]
fn a_dependency_caller_of_the_commit_counts() {
    use crate::engine::l5::commit_scope::{I, N};
    let bits = |hidden_attr: &str, shown_attr: &str| {
        let m = work(
            &[
                seed_s("local"),
                poster("Hidden", hidden_attr, "S()"),
                poster("Shown", shown_attr, "S()"),
            ],
            "",
        );
        let s = id_of(&m, "S");
        let spans = spans_hiding(&m, &["Hidden"], "S");
        let of_s: Vec<u8> = spans
            .iter()
            .filter(|t| t.commit_routine_id == s)
            .map(|t| t.seed_commit)
            .collect();
        assert_eq!(of_s.len(), 1, "precondition: one Commit in S");
        of_s[0]
    };
    assert_eq!(bits(IGNORE, ""), N | I, "a hidden Ignore caller");
    assert_eq!(bits("", IGNORE), N | I, "a hidden plain caller");
}

/// The checked run and the Commit of one routine ask for one walk each: `Post` (Error) is above
/// both. The Commit raises under it, so `Post` is not in the Commit's span; the run does run
/// under it, so it is in the run's. With no Ignore in the model only the template key's
/// `explicit` part tells the two apart.
///
/// Discrimination: that part dropped from `span_template`'s key fails it (`Post` missing from
/// the run's span); restored, it passes.
#[test]
fn a_commits_walk_is_not_a_checked_runs() {
    let m = work(
        &[
            "    procedure Work()\n    begin\n        if Codeunit.Run(Codeunit::\"CB Runner\") then;\n        \
             Commit();\n    end;\n"
                .to_string(),
            caller("Post", ERROR, 'B', "Work"),
        ],
        "",
    );
    assert_eq!(
        spans_of(&m, "Work", SeedKind::ExplicitCommit).members,
        names(&["Work"])
    );
    assert_eq!(run_span(&m, "Work").members, names(&["Post", "Work"]));
}
