//! ENG-312: which routines an expression outside a routine may call. The rows follow what
//! alc 18.0.41 binds (probed 2026-12-20).

use crate::lsp::snapshot::LspSnapshot;
use crate::program::resolve::full::OnDuplicate;

/// `Object.Routine` of every marked routine, sorted.
fn marked(source: &str) -> Vec<String> {
    routines_where(source, "", |snap, r| snap.expression_may_call(&r.id))
}

/// `Object.Routine` of every routine of `source` that `is_it` accepts, sorted. `deps`: the manifest's
/// dependencies, none of which is there.
fn routines_where(
    source: &str,
    deps: &str,
    is_it: impl Fn(&LspSnapshot, &crate::program::node_extract::RoutineNode) -> bool,
) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        format!(
            r#"{{"id":"e3120000-0000-4000-8000-000000000001","name":"E","publisher":"p","version":"1.0.0.0","dependencies":[{deps}]}}"#
        ),
    )
    .unwrap();
    for (i, file) in source.split("// NEXT FILE\n").enumerate() {
        std::fs::write(dir.path().join(format!("{i}.al")), file).unwrap();
    }
    let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build");
    let mut out: Vec<String> = snap
        .graph
        .routines
        .iter()
        .filter(|r| is_it(&snap, r))
        .map(|r| {
            let object = snap.graph.object(&r.id.object).expect("its object");
            format!("{}.{}", object.name, r.name)
        })
        .collect();
    out.sort();
    out
}

/// The source table, another table, and a codeunit: every routine a row below may mean,
/// and one beside it that it may not.
const SHARED: &str = r#"
table 50100 Src
{
    fields { field(1; "No."; Code[20]) { } field(2; Both; Integer) { } }
    procedure Both(): Integer begin end;
    procedure OfTable(): Text begin end;
    local procedure LocalOfTable(): Text begin end;
    procedure Takes(I: Integer): Text begin end;
}
tableextension 50101 SrcExt extends Src { procedure OfTableExt(): Text begin end; }
table 50102 Other { fields { field(1; A; Integer) { } } procedure OfTable(): Text begin end; }
codeunit 50103 Helper
{
    procedure Help(): Text begin end;
    local procedure Hidden(): Text begin end;
    procedure Unused(): Text begin end;
}
codeunit 50104 Twin { procedure Help(): Text begin end; }
"#;

fn page(head: &str, body: &str) -> String {
    format!(
        "{SHARED}
page 50110 Pg
{{
    SourceTable = Src;
    {head}
    layout {{ area(Content) {{ {body} }} }}
    var H: Codeunit Helper;
    local procedure Own(): Text begin end;
    procedure NotCalled(): Text begin end;
}}"
    )
}

#[test]
fn a_bare_name_means_the_object_or_its_source_table() {
    for (source, want) in [
        // A `local` routine of the page itself, with and without parentheses.
        ("Own()", "Pg.Own"),
        ("Own", "Pg.Own"),
        ("OfTable()", "Src.OfTable"),
        ("OfTableExt()", "SrcExt.OfTableExt"),
        // A field and a procedure of one name: alc takes the procedure.
        ("Both", "Src.Both"),
        ("Rec.Both", "Src.Both"),
        ("Rec.OfTable()", "Src.OfTable"),
        ("this.Own()", "Pg.Own"),
        ("H.Help()", "Helper.Help"),
        ("Takes(1)", "Src.Takes"),
    ] {
        assert_eq!(
            marked(&page("", &format!("field(F; {source}) {{ }}"))),
            [want],
            "{source}"
        );
    }
    for source in [
        "Rec.\"No.\"",
        // Another table's, or its own object's `local` routine, is out of reach.
        "LocalOfTable()",
        "H.Hidden()",
        "this.OfTable()",
        // Without parentheses only a routine without parameters is meant.
        "Takes",
        // alc 18.0.41 refuses these (AL0161).
        "CurrPage.Own()",
    ] {
        assert!(
            marked(&page("", &format!("field(F; {source}) {{ }}"))).is_empty(),
            "{source}"
        );
    }
}

