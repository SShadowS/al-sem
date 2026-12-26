//! Gap G-2 (docs/engine-gaps.md): runtime-implied tempness not inferred.
//!
//! Records that are temporary *by runtime contract* but not by structural
//! declaration stayed `Unknown` → detectors fired (false positives). Two shapes:
//!
//! 1. **Self-guarding temp table** (Part 1): a table whose OnInsert refuses a
//!    real record. ENG-541: NO proof (an insert without the trigger skips it), so
//!    nothing on the table becomes temporary. What the guard does do is in
//!    `gap_eng541_expected_temporary`.
//!
//! 2. **Entry-guard temp routine** (Part 2): a routine whose FIRST executable
//!    statement is `if not <X>.IsTemporary[()] then Error(...)` or `then exit`
//!    (ENG-1090) where `<X>` is a
//!    record var/param — within that routine `<X>` is provably temporary →
//!    `Known(true)` on `<X>`'s ops.
//!
//! SOUNDNESS / suppression direction: only the EXACT negated-IsTemporary guard
//! shape upgrades to `Known(true)`. Any deviation — guard not the first
//! statement (Part 2), another then-branch, non-negated condition — leaves the
//! state untouched → detectors keep firing (controls below).
//!
//! Asserts both the L3 resolution (like tests/temp_state_tabletype.rs) and the
//! real detector pipeline (d1 / d33, like tests/gap_g6_virtual_tables.rs).

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-0000000g2abc";

/// Run the named detectors over an inline workspace and return all findings.
fn run_gap_detectors(files: &[(String, String)], wanted: &[&str]) -> Vec<Finding> {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let detectors: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| wanted.contains(&d.name.as_str()))
        .collect();
    assert_eq!(
        detectors.len(),
        wanted.len(),
        "each wanted detector must be registered exactly once"
    );
    run_detectors(&resolved, &detectors).findings
}

fn al(name: &str, body: &str) -> (String, String) {
    (format!("src/{name}.al"), body.to_string())
}

// =============================================================================
// Part 1 — self-guarding temp table (table contract)
// =============================================================================

/// A table whose OnInsert errors unless the instance is temporary.
const GUARDED_TABLE_SRC: &str = r#"
table 50990 "G2 Guarded Buffer"
{
    fields { field(1; Id; Integer) { } }

    trigger OnInsert()
    begin
        if not Rec.IsTemporary() then
            Error('must be temp');
    end;
}
"#;

/// Same shape WITHOUT the parens on IsTemporary (property-style call), guarded
/// in OnDelete instead of OnInsert.
const GUARDED_TABLE_NO_PARENS_SRC: &str = r#"
table 50994 "G2 Guarded NoParens"
{
    fields { field(1; Id; Integer) { } }

    trigger OnDelete()
    begin
        if not Rec.IsTemporary then
            Error('must be temp');
    end;
}
"#;

/// CONTROL: a normal table with NO guard.
const PLAIN_TABLE_SRC: &str = r#"
table 50991 "G2 Plain Buffer"
{
    fields { field(1; Id; Integer) { } }
}
"#;

/// CONTROL: a table whose OnInsert has an IsTemporary if-statement that is NOT
/// the guard shape (non-negated condition, no Error in the negated sense).
const NON_GUARD_TABLE_SRC: &str = r#"
table 50995 "G2 NonGuard Buffer"
{
    fields { field(1; Id; Integer) { } }

    trigger OnInsert()
    begin
        if Rec.IsTemporary() then
            Error('must NOT be temp');
    end;
}
"#;

/// A codeunit doing a db-op-in-loop on a plain (no `temporary` keyword) local
/// record var of the given table.
fn loop_insert_codeunit(number: u32, table: &str) -> String {
    format!(
        r#"
codeunit {number} "G2 Probe {number}"
{{
    procedure LoopInsert()
    var
        Buf: Record "{table}";
        I: Integer;
    begin
        I := 0;
        repeat
            Buf.Id := I;
            Buf.Insert();
            I := I + 1;
        until I > 10;
    end;
}}
"#
    )
}

