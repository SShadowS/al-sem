//! ENG-595: where code has an implicit record, a bare call is the record's procedure when the
//! record has one, and only then the calling object's or its base's. The resolver looked in the
//! object first and picked the wrong routine, so `prove` answered a false `no` for what the
//! table's procedure writes.
//!
//! Every row's winner was measured with alc 18.0.41
//! (`/work/.al-sem/engine-notes/eng595/SCOPES.md`; probes `order*`, `kinds*`, `xsame`,
//! `withorder`). Here the table's `Same` writes `"UT Table Log"` and every other `Same` writes
//! `"UT Own Log"`, so the two answers name the routine the call reached.

use std::path::Path;
use std::process::Command;

const TABLES: &str = r#"table 50100 "UT Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
    procedure Same()
    var
        L: Record "UT Table Log";
    begin
        L.Insert();
    end;

    local procedure Hidden()
    var
        L: Record "UT Table Log";
    begin
        L.Insert();
    end;

    protected procedure Guarded()
    var
        L: Record "UT Table Log";
    begin
        L.Insert();
    end;

    internal procedure Inner()
    var
        L: Record "UT Table Log";
    begin
        L.Insert();
    end;

    procedure InTable()
    begin
        Same();
    end;

    procedure GetCu(): Codeunit "UT Table Cu"
    begin
    end;
}
codeunit 50103 "UT Table Cu"
{
    procedure Go()
    var
        L: Record "UT Table Log";
    begin
        L.Insert();
    end;
}
codeunit 50104 "UT Own Cu"
{
    procedure Go()
    var
        L: Record "UT Own Log";
    begin
        L.Insert();
    end;
}
table 50101 "UT Table Log"
{
    fields { field(1; Id; Integer) { } }
    keys { key(PK; Id) { } }
}
table 50102 "UT Own Log"
{
    fields { field(1; Id; Integer) { } }
    keys { key(PK; Id) { } }
}
"#;