/// ENG-1259: only where nothing else can be meant, no build lacks the call and nothing runs before it.
///
/// DISCRIMINATION: each condition of `sure` alone, by the row that names it.
#[test]
fn a_field_surely_calls_a_routine_of_its_own_page() {
    let sure = |source: &str, deps: &str| {
        routines_where(source, deps, |snap, r| {
            snap.expression_callers.sure_call(&r.id).is_some()
        })
    };
    let field = |source: &str| page("", &format!("field(F; {source}) {{ }}"));
    for source in ["Own()", "Own", "this.Own()", "Own() + Format(Rec.\"No.\")"] {
        assert_eq!(sure(&field(source), ""), ["Pg.Own"], "{source}");
    }
    let own = |name: &str| field("OfTable()").replace("NotCalled()", name);
    let extension = |base: &str| {
        format!(
            "pageextension 50112 Ext extends {base}\n{{\n    layout {{ addlast(Content) {{ field(G; OfExt()) {{ }} }} }}\n    local procedure OfExt(): Text begin end;\n}}\n"
        )
    };
    let report = "report 50113 Rep
{
    dataset { dataitem(D; Src) { column(C; OfRep()) { } } }
    local procedure OfRep(): Text begin end;
}";
    let two_pages = format!("{SHARED}page 50110 Pg {{ }}\npage 50111 Pg2 {{ }}\n");
    assert_eq!(
        sure(&format!("{two_pages}{}", extension("Pg")), ""),
        ["Ext.OfExt"]
    );
    // ENG-1283.
    assert_eq!(sure(&format!("{SHARED}{report}"), ""), ["Rep.OfRep"]);
    let caption = page("DataCaptionExpression = Own();", "");
    assert_eq!(sure(&caption, ""), ["Pg.Own"]);
    for (why, source) in [
        ("another call may check first", field("NotCalled() + Own()")),
        (
            "a call it can't place may check first",
            field("H.Get().Help() + Own()"),
        ),
        (
            "not in every build",
            page("", "\n#if A\nfield(F; Own()) { }\n#endif\n"),
        ),
        (
            "a property",
            page("", "field(F; Rec.\"No.\") { Visible = Own() = ''; }"),
        ),
        ("the table's procedure wins", own("OfTable()")),
        (
            "two overloads",
            field("Own()").replace("NotCalled()", "Own(I: Integer)"),
        ),
        ("not its arguments", field("Own(1)")),
        ("another object's", field("H.Help()")),
        ("its table's", field("OfTableExt()")),
        (
            "another page of its kind",
            field("P.NotCalled()").replace("var H:", "var P: Page Pg; H:"),
        ),
        (
            "a table it doesn't know",
            field("Own()").replace("SourceTable = Src", "SourceTable = Gone"),
        ),
        (
            "a base that a build changes",
            format!(
                "{two_pages}#if A\n{}#else\n{}#endif\n",
                extension("Pg"),
                extension("Pg2")
            ),
        ),
        (
            "another call in the caption",
            page("DataCaptionExpression = NotCalled() + Own();", ""),
        ),
        ("another caption", page("Caption = Own();", "")),
        (
            "a part's, which may not be shown",
            page("", "part(Sub; Pg) { DataCaptionExpression = Own(); }"),
        ),
        (
            "a request page's field",
            format!("{SHARED}{report}").replace(
                "    local procedure",
                "    requestpage { layout { area(Content) { field(F; OnlyAsked()) { } } } }\n    local procedure OnlyAsked(): Text begin end;\n    local procedure",
            )
            .replace("OfRep()) { }", "Src.\"No.\") { }"),
        ),
    ] {
        assert!(!marked(&source).is_empty(), "precondition: {why}");
        assert_eq!(sure(&source, ""), [""; 0], "{why}");
    }
    let gone = r#"{"id":"e3120000-0000-4000-8000-0000000000d9","name":"Gone","publisher":"p","version":"1.0.0.0"}"#;
    // An app that isn't loaded: it can't extend this app's table, but may have one of its name.
    let own = field("Own()");
    assert_eq!(sure(&own, gone), ["Pg.Own"]);
    // In a file with a namespace it may mean that one, but for a table of the same namespace.
    let named = format!("namespace A.B;\n{own}");
    assert_eq!(sure(&named, gone), ["Pg.Own"]);
    let elsewhere = own.replacen(
        SHARED,
        &format!("namespace C.D;\n{SHARED}// NEXT FILE\nnamespace A.B;\nusing C.D;\n"),
        1,
    );
    assert_eq!(sure(&elsewhere, ""), ["Pg.Own"]);
    assert_eq!(sure(&elsewhere, gone), [""; 0]);
}

#[test]
fn a_receiver_al_sem_cannot_type_means_every_routine_of_the_name() {
    // A part's page, a call's result: not a `local` one.
    for source in ["CurrPage.Lines.Page.Help()", "H.Get().Help()"] {
        assert_eq!(
            marked(&page("", &format!("field(F; {source}) {{ }}"))),
            ["Helper.Help", "Twin.Help"],
            "{source}"
        );
    }
    assert!(
        marked(&page("", "field(F; CurrPage.Lines.Page.Hidden()) { }")).is_empty(),
        "a `local` routine of another object"
    );
}