#[test]
fn a_trigger_guard_makes_no_record_of_the_table_temporary() {
    let files = [
        al("G2GuardedBuffer", GUARDED_TABLE_SRC),
        al("G2GuardedNoParens", GUARDED_TABLE_NO_PARENS_SRC),
        al("G2Probe", &loop_insert_codeunit(50992, "G2 Guarded Buffer")),
    ];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    for name in ["G2 Guarded Buffer", "G2 Guarded NoParens"] {
        let table = resolved.table_by_name(name).expect("indexed");
        assert!(!table.is_temporary(), "{name}");
    }

    // A plain local of the table is the real record it is declared to be.
    let routine = resolved
        .routine_by_name("LoopInsert")
        .expect("LoopInsert must be resolved");
    assert_eq!(routine.first_record_op_temp_known("Buf"), Some(false));
    assert_eq!(routine.record_var_temp_known("Buf"), Some(false));
}

#[test]
fn d1_keeps_its_severity_on_a_plain_local_of_a_guarded_table() {
    let files = [
        al("G2GuardedBuffer", GUARDED_TABLE_SRC),
        al("G2Probe", &loop_insert_codeunit(50992, "G2 Guarded Buffer")),
    ];
    let findings = run_gap_detectors(&files, &["d1-db-op-in-loop"]);
    let severities: Vec<_> = findings.iter().map(|f| f.severity.as_str()).collect();
    assert_eq!(severities, ["medium"]);
}

#[test]
fn control_plain_table_stays_physical_and_d1_fires() {
    let files = [
        al("G2PlainBuffer", PLAIN_TABLE_SRC),
        al("G2Probe", &loop_insert_codeunit(50992, "G2 Plain Buffer")),
    ];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);
    let table = resolved
        .table_by_name("G2 Plain Buffer")
        .expect("plain table must be indexed");
    assert!(
        !table.is_temporary(),
        "a table without the guard must stay is_temporary == false",
    );
    let routine = resolved
        .routine_by_name("LoopInsert")
        .expect("LoopInsert must be resolved");
    assert_ne!(
        routine.first_record_op_temp_known("Buf"),
        Some(true),
        "ops on a plain table must NOT be upgraded to Known(true)",
    );

    let findings = run_gap_detectors(&files, &["d1-db-op-in-loop"]);
    assert!(
        findings.iter().any(|f| f.severity != "info"),
        "d1 must keep firing (above info) on an in-loop Insert into a normal \
         physical table",
    );
}

#[test]
fn control_non_negated_istemporary_trigger_is_not_a_guard() {
    let files = [
        al("G2NonGuardBuffer", NON_GUARD_TABLE_SRC),
        al(
            "G2Probe",
            &loop_insert_codeunit(50992, "G2 NonGuard Buffer"),
        ),
    ];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);
    let table = resolved
        .table_by_name("G2 NonGuard Buffer")
        .expect("non-guard table must be indexed");
    assert!(
        !table.is_temporary(),
        "a NON-negated `if Rec.IsTemporary() then Error(...)` (errors when temp!) \
         must NOT mark the table temporary — only the exact negated guard shape",
    );

    let findings = run_gap_detectors(&files, &["d1-db-op-in-loop"]);
    assert!(
        findings.iter().any(|f| f.severity != "info"),
        "d1 must keep firing (above info) — the non-negated shape proves the \
         OPPOSITE contract",
    );
}

// =============================================================================
// Part 2 — entry-guard temp routine
// =============================================================================

/// Routines over a plain physical table: one with the entry guard (provably
/// temp), one without (control), one with the guard NOT first (control), one
/// that exits instead (provably temp too).
const ROUTINES_SRC: &str = r#"
table 50991 "G2 Plain Buffer"
{
    fields { field(1; Id; Integer) { } }
}

codeunit 50993 "G2 Routines"
{
    procedure GuardedDelete(var Buf: Record "G2 Plain Buffer")
    begin
        if not Buf.IsTemporary() then
            Error('temp only');
        Buf.DeleteAll();
    end;

    procedure UnguardedDelete(var Buf: Record "G2 Plain Buffer")
    begin
        Buf.DeleteAll();
    end;

    procedure LateGuardDelete(var Buf: Record "G2 Plain Buffer")
    var
        I: Integer;
    begin
        I := 0;
        if not Buf.IsTemporary() then
            Error('temp only');
        Buf.DeleteAll();
    end;

    procedure ExitGuardDelete(var Buf: Record "G2 Plain Buffer")
    begin
        if not Buf.IsTemporary() then
            exit;
        Buf.DeleteAll();
    end;
}
"#;

