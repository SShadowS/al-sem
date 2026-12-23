//! ENG-541: a table whose `OnInsert` refuses a real record EXPECTS temporary records. That is no
//! proof (an insert without the trigger skips it), so it makes no record temporary. It only lowers
//! a finding to `info`, with the reason, when the record is undecided and no known caller passes a
//! real one.

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-000000000541";
const REASON: &str = "is meant for temporary records";

const D3: &str = "d3-missing-setloadfields";
const D4: &str = "d4-repeated-lookup-in-loop";
const D10: &str = "d10-self-modifying-loop";
const D69: &str = "d69-findfirst-before-next-loop";

fn run(files: &[(String, String)], detector: &str) -> Vec<Finding> {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let one: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == detector)
        .collect();
    assert_eq!(one.len(), 1, "{detector} is registered once");
    run_detectors(&resolved, &one).findings
}

fn table(body: &str) -> (String, String) {
    (
        "src/T.al".into(),
        format!(
            r#"
table 50900 "E541 T"
{{
    fields
    {{
        field(1; "No."; Code[20]) {{ }}
        field(2; Amount; Decimal) {{ }}
        field(3; Note; Text[50]) {{ }}
    }}
    keys
    {{
        key(PK; "No.") {{ }}
        key(ByAmount; Amount) {{ }}
    }}
{body}
}}
"#
        ),
    )
}

fn on_insert(statements: &str) -> String {
    format!("    trigger OnInsert()\n    begin\n{statements}\n    end;\n")
}

const GUARD: &str = "        if not Rec.IsTemporary() then\n            Error('refused');";

/// A loop on a `var` parameter that d69 reports, at `low`.
const WALK: &str = r#"
    procedure Walk(var R: Record "E541 T")
    begin
        if R.FindFirst() then
            repeat
            until R.Next() = 0;
    end;
"#;

fn codeunit(body: &str) -> (String, String) {
    (
        "src/C.al".into(),
        format!("\ncodeunit 50901 \"E541 C\"\n{{\n{body}\n}}\n"),
    )
}

/// The one finding's `(severity, has the reason)`.
fn only(findings: &[Finding]) -> (&str, bool) {
    assert_eq!(findings.len(), 1, "{findings:#?}");
    (
        findings[0].severity.as_str(),
        findings[0].root_cause.contains(REASON),
    )
}

fn walk_with(table_body: &str, callers: &str) -> Vec<Finding> {
    run(
        &[table(table_body), codeunit(&format!("{WALK}{callers}"))],
        D69,
    )
}

/// A caller that hands `Walk` a temporary record: a pair is cleared only when a caller is named.
const GO_TEMP: &str = "    procedure Go()\n    var\n        X: Record \"E541 T\" temporary;\n    begin\n        Walk(X);\n    end;\n";

fn expects(table_body: &str) -> bool {
    match only(&walk_with(table_body, GO_TEMP)) {
        ("info", true) => true,
        ("low", false) => false,
        other => panic!("neither lowered nor untouched: {other:?}"),
    }
}

#[test]
fn both_spellings_of_the_guard_are_read() {
    for cond in [
        "not Rec.IsTemporary()",
        "not Rec.IsTemporary",
        "not IsTemporary()",
        "not IsTemporary",
        "Rec.IsTemporary() = false",
        "false = IsTemporary",
        "not\n            (Rec.IsTemporary())",
    ] {
        let body = on_insert(&format!("        if {cond} then\n            Error('x');"));
        assert!(expects(&body), "{cond}");
    }
}

