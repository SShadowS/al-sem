//! `keys.rs`: coverage wording.

use super::*;

/// A complete coverage is not incomplete; each gap makes it so, with words.
#[test]
fn coverage_incomplete_has_a_reason() {
    let c = Coverage {
        status: "complete".into(),
        ..Coverage::default()
    };
    assert!(!c.incomplete());
    assert!(c.why().is_empty());
    let c = Coverage {
        status: "complete".into(),
        unresolved: 2,
        ..Coverage::default()
    };
    assert!(c.incomplete());
    assert_eq!(c.why(), vec!["2 unresolved calls in its cone".to_string()]);
}

/// ENG-762: what only a configured workflow runs has a cone key of its own beside the code's,
/// so an effect that moves from code to a workflow is a change, and one that goes is not lost.
/// Break: drop `cone_keys`' loop over `entry.conditional` -> the `configured` key is missing.
#[test]
fn a_conditional_effect_has_a_cone_key_of_its_own() {
    use crate::engine::l5::digest::ConditionalEffect;
    use crate::engine::l5::digest_cli::tests::{effect, entry_with};
    let mut entry = entry_with(Vec::new());
    entry.effects = vec![effect("COMMIT", &[], &[])];
    entry.conditional = vec![ConditionalEffect {
        effect_type: "DB_INSERT",
        resource_id: Some("t".into()),
        resource_display: Some("Log".into()),
        via: Default::default(),
        configured_hop: None,
        dispatcher: None,
        evidence: None,
    }];
    let mut labels = BTreeMap::new();
    let (cone, dead) = cone_keys(&entry, &mut labels);
    assert_eq!(
        cone.iter().map(String::as_str).collect::<Vec<_>>(),
        vec!["COMMIT|", "DB_INSERT|t|configured"]
    );
    assert_eq!(dead, 0);
    assert_eq!(
        labels["DB_INSERT|t|configured"],
        "DB_INSERT Log only through a configured workflow"
    );
}

/// ENG-345: an error a platform call raises for some values only is named so, not as one known
/// to be raised.
#[test]
fn an_error_for_some_values_is_named_so() {
    use crate::engine::l5::digest_cli::tests::{effect, entry_with};
    let mut entry = entry_with(Vec::new());
    let marker = crate::engine::l5::prove::CALL_MAY_RAISE;
    entry.effects = vec![
        effect("ERROR_IMPLICIT", &[], &[]),
        effect("ERROR_IMPLICIT", &[("resourceId", marker)], &[]),
    ];
    let mut labels = BTreeMap::new();
    cone_keys(&entry, &mut labels);
    let labels: Vec<&str> = labels.values().map(String::as_str).collect();
    assert_eq!(labels, ["ERROR_IMPLICIT", "ERROR_IMPLICIT for some values"]);
}

/// ENG-1040: an effect that is not settled has a cone key of its own, never the settled one's.
#[test]
fn an_unsettled_effect_has_a_cone_key_of_its_own() {
    use crate::engine::l5::digest_cli::tests::{effect, entry_with};
    let mut entry = entry_with(Vec::new());
    let mut open = effect("DB_INSERT", &[], &[]);
    open.group_resources = vec![("t".to_string(), "Log".to_string())];
    entry.unsettled = vec![open];
    let mut labels = BTreeMap::new();
    let (cone, _) = cone_keys(&entry, &mut labels);
    assert_eq!(Vec::from_iter(cone), ["DB_INSERT|t|not-settled"]);
    assert_eq!(
        labels["DB_INSERT|t|not-settled"],
        "DB_INSERT Log (not settled)"
    );
}

