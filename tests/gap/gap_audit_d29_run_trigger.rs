//! d29 reads the event's name in every spelling, and `RunTrigger = false` is no excuse
//! on a table's own events (ENG-1086).
//!
//! `Modify(false)` skips the table's triggers but not its events: BC raises
//! `OnBefore`/`OnAfterModifyEvent` with `false`, `true` and no argument alike, and the
//! delete events too (measured, TLS-50's RunTrigger probe). An event the table declares
//! and raises from its trigger is not raised then.
//!
//! Drives the REAL detector over inline AL workspaces (mirrors
//! `tests/gap_audit_d2_guards.rs`).

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-00000d29abcd";

const TABLE_SRC: &str = r#"
table 50190 "D29 Item"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Description; Text[100]) { }
    }
    keys { key(PK; "No.") { } }

    trigger OnModify()
    begin
        OnAfterModifyItem(Rec);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnAfterModifyItem(var Rec: Record "D29 Item")
    begin
    end;
}
"#;

/// The lines of d29's findings (0-based) in a codeunit with these members.
fn lines(members: &str) -> Vec<u32> {
    let files = [
        ("src/Table.al".to_string(), TABLE_SRC.to_string()),
        (
            "src/Sub.al".to_string(),
            format!("codeunit 50190 \"D29 Sub\"\n{{\n{members}\n}}\n"),
        ),
    ];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);
    let detectors: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == "d29-subscriber-modify-on-event-record")
        .collect();
    assert_eq!(detectors.len(), 1);
    let mut lines: Vec<_> = run_detectors(&resolved, &detectors)
        .findings
        .iter()
        .map(|f| f.primary_location.start_line)
        .collect();
    lines.sort_unstable(); // findings come in id order
    lines
}

/// The number of findings on one subscriber with this event name (as the attribute
/// writes it) and body.
fn findings(event: &str, body: &str) -> usize {
    lines(&format!(
        r#"[EventSubscriber(ObjectType::Table, Database::"D29 Item", {event}, '', false, false)]
local procedure OnItemEvent(var Rec: Record "D29 Item")
begin
    {body}
end;"#
    ))
    .len()
}

#[test]
fn every_run_trigger_argument_fires_on_a_table_event() {
    for body in [
        "Rec.Modify();",
        "Rec.Modify(true);",
        "Rec.Modify(false);",
        "Rec.ModifyAll(Description, 'x', false);",
    ] {
        assert_eq!(findings("'OnAfterModifyEvent'", body), 1, "{body}");
    }
    for body in [
        "Rec.Delete();",
        "Rec.Delete(false);",
        "Rec.DeleteAll(false);",
    ] {
        assert_eq!(findings("'OnBeforeDeleteEvent'", body), 1, "{body}");
    }
}

/// The table raises this one from its `OnModify`, which `false` skips.
#[test]
fn run_trigger_false_is_safe_on_a_declared_event() {
    assert_eq!(findings("'OnAfterModifyItem'", "Rec.Modify(true);"), 1);
    assert_eq!(findings("'OnAfterModifyItem'", "Rec.Modify(false);"), 0);
    assert_eq!(findings("OnAfterModifyItem", "Rec.Modify(false);"), 0);
}

#[test]
fn every_spelling_of_the_event_name_fires() {
    for event in [
        "'OnAfterModifyEvent'",
        "OnAfterModifyEvent",
        "\"OnAfterModifyEvent\"",
    ] {
        assert_eq!(findings(event, "Rec.Modify();"), 1, "{event}");
    }
}

/// Control: another event, without quotes, stays silent.
#[test]
fn another_event_without_quotes_is_silent() {
    assert_eq!(findings("OnAfterInsertEvent", "Rec.Modify();"), 0);
}

/// One procedure whose `#if` arms hold different attributes: every event counts, in
/// either order, and a call gives one finding.
#[test]
fn every_event_of_one_procedure_counts() {
    let both = |first: &str, second: &str, body: &str| {
        let attribute = |event: &str| {
            format!(
                r#"[EventSubscriber(ObjectType::Table, Database::"D29 Item", '{event}', '', false, false)]"#
            )
        };
        lines(&format!(
            r#"#if A
{}
#else
{}
#endif
local procedure OnItemEvent(var Rec: Record "D29 Item")
begin
    {body}
end;"#,
            attribute(first),
            attribute(second)
        ))
        .len()
    };
    let (table, declared, insert) = (
        "OnAfterModifyEvent",
        "OnAfterModifyItem",
        "OnAfterInsertEvent",
    );
    assert_eq!(both(insert, table, "Rec.Modify();"), 1);
    assert_eq!(both(table, insert, "Rec.Modify();"), 1);
    // `false` helps in the build with the declared event only.
    assert_eq!(both(table, declared, "Rec.Modify(false);"), 1);
    assert_eq!(both(declared, table, "Rec.Modify(false);"), 1);
    assert_eq!(both(declared, insert, "Rec.Modify(false);"), 0);
}

/// Two `#if` arms that are each a whole procedure: each is judged by its own attribute.
#[test]
fn an_if_arm_is_judged_by_its_own_event() {
    let arm = |event: &str, body: &str| {
        format!(
            r#"[EventSubscriber(ObjectType::Table, Database::"D29 Item", '{event}', '', false, false)]
local procedure OnItemEvent(var Rec: Record "D29 Item")
begin
    {body}
end;"#
        )
    };
    let insert = arm("OnAfterInsertEvent", "Rec.Modify();");
    let modify = arm("OnAfterModifyEvent", "Rec.Modify();");
    // Line 0 is the codeunit's, so the bodies are on lines 6 and 12.
    let arms = |a: &str, b: &str| lines(&format!("#if A\n{a}\n#else\n{b}\n#endif"));
    assert_eq!(arms(&insert, &modify), [12]);
    assert_eq!(arms(&modify, &modify), [6, 12]);
}