#[test]
fn a_guard_that_may_not_run_or_is_not_the_platforms_says_nothing() {
    let cases = [
        ("no guard", String::new()),
        (
            "not the first statement",
            on_insert(&format!("        if Amount = 0 then\n            exit;\n{GUARD}")),
        ),
        (
            "inside another if",
            on_insert("        if Amount = 0 then\n            if not IsTemporary then\n                Error('x');"),
        ),
        (
            "guard in an #if",
            on_insert(&format!("#if CLEAN\n{GUARD}\n#endif")),
        ),
        (
            "error in an #if",
            on_insert("        if not IsTemporary then begin\n#if CLEAN\n            Error('x');\n#endif\n        end;"),
        ),
        (
            "trigger in an #if",
            format!("#if CLEAN\n{}#endif\n", on_insert(GUARD)),
        ),
        (
            "not negated",
            on_insert("        if IsTemporary then\n            Error('x');"),
        ),
        (
            "xRec",
            on_insert("        if not xRec.IsTemporary then\n            Error('x');"),
        ),
        (
            "OnDelete only",
            on_insert(GUARD).replace("OnInsert", "OnDelete"),
        ),
        (
            "OnModify only",
            on_insert(GUARD).replace("OnInsert", "OnModify"),
        ),
        (
            "a local IsTemporary",
            "    trigger OnInsert()\n    var\n        IsTemporary: Boolean;\n    begin\n        if not IsTemporary then\n            Error('x');\n    end;\n".into(),
        ),
        (
            "a global IsTemporary",
            format!(
                "{}    var\n        IsTemporary: Boolean;\n",
                on_insert("        if not IsTemporary then\n            Error('x');")
            ),
        ),
        (
            "a procedure IsTemporary",
            format!(
                "{}    procedure IsTemporary(): Boolean\n    begin\n    end;\n",
                on_insert(GUARD)
            ),
        ),
        (
            "a procedure Error",
            format!(
                "{}    procedure Error(T: Text)\n    begin\n    end;\n",
                on_insert(GUARD)
            ),
        ),
        (
            "a local Rec",
            "    trigger OnInsert()\n    var\n        Rec: Record \"E541 T\";\n    begin\n        if not Rec.IsTemporary then\n            Error('x');\n    end;\n".into(),
        ),
    ];
    for (name, body) in cases {
        assert!(!expects(&body), "{name}");
    }
}

#[test]
fn a_field_named_istemporary_takes_the_name() {
    let (path, text) = table(&on_insert(GUARD));
    let text = text.replace(
        "field(3; Note; Text[50]) { }",
        "field(3; IsTemporary; Boolean) { }",
    );
    let found = run(&[(path, text), codeunit(WALK)], D69);
    assert_eq!(only(&found), ("low", false));
}

#[test]
fn a_guard_in_a_table_extension_says_nothing_of_the_table() {
    let ext = (
        "src/X.al".to_string(),
        format!(
            "\ntableextension 50902 \"E541 X\" extends \"E541 T\"\n{{\n{}\n}}\n",
            on_insert(GUARD)
        ),
    );
    let found = run(&[table(""), ext, codeunit(WALK)], D69);
    assert_eq!(only(&found), ("low", false));
}

#[test]
fn every_declaration_of_the_table_must_have_the_guard() {
    let guarded = table(&on_insert(GUARD)).1;
    let plain = table("").1;
    for (a, b, want) in [
        (&guarded, &plain, ("low", false)),
        (&plain, &guarded, ("low", false)),
        (&guarded, &guarded, ("info", true)),
    ] {
        let both = format!("#if CLEAN\n{a}\n#else\n{b}\n#endif\n");
        let walk = codeunit(&format!("{WALK}{GO_TEMP}"));
        let found = run(&[("src/T.al".into(), both), walk], D69);
        assert_eq!(only(&found), want);
    }
}

#[test]
fn a_known_real_caller_keeps_the_severity() {
    let guard = on_insert(GUARD);
    let call = |var: &str| {
        format!(
            "    procedure Go()\n    var\n        X: Record \"E541 T\"{var};\n    begin\n        Walk(X);\n    end;\n"
        )
    };
    let hop =
        "    procedure Hop(var H: Record \"E541 T\")\n    begin\n        Walk(H);\n    end;\n";
    let through_hop = |var: &str| format!("{hop}{}", call(var).replace("Walk(X)", "Hop(X)"));
    let both = format!(
        "{}{}",
        call(" temporary"),
        call("").replace("Go()", "GoReal()")
    );
    for (name, callers, want) in [
        // sol r3: a pair is cleared only when a caller is named.
        ("no caller", String::new(), ("low", false)),
        ("a temporary caller", call(" temporary"), ("info", true)),
        ("a real caller", call(""), ("low", false)),
        ("one of each", both, ("low", false)),
        (
            "temporary through a second parameter",
            through_hop(" temporary"),
            ("info", true),
        ),
        (
            "real through a second parameter",
            through_hop(""),
            ("low", false),
        ),
        (
            "a caller nobody calls, handing on its own parameter",
            hop.to_string(),
            ("low", false),
        ),
        (
            "an element of an array, which is not followed",
            call("")
                .replace("X: Record \"E541 T\"", "X: array[2] of Record \"E541 T\"")
                .replace("Walk(X)", "Walk(X[1])"),
            ("low", false),
        ),
    ] {
        assert_eq!(only(&walk_with(&guard, &callers)), want, "{name}");
    }
}

