//! ENG-1186: an extension whose header `#if` splits over several base objects extends each of them
//! in some builds only.
//!
//! ```al
//! #if A
//! tableextension 50110 "E" extends "T1"
//! #else
//! tableextension 50110 "E" extends "T2"
//! #endif
//! { … }
//! ```
//!
//! al-sem read the first arm's base alone, and as the base of every build: the extension's field hid
//! a page's own procedure in every build, and the other base had no extension at all. Two whole
//! copies of the extension, one per arm, lost both bases instead (ENG-224, ENG-815). Each gave a
//! firm `no` for what some build writes.
//!
//! Every program here is asked in both spellings, the split header and whole copies: they are the
//! same code, so they get the same answers.

use std::path::Path;

use serde_json::Value;

use crate::clean_env::command;

/// The arms of one extension: the directive and the header.
type Arms = &'static [(&'static str, &'static str)];
/// What was asked, whether its answer is right, and the answer.
type Seen = (&'static str, bool, Value);
/// The routines a row asks, or the answers it allows.
type Names = &'static [&'static str];

/// The extension of `arms` over the one `body`, as a split header.
fn split(arms: Arms, body: &str) -> String {
    let headers: String = (arms.iter()).map(|(d, h)| format!("{d}\n{h}\n")).collect();
    format!("{headers}{}{body}\n", ends(arms))
}

/// The same, as whole copies.
fn whole(arms: Arms, body: &str) -> String {
    let copies: String = (arms.iter())
        .map(|(d, h)| format!("{d}\n{h}\n{body}\n"))
        .collect();
    format!("{copies}{}", ends(arms))
}

/// An `#endif` for each `#if` in the arms' directives.
fn ends(arms: Arms) -> String {
    let ifs = arms.iter().map(|(d, _)| d.matches("#if").count()).sum();
    "#endif\n".repeat(ifs)
}

fn workspace(at: &Path, extension: &str, more: &str) {
    std::fs::create_dir_all(at.join("src")).unwrap();
    std::fs::write(
        at.join("app.json"),
        r#"{"id":"11861186-0000-4000-8000-000000001186","name":"E1186","publisher":"t","version":"1.0.0.0","runtime":"15.0","target":"OnPrem","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(at.join("src/base.al"), BASE).unwrap();
    std::fs::write(at.join("src/ext.al"), extension).unwrap();
    std::fs::write(at.join("src/more.al"), more).unwrap();
}

fn alsem(args: &[&str]) -> Value {
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

/// Whether `routine` writes `Log`, when `arms` extend with `body`: split, whole.
fn writes_log(arms: Arms, body: &str, more: &str, routine: &str) -> [String; 2] {
    [split(arms, body), whole(arms, body)].map(|extension| {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, more);
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["prove", ws, routine, "writes-table:Log", "--deterministic"]);
        let answer = v["payload"]["result"]["answer"].as_str();
        answer
            .unwrap_or_else(|| panic!("{routine}: no answer: {v:#}"))
            .into()
    })
}

const BASE: &str = r#"table 50100 "Log"
{
    fields { field(1; K; Integer) { AutoIncrement = true; } }
    keys { key(PK; K) { } }
}
table 50101 "T1"
{
    fields { field(1; No; Code[20]) { } }
    keys { key(PK; No) { } }
}
table 50102 "T2"
{
    fields { field(1; No; Code[20]) { } }
    keys { key(PK; No) { } }
}
table 50103 "T3"
{
    fields { field(1; No; Code[20]) { } }
    keys { key(PK; No) { } }
}
page 50101 "P1"
{
    SourceTable = "T1";

    procedure Ask()
    begin
        if Flag then
            exit;
    end;

    procedure Flag(): Boolean
    var
        L: Record "Log";
    begin
        L.Insert();
        exit(true);
    end;
}
page 50102 "P2"
{
    SourceTable = "T2";

    procedure Ask()
    begin
        if Flag then
            exit;
    end;

    procedure Flag(): Boolean
    var
        L: Record "Log";
    begin
        L.Insert();
        exit(true);
    end;
}
report 50101 "R1"
{
    ProcessingOnly = true;
    dataset { dataitem(D; "T3") { } }
}
report 50102 "R2"
{
    ProcessingOnly = true;
    dataset { dataitem(D; "T3") { } }
}
codeunit 50190 "C"
{
    procedure Page1()
    begin
        Page.Run(Page::"P1");
    end;

    procedure Page2()
    begin
        Page.Run(Page::"P2");
    end;

    procedure Report1()
    begin
        Report.Run(Report::"R1");
    end;

    procedure Report2()
    begin
        Report.Run(Report::"R2");
    end;

    procedure Insert1()
    var
        R: Record "T1";
    begin
        R.Insert(true);
    end;

    procedure Insert2()
    var
        R: Record "T2";
    begin
        R.Insert(true);
    end;

    procedure Insert3()
    var
        R: Record "T3";
    begin
        R.Insert(true);
    end;
}
"#;

