//! ENG-1095: `prove callers-have-pending-writes` where the search arrives at a trigger of a report or
//! XMLport. The platform runs it once per row, beside the object's other triggers, so nothing written
//! before the call in that trigger is no `no` when one of them may write a stored record. The order
//! is not read. A page's row triggers are not covered (ENG-1111).

use std::process::Command;

use crate::dep_dispatch_fixture as dd;

const SHARED: &str = r#"
table 50980 "PR Buf"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
interface "PR Sink"
{
    procedure Take(var C: Record "PR Buf");
}
codeunit 50980 "PR Impl" implements "PR Sink"
{
    procedure Take(var C: Record "PR Buf") begin C.Modify(); end;
}
reportextension 50980 "PR Ext" extends "PR Base"
{
    dataset
    {
        modify(Row)
        {
            trigger OnAfterAfterGetRecord() begin X.Modify(); end;
        }
    }
    var
        X: Record "PR Buf";
}
reportextension 50979 "PR Ext Caller" extends "PR Extended"
{
    dataset
    {
        modify(Row)
        {
            trigger OnAfterAfterGetRecord() begin Walk(); end;
        }
    }
    local procedure Walk() begin end;
}
reportextension 50978 "PR Ext Column" extends "PR Shown"
{
    dataset { add(Row) { column(Extra; Counts()) { } } }
    var
        X: Record "PR Buf";
    local procedure Counts(): Integer begin X.Modify(); exit(1); end;
}
table 50981 "PR Trigger"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    var
        X: Record "PR Buf";
    trigger OnInsert() begin X.Modify(); end;
}
table 50982 "PR Heard"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50983 "PR Calm"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    var
        X: Record "PR Buf";
    trigger OnInsert() begin if X.FindFirst() then; end;
}
codeunit 50981 "PR Subscribers"
{
    var
        X: Record "PR Buf";

    [EventSubscriber(ObjectType::Table, Database::"PR Heard", 'OnAfterInsertEvent', '', false, false)]
    local procedure Heard() begin X.Modify(); end;

    [EventSubscriber(ObjectType::Table, Database::"PR Calm", 'OnAfterInsertEvent', '', false, false)]
    local procedure Calm() begin if X.FindFirst() then; end;
}
"#;

/// `G` is a stored record; `Fill` writes to what it is handed.
const MEMBERS: &str = r#"
    var
        G: Record "PR Buf";
        Away: Record "PR Not In The Code";
        Lib: Codeunit "Dep Lib";

    local procedure Written(): Integer begin G.Modify(); exit(1); end;

    local procedure Counted(): Integer begin exit(G.Count()); end;

    local procedure Fill(var C: Record "PR Buf") begin C.Modify(); end;

    local procedure Through()
    var
        T: Record "PR Buf" temporary;
        Sink: Interface "PR Sink";
        Impl: Codeunit "PR Impl";
    begin
        Sink := Impl;
        Sink.Take(T);
    end;

    local procedure Walk() begin end;
"#;

