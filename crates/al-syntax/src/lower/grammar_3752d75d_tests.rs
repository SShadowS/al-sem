//! GRM-06: what tree-sitter-al `main` 3752d75d (PRs #53-#55, package still v5.4.0)
//! lets the lowerer read. Every shape here was an ERROR or a wrong association on
//! 88bb6871: an attribute cut by `#if` through its brackets (#52), a namespace-
//! qualified or numeric part source (#49, #51), a namespace-qualified name after
//! `Database::` and the other object-type prefixes (#48, #50).
//!
//! DISCRIMINATIONS (2026-12-14), each red with the break, green restored: see each test.

use crate::ir::{AlFile, ExprId, ExprKind, Literal, ParseStatus, RoutineDecl};
use crate::parse;

fn routine<'a>(af: &'a AlFile, name: &str) -> &'a RoutineDecl {
    af.objects
        .iter()
        .flat_map(|o| &o.routines)
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("routine {name}"))
}

fn text_literal(af: &AlFile, e: ExprId) -> String {
    match &af.ir.expr(e).kind {
        ExprKind::Literal(Literal::Text(t)) => t.clone(),
        k => panic!("not a text literal: {k:?}"),
    }
}

fn split_issues(af: &AlFile) -> usize {
    af.issues
        .iter()
        .filter(|i| i.message.contains("attribute cut by `#if`"))
        .count()
}

/// An attribute whose `)]` is in every arm (#52's first example, tail form after the
/// shared `[Name(`), and one whose arms open it and a shared tail closes it (head
/// form): each routine keeps its attribute, read as the FIRST arm a build can take
/// (the policy of an `#if` group among the arguments), conditional, with one
/// `SyntaxIssue` per split attribute. The procedure after each is not lost.
///
/// DISCRIMINATIONS: `PreprocSplitAttribute` removed from `collect_routines`' attribute
/// arm -> "OnA's attribute" 0, not 1; `split_attribute_arm` taking the LAST live arm
/// (no `run.join`: a join after the first arm's rules out every later one, so a
/// `.filter(join).last()` break still reads the first, measured green) -> `OnA`'s
/// arguments `[true, true]`; `|| split` dropped from the selection -> `OnA`'s
/// attribute not conditional.
#[test]
fn a_split_attribute_reads_the_first_arm() {
    let af = parse(
        "codeunit 50100 \"Sample\"\n{\n    [IntegrationEvent(\n#if OLD\n    false, false)]\n#else\n    true, true)]\n#endif\n    procedure OnA()\n    begin\n    end;\n\n#if OLD\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"A\",\n#else\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"B\",\n#endif\n        'OnA', '', false, false)]\n    procedure Sub()\n    begin\n    end;\n\n    procedure After()\n    begin\n    end;\n}\n",
    );
    assert_eq!(af.parse_status, ParseStatus::Clean);
    let on_a = routine(&af, "OnA");
    assert_eq!(on_a.attributes_parsed.len(), 1, "OnA's attribute");
    let a = &on_a.attributes_parsed[0];
    assert_eq!(a.name, "IntegrationEvent");
    assert!(a.conditional, "a split attribute is conditional");
    let bools: Vec<bool> = a
        .args
        .iter()
        .map(|e| match &af.ir.expr(*e).kind {
            ExprKind::Literal(Literal::Bool(b)) => *b,
            k => panic!("not a bool: {k:?}"),
        })
        .collect();
    assert_eq!(bools, vec![false, false], "the #if arm's arguments");

    let sub = routine(&af, "Sub");
    assert_eq!(sub.attributes_parsed.len(), 1, "Sub's attribute");
    let s = &sub.attributes_parsed[0];
    assert_eq!(s.name, "EventSubscriber");
    assert!(s.conditional);
    assert_eq!(s.args.len(), 6, "the arm's two and the shared tail's four");
    assert!(
        matches!(&af.ir.expr(s.args[1]).kind, ExprKind::DatabaseReference(t, None) if t == "Codeunit::\"A\""),
        "the #if arm's publisher"
    );
    assert_eq!(text_literal(&af, s.args[2]), "'OnA'");

    routine(&af, "After");
    assert_eq!(split_issues(&af), 2, "one per split attribute");
}

/// A shared head with arguments before the cut (`[Name(a, b,` then `#if`): the
/// lead list's arguments come first, then the arm's, in order.
///
/// DISCRIMINATION: `attribute_arg_selection` skipping a split's first list (the
/// shared lead before `#if`) -> 4 arguments, not 6.
#[test]
fn a_split_attribute_keeps_the_shared_arguments_first() {
    let af = parse(
        "codeunit 50101 \"Sample 2\"\n{\n    [EventSubscriber(ObjectType::Table, Database::\"T\",\n#if OLD\n        'OnAfterInsertEvent', '', false, false)]\n#else\n        'OnAfterModifyEvent', '', false, false)]\n#endif\n    procedure Sub()\n    begin\n    end;\n}\n",
    );
    assert_eq!(af.parse_status, ParseStatus::Clean);
    let s = &routine(&af, "Sub").attributes_parsed[0];
    assert_eq!(s.args.len(), 6);
    assert!(
        matches!(&af.ir.expr(s.args[1]).kind, ExprKind::DatabaseReference(t, None) if t == "Database::\"T\"")
    );
    assert_eq!(text_literal(&af, s.args[2]), "'OnAfterInsertEvent'");
}

