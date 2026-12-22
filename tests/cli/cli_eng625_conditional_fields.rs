//! ENG-625: a field that some build lacks (declared inside an `#if` arm, or by only some
//! whole-object `#if` copies of its table) does not take a bare name for every build. The
//! declared-value lookup took it as the name's value and stopped, so in a report dataitem
//! trigger the request page table's `GuiAllowed` procedure, which writes, was dropped in the
//! build without the field: prove said `no`. Now the lookup is unsure there (`unknown`). A page
//! and a `TableNo` codeunit, whose record is the only place, read `unknown` too: the card's rule
//! (no build-by-build answer). The control is a plain field. A field of a table written as
//! whole-object `#if` copies is in some builds only even when every copy declares it: the
//! lowerer marks every field of an object in an arm (ENG-163), since it cannot tell whether
//! the copies cover every build. So that shape has no `no` control here.

use std::path::Path;
use std::process::Command;

/// `{ITEM}`: "UT Item", the table whose field may take the name.
const TABLES: &str = r#"table 50000 "UT Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    procedure GuiAllowed(): Boolean
    var
        Log: Record "UT Log";
    begin
        Log.Insert();
        exit(true);
    end;
}
table 50001 "UT Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
{ITEM}
"#;

/// "UT Item" with the field in an `#if` arm (the bug) or plain (the control).
const ITEM_FIELD_IN_ARM: &str = r#"table 50002 "UT Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
#if CLEAN
        field(2; GuiAllowed; Boolean) { }
#endif
    }
    keys { key(PK; Code) { } }
}
"#;

const ITEM_FIELD_PLAIN: &str = r#"table 50002 "UT Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; GuiAllowed; Boolean) { }
    }
    keys { key(PK; Code) { } }
}
"#;

/// "UT Item" as two whole-object `#if` copies, only the first declaring `GuiAllowed`.
const ITEM_COPIES: &str = r#"#if CLEAN
table 50002 "UT Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; GuiAllowed; Boolean) { }
    }
    keys { key(PK; Code) { } }
}
#else
table 50002 "UT Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
    keys { key(PK; Code) { } }
}
#endif
"#;