#[test]
fn entry_guarded_routine_param_ops_resolve_known_true() {
    let files = [al("G2Routines", ROUTINES_SRC)];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    let guarded = resolved
        .routine_by_name("GuardedDelete")
        .expect("GuardedDelete must be resolved");
    assert_eq!(
        guarded.first_record_op_temp_known("Buf"),
        Some(true),
        "`Buf.DeleteAll()` after the entry guard `if not Buf.IsTemporary() then \
         Error(...)` must resolve Known(true) — the guard proves tempness",
    );
    assert_eq!(
        guarded.record_var_temp_known("Buf"),
        Some(true),
        "the guarded by-var param record var must report Known(true)",
    );
}

#[test]
fn control_unguarded_routine_param_stays_unproven() {
    let files = [al("G2Routines", ROUTINES_SRC)];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    let unguarded = resolved
        .routine_by_name("UnguardedDelete")
        .expect("UnguardedDelete must be resolved");
    assert_ne!(
        unguarded.first_record_op_temp_known("Buf"),
        Some(true),
        "without the entry guard a by-var param's op must NOT resolve Known(true)",
    );
}

#[test]
fn control_guard_not_first_statement_is_not_proven() {
    let files = [al("G2Routines", ROUTINES_SRC)];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    let late = resolved
        .routine_by_name("LateGuardDelete")
        .expect("LateGuardDelete must be resolved");
    assert_ne!(
        late.first_record_op_temp_known("Buf"),
        Some(true),
        "a guard that is NOT the routine's first executable statement must NOT \
         upgrade — something ran before it (conservative)",
    );
    assert_ne!(
        late.record_var_temp_known("Buf"),
        Some(true),
        "the late-guard record var must stay unproven",
    );
}

#[test]
fn an_exit_then_branch_proves_the_rest_of_the_body() {
    let files = [al("G2Routines", ROUTINES_SRC)];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    let exit_guard = resolved
        .routine_by_name("ExitGuardDelete")
        .expect("ExitGuardDelete must be resolved");
    assert_eq!(
        exit_guard.first_record_op_temp_known("Buf"),
        Some(true),
        "`if not Buf.IsTemporary() then exit;` (ENG-1090): the body after it runs \
         for temp records only",
    );
}

/// A branch that goes on, or works on the stored record itself, proves nothing.
#[test]
fn control_non_error_then_branch_is_not_proven() {
    for branch in ["Message('stored')", "exit(Buf.Delete())"] {
        let source = format!(
            "{PLAIN_TABLE_SRC}\ncodeunit 50993 \"G2 Other Branch\"\n{{\n    procedure P(var Buf: \
             Record \"G2 Plain Buffer\"): Boolean\n    begin\n        if not Buf.IsTemporary() then\n\
             {branch};\n        Buf.DeleteAll();\n    end;\n}}\n"
        );
        let m = assemble_and_resolve_inline_program_default(&[al("G2Other", &source)], APP_GUID);
        let p = m.routine_by_name("P").expect("declared");
        assert_ne!(p.first_record_op_temp_known("Buf"), Some(true), "{branch}");
        assert_ne!(p.record_var_temp_known("Buf"), Some(true), "{branch}");
    }
}

/// ENG-1090: a `RecordRef` may be opened on a stored table after its guard, so the guard proves
/// nothing of it. Named `Rec`, the name that was taken for the codeunit's own record.
#[test]
fn a_guard_on_a_record_ref_proves_nothing() {
    for branch in ["exit", "Error('temp only')"] {
        let source = format!(
            "{PLAIN_TABLE_SRC}\ncodeunit 50993 \"G2 Ref\"\n{{\n    procedure P(var Rec: RecordRef)\n    \
             begin\n        if not Rec.IsTemporary() then\n            {branch};\n        \
             Rec.Close();\n        Rec.Open(Database::\"G2 Plain Buffer\");\n        \
             Rec.Insert();\n    end;\n}}\n"
        );
        let m = assemble_and_resolve_inline_program_default(&[al("G2Ref", &source)], APP_GUID);
        let p = m.workspace.routines.iter().find(|r| r.name == "P");
        let p = p.expect("declared");
        let insert = p.record_operations.iter().find(|o| o.op == "Insert");
        let state = insert.expect("read").temp_state.get(p);
        assert_ne!(state.and_then(|t| t.known_value()), Some(true), "{branch}");
    }
}