#[test]
fn two_routines_that_call_each_other_take_a_real_record_in() {
    let guard = on_insert(GUARD);
    let pair = |first: &str| {
        format!(
            "    procedure Back(var B: Record \"E541 T\")\n    begin\n        Walk(B);\n    end;\n    procedure Go()\n    var\n        X: Record \"E541 T\"{first};\n    begin\n        Back(X);\n    end;\n"
        )
    };
    let looping = |first: &str| {
        let walk = WALK.replace("    end;\n", "        Back(R);\n    end;\n");
        run(
            &[table(&guard), codeunit(&format!("{walk}{}", pair(first)))],
            D69,
        )
    };
    assert_eq!(only(&looping(" temporary")), ("info", true));
    assert_eq!(only(&looping("")), ("low", false));
}

#[test]
fn the_tables_own_rec_is_followed_as_the_receiver() {
    let own = r#"
    procedure WalkRec()
    begin
        if Rec.FindFirst() then
            repeat
            until Rec.Next() = 0;
    end;
"#;
    let found = |var: &str| {
        run(
            &[
                table(&format!("{}{own}", on_insert(GUARD))),
                codeunit(&format!(
                    "    procedure Go()\n    var\n        X: Record \"E541 T\"{var};\n    begin\n        X.WalkRec();\n    end;\n"
                )),
            ],
            D69,
        )
    };
    assert_eq!(only(&found(" temporary")), ("info", true));
    assert_eq!(only(&found("")), ("low", false));
}

/// The table's own loop on `Rec`, called on a temporary record by a codeunit, beside `object`, a
/// page, report or XmlPort that may hand the platform's records of the table to it.
fn platform_hands_rec(object: &str) -> Vec<Finding> {
    let own = WALK
        .replace("Walk(var R: Record \"E541 T\")", "WalkRec(): Decimal")
        .replace("R.", "Rec.");
    let go = "    procedure Go()\n    var\n        X: Record \"E541 T\" temporary;\n    begin\n        X.WalkRec();\n    end;\n";
    run(
        &[
            table(&format!("{}{own}", on_insert(GUARD))),
            codeunit(go),
            ("src/O.al".into(), object.into()),
        ],
        D69,
    )
}

#[test]
fn a_page_or_report_on_real_records_keeps_the_severity_of_the_tables_own_rec() {
    let page = |property: &str| {
        format!(
            "\npage 50903 \"E541 P\"\n{{\n    SourceTable = \"E541 T\";\n{property}\n    layout\n    {{\n        area(Content)\n        {{\n            field(X; Rec.\"No.\") {{ }}\n        }}\n    }}\n}}\n"
        )
    };
    let report = |property: &str| {
        format!(
            "\nreport 50904 \"E541 R\"\n{{\n    dataset\n    {{\n        dataitem(T; \"E541 T\")\n        {{\n{property}\n            column(X; T.\"No.\") {{ }}\n        }}\n    }}\n}}\n"
        )
    };
    let report_with = |dataset: &str, rest: &str| {
        format!(
            "\nreport 50904 \"E541 R\"\n{{\n    dataset\n    {{\n{dataset}\n    }}\n{rest}\n}}\n"
        )
    };
    for (name, object, want) in [
        ("page", page(""), ("low", false)),
        (
            "temporary page",
            page("    SourceTableTemporary = true;"),
            ("info", true),
        ),
        ("report", report(""), ("low", false)),
        (
            "temporary dataitem",
            report("            UseTemporary = true;"),
            ("info", true),
        ),
        (
            "temporary dataitem in one build only",
            report_with(
                "#if CLEAN\n        dataitem(T; \"E541 T\") { UseTemporary = true; }\n#else\n        dataitem(T; \"E541 T\") { }\n#endif",
                "",
            ),
            ("low", false),
        ),
        (
            "page with the table in one build only",
            page("").replace(
                "    SourceTable = \"E541 T\";",
                "#if CLEAN\n    SourceTable = \"E541 T\";\n#else\n    SourceTable = \"E541 U\";\n#endif",
            ),
            ("low", false),
        ),
        (
            "page with the table by number",
            page("").replace("\"E541 T\";", "50900;"),
            ("low", false),
        ),
        (
            "request page",
            report_with("", "    requestpage\n    {\n        SourceTable = \"E541 T\";\n    }"),
            ("low", false),
        ),
        (
            "global variable",
            report_with("", "    var\n        Buf: Record \"E541 T\";"),
            ("low", false),
        ),
        (
            "global array",
            report_with("", "    var\n        Buf: array[2] of Record \"E541 T\";"),
            ("low", false),
        ),
        (
            "temporary global variable",
            report_with("", "    var\n        Buf: Record \"E541 T\" temporary;"),
            ("info", true),
        ),
        (
            "XmlPort table element",
            "\nxmlport 50905 \"E541 X\"\n{\n    schema\n    {\n        textelement(Root)\n        {\n            tableelement(T; \"E541 T\") { }\n        }\n    }\n}\n".into(),
            ("low", false),
        ),
    ] {
        assert_eq!(only(&platform_hands_rec(&object)), want, "{name}");
    }
}