/// Each holder: its name, the calling routine, its object.
const HOLDERS: [(&str, &str, &str); 3] = [
    (
        "report dataitem, then the request page",
        "OnAfterGetRecord",
        r#"report 50171 "UT Report DI"
{
    dataset
    {
        dataitem(D; "UT Item")
        {
            trigger OnAfterGetRecord()
            begin
                if GuiAllowed then
                    exit;
            end;
        }
    }
    requestpage
    {
        SourceTable = "UT Tab";
    }
}
"#,
    ),
    (
        "page SourceTable",
        "P",
        r#"page 50160 "UT Page"
{
    SourceTable = "UT Item";
    procedure P()
    begin
        if GuiAllowed then
            exit;
    end;
}
"#,
    ),
    (
        "TableNo OnRun",
        "OnRun",
        r#"codeunit 50150 "UT Run"
{
    TableNo = "UT Item";
    trigger OnRun()
    begin
        if GuiAllowed then
            exit;
    end;
}
"#,
    ),
];

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// Whether `routine` writes `UT Log`, by `prove`, in a workspace of `source` alone.
fn answer(source: &str, routine: &str) -> String {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"62562562-0000-4000-8000-000000000625","name":"E625","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), source).unwrap();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["routineName"] == routine)
        .unwrap_or_else(|| panic!("precondition: {routine} is in the inventory"))["stableRoutineId"]
        .as_str()
        .unwrap()
        .to_string();
    alsem(
        t.path(),
        &["prove", "ws", &id, "writes-table:UT Log", "--deterministic"],
    )["payload"]["result"]["answer"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Every holder's answer with "UT Item" as given.
fn answers(item: &str) -> Vec<(&'static str, String)> {
    HOLDERS
        .iter()
        .map(|(holder, routine, object)| {
            let source = format!("{}{object}", TABLES.replace("{ITEM}", item));
            (*holder, answer(&source, routine))
        })
        .collect()
}

#[test]
fn a_field_in_an_if_arm_does_not_take_the_name_in_every_build() {
    let got: Vec<_> = answers(ITEM_FIELD_IN_ARM)
        .into_iter()
        .zip(answers(ITEM_FIELD_PLAIN))
        .map(|((holder, arm), (_, plain))| (holder, arm, plain))
        .collect();
    let want: Vec<_> = HOLDERS
        .iter()
        .map(|(holder, _, _)| (*holder, "unknown".to_string(), "no".to_string()))
        .collect();
    assert_eq!(
        got, want,
        "(holder, field in an #if arm, control: plain field)"
    );
}

#[test]
fn a_field_only_some_whole_object_copies_declare_does_not_take_the_name() {
    // The control (a plain field reads `no`) is the `#if` arm row's.
    let want: Vec<_> = HOLDERS
        .iter()
        .map(|(holder, _, _)| (*holder, "unknown".to_string()))
        .collect();
    assert_eq!(answers(ITEM_COPIES), want, "(holder, one copy declares it)");
}

/// `{FIELD}` in an `#if` arm, plain, or absent.
fn field_cases(field: &str) -> [(&'static str, String); 3] {
    [
        ("arm", format!("#if CLEAN\n{field}\n#endif")),
        ("plain", field.to_string()),
        ("absent", String::new()),
    ]
}

/// A positive control (sol r1): a name no catalog has, so the field-free build reads the
/// request page table's procedure and writes (`yes`), and so does a field in an `#if` arm (the
/// call runs in the builds without it). A PLAIN field also reads `yes` today, which is wrong
/// (alc binds the dataitem's field first) and older than ENG-625: ENG-631, not pinned here.
#[test]
fn a_non_catalog_name_reads_yes_without_the_field() {
    let source = |field: &str| {
        format!(
            r#"table 50000 "UT Tab"
{{
    fields {{ field(1; Code; Code[20]) {{ }} }}
    keys {{ key(PK; Code) {{ }} }}

    procedure MyFlag(): Boolean
    var
        Log: Record "UT Log";
    begin
        Log.Insert();
        exit(true);
    end;
}}
table 50001 "UT Log"
{{
    fields {{ field(1; Code; Code[20]) {{ }} }}
    keys {{ key(PK; Code) {{ }} }}
}}
table 50002 "UT Item"
{{
    fields
    {{
        field(1; Code; Code[20]) {{ }}
{field}
    }}
    keys {{ key(PK; Code) {{ }} }}
}}
{}"#,
            HOLDERS[0].2.replace("GuiAllowed", "MyFlag")
        )
    };
    let got: Vec<_> = field_cases("        field(2; MyFlag; Boolean) { }")
        .into_iter()
        .filter(|(case, _)| *case != "plain")
        .map(|(case, field)| (case, answer(&source(&field), HOLDERS[0].1)))
        .collect();
    assert_eq!(
        got,
        [("arm", "yes".to_string()), ("absent", "yes".to_string())]
    );
}

/// sol r1 P1: a parens-less record operation (`if Delete then`) is a field read only where
/// every build declares the field; in the build without it, `Delete` runs. The site is one
/// unresolved call (`unknown`, as the field-free table); before ENG-625 the arm read `no`.
#[test]
fn a_parensless_record_operation_runs_where_the_field_is_missing() {
    let source = |field: &str| {
        format!(
            r#"table 50001 "UT Log"
{{
    fields
    {{
        field(1; Code; Code[20]) {{ }}
{field}
    }}
    keys {{ key(PK; Code) {{ }} }}

    procedure P()
    begin
        if Delete then
            exit;
    end;
}}
"#
        )
    };
    let got: Vec<_> = field_cases("        field(2; Delete; Boolean) { }")
        .into_iter()
        .map(|(case, field)| (case, answer(&source(&field), "P")))
        .collect();
    assert_eq!(
        got,
        [
            ("arm", "unknown".to_string()),
            ("plain", "no".to_string()),
            ("absent", "unknown".to_string()),
        ]
    );
}

/// "UT Log" with `{FIELDS}` after its key field, and `{PROC}` as a procedure.
fn log_table(fields: &str, proc: &str) -> String {
    format!(
        "table 50001 \"UT Log\"\n{{\n    fields\n    {{\n        field(1; Code; Code[20]) {{ }}\n{fields}\n    }}\n    keys {{ key(PK; Code) {{ }} }}\n{proc}\n}}\n"
    )
}

/// sol and Opus r2: a field-named record operation is a field read only where the field is
/// declared in every build; anywhere else it is the field or the operation, so `unknown`.
/// - Two `Delete` fields in separate arms (no `#else`): the lookup declines (two fields), so
///   r1 still dropped the operation (`no`), though the build with neither field deletes.
/// - One `Delete` field in both arms, read as `R.Delete` on a local record: r1 kept it as the
///   operation, a certain write (`yes`), though every build reads the field. (Every field in
///   an arm is cautiously `conditional`, ENG-629, so `unknown`, not `no`.)
/// - ENG-26's protected record in a page extension (`Other.Delete`), field in an arm.
#[test]
fn a_field_some_build_may_declare_makes_a_record_operation_unresolved() {
    const P_IMPLICIT: &str =
        "    procedure P()\n    begin\n        if Delete then\n            exit;\n    end;";
    let two_arms = log_table(
        "#if A\n        field(2; Delete; Boolean) { }\n#endif\n#if B\n        field(3; Delete; Boolean) { }\n#endif",
        P_IMPLICIT,
    );
    let both_arms = format!(
        "{}{}",
        log_table(
            "#if CLEAN\n        field(2; Delete; Boolean) { }\n#else\n        field(2; Delete; Boolean) { }\n#endif",
            "",
        ),
        r#"codeunit 50150 "UT Run"
{
    procedure P()
    var
        R: Record "UT Log";
    begin
        if R.Delete then
            exit;
    end;
}
"#
    );
    let protected = |field: &str| {
        format!(
            "{}{}",
            log_table(field, ""),
            r#"page 50160 "UT Page"
{
    var
        Dummy: Integer;
    protected var
        Other: Record "UT Log";
}
pageextension 50161 "UT Page Ext" extends "UT Page"
{
    procedure P()
    begin
        if Other.Delete then
            exit;
    end;
}
"#
        )
    };
    let field = "        field(2; Delete; Boolean) { }";
    let got = [
        ("two arms, no else", answer(&two_arms, "P")),
        ("both arms, local record", answer(&both_arms, "P")),
        (
            "protected record, arm",
            answer(&protected(&format!("#if CLEAN\n{field}\n#endif")), "P"),
        ),
        ("protected record, plain", answer(&protected(field), "P")),
    ];
    assert_eq!(
        got,
        [
            ("two arms, no else", "unknown".to_string()),
            ("both arms, local record", "unknown".to_string()),
            ("protected record, arm", "unknown".to_string()),
            ("protected record, plain", "no".to_string()),
        ]
    );
}

/// Opus r1 P1-1: a bare argument typed by a field some build lacks picked one overload; in the
/// other build the request page table's `Amt` (Text) picks the writing one.
#[test]
fn a_conditional_field_does_not_pick_an_overload() {
    let source = |field: &str| {
        format!(
            r#"table 50000 "UT Tab"
{{
    fields {{ field(1; Code; Code[20]) {{ }} field(3; Amt; Text[20]) {{ }} }}
    keys {{ key(PK; Code) {{ }} }}
}}
table 50001 "UT Log"
{{
    fields {{ field(1; Code; Code[20]) {{ }} }}
    keys {{ key(PK; Code) {{ }} }}
}}
table 50002 "UT Item"
{{
    fields
    {{
        field(1; Code; Code[20]) {{ }}
{field}
    }}
    keys {{ key(PK; Code) {{ }} }}
}}
report 50171 "UT Report DI"
{{
    dataset
    {{
        dataitem(D; "UT Item")
        {{
            trigger OnAfterGetRecord()
            begin
                Helper(Amt);
            end;
        }}
    }}
    requestpage
    {{
        SourceTable = "UT Tab";
    }}

    local procedure Helper(V: Decimal)
    begin
    end;

    local procedure Helper(V: Text)
    var
        Log: Record "UT Log";
    begin
        Log.Insert();
    end;
}}
"#
        )
    };
    let got: Vec<_> = field_cases("        field(3; Amt; Decimal) { }")
        .into_iter()
        .take(2)
        .map(|(case, field)| (case, answer(&source(&field), "OnAfterGetRecord")))
        .collect();
    assert_eq!(
        got,
        [("arm", "unknown".to_string()), ("plain", "no".to_string())]
    );
}

/// Opus r1 P3: a table extension's field in an `#if` arm is in some builds only too.
#[test]
fn a_table_extension_field_in_an_if_arm_does_not_take_the_name() {
    let ext = |field: &str| {
        format!(
            "{ITEM_NO_FIELD}tableextension 50300 \"UT Item Ext\" extends \"UT Item\"\n{{\n    fields\n    {{\n{field}\n    }}\n}}\n"
        )
    };
    let got: Vec<_> = field_cases("        field(50000; GuiAllowed; Boolean) { }")
        .into_iter()
        .take(2)
        .map(|(case, field)| {
            let source = format!("{}{}", TABLES.replace("{ITEM}", &ext(&field)), HOLDERS[0].2);
            (case, answer(&source, HOLDERS[0].1))
        })
        .collect();
    assert_eq!(
        got,
        [("arm", "unknown".to_string()), ("plain", "no".to_string())]
    );
}

/// ENG-633 (Opus r2 N1b on ENG-625): a table extension whose `#if` copies extend different
/// tables may extend "UT Log", so its `Delete` field may be what `R.Delete` reads: `unknown`,
/// not the certain delete (`yes`) of the control without the extension. Break: the untargeted
/// extensions left out of `table_scope_may_have_field_from` -> `yes`.
#[test]
fn a_field_of_an_extension_with_no_known_target_leaves_a_record_operation_unresolved() {
    let ext = |table: &str| {
        format!(
            "tableextension 50300 \"UT Log Ext\" extends \"{table}\"\n{{\n    fields\n    {{\n        field(50000; Delete; Boolean) {{ }}\n    }}\n}}\n"
        )
    };
    let split = format!(
        "#if CLEAN\n{}#else\n{}#endif\n",
        ext("UT Log"),
        ext("UT Item")
    );
    let source = |ext: &str| {
        format!(
            "{}{ITEM_NO_FIELD}{ext}{}",
            log_table("", ""),
            r#"codeunit 50150 "UT Run"
{
    procedure P()
    var
        R: Record "UT Log";
    begin
        if R.Delete then
            exit;
    end;
}
"#
        )
    };
    assert_eq!(
        [answer(&source(&split), "P"), answer(&source(""), "P")],
        ["unknown", "yes"],
        "(split extension, control: no extension)"
    );
}

/// ENG-633 (Opus r2 P3 on ENG-625): the conditional field sits in the SECOND place of the value
/// lookup, the request page's table; the dataitem's table has no such name. The field takes the
/// name only in the builds that declare it, so the read stays undecided. (Neither build writes
/// "UT Log": an engine that reads both arms may answer `no`.) No table procedure of the name
/// here: one would end the search by itself. Break: only the first place's field is
/// asked whether every build has it -> `no`, as the plain control.
#[test]
fn a_conditional_field_in_the_second_place_does_not_take_the_name() {
    let source = |field: &str| {
        format!(
            r#"table 50000 "UT Tab"
{{
    fields
    {{
        field(1; Code; Code[20]) {{ }}
{field}
    }}
    keys {{ key(PK; Code) {{ }} }}
}}
{}{ITEM_NO_FIELD}{}"#,
            log_table("", ""),
            HOLDERS[0].2
        )
    };
    let field = "        field(2; GuiAllowed; Boolean) { }";
    let arm = source(&format!("#if CLEAN\n{field}\n#endif"));
    let plain = source(field);
    assert_eq!(
        [answer(&arm, HOLDERS[0].1), answer(&plain, HOLDERS[0].1)],
        ["unknown", "no"],
        "(field in an #if arm of the second place, control: plain field there)"
    );
}

/// ENG-633: a table with a callable `Delete` procedure and a `Delete` field in an `#if` arm:
/// `if Delete then` and `if R.Delete then` bind the procedure, so `alsem graph` keeps both
/// calls. Break: `R.Delete` binds the table's procedure only when no field may take the name ->
/// no edge from `Q`.
#[test]
fn a_procedure_beside_a_conditional_field_keeps_its_graph_edge() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"62562562-0000-4000-8000-000000000625","name":"E625","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(
        t.path().join("a.al"),
        log_table(
            "#if CLEAN\n        field(2; Delete; Boolean) { }\n#endif",
            "    procedure Delete(): Boolean\n    begin\n    end;\n\n    procedure P()\n    begin\n        if Delete then\n            exit;\n    end;\n\n    procedure Q()\n    var\n        R: Record \"UT Log\";\n    begin\n        if R.Delete then\n            exit;\n    end;",
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["graph", "."])
        .current_dir(t.path())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let rows: Vec<serde_json::Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let id = |name: &str| {
        rows.iter()
            .find(|r| r["t"] == "node" && r["v"]["memberName"] == name)
            .unwrap_or_else(|| panic!("no node for {name}: {rows:?}"))["v"]["id"]
            .clone()
    };
    let delete = id("Delete");
    for caller in ["P", "Q"] {
        let from = id(caller);
        assert!(
            rows.iter().any(|r| r["t"] == "edge"
                && r["v"]["caller"] == from
                && r["v"]["callee"] == delete
                && r["v"]["via"] == "call"),
            "{caller}: {rows:?}"
        );
    }
}

/// "UT Item" with no `GuiAllowed` field.
const ITEM_NO_FIELD: &str = r#"table 50002 "UT Item"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
"#;