#[test]
fn every_place_is_read() {
    for (head, body) in [
        ("DataCaptionExpression = Own();", ""),
        ("", "field(F; Rec.\"No.\") { Visible = Own() = ''; }"),
        ("", "group(G) { Editable = Own() = ''; }"),
        ("", "part(Sub; Pg) { Enabled = Own() = ''; }"),
    ] {
        assert_eq!(marked(&page(head, body)), ["Pg.Own"], "{head}{body}");
    }
    let action = page("", "").replace(
        "    var H:",
        "    actions { area(Processing) { action(Do) { Enabled = Own() = ''; } } }\n    var H:",
    );
    assert_eq!(marked(&action), ["Pg.Own"]);
    // Code in a trigger is a call site, not this.
    assert!(
        marked(&page(
            "",
            "field(F; Rec.\"No.\") { trigger OnValidate() begin Own(); end; }"
        ))
        .is_empty()
    );
    let table = "table 50120 Tab
{
    fields { field(1; A; Integer) { CaptionClass = Cap(1); } }
    local procedure Cap(I: Integer): Text begin end;
}";
    assert_eq!(marked(table), ["Tab.Cap"]);
}

#[test]
fn extensions_see_the_base_and_its_other_extensions() {
    let with = |source: &str| {
        format!(
            "{}
pageextension 50111 E1 extends Pg {{ procedure OfSibling(): Text begin end; }}
pageextension 50112 E2 extends Pg
{{
    layout {{ modify(F) {{ Visible = {source} = ''; }} }}
    local procedure OwnOfE2(): Text begin end;
}}",
            page("", "field(F; Rec.\"No.\") { }")
        )
    };
    for (source, want) in [
        ("NotCalled()", "Pg.NotCalled"),
        ("OfSibling()", "E1.OfSibling"),
        ("OwnOfE2()", "E2.OwnOfE2"),
        ("OfTable()", "Src.OfTable"),
    ] {
        assert_eq!(marked(&with(source)), [want], "{source}");
    }
    assert!(
        marked(&with("Own()")).is_empty(),
        "the base's `local` (AL0161)"
    );
}