/// ENG-1090: what a guarded subscriber hands on is temporary, so two of them write no stored table
/// together. `Own`, another record of the same table, is no guarded one.
#[test]
fn a_guarded_record_handed_on_is_no_stored_write_of_the_subscriber() {
    const WANTED: [&str; 2] = [
        "d44-event-multi-subscriber-overlap",
        "d45-event-transitive-table-exposure",
    ];
    let found = |guard: &str, handed: &str| {
        let subscriber = |id: u32| {
            format!(
                "codeunit {id} \"G2 Sub {id}\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, \
                 Codeunit::\"G2 Pub\", 'OnFill', '', false, false)]\n    local procedure \
                 OnFill(var Buf: Record \"G2 Plain Buffer\")\n    var\n        Own: Record \"G2 Plain \
                 Buffer\";\n        W: Codeunit \"G2 Writer\";\n    begin\n        {guard}\n        \
                 W.Put({handed});\n    end;\n}}\n"
            )
        };
        let source = format!(
            "{PLAIN_TABLE_SRC}\ncodeunit 50993 \"G2 Writer\"\n{{\n    procedure Put(var R: Record \"G2 \
             Plain Buffer\")\n    begin\n        R.Insert();\n    end;\n}}\ncodeunit 50994 \"G2 \
             Pub\"\n{{\n    procedure Raise()\n    var\n        TempBuf: Record \"G2 Plain Buffer\" \
             temporary;\n    begin\n        OnFill(TempBuf);\n    end;\n\n    \
             [IntegrationEvent(false, false)]\n    local procedure OnFill(var Buf: Record \"G2 Plain \
             Buffer\")\n    begin\n    end;\n}}\n{}{}",
            subscriber(50995),
            subscriber(50996)
        );
        run_gap_detectors(&[al("G2Subs", &source)], &WANTED)
            .iter()
            .map(|f| f.detector.clone())
            .collect::<std::collections::BTreeSet<_>>()
    };
    for guard in [
        "",
        "if not Buf.IsTemporary() then exit;",
        "if not Buf.IsTemporary() then Error('temp only');",
    ] {
        assert!(found(guard, "Buf").is_empty(), "{guard:?}");
        assert_eq!(found(guard, "Own").len(), 2, "{guard:?}: the control");
    }
}

/// Detector-level Part 2: d33 on a GLOBAL record var (d33 skips by-var params
/// structurally, so the global is the shape that actually fires). The entry
/// guard must suppress it; the unguarded twin codeunit keeps firing.
#[test]
fn d33_suppressed_on_entry_guarded_global_but_fires_unguarded() {
    let guarded_src = r#"
codeunit 50996 "G2 Guarded Global"
{
    var
        Buf: Record "G2 Plain Buffer";

    procedure ClearAll()
    begin
        if not Buf.IsTemporary() then
            Error('temp only');
        Buf.DeleteAll();
    end;
}
"#;
    let unguarded_src = r#"
codeunit 50997 "G2 Unguarded Global"
{
    var
        Buf: Record "G2 Plain Buffer";

    procedure ClearAll()
    begin
        Buf.DeleteAll();
    end;
}
"#;
    let files = [
        al("G2PlainBuffer", PLAIN_TABLE_SRC),
        al("G2GuardedGlobal", guarded_src),
        al("G2UnguardedGlobal", unguarded_src),
    ];
    let findings = run_gap_detectors(&files, &["d33-unfiltered-bulk-write"]);
    let in_guarded: Vec<_> = findings
        .iter()
        .filter(|f| {
            f.primary_location
                .source_unit_id
                .contains("G2GuardedGlobal")
        })
        .collect();
    assert!(
        in_guarded.is_empty(),
        "no d33 finding may point at the entry-guarded codeunit; got: {:?}",
        in_guarded.iter().map(|f| &f.root_cause).collect::<Vec<_>>()
    );
    let in_unguarded: Vec<_> = findings
        .iter()
        .filter(|f| {
            f.primary_location
                .source_unit_id
                .contains("G2UnguardedGlobal")
        })
        .collect();
    assert_eq!(
        in_unguarded.len(),
        1,
        "the UNGUARDED codeunit's unfiltered global DeleteAll must keep firing; \
         all findings: {:?}",
        findings.iter().map(|f| &f.root_cause).collect::<Vec<_>>()
    );
}
