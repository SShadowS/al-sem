//! ENG-595 (places): a bare call is searched in every place alc 18.0.41 searches, in its order
//! (`/work/.al-sem/engine-notes/eng595/SCOPES.md`, "Places" and "Access"): a `TableNo`
//! codeunit's `OnRun` record, a report's request page table, the base's other extensions. A
//! place that exists but cannot be searched (two `#if` tables, a table or package not loaded)
//! leaves the call undecided, never a guess.
//!
//! As in `cli_eng595_bare_call_order.rs`, a table's (or a sibling's) procedure writes
//! `"UT Table Log"` and the calling object's writes `"UT Own Log"`, so `prove` names the routine
//! the call reached; a platform call writes neither.

use std::path::Path;
use std::process::Command;

use crate::symbol_app::write_symbol_app;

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
}
table 50103 "UT Tab2"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
    procedure Same()
    var
        L: Record "UT Table Log";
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

/// `@` stands for one procedure that writes `"UT Own Log"` (`@Same@` is `procedure Same()`),
/// `%` for one that writes `"UT Table Log"` (a sibling's procedure).
const OBJECTS: &str = r#"codeunit 50150 "UT Run Cu"
{
    TableNo = "UT Tab";
    trigger OnRun()
    begin
        Same();
    end;

    procedure NotRun()
    begin
        Same();
    end;

    @Same@
}
report 50160 "UT Req Report"
{
    dataset
    {
        dataitem(D1; "UT Table Log") { }
    }
    requestpage
    {
        SourceTable = "UT Tab";
        trigger OnOpenPage()
        begin
            Same();
        end;
    }
    trigger OnPreReport()
    begin
        Same();
    end;

    procedure CallsSame()
    begin
        Same();
    end;

    @Same@
}
reportextension 50161 "UT Req Ext" extends "UT Req Report"
{
    procedure ExtCalls()
    begin
        Same();
    end;
}
report 50162 "UT Req No Table"
{
    dataset
    {
        dataitem(D1; "UT Table Log") { }
    }
    requestpage
    {
        trigger OnOpenPage()
        begin
            Same();
        end;
    }
    procedure CallsSame()
    begin
        Same();
    end;

    @Same@
}
page 50140 "UT Page Two"
{
#if CLEAN
    SourceTable = "UT Tab";
#else
    SourceTable = "UT Tab2";
#endif
    trigger OnOpenPage()
    begin
        Same();
    end;

    @Same@
}
page 50141 "UT Page Two Same"
{
#if CLEAN
    SourceTable = "UT Tab";
#else
    SourceTable = "UT Tab";
#endif
    trigger OnOpenPage()
    begin
        Same();
    end;

    @Same@
}
page 50142 "UT Page Some Builds"
{
#if CLEAN
    SourceTable = "UT Tab";
#endif
    trigger OnOpenPage()
    begin
        Same();
    end;

    @Same@
}
pageextension 50143 "UT Ext Some Builds" extends "UT Page Some Builds"
{
    procedure CallsSame()
    begin
        Same();
    end;
}
pageextension 50144 "UT Ext Two" extends "UT Page Two"
{
    procedure CallsSame()
    begin
        Same();
    end;
}
report 50163 "UT Req Some Builds"
{
    dataset
    {
        dataitem(D1; "UT Table Log") { }
    }
#if CLEAN
    requestpage
    {
        SourceTable = "UT Tab";
    }
#endif
    procedure CallsSame()
    begin
        Same();
    end;

    @Same@
}
xmlport 50170 "UT Xml"
{
    schema
    {
        textelement(Root) { }
    }
    requestpage
    {
        SourceTable = "UT Tab";
        trigger OnOpenPage()
        begin
            Same();
        end;
    }
    procedure CallsSame()
    begin
        Same();
    end;

    @Same@
}
xmlport 50171 "UT Xml No Table"
{
    schema
    {
        textelement(Root) { }
    }
    requestpage
    {
        trigger OnOpenPage()
        begin
            Same();
        end;
    }
    procedure CallsSame()
    begin
        Same();
    end;

    @Same@
}
page 50180 "UT Sib Base"
{
}
pageextension 50181 "UT Sib A" extends "UT Sib Base"
{
    procedure CallsSib()
    begin
        SibOnly();
    end;

    procedure CallsBoth()
    begin
        Both();
    end;

    @Both@
}
pageextension 50182 "UT Sib B" extends "UT Sib Base"
{
    %SibOnly%
    %Both%
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// `text` with each `@Name@` and `%Name%` written out.
fn expand(text: &str) -> String {
    let body = |name: &str, log: &str| {
        format!(
            "procedure {name}()\n    var\n        L: Record \"{log}\";\n    begin\n        L.Insert();\n    end;\n"
        )
    };
    let mut own = String::new();
    for (i, part) in text.split('@').enumerate() {
        if i % 2 == 0 {
            own.push_str(part);
        } else {
            own.push_str(&body(part, "UT Own Log"));
        }
    }
    let mut out = String::new();
    for (i, part) in own.split('%').enumerate() {
        if i % 2 == 0 {
            out.push_str(part);
        } else {
            out.push_str(&body(part, "UT Table Log"));
        }
    }
    out
}

fn app_json(guid_end: &str, name: &str, features: &str, deps: &[String]) -> String {
    format!(
        r#"{{"id":"59500000-0000-4000-8000-0000000001{guid_end}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","features":[{features}],"dependencies":[{}]}}"#,
        deps.join(",")
    )
}

/// A dependency entry of `app_json` for the app with `guid_end`, at `version`.
fn dep(guid_end: &str, name: &str, version: &str) -> String {
    format!(
        r#"{{"id":"59500000-0000-4000-8000-0000000001{guid_end}","name":"{name}","publisher":"t","version":"{version}"}}"#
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

/// The table's (or a sibling's) procedure ran.
const TABLE: &str = "yes no";
/// The calling object's (or its base's) procedure ran.
const OWN: &str = "no yes";
/// The platform's function ran.
const PLATFORM: &str = "no no";
/// Undecided: never a `no`.
const UNDECIDED: &str = "unknown unknown";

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
fn every_place_alc_searches_is_searched_in_its_order() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("10", "UT Places", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Objects.al"), &expand(OBJECTS));
    check(
        &ws,
        &[
            // A `TableNo` codeunit's `OnRun`: the record's table first.
            (50150, "OnRun", TABLE),
            // A report's trigger, procedure and request page trigger: the request page's table.
            (50160, "OnPreReport", TABLE),
            (50160, "CallsSame", TABLE),
            (50160, "OnOpenPage", TABLE),
            // Two `#if` arms name two tables, each with `Same`: which one is not known.
            (50140, "OnOpenPage", UNDECIDED),
            // A table only some builds set (an `#if` with no `#else`): a page's `SourceTable`,
            // and a request page inside an arm. The other builds have no record.
            (50142, "OnOpenPage", UNDECIDED),
            (50163, "CallsSame", UNDECIDED),
            // A page extension takes its base page's record, so the same holds one level up.
            (50143, "CallsSame", UNDECIDED),
            (50144, "CallsSame", UNDECIDED),
            // An XMLport's procedure and request page trigger: the request page's table
            // (ENG-611, read here).
            (50170, "CallsSame", TABLE),
            (50170, "OnOpenPage", TABLE),
            // Siblings: a page extension finds the base's other extension's procedure, and its
            // own procedure before the sibling's.
            (50181, "CallsSib", TABLE),
            (50181, "CallsBoth", OWN),
            // Controls: no implicit record there.
            (50150, "NotRun", OWN),
            (50162, "CallsSame", OWN),
            (50162, "OnOpenPage", OWN),
            (50171, "CallsSame", OWN),
            (50171, "OnOpenPage", OWN),
            // A report extension does not see its base's request page table (AL0135).
            (50161, "ExtCalls", OWN),
            // Two `#if` arms that name one table are that table.
            (50141, "OnOpenPage", TABLE),
        ],
    );
}

/// The pragma before the object and the app's `NoImplicitWith` switch the `OnRun` record, the
/// request page table and the XMLport's request page off: the object's own procedure runs.
#[test]
fn implicit_with_off_leaves_the_name_to_the_object() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let off = [
        (50150, "OnRun", OWN),
        (50160, "OnPreReport", OWN),
        (50160, "CallsSame", OWN),
        (50160, "OnOpenPage", OWN),
        (50140, "OnOpenPage", OWN),
        (50170, "CallsSame", OWN),
        (50170, "OnOpenPage", OWN),
    ];

    let pragma = root.join("pragma");
    write(
        &pragma.join("app.json"),
        &app_json("11", "UT Pragma", "", &[]),
    );
    write(&pragma.join("src/Tables.al"), TABLES);
    write(
        &pragma.join("src/Objects.al"),
        &format!("#pragma implicitwith disable\n{}", expand(OBJECTS)),
    );
    check(&pragma, &off);

    let feature = root.join("feature");
    write(
        &feature.join("app.json"),
        &app_json("12", "UT Feature", "\"NoImplicitWith\"", &[]),
    );
    write(&feature.join("src/Tables.al"), TABLES);
    write(&feature.join("src/Objects.al"), &expand(OBJECTS));
    check(&feature, &off);
}

/// Dependency app D: the base page, and the log tables.
const D_SRC: &str = r#"page 50200 "UT Dep Base"
{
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

/// Sibling app S (depends on D): an extension of D's page with a `CopyStr` of the platform's
/// shape.
const S_SRC: &str = r#"pageextension 50210 "UT Dep Sib" extends "UT Dep Base"
{
    procedure CopyStr(S: Text; P: Integer): Text
    var
        L: Record "UT Table Log";
    begin
        L.Insert();
    end;
}
"#;

/// The workspace: an extension of D's page that calls `CopyStr` bare.
const W_SRC: &str = r#"pageextension 50220 "UT Ws Ext" extends "UT Dep Base"
{
    procedure CallsCopy()
    var
        S: Text;
    begin
        S := CopyStr('abc', 1);
    end;
}
"#;

/// A workspace `ws` beside source apps D (and S when `with_sibling`), its dependencies `deps`.
fn dep_workspace(root: &Path, deps: &[String], with_sibling: bool) -> std::path::PathBuf {
    write(&root.join("d/app.json"), &app_json("20", "UT D", "", &[]));
    write(&root.join("d/src/D.al"), D_SRC);
    let mut sources = vec!["\"../d\""];
    if with_sibling {
        write(
            &root.join("s/app.json"),
            &app_json("21", "UT S", "", &[dep("20", "UT D", "1.0.0.0")]),
        );
        write(&root.join("s/src/S.al"), S_SRC);
        sources.push("\"../s\"");
    }
    let ws = root.join("ws");
    write(&ws.join("app.json"), &app_json("22", "UT W", "", deps));
    write(
        &ws.join("al-sem.dependencies.json"),
        &format!(r#"{{"sources":[{}]}}"#, sources.join(",")),
    );
    write(&ws.join("src/W.al"), W_SRC);
    ws
}

/// A sibling in another app is found only when the caller's app.json names that app (alc:
/// AL0118 otherwise, and the platform's `CopyStr` runs).
#[test]
fn a_sibling_of_another_app_is_found_when_that_app_is_named() {
    let d = dep("20", "UT D", "1.0.0.0");
    let s = dep("21", "UT S", "1.0.0.0");

    let named = tempfile::tempdir().unwrap();
    let ws = dep_workspace(named.path(), &[d.clone(), s], true);
    check(&ws, &[(50220, "CallsCopy", TABLE)]);

    // Guard: the sibling's app must be a declared dependency (`depends_directly`), not merely
    // loaded.
    let not_named = tempfile::tempdir().unwrap();
    let ws = dep_workspace(not_named.path(), &[d], true);
    check(&ws, &[(50220, "CallsCopy", PLATFORM)]);
}

/// A package missing or too old leaves a platform name undecided in an extension whose own
/// object and base miss: the newer base, or an extension in the missing app, may declare it.
#[test]
fn a_package_not_loaded_as_declared_leaves_the_extension_undecided() {
    // Control: everything loaded as declared, so the platform's `CopyStr` runs.
    let ok = tempfile::tempdir().unwrap();
    let ws = dep_workspace(ok.path(), &[dep("20", "UT D", "1.0.0.0")], false);
    check(&ws, &[(50220, "CallsCopy", PLATFORM)]);

    // Guard (case 1, the extension-base check in `resolve_bare_with_args`): the base app is
    // loaded below the version the workspace requires.
    let old = tempfile::tempdir().unwrap();
    let ws = dep_workspace(old.path(), &[dep("20", "UT D", "2.0.0.0")], false);
    check(&ws, &[(50220, "CallsCopy", UNDECIDED)]);

    // Guard (case 3, `build_dep_layer` marking an app whose symbols did not parse): app X's
    // SymbolReference.json holds a number out of range, so the loader keeps the package and
    // its ABI fails; X counts as not loaded. Control first: X's symbols read.
    for (junk, want) in [("", PLATFORM), (r#""Junk":1e400,"#, UNDECIDED)] {
        let dir = tempfile::tempdir().unwrap();
        let x = "59500000-0000-4000-8000-000000000130";
        let ws = dep_workspace(
            dir.path(),
            &[
                dep("20", "UT D", "1.0.0.0"),
                format!(r#"{{"id":"{x}","name":"UT X","publisher":"t","version":"1.0.0.0"}}"#),
            ],
            false,
        );
        write_symbol_app(
            &ws.join(".alpackages/t_UT X_1.0.0.0.app"),
            x,
            "UT X",
            "1.0.0.0",
            &format!(
                r#"{{"RuntimeVersion":"15.0",{junk}"Codeunits":[],"AppId":"{x}","Name":"UT X","Publisher":"t","Version":"1.0.0.0"}}"#
            ),
        );
        check(&ws, &[(50220, "CallsCopy", want)]);
    }
}

/// A report dataitem over a table of an app that is not loaded: the table may declare `Same`,
/// and it comes before the report's own (case 2: "not loaded" was read as "no dataitem").
#[test]
fn a_dataitem_over_a_table_not_loaded_is_undecided() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(
        &ws.join("app.json"),
        &app_json("30", "UT Rep", "", &[dep("31", "UT Gone", "1.0.0.0")]),
    );
    write(
        &ws.join("src/Rep.al"),
        &expand(
            r#"report 50300 "UT Gone Report"
{
    dataset
    {
        dataitem(D1; "UT Gone Table")
        {
            trigger OnAfterGetRecord()
            begin
                Same();
            end;
        }
        dataitem(D2; "UT Table Log")
        {
            trigger OnPreDataItem()
            begin
                Same();
            end;
        }
    }
    @Same@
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
"#,
        ),
    );
    check(
        &ws,
        &[
            // Guard: an unresolved dataitem table is `Unsearchable` (`implicit_rec_of`).
            (50300, "OnAfterGetRecord", UNDECIDED),
            // Control: a loaded dataitem table without `Same`.
            (50300, "OnPreDataItem", OWN),
        ],
    );
}