/// ENG-1040: a row whose own call is ruled out is not counted as ruled out when all it may do is
/// not settled; with one more table, or of another kind, it is.
///
/// Break: count every `literal_unreachable` row.
#[test]
fn a_row_not_settled_is_not_counted_as_ruled_out() {
    use crate::engine::l5::digest_cli::tests::{effect, entry_with};
    let dead = |ty: &str, tables: &[&str], open: Option<&[&str]>| {
        let row = |ty: &str, tables: &[&str]| {
            let mut e = effect(ty, &[], &[]);
            e.group_resources = tables
                .iter()
                .map(|t| (t.to_string(), String::new()))
                .collect();
            e
        };
        let mut entry = entry_with(Vec::new());
        let mut e = row(ty, tables);
        e.literal_unreachable = true;
        entry.effects = vec![e];
        entry.unsettled = open.iter().map(|t| row("DB_INSERT", t)).collect();
        cone_keys(&entry, &mut BTreeMap::new()).1
    };
    assert_eq!(dead("DB_INSERT", &["t"], None), 1);
    assert_eq!(dead("DB_INSERT", &["t"], Some(&["t"])), 0);
    assert_eq!(dead("DB_INSERT", &["t", "u"], Some(&["t"])), 1);
    assert_eq!(dead("DB_MODIFY", &["t"], Some(&["t"])), 1);
    // A table that is not known, of a row that names none.
    assert_eq!(dead("DB_INSERT", &[], Some(&[])), 0);
}

/// Engine limits B2 (per-arm ids): `Work` is declared in two `#if` arms (arm A
/// inserts `IK A`, arm B, the second row, inserts `IK B` after a call), and
/// `Target` is called from both arms of `Caller`. A summary holds every arm's
/// own sites, each at its own line, and each caller at its own call's line.
/// Breaks: `own_keys` reads the routine's first row only -> arm B's write is
/// missing; `callers` looks the call up in the caller id's last row -> arm
/// A's caller line is the routine's declaration.
#[test]
fn a_two_arm_routine_summarizes_every_arm() {
    const SRC: &str = r#"
table 50380 "IK A"
{
    fields { field(1; "No."; Integer) { } }
}

table 50381 "IK B"
{
    fields { field(1; "No."; Integer) { } }
}

codeunit 50380 "IK Work"
{
    local procedure Touch()
    begin
    end;

#if A
    procedure Work()
    var
        A: Record "IK A";
    begin
        A.Insert();
    end;
#else
    procedure Work()
    var
        B: Record "IK B";
    begin
        Touch();
        B.Insert();
    end;
#endif

    procedure Target()
    begin
    end;

#if A
    procedure Caller()
    begin
        Target();
    end;
#else
    procedure Caller()
    begin
        Touch();
        Target();
    end;
#endif
}
"#;
    let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
        &[("src/T.al".to_string(), SRC.to_string())],
        "22222222-0000-0000-0000-0000000b2a10",
    );
    let rows = |name: &str| -> Vec<&crate::program::model::workspace::ModelRoutine> {
        m.workspace
            .routines
            .iter()
            .filter(|r| r.name == name)
            .collect()
    };
    let (work, caller) = (rows("Work"), rows("Caller"));
    assert_eq!((work.len(), caller.len()), (2, 2), "precondition: two arms");
    let rcx = crate::engine::l5::routine_rollup::RollupCx::new(&m, &[]);
    let names = Names::new(&m, &rcx);
    let s = summarize(&names, &work[0].stable_routine_id, None, None).expect("a summary");
    // 1-based lines of each arm's insert.
    let lines: BTreeSet<u32> = s
        .own
        .iter()
        .filter(|(k, _)| k.starts_with("write|"))
        .flat_map(|(_, v)| v.iter().map(|site| site.line))
        .collect();
    let want: BTreeSet<u32> = work
        .iter()
        .map(|r| r.record_operations[0].source_anchor.start_line + 1)
        .collect();
    assert_eq!(
        lines, want,
        "each arm's insert at its own line: {:?}",
        s.own
    );
    let target = rows("Target")[0];
    let t = summarize(&names, &target.stable_routine_id, None, None).expect("a summary");
    let got: BTreeSet<u32> = t.callers.first.iter().map(|c| c.line).collect();
    let want: BTreeSet<u32> = caller
        .iter()
        .map(|r| {
            r.call_sites
                .iter()
                .find(|c| c.callee_text.contains("Target"))
                .expect("precondition: the arm's call")
                .source_anchor
                .start_line
                + 1
        })
        .collect();
    assert_eq!(got, want, "each caller at its own call's line");
}