/// A page's control expression may hand its real record to a parameter too. A `local` procedure
/// of another object is out of its reach.
#[test]
fn a_page_on_real_records_keeps_the_severity_of_a_parameter() {
    let page = |temporary: &str, local: &str| {
        let own = WALK.replace("procedure", &format!("{local}procedure")) + GO_TEMP;
        format!(
            "\npage 50903 \"E541 P\"\n{{\n    SourceTable = \"E541 T\";\n{temporary}\n{own}\n}}\n"
        )
    };
    let temporary = "    SourceTableTemporary = true;";
    let in_page = |temporary: &str| {
        let files = [
            table(&on_insert(GUARD)),
            ("src/P.al".into(), page(temporary, "local ")),
        ];
        run(&files, D69)
    };
    assert_eq!(only(&in_page("")), ("low", false));
    assert_eq!(only(&in_page(temporary)), ("info", true));
    let in_codeunit = |local: &str| {
        let empty = "\npage 50903 \"E541 P\"\n{\n    SourceTable = \"E541 T\";\n}\n";
        let files = [
            table(&on_insert(GUARD)),
            codeunit(&(WALK.replace("procedure", &format!("{local}procedure")) + GO_TEMP)),
            ("src/P.al".into(), empty.into()),
        ];
        run(&files, D69)
    };
    assert_eq!(only(&in_codeunit("")), ("low", false));
    assert_eq!(only(&in_codeunit("local ")), ("info", true));
}

/// sol r3, shape 1: a page expression hands the table's own `Rec.WalkRec()` the real record a
/// getter returns. The expression is no call edge; ENG-312 marks `WalkRec` as called from it.
#[test]
fn a_getter_in_a_page_expression_keeps_the_severity() {
    let page = |field: &str| {
        format!(
            "\npage 50903 \"E541 P\"\n{{\n    layout\n    {{\n        area(Content)\n        {{\n            field(Probe; {field}) {{ }}\n        }}\n    }}\n    procedure LoadT(): Record \"E541 T\"\n    var\n        R: Record \"E541 T\";\n    begin\n        R.FindFirst();\n        exit(R);\n    end;\n}}\n"
        )
    };
    let own = WALK
        .replace("Walk(var R: Record \"E541 T\")", "WalkRec(): Integer")
        .replace("R.", "Rec.");
    let go = "    procedure Go()\n    var\n        X: Record \"E541 T\" temporary;\n    begin\n        X.WalkRec();\n    end;\n";
    let found = |field: &str| {
        let files = [
            table(&format!("{}{own}", on_insert(GUARD))),
            codeunit(go),
            ("src/P.al".into(), page(field)),
        ];
        // The page's own `R.FindFirst()` is no loop: only `WalkRec`'s is reported.
        run(&files, D69)
    };
    assert_eq!(only(&found("1")), ("info", true));
    assert_eq!(only(&found("LoadT().WalkRec()")), ("low", false));
}