const TABLES: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T1""#),
    ("#else", r#"tableextension 50110 "E" extends "T2""#),
];
const TABLES_SWAPPED: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T2""#),
    ("#else", r#"tableextension 50110 "E" extends "T1""#),
];
const TABLES_A_OR_B: Arms = &[
    ("#if A or B", r#"tableextension 50110 "E" extends "T1""#),
    ("#else", r#"tableextension 50110 "E" extends "T2""#),
];
const THREE: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T1""#),
    ("#elif B", r#"tableextension 50110 "E" extends "T2""#),
    ("#else", r#"tableextension 50110 "E" extends "T3""#),
];
const NO_ELSE: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T1""#),
    ("#elif B", r#"tableextension 50110 "E" extends "T2""#),
];
const NESTED: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T1""#),
    ("#else\n#if B", r#"tableextension 50110 "E" extends "T2""#),
    ("#else", r#"tableextension 50110 "E" extends "T3""#),
];
const NUMBERS: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T1""#),
    ("#else", r#"tableextension 50111 "E" extends "T2""#),
];
const NAMES: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T1""#),
    ("#else", r#"tableextension 50110 "F" extends "T2""#),
];
const PAGES: Arms = &[
    ("#if A", r#"pageextension 50110 "E" extends "P1""#),
    ("#else", r#"pageextension 50110 "E" extends "P2""#),
];
const REPORTS: Arms = &[
    ("#if A", r#"reportextension 50110 "E" extends "R1""#),
    ("#else", r#"reportextension 50110 "E" extends "R2""#),
];

const FIELD: &str = "{\n    fields { field(50110; Flag; Boolean) { } }\n}";
/// `{0}` is a trigger whose code inserts a `Log`.
fn inserts(trigger: &str) -> String {
    format!(
        "{{\n    trigger {trigger}()\n    var\n        L: Record \"Log\";\n    begin\n        \
         L.Insert();\n    end;\n}}"
    )
}

/// Every base may be extended and may be not, so none reads `no`: a trigger runs in some build
/// (`yes`, as for a plain guarded extension), and whose name `Flag` is depends on the build.
///
/// DISCRIMINATION, one break at a time: `header_copies` returning `None` (the split rows of the
/// second base read `no`); `dedup_objects` clearing the bases (the trigger rows read `no` in both
/// spellings).
#[test]
fn a_base_of_some_builds_is_extended_in_some_builds() {
    let insert = inserts("OnAfterInsert");
    let open = inserts("OnOpenPage");
    let report = inserts("OnPreReport");
    let rows: [(&str, Arms, &str, &[&str]); 12] = [
        ("no else", NO_ELSE, &insert, &["C::Insert1", "C::Insert2"]),
        ("field", TABLES, FIELD, &["P1::Ask", "P2::Ask"]),
        (
            "field, swapped",
            TABLES_SWAPPED,
            FIELD,
            &["P1::Ask", "P2::Ask"],
        ),
        (
            "field, A or B",
            TABLES_A_OR_B,
            FIELD,
            &["P1::Ask", "P2::Ask"],
        ),
        ("table", TABLES, &insert, &["C::Insert1", "C::Insert2"]),
        (
            "A or B",
            TABLES_A_OR_B,
            &insert,
            &["C::Insert1", "C::Insert2"],
        ),
        (
            "elif",
            THREE,
            &insert,
            &["C::Insert1", "C::Insert2", "C::Insert3"],
        ),
        (
            "nested",
            NESTED,
            &insert,
            &["C::Insert1", "C::Insert2", "C::Insert3"],
        ),
        ("numbers", NUMBERS, &insert, &["C::Insert1", "C::Insert2"]),
        ("names", NAMES, &insert, &["C::Insert1", "C::Insert2"]),
        ("page", PAGES, &open, &["C::Page1", "C::Page2"]),
        ("report", REPORTS, &report, &["C::Report1", "C::Report2"]),
    ];
    let mut wrong = Vec::new();
    for (name, arms, body, routines) in rows {
        let want = if body == FIELD { "unknown" } else { "yes" };
        for routine in routines {
            let got = writes_log(arms, body, "", routine);
            if got != [want, want] {
                wrong.push(format!("{name}: {routine}: split, whole: {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What such an extension adds besides a trigger: a part and its page, a data item, a procedure
/// `Run`, a lookup page, a trigger a page save runs, an event, and what its own code finds by name
/// in another extension of the same base.
#[test]
fn what_an_extension_of_some_builds_adds_is_there_in_some_builds() {
    const MORE: &str = r#"page 50103 "Sub"
{
    PageType = ListPart;
    trigger OnOpenPage()
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
tableextension 50121 "Other1" extends "T1"
{
    procedure Help1()
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
tableextension 50122 "Other2" extends "T2"
{
    procedure Help2()
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
codeunit 50191 "D"
{
    procedure Own1()
    var
        P: Page "P1";
    begin
        P.Run(7);
    end;

    procedure Own2()
    var
        P: Page "P2";
    begin
        P.Run(7);
    end;

    procedure Look1()
    var
        R: Record "T1";
    begin
        Page.Run(0, R);
    end;

    procedure Look2()
    var
        R: Record "T2";
    begin
        Page.Run(0, R);
    end;

    [EventSubscriber(ObjectType::Table, Database::"T2", 'Raise', '', false, false)]
    local procedure OnRaise()
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
table 50104 "T4"
{
    fields
    {
        field(1; No; Code[20]) { }
        field(2; Amount; Integer) { }
    }
    keys { key(PK; No) { } }
}
page 50105 "S1"
{
    SourceTable = "T4";
    trigger OnAfterGetCurrRecord()
    begin
        Rec.Amount := 1;
        CurrPage.SaveRecord();
    end;
}
page 50106 "S2"
{
    SourceTable = "T4";
    trigger OnAfterGetCurrRecord()
    begin
        Rec.Amount := 1;
        CurrPage.SaveRecord();
    end;
}
"#;
    const SAVES: Arms = &[
        ("#if A", r#"pageextension 50110 "E" extends "S1""#),
        ("#else", r#"pageextension 50110 "E" extends "S2""#),
    ];
    let save = inserts("OnModifyRecord");
    let lookup = "{\n    LookupPageId = \"Sub\";\n}";
    let event = "{\n    procedure Fire()\n    begin\n        Raise();\n    end;\n\n    \
                 [IntegrationEvent(false, false)]\n    local procedure Raise()\n    begin\n    end;\n}";
    let part = "{\n    layout { addlast(Content) { part(S; \"Sub\") { } } }\n}";
    let item = "{\n    dataset {\n        addlast(D) {\n            dataitem(X; \"T3\") {\n                \
                trigger OnAfterGetRecord()\n                var\n                    L: Record \
                \"Log\";\n                begin\n                    L.Insert();\n                \
                end;\n            }\n        }\n    }\n}";
    let run = "{\n    procedure Run(X: Integer)\n    var\n        L: Record \"Log\";\n    begin\n        \
               L.Insert();\n    end;\n}";
    // `Help1` is there where the extension extends `T1`, `Help2` where it extends `T2`.
    let sibling = "{\n    procedure Use1()\n    begin\n        Help1();\n    end;\n\n    \
                   procedure Use2()\n    begin\n        Help2();\n    end;\n}";
    // What a platform run reaches in some builds is `yes`, as for a plain guarded extension. The
    // last two: only never `no`.
    let yes: Names = &["yes"];
    let unknown: Names = &["unknown"];
    let either: Names = &["yes", "unknown"];
    let rows: [(&str, Arms, &str, Names, Names); 7] = [
        ("part", PAGES, part, &["C::Page1", "C::Page2"], yes),
        (
            "data item",
            REPORTS,
            item,
            &["C::Report1", "C::Report2"],
            yes,
        ),
        ("declared Run", PAGES, run, &["D::Own1", "D::Own2"], unknown),
        (
            "lookup page",
            TABLES,
            lookup,
            &["D::Look1", "D::Look2"],
            yes,
        ),
        (
            "page save",
            SAVES,
            &save,
            &["S1::OnAfterGetCurrRecord", "S2::OnAfterGetCurrRecord"],
            unknown,
        ),
        ("sibling", TABLES, sibling, &["E::Use1", "E::Use2"], either),
        ("event", TABLES, event, &["E::Fire"], either),
    ];
    let mut wrong = Vec::new();
    for (name, arms, body, routines, want) in rows {
        for routine in routines {
            let got = writes_log(arms, body, MORE, routine);
            if got[0] == "no" || got[0] != got[1] || !want.contains(&got[0].as_str()) {
                wrong.push(format!("{name}: {routine}: split, whole: {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `ZST.F2` is a table of the namespace `ZST`, or the field `F2` of whatever `ZST` extends. One of
/// its bases is not loaded, so that field may be there: the relation is no firm use of the table,
/// whichever arm names the missing base.
///
/// DISCRIMINATION: `open_stubs` reading one copy's base only fails the arm order it doesn't read.
#[test]
fn one_base_not_loaded_leaves_the_fields_unknown() {
    const GONE_FIRST: Arms = &[
        ("#if A", "tableextension 50110 ZST extends Gone"),
        ("#else", "tableextension 50110 ZST extends T1"),
    ];
    const GONE_LAST: Arms = &[
        ("#if A", "tableextension 50110 ZST extends T1"),
        ("#else", "tableextension 50110 ZST extends Gone"),
    ];
    const RELATION: &str = r#"table 50120 "Rel"
{
    fields { field(1; ZS; Code[10]) { TableRelation = ZST.F2 where(Active = const(true)); } }
}
"#;
    const F2: &str = "namespace ZST;\n\ntable 50121 F2\n{\n    fields\n    {\n        field(1; Id; \
                      Code[10]) { }\n        field(2; Active; Boolean) { }\n    }\n}\n";
    for arms in [GONE_FIRST, GONE_LAST] {
        for extension in [split(arms, FIELD), whole(arms, FIELD)] {
            let t = tempfile::tempdir().unwrap();
            workspace(t.path(), &extension, RELATION);
            std::fs::write(t.path().join("src/f2.al"), F2).unwrap();
            let ws = t.path().to_str().unwrap();
            let v = alsem(&[
                "query", "touches", ws, "--table", "50121", "--field", "Active", "--format", "json",
            ]);
            assert!(
                v.to_string().contains("field-list-incomplete"),
                "{extension}: {v:#}"
            );
        }
    }
}

/// The field `Delete` of the extension takes the name in `R.Delete` only where the extension
/// extends that table, so the platform's delete may run on either.
#[test]
fn a_field_of_an_extension_with_two_bases_takes_no_name_for_certain() {
    const MORE: &str = r#"codeunit 50191 "D"
{
    procedure Delete1()
    var
        R: Record "T1";
    begin
        if R.Delete then
            exit;
    end;

    procedure Delete2()
    var
        R: Record "T2";
    begin
        if R.Delete then
            exit;
    end;
}
"#;
    let body = "{\n    fields { field(50110; Delete; Boolean) { } }\n    trigger OnAfterDelete()\n    \
                var\n        L: Record \"Log\";\n    begin\n        L.Insert();\n    end;\n}";
    for routine in ["D::Delete1", "D::Delete2"] {
        let got = writes_log(TABLES, body, MORE, routine);
        assert_ne!(got[0], "no", "{routine}: split, whole: {got:?}");
        assert_eq!(got[0], got[1], "{routine}: split, whole");
    }
}

/// The extension's own procedure has the name of a platform method, with another parameter: where
/// the extension is there, the call runs the procedure.
#[test]
fn a_procedure_named_like_a_platform_method_is_not_ruled_out() {
    const MORE: &str = r#"table 50104 "T4"
{
    fields { field(1; No; Code[20]) { } }
    keys { key(PK; No) { } }
    procedure SetRecFilter(X: Integer)
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
page 50104 "P4"
{
    SourceTable = "T4";
}
codeunit 50191 "D"
{
    procedure Page1()
    var
        P: Page "P1";
    begin
        P.SetTableView(7);
    end;

    procedure Page2()
    var
        P: Page "P2";
    begin
        P.SetTableView(7);
    end;

    procedure Report1()
    var
        R: Report "R1";
    begin
        R.SaveAsPdf(7);
    end;

    procedure Report2()
    var
        R: Report "R2";
    begin
        R.SaveAsPdf(7);
    end;

    procedure Modify1()
    var
        R: Record "T1";
    begin
        R.Modify('x');
    end;

    procedure Modify2()
    var
        R: Record "T2";
    begin
        R.Modify('x');
    end;

    procedure Filter1()
    var
        R: Record "T1";
    begin
        R.SetRecFilter(7);
    end;

    procedure Filter2()
    var
        R: Record "T2";
    begin
        R.SetRecFilter(7);
    end;
}
"#;
    const T4_FIRST: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T4""#),
        ("#else", r#"tableextension 50110 "E" extends "T2""#),
    ];
    let own = |name: &str, parameter: &str| {
        format!(
            "{{\n    procedure {name}(X: {parameter})\n    var\n        L: Record \"Log\";\n    \
             begin\n        L.Insert();\n    end;\n}}"
        )
    };
    const P4_FIRST: Arms = &[
        ("#if A", r#"pageextension 50110 "E" extends "P4""#),
        ("#else", r#"pageextension 50110 "E" extends "P2""#),
    ];
    let rows: [(&str, Arms, String, &[&str]); 4] = [
        (
            "page",
            PAGES,
            own("SetTableView", "Integer"),
            &["D::Page1", "D::Page2"],
        ),
        (
            "report",
            REPORTS,
            own("SaveAsPdf", "Integer"),
            &["D::Report1", "D::Report2"],
        ),
        (
            "record operation",
            TABLES,
            own("Modify", "Text"),
            &["D::Modify1", "D::Modify2"],
        ),
        (
            "record method",
            TABLES,
            own("SetRecFilter", "Integer"),
            &["D::Filter1", "D::Filter2"],
        ),
    ];
    let mut wrong = Vec::new();
    for (name, arms, body, routines) in rows {
        for routine in routines {
            let got = writes_log(arms, &body, MORE, routine);
            if got.contains(&"no".to_string()) {
                wrong.push(format!("{name}: {routine}: split, whole: {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // In the shared body: one base's table takes the call, or its page's source table does.
    for call in [
        "SetRecFilter(7);",
        "Rec.SetRecFilter(7);",
        "xRec.SetRecFilter(7);",
        "with Rec do SetRecFilter(7);",
    ] {
        let body = format!("{{\n    procedure W()\n    begin\n        {call}\n    end;\n}}");
        for arms in [T4_FIRST, P4_FIRST] {
            let got = writes_log(arms, &body, MORE, "E::W");
            assert_eq!(got, ["unknown", "unknown"], "{call} {arms:?}");
        }
    }
}

/// Who may call a procedure of such an extension is read from every copy: one that is `local` in the
/// first arm only can be called in the other build, one that is `local` in each never.
///
/// Another extension may call a `protected` one (alc 18.0.41), so that stays open.
///
/// DISCRIMINATION: with `visible_or_protected` out of `resolve_in_extendable_scope`'s some-builds
/// branch the second program is `unknown`; with the first copy's access for both the first program is
/// `no`; with `routine_candidate_is_visible` in its place the third is. The report rows are the same
/// for `run_by_other_name_binding`.
#[test]
fn an_access_that_differs_between_the_arms_is_read_from_each() {
    const MORE: &str = r#"codeunit 50191 "D"
{
    procedure Filter2()
    var
        R: Record "T2";
    begin
        R.SetRecFilter();
    end;
}
tableextension 50121 "F" extends "T2"
{
    procedure Go()
    begin
        Rec.SetRecFilter();
    end;
}
"#;
    let ask = |words: [&str; 2], routine: &str| {
        let copy = |(n, word): (usize, &&str)| {
            let (d, base) = [("#if A", "T1"), ("#else", "T2")][n];
            format!(
                "{d}\ntableextension 50110 \"E\" extends \"{base}\"\n{{\n    {word} procedure \
                 SetRecFilter()\n    var\n        L: Record \"Log\";\n    begin\n        \
                 L.Insert();\n    end;\n}}\n"
            )
        };
        let copies: String = words.iter().enumerate().map(copy).collect();
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &format!("{copies}#endif\n"), MORE);
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["prove", ws, routine, "writes-table:Log"]);
        v["payload"]["result"]["answer"].clone()
    };
    assert_eq!(ask(["local", ""], "D::Filter2"), "unknown");
    assert_eq!(ask(["local", "local"], "D::Filter2"), "no");
    assert_eq!(ask(["protected", "protected"], "F::Go"), "unknown");
    // A run method, which `run_by_other_name_binding` weighs against the platform's.
    const REPORT: &str = r#"reportextension 50121 "F" extends "R2"
{
    procedure Go()
    var
        R: Report "R2";
    begin
        R.SaveAsPdf('x');
    end;
}
"#;
    let body = |word: &str| {
        format!(
            "{{\n    {word} procedure SaveAsPdf(X: Text)\n    var\n        L: Record \"Log\";\n    \
             begin\n        L.Insert();\n    end;\n}}"
        )
    };
    let ask = |word: &str| writes_log(REPORTS, &body(word), REPORT, "F::Go");
    assert_eq!(ask("protected"), ["unknown", "unknown"]);
    assert_eq!(ask("local"), ["no", "no"]);
}

/// An arm that names no base does not compile. The base that the other arm names must not lose its
/// extension over it, whichever arm comes first.
#[test]
fn an_arm_without_a_base_takes_no_base_away() {
    const LAST: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T1""#),
        ("#else", r#"tableextension 50110 "E""#),
    ];
    const FIRST: Arms = &[
        ("#if A", r#"tableextension 50110 "E""#),
        ("#else", r#"tableextension 50110 "E" extends "T1""#),
    ];
    for arms in [LAST, FIRST] {
        let got = writes_log(arms, &inserts("OnAfterInsert"), "", "C::Insert1");
        assert!(!got.contains(&"no".to_string()), "{arms:?}: {got:?}");
    }
}

/// Arms that name one base extend it in every build, and an extension with one header is as it was.
#[test]
fn one_base_in_every_arm_stays_certain() {
    const SAME: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T1""#),
        ("#else", r#"tableextension 50110 "F" extends T1"#),
    ];
    // Microsoft's objects got their namespaces in BC 24.
    const WITH_NAMESPACE: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T1""#),
        (
            "#else",
            r#"tableextension 50110 "E" extends Some.Where."T1""#,
        ),
    ];
    let t = tempfile::tempdir().unwrap();
    let body = inserts("OnAfterInsert");
    for extension in [
        split(SAME, &body),
        split(WITH_NAMESPACE, &body),
        format!("tableextension 50110 \"E\" extends \"T1\"\n{body}\n"),
    ] {
        workspace(t.path(), &extension, "");
        let ws = t.path().to_str().unwrap();
        let ask = |routine| {
            let v = alsem(&["prove", ws, routine, "writes-table:Log", "--deterministic"]);
            v["payload"]["result"]["answer"].clone()
        };
        assert_eq!(ask("C::Insert1"), "yes", "{extension}");
        assert_eq!(ask("C::Insert2"), "no", "{extension}");
    }
    // Nor does a name in the body hide a caller where only some builds have the extension: its calls
    // have their edges (without `base_varies` in `expression_calls.rs`: `unknown`).
    const CALLS: &str = r#"#if A
tableextension 50110 "E" extends "T1"
{
    internal procedure Go()
    begin
        if Own() then;
    end;

    internal procedure Own(): Boolean
    begin
        Error('x');
    end;
}
#endif
"#;
    workspace(t.path(), CALLS, "");
    let ws = t.path().to_str().unwrap();
    let question = "callers-intercept-errors";
    let v = alsem(&["prove", ws, "E::Own", question, "--no-dependents"]);
    assert_eq!(v["payload"]["result"]["answer"], "no", "{v}");
}

/// The price of not keeping each arm's condition with its base: the call is compiled only where the
/// extension extends `T2`, so its trigger never runs for `T1`. A known wrong `yes`: a plain guarded
/// extension has it too ([`a_guarded_extension_of_one_base`]).
#[test]
fn a_call_that_never_meets_its_base_is_still_yes() {
    const MORE: &str = r#"codeunit 50191 "D"
{
    procedure Never()
    var
        R: Record "T1";
    begin
#if not A
        R.Insert(true);
#endif
    end;
}
"#;
    let got = writes_log(TABLES, &inserts("OnAfterInsert"), MORE, "D::Never");
    assert_eq!(got, ["yes", "yes"]);
}

/// The control: an extension of one base that a whole `#if` guards. `yes` means that some build
/// does it; `Never` is the known wrong one, since no build has both the call and the trigger.
#[test]
fn a_guarded_extension_of_one_base() {
    const GUARDED: Arms = &[("#if A", r#"tableextension 50110 "E" extends "T1""#)];
    const MORE: &str = r#"codeunit 50191 "D"
{
    procedure Never()
    var
        R: Record "T1";
    begin
#if not A
        R.Insert(true);
#endif
    end;
}
"#;
    let extension = whole(GUARDED, &inserts("OnAfterInsert"));
    let got = ["C::Insert1", "C::Insert2", "D::Never"].map(|routine| {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, MORE);
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["prove", ws, routine, "writes-table:Log", "--deterministic"]);
        v["payload"]["result"]["answer"].clone()
    });
    assert_eq!(got, ["yes", "no", "yes"]);
}

/// A trigger that only some builds have ends nothing for certain: after its `Commit` the caller's
/// write may still be pending, and after its `Error` the code may still run. A plain guarded
/// extension is the control.
#[test]
fn a_trigger_of_some_builds_excludes_nothing() {
    const GUARDED: Arms = &[("#if A", r#"tableextension 50110 "E" extends "T1""#)];
    // Lines 7 and 9 are the write and the call of `Between`.
    const MORE: &str = r#"codeunit 50191 "D"
{
    procedure Between()
    var
        L: Record "Log"; R: Record "T1";
    begin
        L.Insert();
        R.Insert(true);
        AfterInsert();
    end;

    procedure AfterInsert()
    begin
    end;

    procedure Validates()
    var
        L: Record "Log"; R: Record "T1";
    begin
        L.Insert();
        R.Validate(No, 'X');
        AfterValidate();
    end;

    procedure AfterValidate()
    begin
    end;

    procedure WritesAfterInsert()
    var
        L: Record "Log"; R: Record "T1";
    begin
        R.Insert(true);
        L.Insert();
    end;

    procedure WritesAfterValidate()
    var
        L: Record "Log"; R: Record "T1";
    begin
        R.Validate(No, 'X');
        L.Insert();
    end;

    procedure CommitsAfterInsert()
    var
        R: Record "T1";
    begin
        R.Insert(true);
        Commit();
    end;

    procedure CommitsAfterValidate()
    var
        R: Record "T1";
    begin
        R.Validate(No, 'X');
        Commit();
    end;
}
"#;
    const PENDING: &str = "callers-have-pending-writes";
    const SUCCESS: &str = "commits-on-success-path";
    const WRITES: &str = "writes-table:Log";
    let insert = |code: &str| {
        format!("{{\n    trigger OnAfterInsert()\n    begin\n        {code}\n    end;\n}}")
    };
    let validate = |code: &str| {
        format!(
            "{{\n    fields\n    {{\n        modify(No)\n        {{\n            trigger \
             OnAfterValidate()\n            begin\n                {code}\n            end;\n        \
             }}\n    }}\n}}"
        )
    };
    let (commit, error) = ("Commit();", "Error('X');");
    let between: &[&str] = &["--after", "src/more.al:7", "--before", "src/more.al:9"];
    let rows: [(&str, String, &str, &str, &[&str]); 13] = [
        ("commit", insert(commit), "D::AfterInsert", PENDING, &[]),
        ("commit", validate(commit), "D::AfterValidate", PENDING, &[]),
        (
            "commit",
            insert(commit),
            "D::Between",
            "commit-between",
            between,
        ),
        ("commit", insert(commit), "D::Between", "may-commit", &[]),
        ("error", insert(error), "D::AfterInsert", PENDING, &[]),
        ("error", validate(error), "D::AfterValidate", PENDING, &[]),
        ("error", insert(error), "D::WritesAfterInsert", WRITES, &[]),
        (
            "error",
            validate(error),
            "D::WritesAfterValidate",
            WRITES,
            &[],
        ),
        (
            "error",
            insert(error),
            "D::CommitsAfterInsert",
            SUCCESS,
            &[],
        ),
        (
            "error",
            validate(error),
            "D::CommitsAfterValidate",
            SUCCESS,
            &[],
        ),
        ("error", insert(error), "D::Between", "throws-error", &[]),
        ("exit", insert("exit;"), "D::WritesAfterInsert", WRITES, &[]),
        ("nothing", insert(""), "D::AfterInsert", PENDING, &[]),
    ];
    let mut wrong = Vec::new();
    for (name, body, routine, question, sites) in rows {
        let spellings = [
            split(TABLES, &body),
            whole(TABLES, &body),
            whole(GUARDED, &body),
        ];
        let got = spellings.map(|extension| {
            let t = tempfile::tempdir().unwrap();
            workspace(t.path(), &extension, MORE);
            let ws = t.path().to_str().unwrap();
            let mut args = vec!["prove", ws, routine, question, "--deterministic"];
            args.extend(sites);
            let v = alsem(&args);
            let answer = &v["payload"]["result"]["answer"];
            answer.as_str().unwrap_or("none").to_string()
        });
        // Where the base is another in each build, `unknown` may stand for the guarded one's `yes`.
        if got.iter().any(|a| a == "no" || a == "none") || got[0] != got[1] {
            wrong.push(format!(
                "{name}: {routine} {question}: split, whole, guarded: {got:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The base's own trigger writes, the extension's does not: the write is there in every build.
#[test]
fn the_bases_own_trigger_still_writes() {
    const MORE: &str = r#"table 50104 "T4"
{
    fields { field(1; No; Code[20]) { } }
    keys { key(PK; No) { } }
    trigger OnInsert()
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
codeunit 50191 "D"
{
    procedure Insert4()
    var
        R: Record "T4";
    begin
        R.Insert(true);
    end;
}
"#;
    const T4_FIRST: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T4""#),
        ("#else", r#"tableextension 50110 "E" extends "T2""#),
    ];
    const T4_LAST: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T2""#),
        ("#else", r#"tableextension 50110 "E" extends "T4""#),
    ];
    let body = "{\n    trigger OnBeforeInsert()\n    begin\n        Error('X');\n    end;\n}";
    for arms in [T4_FIRST, T4_LAST] {
        assert_eq!(writes_log(arms, body, MORE, "D::Insert4"), ["yes", "yes"]);
    }
}

/// A routine of the shared body is there in every build, but on another base each time: a call to
/// it through one base is not decided.
#[test]
fn a_procedure_of_the_shared_body_is_on_no_base_for_certain() {
    const MORE: &str = r#"codeunit 50191 "D"
{
    procedure Foo1()
    var
        R: Record "T1";
    begin
        R.Foo();
    end;

    procedure Foo2()
    var
        R: Record "T2";
    begin
        R.Foo();
    end;
}
"#;
    let body = "{\n    procedure Foo()\n    var\n        L: Record \"Log\";\n    begin\n        \
                L.Insert();\n    end;\n}";
    for routine in ["D::Foo1", "D::Foo2"] {
        let got = writes_log(TABLES, body, MORE, routine);
        assert_eq!(got, ["unknown", "unknown"], "{routine}");
    }
}

/// `v` without the places in the source, which the two spellings have in different lines, and each
/// list as a set: the whole copies' two places are one entry then.
fn without_places(v: &Value) -> Value {
    const PLACES: [&str; 8] = [
        "line",
        "column",
        "anchor",
        "location",
        "range",
        "span",
        "generatedat",
        "otherdeclarations",
    ];
    match v {
        Value::Object(m) => Value::Object(
            (m.iter())
                .filter(|(k, _)| {
                    let k = k.to_lowercase();
                    !PLACES.iter().any(|p| k.contains(p))
                })
                .map(|(k, v)| (k.clone(), without_places(v)))
                .collect(),
        ),
        Value::Array(a) => {
            let mut out: Vec<Value> = a.iter().map(without_places).collect();
            out.sort_by_key(ToString::to_string);
            out.dedup();
            Value::Array(out)
        }
        _ => v.clone(),
    }
}

/// Where `a` and `b` ([`without_places`]) differ, by path: the values, or a list's entries that the
/// other lacks.
fn differences(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                let at = |m: &serde_json::Map<String, Value>| m.get(k).cloned().unwrap_or_default();
                differences(&at(x), &at(y), &format!("{path}.{k}"), out);
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == 1 && y.len() == 1 => {
            differences(&x[0], &y[0], path, out);
        }
        (Value::Array(x), Value::Array(y)) => {
            let only = |x: &[Value], y: &[Value], side: &str, out: &mut Vec<String>| {
                for v in x.iter().filter(|v| !y.contains(v)) {
                    out.push(format!("{path}: only {side}: {v}"));
                }
            };
            only(x, y, "split", out);
            only(y, x, "whole", out);
        }
        _ if a != b => out.push(format!("{path}: {a} | {b}")),
        _ => {}
    }
}

/// The lists in `v` that hold one entry (an object) twice, by their path.
fn twice(v: &Value, path: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => m
            .iter()
            .for_each(|(k, v)| twice(v, &format!("{path}.{k}"), out)),
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                if x.is_object() && a[..i].contains(x) {
                    out.push(format!("{path}: {x}"));
                }
                twice(x, path, out);
            }
        }
        _ => {}
    }
}

/// The copies of a split header share one body. No output lists it, or what it does, twice, and
/// each says of it what it says of whole copies.
#[test]
fn the_shared_body_is_nowhere_listed_twice() {
    const MORE: &str = r#"codeunit 50191 "D"
{
    procedure Run1()
    var
        R: Record "T1";
    begin
        R.Insert(true);
        Raise();
    end;

    [IntegrationEvent(false, false)]
    procedure Raise()
    begin
    end;
}
"#;
    // An unfiltered `DeleteAll`, a write in a loop, a call in the object, a dead procedure and a
    // subscriber: something to say for the detectors and for every list.
    let body = r#"{
    fields { field(50110; Flag; Boolean) { } }
    trigger OnAfterInsert()
    begin
        Work();
    end;

    local procedure Work()
    var
        L: Record "Log";
        I: Integer;
    begin
        L.DeleteAll();
        for I := 1 to 10 do
            L.Insert();
    end;

    local procedure Dead()
    begin
    end;
}"#;
    let asks: [&[&str]; 5] = [
        &[
            "query", "touches", "WS", "--table", "Log", "--format", "json",
        ],
        &[
            "query",
            "effects",
            "WS",
            "--routine",
            "C::Insert1",
            "--format",
            "json",
        ],
        &["explain", "WS", "--routine", "E::Work", "--format", "json"],
        &["fingerprint", "WS", "--inventory-only", "--format", "json"],
        &["graph", "WS"],
    ];
    let mut wrong = Vec::new();
    for ask in asks {
        let [split, whole] = [split(TABLES, body), whole(TABLES, body)].map(|extension| {
            let t = tempfile::tempdir().unwrap();
            workspace(&t.path().join("ws"), &extension, MORE);
            let ws = t.path().join("ws");
            let ws = ws.to_str().unwrap();
            let args: Vec<&str> = (ask.iter())
                .map(|a| if *a == "WS" { ws } else { a })
                .collect();
            let out = command(env!("CARGO_BIN_EXE_alsem"))
                .args(&args)
                .env("RUST_LOG", "off")
                .output()
                .unwrap();
            let text = String::from_utf8(out.stdout).unwrap().replace(ws, "WS");
            assert!(
                text.contains("50110"),
                "{args:?} says nothing of `E`: {text}"
            );
            // `graph` writes a line per row.
            let rows = serde_json::Deserializer::from_str(&text).into_iter::<Value>();
            Value::Array(rows.map(Result::unwrap).collect())
        });
        let mut double = Vec::new();
        twice(&split, "", &mut double);
        if !double.is_empty() {
            wrong.push(format!("{ask:?}: twice: {double:#?}"));
        }
        // Of the effects only what they are: the document numbers its routines, and a write the cone
        // names at one place says nothing of the other copy's place (its `literalRoute`).
        let said = |v: &Value| match v[0]["payload"]["effects"].as_array() {
            Some(rows) if ask[1] == "effects" => {
                let row =
                    |r: &Value| serde_json::json!([r["op"], r["operationId"], r["tempState"]]);
                without_places(&rows.iter().map(row).collect())
            }
            _ => without_places(v),
        };
        let (s, w) = (said(&split), said(&whole));
        let mut differ = Vec::new();
        differences(&s, &w, "", &mut differ);
        if !differ.is_empty() {
            wrong.push(format!("{ask:?}: split, whole: {differ:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Every detector says of the shared body what it says of whole copies, and says it once: the same
/// (detector, code at the place, text), and in the split header no two at one place.
///
/// DISCRIMINATION: `finish_run` without `one_finding_per_shared_body` gives the findings twice.
#[test]
fn every_detector_reports_the_shared_body_once() {
    let body = r#"{
    fields { field(50110; Flag; Boolean) { } }
    trigger OnAfterInsert()
    begin
        Work(1);
        Touch();
    end;

    local procedure Work(Unused: Integer)
    var
        L: Record "Log";
        I: Integer;
    begin
        L.DeleteAll();
        for I := 1 to 10 do begin
            L.Insert();
            Commit();
        end;
        L.FindSet();
        L.Modify();
    end;

    local procedure Touch()
    begin
        if Rec.FindSet() then
            repeat
                Rec.No := 'X';
                Rec.Modify();
            until Rec.Next() = 0;
        Rec.DeleteAll();
        exit;
        Rec.Get('X');
    end;

    local procedure Dead()
    begin
    end;
}"#;
    let all = al_sem::engine::l5::detectors::registered_detectors();
    let all = (all.into_iter().map(|d| d.name))
        .collect::<Vec<_>>()
        .join(",");
    let [split, whole] = [split(TABLES, body), whole(TABLES, body)].map(|extension| {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, "");
        let ws = t.path().to_str().unwrap();
        let v = alsem(&[
            "analyze",
            ws,
            "--detector",
            &all,
            "--format",
            "json",
            "--deterministic",
        ]);
        let findings = v["payload"]["findings"].as_array().unwrap();
        let said = |f: &Value| {
            let at = &f["primaryLocation"];
            let file = at["file"].as_str().unwrap().trim_start_matches("ws:");
            let line = at["line"].as_u64().unwrap() as usize;
            let source = std::fs::read_to_string(t.path().join(file)).unwrap();
            // The text without its line numbers.
            let text = format!("{}: {}", f["title"], f["rootCause"]);
            let mut parts = text.split("line ");
            let mut text = parts.next().unwrap().to_string();
            for p in parts {
                text += p.trim_start_matches(|c: char| c.is_ascii_digit());
            }
            let code = source.lines().nth(line - 1).unwrap().trim();
            (line, format!("{}: {code}: {text}", f["detector"]))
        };
        findings.iter().map(said).collect::<Vec<_>>()
    });
    let mut once = split.clone();
    once.sort();
    once.dedup();
    assert_eq!(once.len(), split.len(), "twice at one place: {split:#?}");
    let set = |v: &[(usize, String)]| -> std::collections::BTreeSet<String> {
        v.iter().map(|(_, s)| s.clone()).collect()
    };
    let (s, w) = (set(&split), set(&whole));
    let only = |a: &std::collections::BTreeSet<String>, b| -> Vec<String> {
        a.difference(b).cloned().collect()
    };
    assert_eq!(only(&s, &w), only(&w, &s), "only split, only whole");
    let detectors: std::collections::BTreeSet<&str> =
        s.iter().map(|f| f.split(':').next().unwrap()).collect();
    assert!(detectors.len() > 4, "too few to compare: {detectors:?}");
}

/// What is counted over the source counts the shared body once, as under one plain header: the
/// routines of `analyze`'s coverage, and each procedure of `--project --analyze`.
///
/// DISCRIMINATION, one break at a time: `project_coverage` without its `object_copy` filter, and
/// `file_metrics` without its skip, each count `Work` once per arm.
#[test]
fn the_shared_body_is_counted_once() {
    let body = "{\n    procedure Work()\n    begin\n        if true then;\n    end;\n}\n";
    let plain = format!("tableextension 50110 \"E\" extends \"T1\"\n{body}");
    let [split, plain] = [split(THREE, body), plain].map(|extension| {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, "");
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["analyze", ws, "--format", "json", "--deterministic"]);
        let routines = v["payload"]["summary"]["routinesAnalyzed"].clone();
        assert!(routines.is_u64(), "{v:#}");
        let out = command(env!("CARGO_BIN_EXE_al-call-hierarchy"))
            .args(["--project", ws, "--analyze", "--format", "csv"])
            .args(["--no-telemetry"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let rows = String::from_utf8(out.stdout).unwrap();
        (routines, rows.matches(",Work,").count())
    });
    assert_eq!(plain.1, 1);
    assert_eq!(split, plain);
}

/// Both copies' operations on `Rec` stand at one place, on two tables: `query effects` judges the
/// route of each as it does for whole copies, not by the other's.
#[test]
fn a_route_is_not_judged_by_the_other_copys_table() {
    let body = "{\n    trigger OnAfterInsert()\n    begin\n        Rec.Modify();\n        \
                Rec.Delete();\n    end;\n}";
    for routine in ["C::Insert1", "C::Insert2"] {
        let [split, whole] = [split(TABLES, body), whole(TABLES, body)].map(|extension| {
            let t = tempfile::tempdir().unwrap();
            workspace(t.path(), &extension, "");
            let ws = t.path().to_str().unwrap();
            let v = alsem(&[
                "query",
                "effects",
                ws,
                "--routine",
                routine,
                "--format",
                "json",
            ]);
            let rows = v["payload"]["effects"].as_array().unwrap();
            let judged = |r: &Value| {
                let route = &r["literalRoute"]["status"];
                format!("{} {} {route}", r["op"], r["operationId"])
            };
            let mut rows: Vec<String> = rows.iter().map(judged).collect();
            rows.sort();
            rows
        });
        assert!(split.len() > 2, "{split:?}");
        assert_eq!(split, whole, "{routine}");
    }
}

/// What only one base has, in the forms that a name in the shared body can take it: a procedure or
/// variable of the base, one of its page's part, or a trigger that a platform method runs.
const ONE_BASE: &str = r#"table 50104 "T4"
{
    fields { field(1; No; Code[20]) { } }
    keys { key(PK; No) { } }
    protected var
        PL: Record "Log";
        H: Codeunit "H";

    procedure Foo(): Boolean
    var
        L: Record "Log";
    begin
        L.Insert();
        Commit();
        Error('X');
    end;

    procedure FindFirst(X: Integer)
    var
        L: Record "Log";
    begin
        L.Insert();
    end;

    protected procedure SetRecFilter(X: Integer)
    var
        L: Record "Log";
    begin
        L.Insert();
    end;

    protected procedure ProtFoo(): Boolean
    var
        L: Record "Log";
    begin
        L.Insert();
    end;

    [IntegrationEvent(false, false)]
    procedure Raise()
    begin
    end;
}
codeunit 50104 "H"
{
    procedure DoIt(): Boolean
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
page 50105 "Sub"
{
    PageType = ListPart;

    procedure Flag(): Boolean
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
page 50104 "P4"
{
    SourceTable = "T4";
    layout { area(Content) { part(Lines; "Sub") { } } }

    procedure Foo(): Boolean
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
report 50104 "R4"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(Item; "T3")
        {
            trigger OnAfterGetRecord()
            var
                L: Record "Log";
            begin
                L.Insert();
            end;
        }
    }
}
"#;
const T4_FIRST: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T4""#),
    ("#else", r#"tableextension 50110 "E" extends "T2""#),
];
const T4_LAST: Arms = &[
    ("#if A", r#"tableextension 50110 "E" extends "T2""#),
    ("#else", r#"tableextension 50110 "E" extends "T4""#),
];

/// A body whose `W` holds `statement`.
fn doing(statement: &str) -> String {
    format!("{{\n    procedure W()\n    begin\n        {statement}\n    end;\n}}")
}

/// Whatever form the name takes and whichever arm has the base, the body's code is no `no`. A plain
/// extension of that base says `yes`: every row is a real write.
#[test]
fn what_only_one_base_has_is_unknown_in_the_shared_body() {
    const P4_FIRST: Arms = &[
        ("#if A", r#"pageextension 50110 "E" extends "P4""#),
        ("#else", r#"pageextension 50110 "E" extends "P2""#),
    ];
    const P4_LAST: Arms = &[
        ("#if A", r#"pageextension 50110 "E" extends "P2""#),
        ("#else", r#"pageextension 50110 "E" extends "P4""#),
    ];
    const R4_FIRST: Arms = &[
        ("#if A", r#"reportextension 50110 "E" extends "R4""#),
        ("#else", r#"reportextension 50110 "E" extends "R2""#),
    ];
    const R4_LAST: Arms = &[
        ("#if A", r#"reportextension 50110 "E" extends "R2""#),
        ("#else", r#"reportextension 50110 "E" extends "R4""#),
    ];
    let table: &[Arms] = &[T4_FIRST, T4_LAST];
    let page: &[Arms] = &[P4_FIRST, P4_LAST];
    let report: &[Arms] = &[R4_FIRST, R4_LAST];
    let rows = [
        (table, "if Foo then;"),
        (table, "if Rec.Foo then;"),
        (table, "if Foo() then;"),
        (table, "Rec.FindFirst(7);"),
        (table, "FindFirst(7);"),
        (table, "Rec.SetRecFilter(7);"),
        (table, "if Rec.ProtFoo then;"),
        (table, "if PL.Insert then;"),
        (table, "if H.DoIt then;"),
        (page, "if Foo then;"),
        (page, "Rec.FindFirst(7);"),
        (page, "if CurrPage.Lines.Page.Flag then;"),
        (report, "CurrReport.Run();"),
    ];
    let mut wrong = Vec::new();
    for (forms, statement) in rows {
        for (i, arms) in forms.iter().enumerate() {
            let got = writes_log(arms, &doing(statement), ONE_BASE, "E::W");
            if got != ["unknown", "unknown"] {
                wrong.push(format!(
                    "{statement}: base in arm {i}: split, whole: {got:?}"
                ));
            }
        }
        let (_, header) = forms[0][0];
        let plain = &[("", header)];
        let t = tempfile::tempdir().unwrap();
        workspace(
            t.path(),
            &format!("{}\n{}\n", plain[0].1, doing(statement)),
            ONE_BASE,
        );
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["prove", ws, "E::W", "writes-table:Log", "--deterministic"]);
        let answer = &v["payload"]["result"]["answer"];
        if answer != "yes" {
            wrong.push(format!("{statement}: plain: {answer}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Two spellings of a split header that alc compiles and the grammar gives as an ERROR today: only the
/// last base is read, and the code the parser lost leaves the other one open. Asserted is "not `no`",
/// not the answer: once the grammar reads both bases, today's `yes` and `unknown` may change places.
#[test]
fn a_split_header_the_grammar_cannot_read_rules_nothing_out() {
    const HEADER: &str = r#"tableextension 50110 "E" extends"#;
    let inline = |a: &str, b: &str, body: &str| {
        format!("{HEADER}\n#if A\n\"{a}\"\n#else\n\"{b}\"\n#endif\n{body}\n")
    };
    let two_ifs = |a: &str, b: &str, body: &str| {
        format!("#if A\n{HEADER} \"{a}\"\n#endif\n#if not A\n{HEADER} \"{b}\"\n#endif\n{body}\n")
    };
    let mut wrong = Vec::new();
    let mut ask = |extension: String, routine: &str| {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, ONE_BASE);
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["prove", ws, routine, "writes-table:Log", "--deterministic"]);
        let answer = &v["payload"]["result"]["answer"];
        if answer != "yes" && answer != "unknown" {
            wrong.push(format!("{routine}: {answer}: {extension}"));
        }
    };
    // What the extension adds, on either base.
    let trigger = inserts("OnAfterInsert");
    for (a, b) in [("T1", "T2"), ("T2", "T1")] {
        for routine in ["C::Insert1", "C::Insert2"] {
            ask(inline(a, b, &trigger), routine);
            ask(two_ifs(a, b, &trigger), routine);
        }
    }
    // What the body takes from the base, whichever arm has it.
    for statement in ["if Foo then;", "Rec.FindFirst(7);", "if PL.Insert then;"] {
        for (a, b) in [("T4", "T2"), ("T2", "T4")] {
            ask(inline(a, b, &doing(statement)), "E::W");
            ask(two_ifs(a, b, &doing(statement)), "E::W");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Each reader, not only `writes-table`: none rules out for the shared body, or for what it may call,
/// what one of its bases would add. `W` calls `Foo` and `Raise` of `T4` by a bare name.
#[test]
fn every_reader_leaves_the_shared_body_open() {
    let body = "{\n    procedure W()\n    var\n        L: Record \"Log\";\n    begin\n        \
                L.Insert();\n        if Foo then;\n        Raise();\n    end;\n}";
    let plain = format!("{}\n{body}\n", T4_FIRST[0].1);
    let forms = [
        ("plain", plain),
        ("first", split(T4_FIRST, body)),
        ("last", split(T4_LAST, body)),
        ("whole", whole(T4_LAST, body)),
    ];
    let mut wrong = Vec::new();
    for (form, extension) in forms {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, ONE_BASE);
        let ws = t.path().to_str().unwrap();
        let mut not = |what: &str, bad: bool, v: &Value| {
            if bad {
                wrong.push(format!("{form}: {what}: {v}"));
            }
        };
        let ask = |routine: &str, question: &str| {
            let v = alsem(&["prove", ws, routine, question, "--deterministic"]);
            v["payload"]["result"].clone()
        };
        for question in ["throws-error", "may-commit", "commits-on-success-path"] {
            let r = ask("E::W", question);
            not(question, r["answer"] == "no", &r);
            if form != "plain" && r["answer"] == "unknown" {
                let said = r.to_string().contains("extends depends on the build");
                not("the reason", !said, &r);
            }
        }
        let at = |code: &str| {
            let line = extension.lines().position(|l| l.contains(code)).unwrap() + 1;
            format!("src/ext.al:{line}")
        };
        let (after, before) = (at("L.Insert();"), at("Raise();"));
        let mut args = vec!["prove", ws, "E::W", "commit-between"];
        args.extend(["--after", &after, "--before", &before]);
        let r = alsem(&args)["payload"]["result"].clone();
        let said = r["answer"] == "yes" || r.to_string().contains("extends depends on the build");
        not("commit-between", r["answer"] == "no" || !said, &r);
        if form == "plain" {
            continue;
        }
        let v = alsem(&["digest", ws, "--routine", "E::W", "--format", "json"]);
        let said = v.to_string().contains("extends depends on the build");
        not("digest", !said, &v["payload"]);
        let v = alsem(&[
            "query",
            "effects",
            ws,
            "--routine",
            "E::W",
            "--format",
            "json",
        ]);
        let scope = &v["payload"]["result"]["scope"];
        not(
            "query effects",
            scope.to_string().contains("\"exhaustive\""),
            scope,
        );
        let v = alsem(&["explain", ws, "--routine", "T4::Foo", "--format", "json"]);
        not(
            "explain",
            !v.to_string().contains("\"expressionCaller\":true"),
            &v["payload"],
        );
        let v = alsem(&["events", "contract", ws, "--format", "json"]);
        not("events contract", v["summary"]["neverRaised"] != 0, &v);
        let v = alsem(&["analyze", ws, "--format", "json", "--deterministic"]);
        let found = v["payload"]["findings"].to_string();
        let dead = found.contains("d14-dead-routine") || found.contains("d32-");
        not("d14, d32", dead, &v["payload"]["findings"]);
        let out = command(env!("CARGO_BIN_EXE_alsem"))
            .args(["graph", ws])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let foo = (text.lines())
            .find(|l| l.contains("\"T4\"") && l.contains("\"Foo\""))
            .unwrap_or("");
        not(
            "graph",
            !foo.contains("expressionCaller"),
            &Value::String(foo.into()),
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Upward, with everything internal so that no code outside can call it: the shared body stays a
/// possible caller of what its base's variables run and its base's procedures are, also from a body
/// that `#if` splits. A plain extension of that base says `yes`: every row is a real call.
///
/// DISCRIMINATION, one at a time: without `base_varies` at `full.rs`'s `unseen_call` the `H.Run` rows
/// are `no`; without the split bodies in `declared_calls::body_names` the `split body` rows are;
/// without `callers_context.rs`'s `names_vary` block the `Quiet` row does not say why.
#[test]
fn the_shared_body_may_call_what_nothing_else_does() {
    const BASE: &str = r#"table 50105 "T5"
{
    Access = Internal;
    fields { field(1; No; Code[20]) { } field(2; Kind; Option) { OptionMembers = A,B; } }
    protected var
        H: Codeunit "R5";

    internal procedure Fails(): Boolean
    begin
        Error('x');
    end;

    internal procedure Line(): Record "T5"
    begin
        Error('x');
    end;

    internal procedure Writes(): Boolean
    var
        L: Record "Log";
    begin
        L.Insert();
    end;
}
codeunit 50105 "R5"
{
    Access = Internal;
    trigger OnRun()
    var
        X: Codeunit "X5";
    begin
        X.Work();
    end;
}
codeunit 50106 "X5"
{
    Access = Internal;
    procedure Work()
    begin
        Error('x');
    end;

    procedure Quiet()
    begin
    end;
}
"#;
    const FIRST: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T5""#),
        ("#else", r#"tableextension 50110 "E" extends "T2""#),
    ];
    const LAST: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T2""#),
        ("#else", r#"tableextension 50110 "E" extends "T5""#),
    ];
    let one = |code: &str| {
        format!(
            "{{\n    procedure W()\n    var\n        L: Record \"Log\";\n        X: Codeunit \
             \"X5\";\n    begin\n        {code}\n    end;\n}}"
        )
    };
    let split_body = "{\n    procedure W()\n#if Z\n    var\n        I: Integer;\n    begin\n        if Fails \
                      then;\n    end;\n#else\n    begin\n        if Fails then;\n    end;\n#endif\n}";
    let pending = "callers-have-pending-writes";
    let rows = [
        (
            "H.Run",
            one("if H.Run then;"),
            "X5::Work",
            "callers-intercept-errors",
        ),
        (
            "H.Run, after a write",
            one("L.Insert();\n        H.Run();"),
            "X5::Work",
            pending,
        ),
        (
            "Quiet",
            one("if Writes then;\n        X.Quiet();"),
            "X5::Quiet",
            pending,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, body, routine, question) in rows {
        let plain = format!("{}\n{body}\n", FIRST[0].1);
        let forms = [
            ("plain", plain, "yes"),
            ("first", split(FIRST, &body), "unknown"),
            ("last", split(LAST, &body), "unknown"),
            ("whole", whole(LAST, &body), "unknown"),
        ];
        for (form, extension, want) in forms {
            let t = tempfile::tempdir().unwrap();
            workspace(t.path(), &extension, BASE);
            let ws = t.path().to_str().unwrap();
            let v = alsem(&[
                "prove",
                ws,
                routine,
                question,
                "--no-dependents",
                "--deterministic",
            ]);
            let r = &v["payload"]["result"];
            let why = "depends on the build, so another build may run other procedures";
            let unsaid = name == "Quiet" && form != "plain" && !r.to_string().contains(why);
            if r["answer"] != want || unsaid {
                wrong.push(format!("{name}, {form}: {r}"));
            }
        }
    }
    // A name before `::` runs a procedure too.
    let enum_value = one("if 0 = Line().Kind::A then;");
    for (extension, routine) in [
        (split(FIRST, split_body), "T5::Fails"),
        (split(LAST, split_body), "T5::Fails"),
        (whole(LAST, split_body), "T5::Fails"),
        (split(FIRST, &enum_value), "T5::Line"),
        (split(LAST, &enum_value), "T5::Line"),
    ] {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, BASE);
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["explain", ws, "--routine", routine, "--format", "json"]);
        if !v.to_string().contains("\"expressionCaller\":true") {
            wrong.push(format!("{routine}: {extension}: {}", v["payload"]));
        }
    }
    let work = |ws: &Path, question: &str| {
        let ws = ws.to_str().unwrap();
        let ask = ["prove", ws, "X5::Work", question, "--no-dependents"];
        alsem(&ask)["payload"]["result"].clone()
    };
    let ask = |extension: &str, question: &str, more: &str| {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), extension, &format!("{BASE}{more}"));
        work(t.path(), question)
    };
    // Two bases with one name, in two namespaces. One app can't have both (AL0197), so the second is
    // another app's.
    const TWO: &str = r#"namespace Two;
table 50207 "T5"
{
    fields { field(1; No; Code[20]) { } }
}
"#;
    const DEP: &str = r#""id":"11861186-0000-4000-8000-000000001187","name":"D1186","publisher":"t","version":"1.0.0.0""#;
    const NAMESPACES: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends One."T5""#),
        ("#else", r#"tableextension 50110 "E" extends Two."T5""#),
    ];
    let runs = one("if H.Run then;");
    let copy = |at: usize| format!("{}\n{runs}\n#endif\n", NAMESPACES[at].1);
    let (first, second) = (format!("#if A\n{}", copy(0)), copy(1));
    let second = format!("#if not A\n{second}");
    for (extension, second_file) in [
        (split(NAMESPACES, &runs), ""),
        (whole(NAMESPACES, &runs), ""),
        (first, second.as_str()),
    ] {
        let t = tempfile::tempdir().unwrap();
        let (ws, dep) = (t.path().join("ws"), t.path().join("dep"));
        workspace(&ws, &extension, &format!("namespace One;\n{BASE}"));
        std::fs::create_dir_all(dep.join("src")).unwrap();
        for (file, text) in [
            (
                dep.join("app.json"),
                &*format!(r#"{{{DEP},"runtime":"15.0","dependencies":[]}}"#),
            ),
            (dep.join("src/two.al"), TWO),
            (
                ws.join("al-sem.dependencies.json"),
                r#"{"sources":["../dep"]}"#,
            ),
            (
                ws.join("app.json"),
                &format!(
                    r#"{{"id":"11861186-0000-4000-8000-000000001186","name":"E1186","publisher":"t","version":"1.0.0.0","runtime":"15.0","target":"OnPrem","dependencies":[{{{DEP}}}]}}"#
                ),
            ),
            (ws.join("src/second.al"), second_file),
        ] {
            std::fs::write(file, text).unwrap();
        }
        let r = work(&ws, "callers-intercept-errors");
        if r["answer"] != "unknown" {
            wrong.push(format!("namespaces: {extension}: {r}"));
        }
    }
    // What the body leaves open is still open in the code that validates the field, also after the
    // body's own `Commit`. No call enters the body, so none is undecided there.
    let entered = |code: &str| {
        format!(
            "{{\n    fields\n    {{\n        modify(No)\n        {{\n            trigger OnAfterValidate()\n            \
             var\n                L: Record \"Log\";\n            begin\n                {code}\n            \
             end;\n        }}\n    }}\n}}"
        )
    };
    const CALLER: &str = r#"codeunit 50109 "D5"
{
    procedure Go()
    var
        T: Record "T5";
        X: Codeunit "X5";
    begin
        T.Validate(No);
        X.Work();
    end;
}
"#;
    for code in [
        "if Writes then;",
        "L.Insert();\n        Commit();\n        if Writes then;",
    ] {
        let body = entered(code);
        let r = ask(&format!("{}\n{body}\n", FIRST[0].1), pending, CALLER);
        assert_eq!(r["answer"], "yes", "precondition, {code}: {r}");
        for extension in [split(FIRST, &body), split(LAST, &body), whole(LAST, &body)] {
            let r = ask(&extension, pending, CALLER);
            if r["answer"] == "no" {
                wrong.push(format!("left open: {extension}: {r}"));
            }
        }
    }
    // The save of a page may run the trigger of the page it is in some build, with the insert open.
    const SAVED: &str = r#"page 50107 "S5"
{
    SourceTable = "T5";
    trigger OnModifyRecord(): Boolean
    var
        X: Codeunit "X5";
    begin
        X.Work();
    end;
}
page 50108 "S6" { SourceTable = "T5"; }
"#;
    const SAVES: Arms = &[
        ("#if A", r#"pageextension 50110 "E" extends "S5""#),
        ("#else", r#"pageextension 50110 "E" extends "S6""#),
    ];
    let save = "{\n    actions\n    {\n        addlast(Processing)\n        {\n            action(Go)\n            \
                {\n                trigger OnAction()\n                var\n                    L: Record \
                \"Log\";\n                begin\n                    L.Insert();\n                    \
                Rec.Kind := Rec.Kind::B;\n                    CurrPage.SaveRecord();\n                \
                end;\n            }\n        }\n    }\n}";
    let plain = format!("{}\n{save}\n", SAVES[0].1);
    let r = ask(&plain, pending, SAVED);
    assert_eq!(r["answer"], "yes", "precondition: {r}");
    for extension in [split(SAVES, save), whole(SAVES, save)] {
        let r = ask(&extension, pending, SAVED);
        if r["answer"] == "no" {
            wrong.push(format!("page save: {extension}: {r}"));
        }
    }
    // The graph says that the trigger may not run (without `project.rs`'s `undecided` arm: no reason).
    for (extension, why) in [
        (plain, None),
        (split(SAVES, save), Some("ambiguousDispatch")),
    ] {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, &format!("{BASE}{SAVED}"));
        let out = command(env!("CARGO_BIN_EXE_alsem"))
            .args(["graph", t.path().to_str().unwrap()])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let lines: Vec<Value> = (text.lines())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let trigger = (lines.iter())
            .find(|l| l["t"] == "node" && l["v"]["memberName"] == "OnModifyRecord")
            .unwrap_or_else(|| panic!("no trigger: {text}"));
        let edges: Vec<&Value> = (lines.iter())
            .filter(|l| l["t"] == "edge" && l["v"]["callee"] == trigger["v"]["id"])
            .collect();
        assert!(!edges.is_empty(), "no edge to the trigger: {text}");
        if edges
            .iter()
            .any(|e| e["v"]["conditions"][0].as_str() != why)
        {
            wrong.push(format!("graph, page save: {extension}: {edges:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The lists say that they may miss something: a write through `PL`, a variable of `T4`, is no write
/// al-sem can place when the base depends on the build. And two answers that nothing but the mark
/// holds open: a body whose only call is `if Foo then`, and an event with a platform method's name.
///
/// DISCRIMINATION, one at a time: without `variesByBuild` in `touches`' table answer, without
/// `Coverage::names_vary`, without `NamesVary` in `query effects`' count, and without `names_vary` in
/// `undecided_calls.rs`, its own row fails.
#[test]
fn what_is_listed_may_not_be_all() {
    const EVENT: &str = r#"
table 50105 "T5"
{
    fields { field(1; No; Code[20]) { } }
    [IntegrationEvent(false, false)]
    procedure SetRecFilter(X: Integer)
    begin
    end;
}
codeunit 50108 "Tests"
{
    Subtype = Test;
    [Test]
    procedure Try()
    var
        T: Record "T5";
    begin
        T.FindFirst();
    end;
}
"#;
    const FIRST: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T5""#),
        ("#else", r#"tableextension 50110 "E" extends "T2""#),
    ];
    let said = "extends depends on the build";
    let mut wrong = Vec::new();
    let mut check = |arms: Arms, code: &str, look: &dyn Fn(&str) -> Vec<Seen>| {
        let body = doing(code);
        for extension in [split(arms, &body), whole(arms, &body)] {
            let t = tempfile::tempdir().unwrap();
            workspace(t.path(), &extension, &format!("{ONE_BASE}{EVENT}"));
            for (what, good, v) in look(t.path().to_str().unwrap()) {
                if !good {
                    wrong.push(format!("{what}: {extension}: {v}"));
                }
            }
        }
    };
    check(T4_FIRST, "PL.K := 1;\n        PL.Insert();", &|ws| {
        let table = alsem(&["query", "touches", ws, "--table", "Log", "--format", "json"]);
        let field = alsem(&[
            "query", "touches", ws, "--table", "Log", "--field", "K", "--format", "json",
        ]);
        let explain = alsem(&[
            "explain", ws, "--table", "Log", "--field", "K", "--format", "json",
        ]);
        let partial = |v: &Value| {
            v.to_string().contains(said) && !v.to_string().contains("\"analysis\":\"complete\"")
        };
        vec![
            (
                "touches, table",
                partial(&table),
                table["payload"]["result"].clone(),
            ),
            (
                "touches, field",
                partial(&field),
                field["payload"]["result"].clone(),
            ),
            (
                "explain, field",
                partial(&explain),
                explain["payload"].clone(),
            ),
        ]
    });
    check(T4_FIRST, "if Foo then;", &|ws| {
        let v = alsem(&[
            "query",
            "effects",
            ws,
            "--routine",
            "E::W",
            "--format",
            "json",
        ]);
        let scope = &v["payload"]["result"]["scope"];
        let open = !scope.to_string().contains("\"exhaustive\"") && v.to_string().contains(said);
        // Who calls `T4`'s `Foo`: each says that a caller may be missing.
        let foo = |args: &[&str]| {
            let routine = ["--routine", "T4::Foo", "--format", "json"];
            alsem(&[args, &routine[..]].concat())
        };
        let up = alsem(&[
            "query",
            "touches",
            ws,
            "--table",
            "Log",
            "--from",
            "T4::Foo",
            "--direction",
            "up",
            "--format",
            "json",
        ]);
        let up_open =
            up.to_string().contains(said) && !up.to_string().contains("\"analysis\":\"complete\"");
        // Their headers are partial too.
        let header = |v: &Value| v.to_string().contains("callers: ws:src/ext.al: ");
        let explain = foo(&["explain", ws]);
        let impact = foo(&["impact", ws]);
        let hidden = "\"byChannel\":{\"expressionCaller\":1}";
        // One that no such caller may call says nothing of it.
        let other = ["impact", ws, "--routine", "C::Insert1", "--format", "json"];
        let quiet = !alsem(&other).to_string().contains("variesByBuild");
        let impact_open = impact.to_string().contains(hidden) && header(&impact) && quiet;
        let tests = foo(&["tests", ws]);
        let tests_open = tests.to_string().contains("\"expression-caller\"")
            && tests.to_string().contains("\"analysis\":\"partial\"");
        vec![
            ("query effects", open, scope.clone()),
            ("touches, up", up_open, up),
            ("explain", header(&explain), explain),
            ("impact", impact_open, impact),
            ("tests", tests_open, tests),
        ]
    });
    check(FIRST, "Rec.SetRecFilter(7);", &|ws| {
        let v = alsem(&["events", "contract", ws, "--format", "json"]);
        // `T4`'s `Raise` is the one that nobody raises.
        let never = v["summary"]["neverRaised"] == 1;
        // The shared body has a row per base, and each of its calls is listed once.
        let at: Vec<String> = (v["rows"].as_array().unwrap().iter())
            .filter(|r| !r["raiseSite"].is_null())
            .map(|r| format!("{} {}", r["publisher"]["eventId"], r["raiseSite"]["anchor"]))
            .collect();
        let once = at.iter().collect::<std::collections::HashSet<_>>().len() == at.len();
        vec![("events contract", never && once && !at.is_empty(), v)]
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A subscription names the publisher by a base that is not loaded, and that only a later copy has.
///
/// DISCRIMINATION: with the first copy's base alone, d12 calls `OnFoo` dead.
#[test]
fn a_later_copys_base_counts_too() {
    const NOT_LOADED: Arms = &[
        ("#if A", r#"tableextension 50110 "E" extends "T1""#),
        ("#else", r#"tableextension 50110 "E" extends "Gone""#),
    ];
    let event =
        "{\n    [IntegrationEvent(false, false)]\n    procedure OnFoo()\n    begin\n    end;\n}";
    const SUBSCRIBER: &str = r#"codeunit 50193 "S"
{
    [EventSubscriber(ObjectType::Table, Database::"Gone", 'OnFoo', '', false, false)]
    local procedure Foo()
    begin
    end;
}
"#;
    let plain = format!("{}\n{event}\n", NOT_LOADED[0].1);
    for (extension, dead) in [
        (plain, true),
        (split(NOT_LOADED, event), false),
        (whole(NOT_LOADED, event), false),
    ] {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &extension, SUBSCRIBER);
        let ws = t.path().to_str().unwrap();
        let d12 = "d12-dead-integration-event";
        let v = alsem(&["analyze", ws, "--detector", d12, "--format", "json"]);
        let found = v["payload"]["findings"].as_array().unwrap();
        assert_eq!(!found.is_empty(), dead, "{extension}: {found:?}");
    }
}

/// A routine that only the second arm's copy has is counted too, and arms with two object numbers
/// count the body once, with the callers of both.
#[test]
fn a_routine_of_a_later_copy_is_counted() {
    let work = "    procedure Work()\n    begin\n        if true then;\n    end;\n";
    let later = format!("{{\n#if not A\n{work}#endif\n}}\n");
    let both = format!("{{\n{work}}}\n");
    // Only the second number's copy is called.
    const MORE: &str = r#"codeunit 50191 "D"
{
    trigger OnRun()
    var
        R: Record "T2";
    begin
        R.Work();
    end;
}
"#;
    for (name, arms, body) in [("later", TABLES, &later), ("numbers", NUMBERS, &both)] {
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &split(arms, body), MORE);
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["analyze", ws, "--format", "json", "--deterministic"]);
        // Two of each page, seven of `C`, `OnRun` and `Work`.
        assert_eq!(v["payload"]["summary"]["routinesAnalyzed"], 13, "{name}");
        let run = |format: &str| {
            let out = command(env!("CARGO_BIN_EXE_al-call-hierarchy"))
                .args(["--project", ws, "--analyze", "--format", format])
                .args(["--no-telemetry"])
                .env("RUST_LOG", "off")
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(run("csv").matches(",Work,").count(), 1, "{name}");
        let json = run("json");
        assert!(!json.contains(".Work' is never called"), "{name}: {json}");
    }
}

/// Code in the body on `Rec` works on the base of its own copy: the extension's trigger modifies
/// `T1` in one build and `T2` in the other. In an arm of the body only that copy has it.
///
/// DISCRIMINATION: `declaring::pick` without `object_copy` gives both copies' rows the first base,
/// and `query touches` counts no site of `E` for `T2`. `prove` cannot show it: it is open on every table here.
#[test]
fn the_body_works_on_the_record_of_its_own_copy() {
    let every = "{\n    procedure Work()\n    begin\n        Rec.Modify();\n    end;\n}";
    let not_a = "{\n#if not A\n    procedure Work()\n    begin\n        Rec.Modify();\n    end;\n\
                 #endif\n}";
    for (body, table, listed) in [
        (every, "T1", true),
        (every, "T2", true),
        (not_a, "T1", false),
        (not_a, "T2", true),
    ] {
        for extension in [split(TABLES, body), whole(TABLES, body)] {
            let t = tempfile::tempdir().unwrap();
            workspace(t.path(), &extension, "");
            let ws = t.path().to_str().unwrap();
            let ask = format!("writes-table:{table}");
            let v = alsem(&["prove", ws, "E::Work", &ask, "--deterministic"]);
            let answer = v["payload"]["result"]["answer"].as_str().unwrap_or("none");
            assert_ne!(answer, "no", "{table}: {extension}");
            assert!(listed || answer == "unknown", "{table}: {answer}");
            let v = alsem(&["query", "touches", ws, "--table", table, "--format", "json"]);
            let sites = &v["payload"]["up"]["directSites"]["workspaceByObject"];
            let writes = sites["TableExtension E"] == 1;
            assert_eq!(writes, listed, "{table}: {extension}: {sites}");
        }
    }
}