/// A dependency's page calls its own `Help.Label()`. A build that reads no dependency tree
/// (`LIGHT`, the LSP) shares its tier with `ON_DEMAND` (`--low-mem`): built first, it must
/// not leave its empty answer in the tier's cell. `FULL` and `ON_DEMAND` mark the routine.
#[test]
fn a_build_without_trees_leaves_the_dependency_marks_to_the_next() {
    use crate::engine::deps::app_package_zip::test_apps;
    use crate::program::dep_cache::DepCache;
    use crate::program::profile::BuildProfile;
    use crate::program::resolve::full::build_context_with;
    use crate::snapshot::DependencySource;
    const DEP: &str = "e3120000-0000-4000-8000-0000000000d1";
    let dir = tempfile::tempdir().unwrap();
    let packages = dir.path().join(".alpackages");
    std::fs::create_dir_all(&packages).unwrap();
    let page = "page 50200 DepPage\n{\n    layout { area(Content) { field(F; H.Label()) { } } }\n    var H: Codeunit DepHelp;\n}\n";
    let help = "codeunit 50201 DepHelp\n{\n    procedure Label(): Text\n    begin\n    end;\n}\n";
    let manifest = test_apps::manifest_xml(DEP, "Dep");
    let symbols =
        r#"{"Codeunits":[{"Id":50201,"Name":"DepHelp","Methods":[{"Name":"Label","Id":1}]}]}"#;
    let app = test_apps::build_app(&[
        ("NavxManifest.xml", manifest.as_bytes()),
        ("SymbolReference.json", symbols.as_bytes()),
        ("src/Page.al", page.as_bytes()),
        ("src/Help.al", help.as_bytes()),
    ]);
    std::fs::write(packages.join("probe_Dep_1.0.0.0.app"), app).unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        format!(
            r#"{{"id":"e3120000-0000-4000-8000-0000000000a2","name":"W","publisher":"p","version":"1.0.0.0","dependencies":[{{"id":"{DEP}","name":"Dep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.path().join("W.al"), "codeunit 50100 W { }\n").unwrap();
    let cache = DepCache::default();
    let marked = |profile| {
        let ctx = build_context_with(
            dir.path(),
            DependencySource::Embedded,
            profile,
            OnDuplicate::Label,
            &cache,
        )
        .expect("context");
        let callers = ctx.expression_callers();
        let label = ctx
            .graph()
            .routines
            .iter()
            .find(|r| &*r.name == "Label")
            .expect("precondition: the dependency's Label is a node");
        callers.may_call(label)
    };
    assert!(!marked(BuildProfile::LIGHT), "no tree read, no mark");
    assert!(marked(BuildProfile::ON_DEMAND), "after a LIGHT build");
    assert!(marked(BuildProfile::FULL));
}

#[test]
fn reports_read_their_dataitems_and_request_page() {
    let report = |column: &str, control: &str| {
        format!(
            "{SHARED}
report 50130 Rep
{{
    dataset {{ dataitem(D; Src) {{ column(C; {column}) {{ }} }} }}
    requestpage
    {{
        SourceTable = Other;
        layout {{ area(Content) {{ field(R; {control}) {{ }} }} }}
    }}
    var H: Codeunit Helper;
    local procedure Own(): Text begin end;
}}"
        )
    };
    assert_eq!(marked(&report("Own()", "1")), ["Rep.Own"]);
    assert_eq!(marked(&report("D.OfTable()", "1")), ["Src.OfTable"]);
    assert_eq!(marked(&report("H.Help()", "1")), ["Helper.Help"]);
    assert_eq!(marked(&report("1", "Own()")), ["Rep.Own"]);
    // Both tables are in scope: no winner is picked.
    assert_eq!(
        marked(&report("1", "OfTable()")),
        ["Other.OfTable", "Src.OfTable"]
    );
    // A request page may declare its own `H`: any routine of the name.
    assert_eq!(
        marked(&report("1", "H.Help()")),
        ["Helper.Help", "Twin.Help"]
    );
}

/// ENG-581: a call in the arm of an `#if` that a routine's body does not hold. Breaks: with the object's
/// variables for a receiver, "a local variable" fails.
#[test]
fn a_call_in_an_arm_that_is_not_read_marks_its_routine() {
    let go = |call: &str| {
        format!(
            "{SHARED}
codeunit 50150 Cu
{{
    var H: Codeunit Twin;
    procedure Go()
    var
        H: Codeunit Helper;
        I: Integer;
    begin
        I := StrLen(
#if X
            ''
#else
            {call}
#endif
        ) +
#if X
            1
#else
            {call}
#endif
        ;
    end;
    local procedure Own(): Integer begin end;
    procedure NotCalled(): Integer begin end;
}}"
        )
    };
    assert_eq!(marked(&go("Own()")), ["Cu.Own"]);
    assert_eq!(marked(&go("this.Own()")), ["Cu.Own"]);
    // A local variable hides the object's: any routine of the name.
    assert_eq!(marked(&go("H.Help()")), ["Helper.Help", "Twin.Help"]);
    // Not a `local` one of another object.
    assert!(marked(&go("H.Hidden()")).is_empty());
    assert!(marked(&go("2")).is_empty());
    // A `with`, or the codeunit's `TableNo`, may give a bare name its record.
    assert!(marked(&go("OfTable()")).contains(&"Src.OfTable".to_string()));
}

/// ENG-581 beside ENG-1095: a call in an unread arm of a report's code marks its routine, but it is no
/// expression of the report: a run evaluates nothing for it, and no row may write through it. The same
/// call as a column's source is one. Break: with `in_code` always false, "in code: Own()" fails.
#[test]
fn a_call_in_an_unread_arm_is_no_expression_of_its_report() {
    let seen = |column: &str, call: &str| {
        let source = format!(
            "{SHARED}
report 50160 Rep
{{
    dataset {{ dataitem(D; Src) {{ column(C; {column}) {{ }} }} }}
    trigger OnPreReport()
    var
        I: Integer;
    begin
        I := 1 +
#if X
            1
#else
            {call}
#endif
        ;
    end;
    local procedure Own(): Text begin end;
}}"
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"e3120000-0000-4000-8000-000000000001","name":"E","publisher":"p","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("A.al"), source).unwrap();
        let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build");
        let report = snap.graph.objects.iter().find(|o| &*o.name == "Rep");
        let callers = &snap.expression_callers;
        let rows = callers.rows_of(&report.expect("the report").id).count();
        let marks = snap.graph.routines.iter();
        let marks = marks.filter(|r| snap.expression_may_call(&r.id)).count();
        (rows, callers.runs().len(), marks)
    };
    // Found in the report; on a receiver al-sem cannot type; and `Run`, which may run other code.
    for (call, marks) in [("Own()", 1), ("X.Help()", 2), ("this.Run()", 0)] {
        assert_eq!(seen("1", call), (0, 0, marks), "in code: {call}");
    }
    for (call, runs, marks) in [("Own()", 1, 1), ("X.Help()", 1, 2), ("this.Run()", 0, 0)] {
        assert_eq!(seen(call, "''"), (1, runs, marks), "a column: {call}");
    }
}

/// ENG-1201: two tables have the name of the extension's base, so a call to the extension's procedure
/// through a record of that name is not decided. The editor must not call the procedure unused.
/// Break: without `build::mark_shared_bases`, the first row fails.
#[test]
fn an_extension_of_a_shared_name_may_be_called() {
    let seen = |second: &str| {
        let dir = tempfile::tempdir().unwrap();
        let write = |at: &str, text: &str| {
            let at = dir.path().join(at);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        };
        const DEP: &str = r#""id":"e3120000-0000-4000-8000-000000000002","name":"D","publisher":"p","version":"1.0.0.0""#;
        write("dep/app.json", &format!("{{{DEP}}}"));
        write("dep/D.al", &format!("table 50200 {second} {{ }}"));
        write(
            "ws/app.json",
            &format!(
                r#"{{"id":"e3120000-0000-4000-8000-000000000001","name":"E","publisher":"p","version":"1.0.0.0","dependencies":[{{{DEP}}}]}}"#
            ),
        );
        write("ws/al-sem.dependencies.json", r#"{"sources":["../dep"]}"#);
        write(
            "ws/A.al",
            "table 50100 Src { }
tableextension 50101 Ext extends Src
{
    procedure Seen() begin end;
    local procedure Own() begin end;
}",
        );
        let snap =
            LspSnapshot::build_full(&dir.path().join("ws"), OnDuplicate::Label).expect("build");
        let mut out: Vec<String> = (snap.graph.routines.iter())
            .filter(|r| snap.expression_may_call(&r.id))
            .map(|r| r.name.to_string())
            .collect();
        out.sort();
        out
    };
    assert_eq!(seen("Src"), ["Seen"]);
    assert!(seen("Another").is_empty());
}

/// ENG-1201: another build gives the bases another name, so which objects the extensions extend is not
/// known there, and what a name in their expressions means is any routine, not only one of the base.
/// Break: without `open` in `own_scope`, `Cap` goes; without it in `base_page_records`, `IsBig`.
#[test]
fn an_expression_of_an_extension_of_an_unsure_base_means_any_routine() {
    let marked = |table: &str, page: &str| {
        marked(&format!(
            "namespace Own;
{table} {{ fields {{ field(1; A; Integer) {{ }} }} }}
table 50101 Other
{{
    fields {{ field(1; A; Integer) {{ }} }}
    procedure IsBig(): Boolean begin end;
    procedure Cap(): Text begin end;
}}
{page} {{ SourceTable = 50100; layout {{ area(Content) {{ }} }} }}
pageextension 50103 PE extends P
{{
    layout {{ addlast(Content) {{ group(G) {{ Visible = Rec.IsBig(); }} }} }}
}}
tableextension 50104 TE extends Src
{{
    fields {{ field(50100; F; Integer) {{ CaptionClass = Cap(); }} }}
}}"
        ))
    };
    let two = |header: &str| format!("#if A\n{header}\n#else\n{header}Old\n#endif\n");
    let (table, page) = ("table 50100 Src", "page 50102 P");
    assert!(marked(table, page).is_empty());
    assert_eq!(
        marked(&two(table), &two(page)),
        ["Other.Cap", "Other.IsBig"]
    );
}

/// A subscriber whose `#if` arms subscribe differently is one node per declaration
/// (`split_decls`); name lookup shows one of them, and either may be the one built.
#[test]
fn every_declaration_of_a_split_routine_is_marked() {
    let source = r#"
codeunit 50140 Pub
{
    [IntegrationEvent(false, false)] procedure OnA() begin end;
    [IntegrationEvent(false, false)] procedure OnB() begin end;
}
codeunit 50141 Split
{
#if X
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnA', '', false, false)]
    procedure Label() begin end;
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnB', '', false, false)]
    procedure Label() begin end;
#endif
}
table 50142 T { fields { field(1; A; Integer) { } } }
page 50143 P
{
    SourceTable = T;
    layout { area(Content) { field(F; H.Label()) { } } }
    var H: Codeunit Split;
}
"#;
    assert_eq!(marked(source), ["Split.Label", "Split.Label"]);
}