/// sol r3, shape 2: a page extension's expression hands its own `local` procedure the base page's
/// `Rec`. With a base page in a symbol-only app no source table tells what that record is; ENG-312
/// marks the procedure as called from the expression whatever the base page is. Here the base page
/// is loaded, on temporary records, so only the expression's mark keeps the severity.
#[test]
fn a_page_extension_expression_keeps_the_severity() {
    let extension = |field: &str| {
        let walk = WALK.replace("procedure", "local procedure");
        let temp = GO_TEMP.replace("procedure", "local procedure");
        format!(
            "\npageextension 50907 \"E541 PX\" extends \"E541 P\"\n{{\n    layout\n    {{\n        addlast(Content)\n        {{\n            field(Probe; {field}) {{ }}\n        }}\n    }}\n{walk}{temp}\n}}\n"
        )
    };
    let base = "\npage 50903 \"E541 P\"\n{\n    SourceTable = \"E541 T\";\n    SourceTableTemporary = true;\n    layout\n    {\n        area(Content)\n        {\n            field(\"No.\"; Rec.\"No.\") { }\n        }\n    }\n}\n";
    let found = |field: &str| {
        let files = [
            table(&on_insert(GUARD)),
            ("src/P.al".into(), base.into()),
            ("src/PX.al".into(), extension(field)),
        ];
        run(&files, D69)
    };
    assert_eq!(only(&found("1")), ("info", true));
    assert_eq!(only(&found("Walk(Rec)")), ("low", false));
}

#[test]
fn a_subscriber_keeps_the_severity() {
    let subscriber = WALK.replace(
        "    procedure Walk(var R: Record",
        "    [EventSubscriber(ObjectType::Page, Page::\"E541 P\", 'OnAfterGetRecordEvent', '', false, false)]\n    local procedure Walk(var Rec: Record",
    );
    let subscriber = subscriber.replace("R.", "Rec.");
    let page = "\npage 50903 \"E541 P\"\n{\n    SourceTable = \"E541 T\";\n    SourceTableTemporary = true;\n}\n";
    let found = run(
        &[
            table(&on_insert(GUARD)),
            codeunit(&subscriber),
            ("src/P.al".into(), page.into()),
        ],
        D69,
    );
    assert_eq!(only(&found), ("low", false));
}

#[test]
fn a_call_that_did_not_resolve_keeps_the_severity() {
    let walk = WALK.replace("\"E541 T\")", "\"E541 T\"; V: Integer)");
    let other = "    procedure Walk(var R: Record \"E541 T\"; V: Decimal)\n    begin\n    end;\n";
    let go = |argument: &str| {
        let body = format!(
            "{walk}{other}    procedure Go()\n    var\n        X: Record \"E541 T\" temporary;\n        N: Integer;\n        Missing: Codeunit \"E541 Not Loaded\";\n    begin\n        Walk(X, {argument});\n    end;\n"
        );
        run(&[table(&on_insert(GUARD)), codeunit(&body)], D69)
    };
    // An Integer variable, not the literal 1: the literal's overload pick is ENG-619's gap.
    assert_eq!(only(&go("N")), ("info", true));
    assert_eq!(only(&go("Missing.Get()")), ("low", false));
}

#[test]
fn a_platform_method_of_the_same_name_is_no_caller() {
    let walk = WALK.replace("Walk(", "Close(");
    let go =
        "    procedure Go()\n    var\n        F: File;\n    begin\n        F.Close();\n    end;\n";
    let temp = GO_TEMP
        .replace("Go()", "GoTemp()")
        .replace("Walk(", "Close(");
    let found = run(
        &[
            table(&on_insert(GUARD)),
            codeunit(&format!("{walk}{go}{temp}")),
        ],
        D69,
    );
    assert_eq!(only(&found), ("info", true));
}

/// An unresolved call in another object can't be to a `local` procedure.
#[test]
fn an_unresolved_call_reaches_a_local_procedure_only_in_its_own_object() {
    let local = WALK.replace("procedure", "local procedure") + &GO_TEMP.replace("Go()", "GoTemp()");
    let call = "    procedure Go()\n    var\n        Missing: Codeunit \"E541 Not Loaded\";\n        X: Record \"E541 T\" temporary;\n    begin\n        Missing.Walk(X);\n    end;\n";
    let elsewhere = format!("\ncodeunit 50906 \"E541 D\"\n{{\n{call}\n}}\n");
    let guarded = || table(&on_insert(GUARD));
    let same = run(&[guarded(), codeunit(&format!("{local}{call}"))], D69);
    assert_eq!(only(&same), ("low", false));
    let other = run(
        &[guarded(), codeunit(&local), ("src/D.al".into(), elsewhere)],
        D69,
    );
    assert_eq!(only(&other), ("info", true));
}