/// Object, its row trigger's body, what else the data item declares, what to ask, and the answer.
/// The row is a temporary record.
const REPORTS: [(&str, &str, &str, &str, &str); 21] = [
    // ENG-78: another build writes in the statement.
    (
        "PR Varies",
        "Walk(); if (G.IsEmpty()\n#if X\nor G.Insert()\n#endif\n) then;",
        "",
        "Walk",
        "unknown",
    ),
    (
        "PR Varies Beside",
        "Walk();",
        "trigger OnPostDataItem() begin if (G.IsEmpty()\n#if X\nor G.Insert()\n#endif\n) then; end;",
        "Walk",
        "unknown",
    ),
    // Built-in methods, which no routine stands for.
    (
        "PR Column Inserts",
        "Walk();",
        "column(A; G.Insert()) { }",
        "Walk",
        "unknown",
    ),
    (
        "PR Column Runs",
        "Walk();",
        "column(A; Lib.Run()) { }",
        "Walk",
        "unknown",
    ),
    // A column's expression runs once per row too: a function of the report, of its extension, of a
    // dependency, and of something al-sem cannot place.
    (
        "PR Column",
        "Walk();",
        "column(A; Written()) { }",
        "Walk",
        "unknown",
    ),
    ("PR Shown", "Walk();", "", "Walk", "unknown"),
    (
        "PR Column Library",
        "Walk();",
        "column(A; Lib.Inner()) { }",
        "Walk",
        "unknown",
    ),
    (
        "PR Column Unplaced",
        "Walk();",
        "column(A; Nowhere.Give(1)) { }",
        "Walk",
        "unknown",
    ),
    (
        "PR Column Reads",
        "Walk();",
        "column(A; Counted()) { }",
        "Walk",
        "no",
    ),
    (
        "PR Rows",
        "Fill(Row); Walk(); Fill(G);",
        "",
        "Walk",
        "unknown",
    ),
    // The trigger itself is asked.
    (
        "PR Itself",
        "Walk(); Fill(G);",
        "",
        "OnAfterGetRecord",
        "unknown",
    ),
    (
        "PR Deeper",
        "Through(); Walk(); G.Modify();",
        "",
        "Walk",
        "unknown",
    ),
    (
        "PR Other",
        "Fill(Row); Walk();",
        "trigger OnPostDataItem() begin G.Modify(); end;",
        "Walk",
        "unknown",
    ),
    // Its extension writes.
    ("PR Base", "Fill(Row); Walk();", "", "Walk", "unknown"),
    // The walk starts in the extension, and the report writes.
    ("PR Extended", "G.Modify();", "", "", "unknown"),
    // What the other trigger runs is not known.
    (
        "PR Not Known",
        "Fill(Row); Walk();",
        "trigger OnPostDataItem() begin Codeunit.Run(G.K); end;",
        "Walk",
        "unknown",
    ),
    // The other trigger runs a field's trigger that is not in the code.
    (
        "PR Not There",
        "Fill(Row); Walk();",
        "trigger OnPostDataItem() begin Away.Validate(K); end;",
        "Walk",
        "unknown",
    ),
    // The Commit runs before every call.
    ("PR Commits", "Commit(); Walk(); Fill(G);", "", "Walk", "no"),
    (
        "PR Temporary",
        "Walk(); Fill(Row); Row.Modify();",
        "",
        "Walk",
        "no",
    ),
    (
        "PR Reads",
        "Walk(); if G.FindFirst() then;",
        "trigger OnPostDataItem() begin if G.FindLast() then; end;",
        "Walk",
        "no",
    ),
    ("PR Quiet", "Walk();", "", "Walk", "no"),
];

/// Object, its properties, its table element's properties, its row trigger's body, and the answer.
/// An import into a temporary record still may run the table's triggers and events: one row per
/// table, which the last word of the object's name names ([`table_of`]).
const PORTS: [(&str, &str, &str, &str, &str); 11] = [
    // A subscriber in the dependency writes; nothing in the workspace runs it.
    (
        "PR Port Customer",
        "",
        "UseTemporary = true;",
        "Walk();",
        "unknown",
    ),
    // The table is not in the code.
    (
        "PR Port Nowhere",
        "",
        "UseTemporary = true;",
        "Walk();",
        "unknown",
    ),
    (
        "PR Port Trigger",
        "",
        "UseTemporary = true;",
        "Walk();",
        "unknown",
    ),
    (
        "PR Port Heard",
        "",
        "UseTemporary = true;",
        "Walk();",
        "unknown",
    ),
    ("PR Port Calm", "", "UseTemporary = true;", "Walk();", "no"),
    (
        "PR Port",
        "",
        "AutoSave = false; UseTemporary = true;",
        "Fill(Row); Walk(); Fill(G);",
        "unknown",
    ),
    // The import saves each row by itself.
    ("PR Port Saves", "", "", "Walk();", "unknown"),
    ("PR Port Keeps", "", "AutoSave = false;", "Walk();", "no"),
    (
        "PR Port Temporary",
        "",
        "UseTemporary = true;",
        "Walk();",
        "no",
    ),
    (
        "PR Port Import",
        "Direction = Import;",
        "",
        "Walk();",
        "unknown",
    ),
    ("PR Port Export", "Direction = Export;", "", "Walk();", "no"),
];

#[test]
fn an_earlier_row_or_another_trigger_may_have_written() {
    let mut code = SHARED.to_string();
    let mut asked: Vec<(String, &str)> = Vec::new();
    for (n, (name, body, other, ask, want)) in REPORTS.iter().enumerate() {
        code += &report(50981 + n, name, body, other);
        asked.push(match *ask {
            "" => ("PR Ext Caller.Walk".to_string(), want),
            ask => (format!("{name}.{ask}"), want),
        });
    }
    for (n, (name, own, element, body, want)) in PORTS.iter().enumerate() {
        // Before the import saves the row; an export never runs it.
        let trigger = if own.contains("Export") {
            "OnAfterGetRecord"
        } else {
            "OnBeforeInsertRecord"
        };
        let table = table_of(name);
        code += &format!(
            "xmlport {} \"{name}\"\n{{\n    {own}\n    schema\n    {{\n        textelement(Root)\n        \
             {{\n            tableelement(Row; \"{table}\")\n            {{\n                {element}\n                \
             fieldelement(K; Row.K) {{ }}\n                trigger {trigger}() begin {body} end;\n            \
             }}\n        }}\n    }}\n{MEMBERS}}}\n",
            50981 + n
        );
        asked.push((format!("{name}.Walk"), want));
    }
    let own = tempfile::tempdir().unwrap();
    dd::write_own_lib(own.path(), &code, LIB);
    check(own.path(), asked);
}