/// ENG-10: a used try call's refusal keys as its cone row does
/// (`error|error-implicit|write-in-try`, paired by `delta::cone_twin`), not as
/// a plain implicit error (`error|error-implicit|`), at the call's line.
/// Break: drop the `WRITE_IN_TRY` arm in `own_keys` -> the key reads
/// `error|error-implicit|`.
#[test]
fn two_labels_spelled_with_sharp_s_and_capital_sharp_s_have_two_keys() {
    // ENG-131 (sol): `Aẞ` and `Aß` are two labels to the compiler; `to_lowercase` keyed
    // `Error(Aẞ)` and `Error(Aß)` alike, hiding a switch between two messages.
    const SRC: &str = r#"
codeunit 50391 "IK Labels"
{
    procedure Caller(B: Boolean)
    var
        Aẞ: Label 'one';
        Aß: Label 'two';
    begin
        if B then
            Error(Aẞ)
        else
            Error(Aß);
    end;
}
"#;
    let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
        &[("src/L.al".to_string(), SRC.to_string())],
        "22222222-0000-0000-0000-0000000e1311",
    );
    let caller = m
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "Caller")
        .expect("Caller");
    let rcx = crate::engine::l5::routine_rollup::RollupCx::new(&m, &[]);
    let names = Names::new(&m, &rcx);
    let s = summarize(&names, &caller.stable_routine_id, None, None).expect("a summary");
    let labels: Vec<&String> = s.own.keys().filter(|k| k.contains("label:")).collect();
    assert_eq!(
        labels.len(),
        2,
        "two label keys: {:?}",
        s.own.keys().collect::<Vec<_>>()
    );
}

#[test]
fn a_try_calls_refusal_has_its_own_key() {
    const SRC: &str = r#"
table 50390 "IK T"
{
    fields { field(1; "No."; Integer) { } }
}

codeunit 50390 "IK Try"
{
    procedure Caller()
    var
        Ok: Boolean;
    begin
        Ok := TryInsert();
    end;

    [TryFunction]
    local procedure TryInsert()
    var
        T: Record "IK T";
    begin
        T.Insert();
    end;
}
"#;
    let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
        &[("src/T.al".to_string(), SRC.to_string())],
        "22222222-0000-0000-0000-0000000e1010",
    );
    let caller = m
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "Caller")
        .expect("Caller");
    let rcx = crate::engine::l5::routine_rollup::RollupCx::new(&m, &[]);
    let names = Names::new(&m, &rcx);
    let s = summarize(&names, &caller.stable_routine_id, None, None).expect("a summary");
    let lines: Vec<u32> = s
        .own
        .get("error|error-implicit|write-in-try")
        .unwrap_or_else(|| panic!("the refusal key: {:?}", s.own.keys().collect::<Vec<_>>()))
        .iter()
        .map(|site| site.line)
        .collect();
    assert_eq!(lines, vec![13], "at the try call's line");
}

/// ENG-482: a `Truncate` on a table with a delete-event subscriber keys as its
/// cone row does (`error|error-implicit|truncate-subscribed`, paired by
/// `delta::cone_twin`), not as a plain implicit error, at the operation's line.
#[test]
fn a_truncate_error_has_its_own_key() {
    const SRC: &str = r#"
table 50482 "IK Trunc"
{
    fields { field(1; "No."; Integer) { } }
}

codeunit 50482 "IK Trunc Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"IK Trunc", 'OnAfterDeleteEvent', '', false, false)]
    local procedure AfterDelete(var Rec: Record "IK Trunc"; RunTrigger: Boolean)
    begin
    end;

    procedure Caller()
    var
        T: Record "IK Trunc";
    begin
        T.Truncate();
    end;
}
"#;
    let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
        &[("src/T.al".to_string(), SRC.to_string())],
        "22222222-0000-0000-0000-0000000e4820",
    );
    let caller = m
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "Caller")
        .expect("Caller");
    let rcx = crate::engine::l5::routine_rollup::RollupCx::new(&m, &[]);
    let names = Names::new(&m, &rcx);
    let s = summarize(&names, &caller.stable_routine_id, None, None).expect("a summary");
    let lines: Vec<u32> = s
        .own
        .get("error|error-implicit|truncate-subscribed")
        .unwrap_or_else(|| panic!("the truncate key: {:?}", s.own.keys().collect::<Vec<_>>()))
        .iter()
        .map(|site| site.line)
        .collect();
    assert_eq!(lines, vec![18], "at the Truncate's line");
}