#[test]
fn an_interface_member_keeps_the_severity() {
    let interface = "\ninterface \"E541 I\"\n{\n    procedure Walk(var R: Record \"E541 T\");\n}\n";
    let (path, text) = codeunit(WALK);
    let text = text.replace("\"E541 C\"", "\"E541 C\" implements \"E541 I\"");
    let found = run(
        &[
            table(&on_insert(GUARD)),
            (path, text),
            ("src/I.al".into(), interface.into()),
        ],
        D69,
    );
    assert_eq!(only(&found), ("low", false));
}

#[test]
/// sol r3: only a procedure can have every caller named. A page edit or a `RecordRef.Modify(true)`
/// may fire a trigger with no call al-sem sees, so a temporary `Modify(true)` clears nothing.
fn a_trigger_keeps_the_severity_even_when_the_operation_is_temporary() {
    let on_modify = r#"
    trigger OnModify()
    begin
        if Rec.FindFirst() then
            repeat
            until Rec.Next() = 0;
    end;
"#;
    let found = |var: &str| {
        run(
            &[
                table(&format!("{}{on_modify}", on_insert(GUARD))),
                codeunit(&format!(
                    "    procedure Go()\n    var\n        X: Record \"E541 T\"{var};\n    begin\n        X.Modify(true);\n    end;\n"
                )),
            ],
            D69,
        )
    };
    assert_eq!(only(&found(" temporary")), ("low", false));
    assert_eq!(only(&found("")), ("low", false));
}

#[test]
fn a_record_known_to_be_real_keeps_the_severity() {
    let guard = on_insert(GUARD);
    let by_value = WALK.replace("var R:", "R:");
    let local = WALK.replace("(var R: Record \"E541 T\")", "()").replace(
        "    begin\n",
        "    var\n        R: Record \"E541 T\";\n    begin\n",
    );
    for body in [by_value, local] {
        let found = run(&[table(&guard), codeunit(&body)], D69);
        assert_eq!(only(&found), ("low", false), "{body}");
    }
}

#[test]
fn a_declared_temporary_table_or_parameter_stays_quiet() {
    let declared = WALK.replace("\"E541 T\")", "\"E541 T\" temporary)");
    assert!(run(&[table(&on_insert(GUARD)), codeunit(&declared)], D69).is_empty());
    let temp_table = format!("    TableType = Temporary;\n{}", on_insert(GUARD));
    let (path, text) = table("");
    let text = text.replace("{\n    fields", &format!("{{\n{temp_table}\n    fields"));
    assert!(run(&[(path, text), codeunit(WALK)], D69).is_empty());
}

/// A temporary record is no reason to lower d10: measured on BC 28.4 (ENG-804), a far key
/// change, `DeleteAll`, a `Rename` ahead and a `ModifyAll` on a filter field end the loop
/// after one row, temporary or not.
#[test]
fn d10_keeps_its_severity() {
    let moves_its_key = r#"
    procedure P(var R: Record "E541 T")
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Amount += 1;
                R.Modify();
            until R.Next() = 0;
    end;
"#;
    let found = run(&[table(&on_insert(GUARD)), codeunit(moves_its_key)], D10);
    assert_eq!(only(&found), ("medium", false));
}

#[test]
fn d3_d4_and_d69_lower_and_keep_the_fingerprint() {
    let guard = on_insert(GUARD);
    let d3 = r#"
    procedure P(var R: Record "E541 T"): Text
    begin
        R.FindFirst();
        exit(R.Note);
    end;
"#;
    let d4 = r#"
    procedure P(var R: Record "E541 T")
    var
        I: Integer;
    begin
        for I := 1 to 10 do begin
            R.Get('A');
            R.Get('A');
        end;
    end;
"#;
    let d69 = r#"
    procedure P(var R: Record "E541 T")
    begin
        if R.FindFirst() then
            repeat
            until R.Next() = 0;
    end;
"#;
    let go = GO_TEMP.replace("Walk(X)", "P(X)");
    for (detector, body, base) in [(D3, d3, "medium"), (D4, d4, "medium"), (D69, d69, "low")] {
        let body = format!("{body}{go}");
        let plain = run(&[table(""), codeunit(&body)], detector);
        let guarded = run(&[table(&guard), codeunit(&body)], detector);
        assert_eq!(only(&plain), (base, false), "{detector}");
        assert_eq!(only(&guarded), ("info", true), "{detector}");
        assert_eq!(
            plain[0].fingerprint, guarded[0].fingerprint,
            "{detector}: the guard moves no fingerprint"
        );
        assert!(plain[0].fingerprint.is_some());
    }
}
