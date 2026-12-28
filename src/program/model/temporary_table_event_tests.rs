//! ENG-1092: a subscriber that exits first thing for a temporary record gets no edge from an operation on
//! a `local` procedure's `var` parameter that every caller hands one (`drop_events_of_temporary_params`).

use super::*;

/// Whether `Fill`'s `Insert` keeps its edge to `sub`, the subscriber of the table's insert event, where
/// `code` is the codeunit's other code.
fn runs(sub: &str, fill: &str, code: &str) -> bool {
    let buffer = format!(
        r#"codeunit 50900 "TP Buffer"
{{
    {fill}(var Rec: Record "TP Row" temporary; A: Integer)
    begin
        Rec.Insert();
    end;

    local procedure Quiet(var Rec: Record "TP Row" temporary; A: Integer)
    begin
    end;

{code}
}}
"#
    );
    let rest = format!(
        r#"table 50900 "TP Row"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}
codeunit 50901 "TP Sub"
{{
    [EventSubscriber(ObjectType::Table, Database::"TP Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsert(var Rec: Record "TP Row"; RunTrigger: Boolean)
    begin
{sub}
        Commit();
    end;
}}
"#
    );
    let m = assemble_and_resolve_inline_program(
        &[
            ("Buffer.al".to_string(), buffer),
            ("Rest.al".to_string(), rest),
        ],
        "22222222-0000-0000-0000-000000109201",
    );
    let routines = &m.workspace.routines;
    let fill = routines.iter().find(|r| r.name == "Fill").expect("Fill");
    assert_eq!(fill.record_operations.len(), 1, "its Insert");
    let mut edges = m.calls.kept_edges().iter();
    edges.any(|e| e.from == fill.id && e.dispatch_kind == DispatchKind::TableEvent)
}

/// A procedure `head` with a stored and a temporary record.
fn proc(head: &str, body: &str) -> String {
    format!(
        "    {head}\n    var\n        Row: Record \"TP Row\";\n        TempRow: Record \"TP Row\" temporary;\n        Ref: RecordRef;\n        V: Variant;\n    begin\n{body}\n    end;\n\n"
    )
}

const GUARD: &str = "        if Rec.IsTemporary() then\n            exit;";
const LOCAL: &str = "local procedure Fill";

/// Breaks: without `local` in `unseen`, "through a procedure others may call" fails; without
/// `unresolved.may_call`, the unresolved and both `#if` rows; without `may_have_unseen_caller`, "lost code";
/// without `from_split`, "a caller split by `#if`"; without the subscriber's exit, the last two; with
/// "contains `TEMPORARY`" for "is only that", "one of each" and every row with a second, doubtful caller.
#[test]
fn an_edge_goes_only_when_every_caller_hands_over_a_temporary_record() {
    let go = |body: &str| proc("procedure Go()", body);
    let temp = go("Fill(TempRow, 1);");
    let with = |more: &str| format!("{temp}{more}");
    let step = |head: &str| {
        format!(
            "    {head} Step(var Rec: Record \"TP Row\" temporary)\n    begin\n        Fill(Rec, 1);\n    end;\n\n"
        )
    };
    let lost = format!(
        "    [IntegrationEvent(\n#if OLD\n    false, false\n#else\n    true, false\n#endif\n{}",
        proc("procedure Lost()", "Fill(Row, 1);")
    );
    // The shape al-sem reads as one call (`cli_if_inside_call`), beside a caller it proves.
    let picks = |a: &str, b: &str| {
        with(&proc(
            "procedure Two()",
            &format!("#if CLEAN\n{a}(Row,\n#else\n{b}(Row,\n#endif\n1);"),
        ))
    };
    let gone = [
        ("one caller", temp.clone()),
        (
            "two callers",
            with(&proc("procedure Two()", "Fill(TempRow, 1);")),
        ),
        (
            "through another local procedure",
            format!("{}{}", go("Step(TempRow);"), step("local procedure")),
        ),
    ];
    let mut wrong: Vec<&str> = Vec::new();
    wrong.extend((gone.iter().filter(|(_, c)| runs(GUARD, LOCAL, c))).map(|(n, _)| *n));
    let kept = [
        ("a stored record", go("Fill(Row, 1);")),
        (
            "one of each",
            with(&proc("procedure Two()", "Fill(Row, 1);")),
        ),
        (
            "a stored record it copied to",
            go("Row := TempRow;\nFill(Row, 1);"),
        ),
        (
            "a stored record after Copy",
            go("Row.Copy(TempRow);\nFill(Row, 1);"),
        ),
        (
            "a record from a RecordRef",
            go("Ref.GetTable(TempRow);\nRef.SetTable(Row);\nFill(Row, 1);"),
        ),
        ("a Variant", go("V := TempRow;\nFill(V, 1);")),
        ("nobody calls it", String::new()),
        ("nobody calls its caller", step("local procedure")),
        (
            "through a procedure others may call",
            format!("{}{}", go("Step(TempRow);"), step("procedure")),
        ),
        (
            "a call that does not resolve",
            with(&proc("procedure Two()", "Missing.Fill(Row, 1);")),
        ),
        ("an `#if` picks the callee, first", picks("Fill", "Quiet")),
        ("an `#if` picks the callee, last", picks("Quiet", "Fill")),
        (
            "ENG-581: a call in the arm of an `#if` that is not read",
            with(&proc(
                "procedure Two()",
                "A := 1 +\n#if CLEAN\n1\n#else\nFill(Row, 1)\n#endif\n;",
            )),
        ),
        (
            "a call in an array's second index",
            with(&proc("procedure Two()", "A := M[1, Fill(Row, 1)];")),
        ),
        ("lost code", with(&lost)),
        (
            "a caller split by `#if`",
            go(
                "#if CLEAN\nif Row.IsEmpty() then begin\n#else\nif Row.FindFirst() then begin\n#endif\nFill(TempRow, 1);\nend;",
            ),
        ),
        (
            "a body not read whole",
            with(&proc(
                "procedure Two()",
                "Fill(Row, 1);\nif then ) begin := ;",
            )),
        ),
    ];
    wrong.extend((kept.iter().filter(|(_, c)| !runs(GUARD, LOCAL, c))).map(|(n, _)| *n));
    let one_arm = format!("#if CLEAN\n{GUARD}\n#endif");
    let others = [
        ("another object may call it", GUARD, "procedure Fill"),
        ("a subscriber without the guard", "", LOCAL),
        ("a guard in one build only", &one_arm, LOCAL),
    ];
    wrong.extend((others.iter().filter(|(_, s, f)| !runs(s, f, &temp))).map(|(n, ..)| *n));
    assert!(wrong.is_empty(), "wrong rows: {wrong:#?}");
}

/// ENG-1227: where some build hands the subscriber a copy, its edge stays and names it, beside one open edge
/// for the operation. Who may run there is told only when nothing else is open there: the second round has
/// the open edge already, as a table whose code isn't loaded gives one.
#[test]
fn an_opened_table_event_names_its_subscriber_and_hides_no_other_doubt() {
    let code = r#"table 50900 "TP Row" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }
codeunit 50901 "TP Sub"
{
    procedure Go() var R: Record "TP Row" temporary; begin R.Insert(); end;
    [EventSubscriber(ObjectType::Table, Database::"TP Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure Hears(
#if not X
        var Rec: Record "TP Row"
#else
        Rec: Record "TP Row"
#endif
    ) begin Rec.Modify(); end;
}
"#;
    let mut m = assemble_and_resolve_inline_program(
        &[("Rows.al".to_string(), code.to_string())],
        "22222222-0000-0000-0000-000000122701",
    );
    let id = |n: &str| {
        let r = m.workspace.routines.iter().find(|r| r.name == n);
        r.expect(n).id.clone()
    };
    let hears = id("Hears");
    let table_event = |e: &&CallEdge| e.dispatch_kind == DispatchKind::TableEvent;
    let look = |m: &crate::program::model::workspace::Model| {
        let mut events = m.calls.kept_edges().iter().filter(table_event);
        let e = events.next().expect("the event keeps its edge");
        assert!(events.next().is_none());
        let named = match &e.target {
            CallTarget::OneOf { ids, .. } => ids.clone(),
            other => panic!("not opened: {other:?}"),
        };
        let edges = m.calls.kept_edges().iter();
        let open = edges.filter(|o| o.operation_id == e.operation_id && !table_event(o));
        let told = m.calls.platform_sites.opened_subscribers(&e.operation_id);
        (named, open.count(), told.to_vec())
    };
    assert_eq!(look(&m), (vec![hears.clone()], 1, vec![hears.clone()]));
    let calls = std::sync::Arc::make_mut(&mut m.calls);
    for e in calls.edges_mut() {
        if e.dispatch_kind == DispatchKind::TableEvent {
            e.target = CallTarget::One(hears.clone());
        }
    }
    open_handovers_to_copies(&mut m);
    assert_eq!(look(&m), (vec![hears], 1, vec![]));
}