/// `@` stands for one procedure that writes `"UT Own Log"`: `@Same@` is `procedure Same()`.
const OBJECTS: &str = r#"page 50120 "UT Page"
{
    SourceTable = "UT Tab";
    trigger OnOpenPage()
    begin
        Same();
    end;

    procedure CallsHidden()
    begin
        Hidden();
    end;

    procedure CallsGuarded()
    begin
        Guarded();
    end;

    procedure CallsInner()
    begin
        Inner();
    end;

    procedure CallsThis()
    begin
        this.Same();
    end;

    procedure CallsRecordMethod()
    begin
        if GetFilters() <> '' then;
    end;

    procedure CallsRecordOp()
    begin
        if Count() > 0 then;
    end;

    procedure CallsOwn()
    begin
        OnlyOwn();
    end;

    // The type of a bare call's result: asked with the same places and order as the call.
    procedure CallsChain()
    begin
        GetCu().Go();
    end;

    procedure GetCu(): Codeunit "UT Own Cu"
    begin
    end;

    @Same@
    @Hidden@
    @Guarded@
    @Inner@
    @GetFilters@
    @Count@
    @OnlyOwn@
}
page 50121 "UT Page No Table"
{
    trigger OnOpenPage()
    begin
        Same();
    end;

    @Same@
}
pageextension 50122 "UT Page Ext" extends "UT Page Base"
{
    trigger OnOpenPage()
    begin
        Same();
    end;

    procedure CallsBase()
    begin
        Inner();
    end;

    @Same@
}
page 50123 "UT Page Base"
{
    SourceTable = "UT Tab";
    @Inner@
}
report 50130 "UT Report"
{
    dataset
    {
        dataitem(D1; "UT Tab")
        {
            trigger OnAfterGetRecord()
            begin
                Same();
            end;
        }
    }
    procedure CallsSame()
    begin
        Same();
    end;

    @Same@
}
codeunit 50110 "UT With"
{
    procedure InWith()
    var
        R: Record "UT Tab";
    begin
        with R do
            Same();
    end;

    procedure NoWith()
    begin
        Same();
    end;

    @Same@
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// `OBJECTS` with each `@Name@` written out.
fn objects() -> String {
    let mut out = String::new();
    for (i, part) in OBJECTS.split('@').enumerate() {
        if i % 2 == 0 {
            out.push_str(part);
        } else {
            out.push_str(&format!(
                "procedure {part}()\n    var\n        L: Record \"UT Own Log\";\n    begin\n        L.Insert();\n    end;\n"
            ));
        }
    }
    out
}

fn app_json(guid_end: &str, name: &str, features: &str, deps: &str) -> String {
    format!(
        r#"{{"id":"59500000-0000-4000-8000-0000000000{guid_end}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","features":[{features}],"dependencies":[{deps}]}}"#
    )
}

fn alsem(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

/// Whether the routine writes the table's log and the own log, by `prove`, e.g. `"yes no"`.
fn writes(ws: &str, object: u64, routine: &str) -> String {
    let inv = alsem(&["fingerprint", ws, "--inventory-only", "--format", "json"]);
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["objectNumber"] == object && r["routineName"] == routine)
        .unwrap_or_else(|| panic!("precondition: {object}::{routine} is in the inventory"))["stableRoutineId"]
        .as_str()
        .unwrap()
        .to_string();
    let answer = |log: &str| {
        alsem(&["prove", ws, &id, &format!("writes-table:{log}")])["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };
    format!("{} {}", answer("UT Table Log"), answer("UT Own Log"))
}

const TABLE: &str = "yes no";
const OWN: &str = "no yes";

fn check(ws: &Path, rows: &[(u64, &str, &str)]) {
    let wrong: Vec<String> = rows
        .iter()
        .filter_map(|(object, routine, want)| {
            let got = writes(ws.to_str().unwrap(), *object, routine);
            (got != *want).then(|| format!("{object}::{routine}: got {got}, want {want}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_implicit_record_takes_the_name_before_the_calling_object() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("f0", "UT Order", "", ""));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Objects.al"), &objects());
    check(
        &ws,
        &[
            (50120, "OnOpenPage", TABLE),
            (50120, "CallsInner", TABLE),
            (50120, "CallsChain", TABLE),
            (50122, "OnOpenPage", TABLE),
            (50122, "CallsBase", TABLE),
            (50130, "OnAfterGetRecord", TABLE),
            // Controls: the table's procedure is not visible, or there is no implicit record.
            (50120, "CallsHidden", OWN),
            (50120, "CallsGuarded", OWN),
            (50120, "CallsThis", OWN),
            (50120, "CallsOwn", OWN),
            (50121, "OnOpenPage", OWN),
            (50130, "CallsSame", OWN),
            (50110, "NoWith", OWN),
            (50100, "InTable", TABLE),
            // The record's own method, and a record operation the resolver does not bind.
            (50120, "CallsRecordMethod", "no no"),
            (50120, "CallsRecordOp", "unknown unknown"),
            // `with R do Same()` is R's: ENG-627 binds it to R's table's procedure.
            (50110, "InWith", TABLE),
        ],
    );
}

/// `NoImplicitWith` (asked per app) and the pragma before the object switch a page's table off,
/// never a dataitem's.
#[test]
fn implicit_with_off_leaves_the_name_to_the_object_except_in_a_dataitem() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let off = [
        (50120, "OnOpenPage", OWN),
        (50120, "CallsInner", OWN),
        (50120, "CallsChain", OWN),
        (50122, "OnOpenPage", OWN),
        (50130, "OnAfterGetRecord", TABLE),
    ];

    let pragma = root.join("pragma");
    write(
        &pragma.join("app.json"),
        &app_json("f1", "UT Pragma", "", ""),
    );
    write(&pragma.join("src/Tables.al"), TABLES);
    write(
        &pragma.join("src/Objects.al"),
        &format!("#pragma implicitwith disable\n{}", objects()),
    );
    check(&pragma, &off);

    let feature = root.join("feature");
    write(
        &feature.join("app.json"),
        &app_json("f2", "UT Feature", "\"NoImplicitWith\"", ""),
    );
    write(&feature.join("src/Tables.al"), TABLES);
    write(&feature.join("src/Objects.al"), &objects());
    check(&feature, &off);

    // The workspace's own feature list says nothing about its dependency's pages: here the
    // dependency has the feature and the workspace does not, then the other way round.
    for (dep_feature, ws_feature, dep_page, ws_page) in [
        ("\"NoImplicitWith\"", "", OWN, TABLE),
        ("", "\"NoImplicitWith\"", TABLE, OWN),
    ] {
        let case = root.join(format!("mixed{}", ws_feature.len()));
        let ws = case.join("ws");
        write(
            &case.join("dep/app.json"),
            &app_json("f3", "UT Dep", dep_feature, ""),
        );
        write(&case.join("dep/src/Tables.al"), TABLES);
        write(&case.join("dep/src/Objects.al"), &objects());
        write(
            &ws.join("app.json"),
            &app_json(
                "f4",
                "UT Mixed",
                ws_feature,
                r#"{"id":"59500000-0000-4000-8000-0000000000f3","name":"UT Dep","publisher":"t","version":"1.0.0.0"}"#,
            ),
        );
        write(
            &ws.join("al-sem.dependencies.json"),
            r#"{"sources":["../dep"]}"#,
        );
        write(
            &ws.join("src/Ws.al"),
            r#"page 50300 "UT Ws Page"
{
    SourceTable = "UT Tab";
    trigger OnOpenPage()
    begin
        Same();
    end;

    procedure Same()
    var
        L: Record "UT Own Log";
    begin
        L.Insert();
    end;
}
codeunit 50301 "UT Ws Caller"
{
    procedure CallsDep()
    var
        P: Codeunit "UT Dep Calls";
    begin
        P.Go();
    end;
}
"#,
        );
        write(
            &case.join("dep/src/Calls.al"),
            r#"codeunit 50302 "UT Dep Calls"
{
    procedure Go()
    var
        P: Page "UT Page";
    begin
        P.CallsInner();
    end;
}
"#,
        );
        check(
            &ws,
            &[
                (50300, "OnOpenPage", ws_page),
                (50301, "CallsDep", dep_page),
            ],
        );
    }
}