/// A namespace-qualified name after an object-type prefix is one reference whose
/// text keeps the last segment as written, so every reader that splits at `::` reads
/// the object's own name; the segments before it are kept as its namespace.
///
/// DISCRIMINATION: `database_reference_text` returning the node's whole text ->
/// `Database::KA.T`, `Database::"A"."B"."T"`, `Codeunit::KA.X`.
#[test]
fn a_qualified_database_reference_reads_its_last_segment_and_namespace() {
    let af = parse(
        "codeunit 50102 U\n{\n    procedure G()\n    var\n        N: Integer;\n    begin\n        N := Database::KA.T;\n        N := Database::\"A\".\"B\".\"T\";\n        Codeunit.Run(Codeunit::KA.X);\n        N := Database::Customer;\n        N := Database::KA.\n#pragma warning disable\nKB.T;\n    end;\n}\n",
    );
    assert_eq!(af.parse_status, ParseStatus::Clean);
    let refs: Vec<(&str, Option<&str>)> = af
        .ir
        .iter_exprs()
        .filter_map(|e| match &e.kind {
            ExprKind::DatabaseReference(t, n) => {
                Some((t.as_str(), n.as_ref().map(|n| n.0.as_str())))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        refs,
        vec![
            ("Database::T", Some("KA")),
            ("Database::\"T\"", Some("A.B")),
            ("Codeunit::X", Some("KA")),
            ("Database::Customer", None),
            ("Database::T", Some("KA.KB")),
        ]
    );
}

/// A part's source page namespace-qualified (#49) names the page by its last
/// segment and keeps the namespace; by number (#51) it stays the number. The table after the page is no
/// longer swallowed.
///
/// DISCRIMINATION: `collect_page_controls` reading the source with `ident_text`
/// -> the qualified part's target is `KA.P`.
#[test]
fn a_qualified_or_numeric_part_source_names_its_page() {
    let af = parse(
        "page 50163 \"P Host\"\n{\n    layout\n    {\n        area(Content)\n        {\n            part(Sub; KA.P) { }\n            part(\"Sub 2\"; 50162) { }\n        }\n    }\n}\n\ntable 50164 \"T Next\"\n{\n    fields { field(1; Id; Code[10]) { } }\n}\n",
    );
    assert_eq!(af.parse_status, ParseStatus::Clean);
    let targets: Vec<(&str, Option<&str>)> = af.objects[0]
        .page_controls
        .iter()
        .map(|c| (c.target.as_str(), c.target_namespace.as_deref()))
        .collect();
    assert_eq!(targets, vec![("P", Some("KA")), ("50162", None)]);
    assert_eq!(af.objects.len(), 2, "the table after the page");
}

/// ENG-828: a page extension's layout `modify()` that writes `Visible` is listed as a
/// `visibleoverride` of that control; one that writes no `Visible` is not.
#[test]
fn a_modify_that_writes_visible_is_an_override() {
    let af = parse(
        "pageextension 50166 \"P Vis X\" extends \"P Vis\"\n{\n    layout\n    {\n        modify(A)\n        {\n            Visible = ShowIt;\n        }\n        modify(\"B 2\")\n        {\n            Caption = 'B';\n        }\n    }\n    var\n        ShowIt: Boolean;\n}\n",
    );
    assert_eq!(af.parse_status, ParseStatus::Clean);
    let got: Vec<(&str, &str)> = af.objects[0]
        .page_controls
        .iter()
        .map(|c| (c.name.as_str(), c.kind.as_str()))
        .collect();
    assert_eq!(got, vec![("A", "visibleoverride")]);
}

/// ENG-828: a part is hidden only when `Visible = false` in every build; a `Visible`
/// expression, `Visible = true`, a `#if`-only `Visible = false` and no `Visible` are not.
#[test]
fn a_part_with_visible_false_is_hidden() {
    let af = parse(
        "page 50165 \"P Vis\"\n{\n    layout\n    {\n        area(Content)\n        {\n            part(A; P1) { Visible = false; }\n            part(B; P2) { Visible = Show; }\n            part(C; P3) { Visible = true; }\n            part(D; P4)\n            {\n#if X\n                Visible = false;\n#endif\n            }\n            part(E; P5) { ApplicationArea = All; }\n        }\n    }\n    var\n        Show: Boolean;\n}\n",
    );
    assert_eq!(af.parse_status, ParseStatus::Clean);
    let hidden: Vec<(&str, bool)> = af.objects[0]
        .page_controls
        .iter()
        .map(|c| (c.name.as_str(), c.hidden))
        .collect();
    assert_eq!(
        hidden,
        vec![
            ("A", true),
            ("B", false),
            ("C", false),
            ("D", false),
            ("E", false)
        ]
    );
}