fn table_of(port: &str) -> String {
    match port.rsplit(' ').next() {
        Some(t @ ("Trigger" | "Heard" | "Calm" | "Nowhere")) => format!("PR {t}"),
        Some("Customer") => "Customer".to_string(),
        _ => "PR Buf".to_string(),
    }
}

const LIB: &str = r#"codeunit 10 "Dep Lib"
{
    procedure Outer() begin end;

    procedure Inner()
    var
        Cust: Record Customer;
    begin
        Cust.Insert();
    end;

    [IntegrationEvent(false, false)]
    procedure OnDepEvent() begin end;
}
table 11 "Dep Log"
{
    fields { field(1; K; Integer) { } }
}
codeunit 11 "Dep Sub"
{
    [EventSubscriber(ObjectType::Table, Database::Customer, 'OnAfterInsertEvent', '', false, false)]
    local procedure Heard()
    var
        Log: Record "Dep Log";
    begin
        Log.Insert();
    end;
}
"#;

/// The dependency ships no source: nobody can read what a report's own triggers, or a table's, do.
#[test]
fn a_report_or_table_known_by_symbols_only_may_have_written() {
    let own = tempfile::tempdir().unwrap();
    let code = r#"
reportextension 50110 "PR Over Symbols" extends "Sym Report"
{
    trigger OnPreReport() begin Walk(); end;
    local procedure Walk() begin end;
}
// Its report is in no app that is loaded.
reportextension 50111 "PR Over Nothing" extends "Gone Report"
{
    trigger OnPreReport() begin Walk(); end;
    local procedure Walk() begin end;
}
xmlport 50110 "PR Port Symbols"
{
    schema
    {
        textelement(Root)
        {
            tableelement(Row; "Sym Table")
            {
                UseTemporary = true;
                fieldelement(K; Row.K) { }
                trigger OnBeforeInsertRecord() begin Walk(); end;
            }
        }
    }
    local procedure Walk() begin end;
}
"#;
    dd::write_workspace(own.path(), code);
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":19,"Name":"Sym Table","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"Reports":[{{"Id":19,"Name":"Sym Report"}}],"AppId":"{}","Name":"XBase","Publisher":"probe","Version":"1.0.0.0"}}"#,
        dd::DEP_GUID
    );
    crate::symbol_app::write_symbol_app(
        &own.path().join(".alpackages").join(dd::DEP_APP_FILE),
        dd::DEP_GUID,
        "XBase",
        "1.0.0.0",
        &symbols,
    );
    let asked = [
        "PR Over Symbols.Walk",
        "PR Over Nothing.Walk",
        "PR Port Symbols.Walk",
    ];
    check(
        own.path(),
        asked.map(|a| (a.to_string(), "unknown")).to_vec(),
    );
}

/// The other trigger was read in part only. A project of its own: the error there makes the whole
/// project's answers less sure.
#[test]
fn a_trigger_read_in_part_may_have_written() {
    let other = "trigger OnPostDataItem() begin if then; end;";
    let code = SHARED.to_string() + &report(50981, "PR Half Read", "Walk();", other);
    let own = tempfile::tempdir().unwrap();
    dd::write_own(own.path(), &code);
    check(
        own.path(),
        vec![("PR Half Read.Walk".to_string(), "unknown")],
    );
}

fn report(n: usize, name: &str, body: &str, other: &str) -> String {
    format!(
        "report {n} \"{name}\"\n{{\n    ProcessingOnly = true;\n    dataset\n    {{\n        \
         dataitem(Row; \"PR Buf\")\n        {{\n            UseTemporary = true;\n            \
         {other}\n            trigger OnAfterGetRecord() begin {body} end;\n        }}\n    \
         }}\n{MEMBERS}}}\n"
    )
}

/// `unknown` has to come from the rule of the rows, and no other answer may name it.
fn check(project: &std::path::Path, asked: Vec<(String, &str)>) {
    let mut wrong = Vec::new();
    for (routine, want) in asked {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", ".", &routine])
            .args(["callers-have-pending-writes", "--no-dependents"])
            .args(["--format", "json"])
            .current_dir(project)
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{routine}: {e}: {}", String::from_utf8_lossy(&out.stderr)));
        let result = &doc["payload"]["result"];
        let blocked = result["blockedBy"].to_string().contains("an earlier row");
        if result["answer"] != want || blocked != (want == "unknown") {
            wrong.push(format!("{routine}, want {want}: {result}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
