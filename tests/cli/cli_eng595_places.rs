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

use crate::symbol_app::{write_source_app, write_symbol_app};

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

/// `text` with each `@Name@` and `%Name%` written out. A name may carry an access word and a
/// parameter list (`%protected V(I: Integer)%`); with no list it takes none.
fn expand(text: &str) -> String {
    let body = |sig: &str, log: &str| {
        let (access, sig) = match sig.split_once(' ') {
            Some((a @ ("local" | "protected" | "internal"), rest)) => (format!("{a} "), rest),
            _ => (String::new(), sig),
        };
        let sig = if sig.contains('(') {
            sig.to_string()
        } else {
            format!("{sig}()")
        };
        format!(
            "{access}procedure {sig}\n    var\n        L: Record \"{log}\";\n    begin\n        L.Insert();\n    end;\n"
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

/// The workspace's own call edges (`aldump --program-call-graph-stats`, `primaryScoped`): the
/// reason of every unknown one (which guard left a row undecided), and how many bound to a
/// platform function (`resolvedCatalog`, a `no no` row's target) or to a symbol-only routine
/// (`resolvedAbiExternal`).
struct Edges {
    unknown_by_reason: serde_json::Value,
    catalog: u64,
    abi: u64,
    /// Calls left between several candidates (`ambiguousResolved`).
    ambiguous: u64,
}

fn edges(ws: &Path) -> Edges {
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .arg("--program-call-graph-stats")
        .arg(ws)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "aldump: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stats JSON");
    let s = &v["primaryScoped"];
    Edges {
        unknown_by_reason: s["unknownByReason"].clone(),
        catalog: s["resolvedCatalog"].as_u64().unwrap(),
        abi: s["resolvedAbiExternal"].as_u64().unwrap(),
        ambiguous: s["ambiguousResolved"].as_u64().unwrap(),
    }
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

    // ENG-1177: in an `#if` that stands above the `namespace` line only some builds have it, with
    // and without a pragma in the other builds. It was read as in every build: a firm wrong `no`.
    let undecided = off.map(|(object, routine, _)| (object, routine, UNDECIDED));
    for (name, pragmas) in [
        (
            "one-arm",
            "#if A\n#pragma implicitwith disable\n#endif\nnamespace UT;\n",
        ),
        (
            "both-arms",
            "#if not A\n#pragma implicitwith disable\n#else\n#pragma implicitwith restore\n#endif\nnamespace UT;\n",
        ),
        (
            "restored",
            "#pragma implicitwith disable\n#if A\n#pragma implicitwith restore\n#endif\nnamespace UT;\n",
        ),
    ] {
        let ws = root.join(name);
        write(&ws.join("app.json"), &app_json("13", "UT Arm", "", &[]));
        write(
            &ws.join("src/Tables.al"),
            &format!("namespace UT;\n{TABLES}"),
        );
        write(
            &ws.join("src/Objects.al"),
            &format!("{pragmas}{}", expand(OBJECTS)),
        );
        check(&ws, &undecided);
    }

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
    dep_workspace_with(root, deps, with_sibling.then_some(S_SRC))
}

/// [`dep_workspace`] with the sibling app's source `sibling`.
fn dep_workspace_with(root: &Path, deps: &[String], sibling: Option<&str>) -> std::path::PathBuf {
    write(&root.join("d/app.json"), &app_json("20", "UT D", "", &[]));
    write(&root.join("d/src/D.al"), D_SRC);
    let mut sources = vec!["\"../d\""];
    if let Some(sibling) = sibling {
        write(
            &root.join("s/app.json"),
            &app_json("21", "UT S", "", &[dep("20", "UT D", "1.0.0.0")]),
        );
        write(&root.join("s/src/S.al"), sibling);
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

/// A sibling whose app is loaded only through another dependency (the workspace names D and
/// M, M names S) is not found (alc 18.0.41, probes `xtrans`/`xmid`: AL0118, for a public and a
/// protected procedure): the platform's `CopyStr` runs, decided, not undecided.
#[test]
fn a_sibling_loaded_only_through_another_dependency_is_not_found() {
    for access in ["", "protected "] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let ws = dep_workspace_with(
            root,
            &[dep("20", "UT D", "1.0.0.0"), dep("23", "UT M", "1.0.0.0")],
            Some(
                S_SRC
                    .replace(
                        "    procedure CopyStr",
                        &format!("    {access}procedure CopyStr"),
                    )
                    .as_str(),
            ),
        );
        // M: names S (and D), declares nothing the call could take.
        write(
            &root.join("m/app.json"),
            &app_json(
                "23",
                "UT M",
                "",
                &[dep("20", "UT D", "1.0.0.0"), dep("21", "UT S", "1.0.0.0")],
            ),
        );
        write(
            &root.join("m/src/M.al"),
            "codeunit 50230 \"UT M Cu\"\n{\n}\n",
        );
        write(
            &ws.join("al-sem.dependencies.json"),
            r#"{"sources":["../d","../s","../m"]}"#,
        );
        check(&ws, &[(50220, "CallsCopy", PLATFORM)]);
        let e = edges(&ws);
        assert_eq!(e.catalog, 1, "{access:?}: the platform's CopyStr");
        assert_eq!(e.unknown_by_reason, serde_json::json!({}), "{access:?}");
    }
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

// ---------------------------------------------------------------------------
// Fix round (reviews r1)
// ---------------------------------------------------------------------------

/// A page extension's own object, its base and the base's other extensions: ONE set of
/// overloads (SCOPES.md "After sol's review"), each place by its own access rule, a sibling
/// found by the base its target resolves to.
const SIBLINGS: &str = r#"page 50400 "UT S Base"
{
    %G(I: Integer)%
}
page 50401 "UT S Other"
{
}
pageextension 50402 "UT S Caller" extends "UT S Base"
{
    procedure CallsG0()
    begin
        G();
    end;

    procedure CallsG1()
    begin
        G(1);
    end;

    procedure CallsF0()
    begin
        F();
    end;

    procedure CallsF1()
    begin
        F(1);
    end;

    procedure CallsProt()
    begin
        ProtSib();
    end;

    procedure CallsView()
    begin
        V(1);
    end;

    procedure CallsLocal()
    var
        S: Text;
    begin
        S := CopyStr('abc', 1);
    end;

    procedure CallsTwo0()
    begin
        Two();
    end;

    procedure CallsTwo1()
    begin
        Two(1);
    end;

    procedure CallsUnplaced()
    var
        I: Integer;
    begin
        I := StrLen('abc');
    end;

    @G@
    @F@
}
pageextension 50403 "UT S Sib B" extends "UT S Base"
{
    %F(I: Integer)%
    %protected ProtSib%
    %protected V(I: Integer)%
    @local V(T: Text)@
    %local CopyStr(S: Text; P: Integer): Text%
    %Two%
}
pageextension 50404 "UT S Sib C" extends "UT S Base"
{
    %Two(I: Integer)%
}
#if CLEAN
pageextension 50405 "UT S Unplaced" extends "UT S Base"
{
    %StrLen(S: Text): Integer%
}
#else
pageextension 50405 "UT S Unplaced" extends "UT S Other"
{
    %StrLen(S: Text): Integer%
}
#endif
report 50410 "UT S Rep"
{
    dataset
    {
        dataitem(D1; "UT Table Log") { }
    }
}
reportextension 50411 "UT S RepExt A" extends "UT S Rep"
{
    procedure CallsR()
    begin
        RSib();
    end;
}
reportextension 50412 "UT S RepExt B" extends "UT S Rep"
{
    %RSib%
}
"#;

#[test]
fn own_base_and_siblings_are_one_overload_set() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("40", "UT Sib", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Objects.al"), &expand(SIBLINGS));
    check(
        &ws,
        &[
            // The own `G()` and the base's `G(Integer)`: the arguments pick.
            (50402, "CallsG0", OWN),
            (50402, "CallsG1", TABLE),
            // The own `F()` and a sibling's `F(Integer)`: the arguments pick (the own object's
            // arity miss stopped the search).
            (50402, "CallsF0", OWN),
            (50402, "CallsF1", TABLE),
            // A sibling's `protected` procedure is visible.
            (50402, "CallsProt", TABLE),
            // Its `protected V(Integer)` beside a `local V(Text)`: the local one is no candidate,
            // and the protected one takes `V(1)` (the viewer swap dropped it).
            (50402, "CallsView", TABLE),
            // Its `local CopyStr` is no candidate: the platform's runs (one catalog edge below).
            (50402, "CallsLocal", PLATFORM),
            // Two siblings, one overload each.
            (50402, "CallsTwo0", TABLE),
            (50402, "CallsTwo1", TABLE),
            // An extension whose `#if` copies extend two pages declares `StrLen`: it may be a
            // sibling, so the platform's `StrLen` is not sure (`receiverOutOfClosure` below).
            (50402, "CallsUnplaced", UNDECIDED),
            // A report extension finds its base's other extension.
            (50411, "CallsR", TABLE),
        ],
    );
    let e = edges(&ws);
    assert_eq!(
        e.unknown_by_reason,
        serde_json::json!({"receiverOutOfClosure": 1}),
        "only the unplaced sibling leaves a call undecided"
    );
    assert_eq!(e.catalog, 1, "the one platform call: CallsLocal's CopyStr");
}

/// A sibling in another app: its `protected` procedure is visible, its `internal` one only
/// from its own app or a friend, its `local` one never (alc 18.0.41, SCOPES.md "Access").
#[test]
fn a_sibling_of_another_app_is_seen_by_its_access() {
    for (access, want, catalog) in [
        ("protected", TABLE, 0),
        ("internal", PLATFORM, 1),
        ("local", PLATFORM, 1),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ws = dep_workspace_with(
            dir.path(),
            &[dep("20", "UT D", "1.0.0.0"), dep("21", "UT S", "1.0.0.0")],
            Some(
                S_SRC
                    .replace(
                        "    procedure CopyStr",
                        &format!("    {access} procedure CopyStr"),
                    )
                    .as_str(),
            ),
        );
        check(&ws, &[(50220, "CallsCopy", want)]);
        let e = edges(&ws);
        assert_eq!(e.catalog, catalog, "{access}: the platform's CopyStr");
        assert_eq!(e.unknown_by_reason, serde_json::json!({}), "{access}");
    }
}

const SYM_D: &str = "59500000-0000-4000-8000-000000000150";
const SYM_S: &str = "59500000-0000-4000-8000-000000000151";

/// A base page and a sibling read from symbols only. D's page `UT Sym Base` has `SourceTable`
/// as alc's symbol files write it (the table's number), and the table declares `TabProc` (a
/// name the platform lacks: a table procedure named like a builtin reads undecided by the
/// ENG-266 collision rule); S extends D's other page and report, each with a `StrLen`.
#[test]
fn a_symbol_only_base_page_and_sibling_are_searched() {
    let text = r#"{"Name":"S","TypeDefinition":{"Name":"Text"}}"#;
    let strlen = format!(
        r#"{{"Name":"StrLen","Parameters":[{text}],"ReturnTypeDefinition":{{"Name":"Integer"}}}}"#
    );
    let d_symbols = format!(
        r#"{{"RuntimeVersion":"15.0","Tables":[{{"Id":50500,"Name":"UT Sym Tab","Fields":[{{"Id":1,"Name":"Code","TypeDefinition":{{"Name":"Code"}}}}],"Methods":[{{"Name":"TabProc","Parameters":[]}}]}}],"Pages":[{{"Id":50501,"Name":"UT Sym Base","Properties":[{{"Name":"SourceTable","Value":"50500"}}]}},{{"Id":50502,"Name":"UT Sym Base2"}}],"Reports":[{{"Id":50503,"Name":"UT Sym Rep"}}],"AppId":"{SYM_D}","Name":"UT Sym D","Publisher":"t","Version":"1.0.0.0"}}"#
    );
    let s_symbols = format!(
        r#"{{"RuntimeVersion":"15.0","PageExtensions":[{{"Id":50510,"Name":"UT Sym Sib","TargetObject":"UT Sym Base2","Methods":[{strlen}]}}],"ReportExtensions":[{{"Id":50511,"Name":"UT Sym RepSib","TargetObject":"UT Sym Rep","Methods":[{strlen}]}}],"AppId":"{SYM_S}","Name":"UT Sym S","Publisher":"t","Version":"1.0.0.0"}}"#
    );
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let d = format!(r#"{{"id":"{SYM_D}","name":"UT Sym D","publisher":"t","version":"1.0.0.0"}}"#);
    let s = format!(r#"{{"id":"{SYM_S}","name":"UT Sym S","publisher":"t","version":"1.0.0.0"}}"#);
    write(
        &ws.join("app.json"),
        &app_json("52", "UT Sym W", "", &[d, s]),
    );
    write_symbol_app(
        &ws.join(".alpackages/t_UT Sym D_1.0.0.0.app"),
        SYM_D,
        "UT Sym D",
        "1.0.0.0",
        &d_symbols,
    );
    write_source_app(
        &ws.join(".alpackages/t_UT Sym S_1.0.0.0.app"),
        SYM_S,
        "UT Sym S",
        "1.0.0.0",
        &s_symbols,
        &[],
        &format!(
            r#"<Dependencies><Dependency Id="{SYM_D}" Name="UT Sym D" Publisher="t" MinVersion="1.0.0.0" /></Dependencies>"#
        ),
    );
    write(
        &ws.join("src/W.al"),
        r#"pageextension 50520 "UT W Ext" extends "UT Sym Base"
{
    procedure CallsTab()
    begin
        TabProc();
    end;
}
pageextension 50521 "UT W Ext2" extends "UT Sym Base2"
{
    procedure CallsLen()
    var
        I: Integer;
    begin
        I := StrLen('abc');
    end;
}
reportextension 50522 "UT W RepExt" extends "UT Sym Rep"
{
    procedure CallsLen()
    var
        I: Integer;
    begin
        I := StrLen('abc');
    end;
}
"#,
    );
    let e = edges(&ws);
    // Each call binds to the symbol-only procedure: the base page's table's `TabProc` (the
    // symbols' `SourceTable`, ENG-595 reviews r1 item 1), the page sibling's and the report
    // sibling's `StrLen` (a report extension's target and methods read from symbols).
    assert_eq!(e.abi, 3, "three calls to symbol-only procedures");
    assert_eq!(e.catalog, 0, "no platform call");
    assert_eq!(e.unknown_by_reason, serde_json::json!({}));
}

/// More places: a `TableNo` some builds lack, a page's whole-object `#if` copies that name
/// two tables (`build::dedup_objects`), and a dataitem trigger that searches its table, then
/// the request page's (probe `scopes2`).
const PLACES2: &str = r#"codeunit 50600 "UT C Some"
{
#if CLEAN
    TableNo = "UT Tab";
#endif
    trigger OnRun()
    begin
        Same();
    end;

    @Same@
}
#if CLEAN
page 50610 "UT C Copies"
{
    SourceTable = "UT Tab";
    @Same@
}
#else
page 50610 "UT C Copies"
{
    SourceTable = "UT Tab2";
    @Same@
}
#endif
pageextension 50611 "UT C Copies Ext" extends "UT C Copies"
{
    procedure CallsSame()
    begin
        Same();
    end;
}
page 50612 "UT C Two Len"
{
#if CLEAN
    SourceTable = "UT Tab";
#else
    SourceTable = "UT Tab2";
#endif
    procedure CallsLen()
    var
        I: Integer;
    begin
        I := StrLen('abc');
    end;
}
reportextension 50630 "UT C Lost Ext" extends "UT C Lost Report"
{
    procedure CallsP()
    begin
        P(CopyStr('abc', 1));
    end;

    %P(T: Text)%
    @P(I: Integer)@
}
report 50620 "UT C DiRp"
{
    dataset
    {
        dataitem(D1; "UT Table Log")
        {
            trigger OnAfterGetRecord()
            begin
                Same();
            end;
        }
    }
    requestpage
    {
        SourceTable = "UT Tab";
    }
    @Same@
}
#pragma implicitwith disable
report 50621 "UT C DiRp Off"
{
    dataset
    {
        dataitem(D1; "UT Table Log")
        {
            trigger OnAfterGetRecord()
            begin
                Same();
            end;
        }
    }
    requestpage
    {
        SourceTable = "UT Tab";
    }
    @Same@
}
report 50622 "UT C Di Off"
{
    dataset
    {
        dataitem(D2; "UT Tab2")
        {
            trigger OnAfterGetRecord()
            begin
                Same();
            end;
        }
    }
    @Same@
}
#pragma implicitwith restore
"#;

#[test]
fn a_table_not_known_for_every_build_and_the_dataitem_then_request_page() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("60", "UT Places2", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Objects.al"), &expand(PLACES2));
    check(
        &ws,
        &[
            // A `TableNo` only some builds set: which record `OnRun` has is not known.
            (50600, "OnRun", UNDECIDED),
            // The page's copies name two tables: its extension cannot search the base's record
            // (it took the base page's own `Same`).
            (50611, "CallsSame", UNDECIDED),
            // The dataitem's table lacks `Same`, the request page's table has it.
            (50620, "OnAfterGetRecord", TABLE),
            // Implicit `with` off at the header: the request page's record is off for a
            // dataitem trigger, the dataitem's never is.
            (50621, "OnAfterGetRecord", OWN),
            (50622, "OnAfterGetRecord", TABLE),
            // Reviews r1 6b (option A): a record whose table is not known takes every name it
            // could hold, a platform one no verdict reads included (`StrLen` was the
            // platform's, "no no").
            (50612, "CallsLen", UNDECIDED),
        ],
    );
    let e = edges(&ws);
    assert_eq!(
        e.unknown_by_reason,
        // ENG-613: CallsP's `P(...)` is the fourth `receiverOutOfClosure`: the base it may
        // find a better `P` in is not loaded. It was `ambiguousResolved` (6c, below); the twin
        // `a_platform_call_whose_scope_is_open_types_no_overload` keeps that pin.
        serde_json::json!({"bindingUndecided": 1, "receiverOutOfClosure": 4}),
        "the TableNo, the copies' record, the two-table page's StrLen, CallsP's P; CallsP's \
         CopyStr"
    );
    // Reviews r1 6c: the report extension's base is not loaded, so it may declare a `CopyStr`
    // of another return type. The call is undecided (its verdict's scope is open: ENG-382's
    // `bindingUndecided` above).
    assert_eq!(e.catalog, 0, "no platform call is sure");
    // ENG-613: was 1 (`P` between its two overloads); now `P` is undecided as a whole.
    assert_eq!(e.ambiguous, 0, "CallsP's P: its base is not loaded");
}

/// Reviews r1 6c (twin of the CallsP row above, whose base ENG-613 makes undecided): a loaded
/// base, and a declared dependency not loaded, which leaves `CopyStr`'s scope open. Its type is
/// no answer: `P(...)` cannot pick `P(Text)` by it and stays between its two overloads.
#[test]
fn a_platform_call_whose_scope_is_open_types_no_overload() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let missing = r#"{"id":"59500000-0000-4000-8000-000000000199","name":"UT Missing","publisher":"t","version":"1.0.0.0"}"#;
    write(
        &ws.join("app.json"),
        &app_json("61", "UT Open", "", &[missing.to_string()]),
    );
    write(&ws.join("src/Tables.al"), TABLES);
    write(
        &ws.join("src/Objects.al"),
        &expand(
            r#"report 50640 "UT C Open Report"
{
}
reportextension 50641 "UT C Open Ext" extends "UT C Open Report"
{
    procedure CallsP()
    begin
        P(CopyStr('abc', 1));
    end;

    %P(T: Text)%
    @P(I: Integer)@
}
"#,
        ),
    );
    let e = edges(&ws);
    assert_eq!(
        e.unknown_by_reason,
        serde_json::json!({"bindingUndecided": 1}),
        "CallsP's CopyStr: a missing package may extend the base with one"
    );
    assert_eq!(e.ambiguous, 1, "CallsP's P: its argument is not typed");
}

/// Where alc reads `#pragma implicitwith` (probe `partial2`, alc 18.0.41): an object's state
/// is the one in force where the object starts; a pragma inside it changes nothing. A request
/// page has its own, read at `requestpage`, and a routine inside it sees the request page's
/// table when either state is on. Then a bare record operation in a page extension whose
/// record is off (sol finding 6a).
const PRAGMAS: &str = r#"#pragma implicitwith disable
page 50720 "UT P1"
#pragma implicitwith restore
{
    SourceTable = "UT Tab";
    procedure A()
    begin
        Same();
    end;

    @Same@
}
page 50721 "UT P2"
#pragma implicitwith disable
{
    SourceTable = "UT Tab";
    procedure A()
    begin
        Same();
    end;

    @Same@
}
#pragma implicitwith restore
page 50722 "UT P3"
{
#pragma implicitwith disable
    SourceTable = "UT Tab";
#pragma implicitwith restore
    procedure A()
    begin
        Same();
    end;

    @Same@
}
#pragma implicitwith disable
codeunit 50710 "UT C1"
{
#pragma implicitwith restore
    TableNo = "UT Tab";
    trigger OnRun()
    begin
        Same();
    end;

    @Same@
}
codeunit 50711 "UT C2"
{
    TableNo = "UT Tab";
#pragma implicitwith disable
    trigger OnRun()
    begin
        Same();
    end;
#pragma implicitwith restore

    @Same@
}
#pragma implicitwith disable
report 50730 "UT R1"
{
#pragma implicitwith restore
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

    @Same@
}
report 50731 "UT R2"
{
#pragma implicitwith disable
    requestpage
    {
        SourceTable = "UT Tab";
        trigger OnOpenPage()
        begin
            Same();
        end;
    }
#pragma implicitwith restore
    trigger OnPreReport()
    begin
        Same();
    end;

    @Same@
}
page 50723 "UT B On"
{
    SourceTable = "UT Tab";
}
#pragma implicitwith disable
page 50724 "UT B Off"
{
    SourceTable = "UT Tab";
}
pageextension 50725 "UT E Off" extends "UT B On"
{
    trigger OnOpenPage()
    begin
        Same();
    end;

    @Same@
}
#pragma implicitwith restore
pageextension 50726 "UT E On" extends "UT B Off"
{
    trigger OnOpenPage()
    begin
        Same();
    end;

    @Same@
}
table 50743 "UT Op Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
    trigger OnInsert()
    var
        L: Record "UT Own Log";
    begin
        L.Insert();
    end;
}
page 50740 "UT Op Base"
{
    SourceTable = "UT Op Tab";
    %Insert(B: Boolean)%
}
#pragma implicitwith disable
pageextension 50741 "UT Op Off" extends "UT Op Base"
{
    procedure CallsInsert()
    begin
        Insert(true);
    end;
}
#pragma implicitwith restore
pageextension 50742 "UT Op On" extends "UT Op Base"
{
    procedure CallsInsert()
    begin
        Insert(true);
    end;
}
#pragma implicitwith disable
report 50732 "UT R3"
{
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

    @Same@
}
xmlport 50750 "UT X1"
{
#pragma implicitwith restore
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
    trigger OnPreXmlPort()
    begin
        Same();
    end;

    @Same@
}
xmlport 50751 "UT X2"
{
#pragma implicitwith disable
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
#pragma implicitwith restore
    trigger OnPreXmlPort()
    begin
        Same();
    end;

    @Same@
}
"#;

#[test]
fn implicit_with_is_read_where_the_object_and_its_request_page_start() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("70", "UT Pragmas", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Objects.al"), &expand(PRAGMAS));
    check(
        &ws,
        &[
            // alc's answer at each probe line (partial2 line in brackets).
            (50720, "A", OWN),     // off before the header, restored after it (20)
            (50721, "A", TABLE),   // off after the header line (35)
            (50722, "A", TABLE),   // off around the SourceTable property (52)
            (50710, "OnRun", OWN), // off at the header, restored inside (68)
            (50711, "OnRun", TABLE), // off around OnRun only (83)
            (50730, "OnOpenPage", TABLE), // report off, request page on (102)
            (50730, "OnPreReport", OWN), // ... a report trigger (109)
            (50731, "OnOpenPage", TABLE), // report on, request page off (126)
            (50731, "OnPreReport", TABLE), // ... a report trigger (134)
            (50725, "OnOpenPage", OWN), // the extension off, its base on (156)
            (50726, "OnOpenPage", TABLE), // the extension on, its base off (170)
            // `Insert(true)` with the record off is the base page's `Insert`; with it on, the
            // record's, which runs "UT Op Tab"'s `OnInsert` (reviews r2, sol checklist 6: was
            // `PLATFORM` over a table with no trigger, which a dropped operation also gave).
            (50741, "CallsInsert", TABLE),
            (50742, "CallsInsert", OWN),
            // Probe `xpragma`: both off (R3); an XMLport as a report (X1 off/on, X2 on/off).
            (50732, "OnOpenPage", OWN),
            (50732, "OnPreReport", OWN),
            (50750, "OnOpenPage", TABLE),
            (50750, "OnPreXmlPort", OWN),
            (50751, "OnOpenPage", TABLE),
            (50751, "OnPreXmlPort", TABLE),
        ],
    );
    let e = edges(&ws);
    assert_eq!(
        e.unknown_by_reason,
        serde_json::json!({}),
        "every state decided"
    );
}

// ---------------------------------------------------------------------------
// ENG-613: an extension whose base is not one object
// ---------------------------------------------------------------------------

/// A page extension over a page no loaded app declares, implicit `with` off (so no record
/// place answers first; the base page's table is not known either).
const GONE: &str = r#"#pragma implicitwith disable
pageextension 50800 "UT Gone Ext" extends "UT Gone Page"
{
    procedure CallsG1()
    begin
        G(1);
    end;

    procedure CallsH0()
    begin
        H();
    end;

    procedure CallsLen()
    var
        I: Integer;
    begin
        I := StrLen('abc');
    end;

    procedure CallsInsert()
    begin
        Insert(true);
    end;

    procedure CallsXExact()
    var
        J: Integer;
    begin
        X(J);
    end;

    procedure CallsYType()
    var
        J: Integer;
    begin
        Y(J);
    end;

    procedure CallsWVar()
    begin
        W(Database::"UT Tab");
    end;

    procedure CallsZUnknown()
    var
        J: Integer;
    begin
        Z(J + 1);
    end;

    @G(I: Integer)@
    @H@
    @X(N: Integer)@
    @Y(N: Decimal)@
    @W(var N: Integer)@
    @Z(N: Integer)@
}
"#;

/// A table extension over a table name two dependencies declare (the extension names neither
/// app's object by namespace).
const AMB_EXT: &str = r#"tableextension 50812 "UT Amb Ext" extends "UT Amb Tab"
{
    procedure CallsF1()
    begin
        F(1);
    end;

    procedure CallsK0()
    begin
        K();
    end;

    procedure CallsThisF1()
    begin
        this.F(1);
    end;

    procedure CallsThisK0()
    begin
        this.K();
    end;

    @F(I: Integer)@
    @K@
}
"#;

/// An extension whose base is not one object (not loaded, or two of the name) may find any
/// name there: a bare call or `this.X()` is undecided, the own object's hit included, but for
/// a call with no arguments, or one whose every argument is exactly the own object's one
/// candidate's parameter (alc 18.0.41 `owneq`/`owneqx`: the base cannot beat it).
#[test]
fn an_extension_whose_base_is_not_one_object_leaves_its_calls_undecided() {
    // Not loaded (Step 2 in the one overload set, `resolve_in_extension_set`; and
    // `bare_record_op_is_a_call`). Precondition: no app declares "UT Gone Page".
    let gone = tempfile::tempdir().unwrap();
    let ws = gone.path().join("ws");
    write(&ws.join("app.json"), &app_json("33", "UT Gone", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Gone.al"), &expand(GONE));
    check(
        &ws,
        &[
            // The own `G(Integer)`: the base may hold a better fit.
            (50800, "CallsG1", UNDECIDED),
            // The own `H()` takes a call with no arguments.
            (50800, "CallsH0", OWN),
            // Every name, not only the ones a verdict reads (`StrLen` is not one).
            (50800, "CallsLen", UNDECIDED),
            // The own one `X(Integer)`, given an Integer variable: exact, it stands.
            (50800, "CallsXExact", OWN),
            // The own one `Y(Decimal)`, given an Integer: the base may hold `Y(Integer)`.
            (50800, "CallsYType", UNDECIDED),
            // The own one `W(var Integer)`, given a number no `var` can take: not exact.
            (50800, "CallsWVar", UNDECIDED),
            // `J + 1` is not typed here: not exact.
            (50800, "CallsZUnknown", UNDECIDED),
        ],
    );
    let e = edges(&ws);
    assert_eq!(
        e.unknown_by_reason,
        serde_json::json!({"receiverOutOfClosure": 6}),
        "CallsG1, CallsLen, CallsYType, CallsWVar, CallsZUnknown and CallsInsert: `Insert(true)` \
         may be the base's procedure, so it is a call, undecided"
    );
    assert_eq!(e.catalog, 0, "no platform function is sure");

    // Two of the name (a table extension's one overload set, reviews r2 sol 4c; and
    // `this.X()`, `resolve_in_extension_base`). Precondition: apps A30 and A31 each declare "UT Amb Tab"; W names both. With
    // `obsolete`, A31's copy is `ObsoleteState = Moved` and gives way to A30's live one.
    let amb_ws = |root: &Path, obsolete: bool| {
        for (end, id) in [("30", 50810), ("31", 50811)] {
            let state = if obsolete && end == "31" {
                "    ObsoleteState = Moved;\n"
            } else {
                ""
            };
            write(
                &root.join(format!("a{end}/app.json")),
                &app_json(end, &format!("UT A{end}"), "", &[]),
            );
            write(
                &root.join(format!("a{end}/src/A.al")),
                &format!(
                    "table {id} \"UT Amb Tab\"\n{{\n{state}    fields {{ field(1; Code; Code[20]) {{ }} }}\n    keys {{ key(PK; Code) {{ }} }}\n}}\n"
                ),
            );
        }
        let ws = root.join("ws");
        write(
            &ws.join("app.json"),
            &app_json(
                "32",
                "UT Amb",
                "",
                &[
                    dep("30", "UT A30", "1.0.0.0"),
                    dep("31", "UT A31", "1.0.0.0"),
                ],
            ),
        );
        write(
            &ws.join("al-sem.dependencies.json"),
            r#"{"sources":["../a30","../a31"]}"#,
        );
        write(&ws.join("src/Tables.al"), TABLES);
        write(&ws.join("src/Ext.al"), &expand(AMB_EXT));
        ws
    };
    let amb = tempfile::tempdir().unwrap();
    // The own `K()` runs. No `no` beside it: alc 18.0.41 refuses this program (AL0275, `extends` is
    // ambiguous), so which table's code belongs to the extension isn't known (ENG-1201).
    check(
        &amb_ws(amb.path(), false),
        &[
            (50812, "CallsF1", UNDECIDED),
            (50812, "CallsK0", "unknown yes"),
            (50812, "CallsThisF1", UNDECIDED),
            (50812, "CallsThisK0", "unknown yes"),
        ],
    );

    // A live base and an obsolete (`Moved`) copy of its name: the live one is the base, it has
    // no `F`, so the own `F(Integer)` takes the call, decided.
    let obsolete = tempfile::tempdir().unwrap();
    check(
        &amb_ws(obsolete.path(), true),
        &[(50812, "CallsF1", OWN), (50812, "CallsThisF1", OWN)],
    );

    // No target to read: the extension's `#if` copies extend two tables, so the base is not
    // known. Precondition: both copies declare the same procedures.
    let no_target = tempfile::tempdir().unwrap();
    let ws = no_target.path().join("ws");
    write(
        &ws.join("app.json"),
        &app_json("34", "UT NoTarget", "", &[]),
    );
    write(&ws.join("src/Tables.al"), TABLES);
    let copy = |table: &str| expand(AMB_EXT).replace("\"UT Amb Tab\"", &format!("\"{table}\""));
    write(
        &ws.join("src/Ext.al"),
        &format!(
            "#if CLEAN\n{}#else\n{}#endif\n",
            copy("UT Tab"),
            copy("UT Tab2")
        ),
    );
    check(
        &ws,
        &[
            (50812, "CallsF1", UNDECIDED),
            // The own `K()` runs. ENG-1186: but nothing is ruled out in code whose names are
            // read against another table in another build.
            (50812, "CallsK0", "unknown yes"),
        ],
    );
}

/// A table extension over a table no loaded app declares (r0-corpus/ws-d40's shape): `Rec` is a
/// `Record` of the target as written.
const LOST_EXT: &str = r#"tableextension 50820 "UT Lost Ext" extends "UT Lost Tab"
{
    trigger OnAfterInsert()
    begin
        TouchSame(Rec);
    end;

    trigger OnAfterModify()
    begin
        TouchOther(Rec);
    end;

    trigger OnAfterDelete()
    begin
        TouchQualified(Rec);
    end;

    @local TouchSame(var C: Record "UT Lost Tab")@
    @local TouchOther(var C: Record "UT Other Tab")@
    @local TouchQualified(var C: Record Lost.Ns."UT Lost Tab")@
}
"#;

/// ENG-613: a `Record` argument and parameter whose tables do not resolve are exact when the
/// tables as written are the same name: both unqualified and equal, or both qualified and equal
/// (a namespace is never stripped: two namespaces may hold one name), `temporary` alike.
#[test]
fn a_record_of_a_table_not_loaded_is_exact_by_its_written_name() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("35", "UT Lost", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Lost.al"), &expand(LOST_EXT));
    check(
        &ws,
        &[
            // `Rec` is `Record "UT Lost Tab"`, the parameter's type as written: OWN.
            (50820, "OnAfterInsert", OWN),
            // Another name: the base may hold a better fit.
            (50820, "OnAfterModify", UNDECIDED),
            // Qualified against unqualified: not the same name as written.
            (50820, "OnAfterDelete", UNDECIDED),
        ],
    );
}

// ---------------------------------------------------------------------------
// ENG-595 fix round (reviews r2)
// ---------------------------------------------------------------------------

/// A base page whose `SourceTable` only some builds set (`ObjectNode::source_table_unknown`),
/// with a procedure `Insert(Boolean)`, and an extension of it with implicit `with` on.
const OP_UNKNOWN: &str = r#"page 50870 "UT OpU Base"
{
#if CLEAN
    SourceTable = "UT Tab";
#endif
    %Insert(B: Boolean)%
}
pageextension 50871 "UT OpU Ext" extends "UT OpU Base"
{
    procedure CallsInsert()
    begin
        Insert(true);
    end;

    procedure CallsRecSame()
    begin
        Rec.Same();
    end;
}
"#;

/// Reviews r2 (sol 1): a record that cannot be searched does not take a bare record operation
/// for sure (the base page's `Insert(Boolean)` may, in a build with no table), and the base's
/// table some builds lack types no `Rec`. The twin with a known table is row 50742.
#[test]
fn a_base_page_table_not_known_for_every_build_decides_no_record_operation() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("80", "UT OpU", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/OpU.al"), &expand(OP_UNKNOWN));
    check(
        &ws,
        &[
            // Was `PLATFORM`: the record operation on the retained "UT Tab".
            (50871, "CallsInsert", UNDECIDED),
            // Was `TABLE`: "UT Tab"'s `Same`, though some builds have no table.
            (50871, "CallsRecSame", UNDECIDED),
        ],
    );
}

/// A page extension over a page no loaded app declares (as `GONE`): each call passes a
/// `Record "UT Tab"` variable to the own object's one candidate.
const GONE_REC: &str = r#"#pragma implicitwith disable
pageextension 50830 "UT Gone Rec" extends "UT Gone Page2"
{
    procedure CallsRecSame()
    var
        R: Record "UT Tab";
    begin
        RS(R);
    end;

    procedure CallsRecTemp()
    var
        R: Record "UT Tab";
    begin
        RT(R);
    end;

    procedure CallsRecNs()
    var
        R: Record "UT Tab";
    begin
        RN(R);
    end;

    @RS(var C: Record "UT Tab")@
    @RT(var C: Record "UT Tab" temporary)@
    @RN(var C: Record Other.Ns."UT Tab")@
}
"#;

/// A table extension over a table no loaded app declares, its target written qualified.
const LOST_QUALIFIED: &str = r#"tableextension 50821 "UT Lost Q" extends Lost.Ns."UT Lost Tab"
{
    trigger OnAfterInsert()
    begin
        TouchSame(Rec);
    end;

    @local TouchSame(var C: Record "UT Lost Tab")@
}
"#;

/// Reviews r2 (sol 3, Fable N2): a `Record` argument is exact only when its table as written is
/// the parameter's, namespace and `temporary` included, even where both resolve to one table;
/// and a table extension's `Rec` has no written name when its target was written qualified.
#[test]
fn a_record_argument_is_exact_only_as_written() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("81", "UT GoneRec", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Gone.al"), &expand(GONE_REC));
    write(&ws.join("src/Lost.al"), &expand(LOST_QUALIFIED));
    check(
        &ws,
        &[
            // Same table, same text: exact, it stands.
            (50830, "CallsRecSame", OWN),
            // The parameter is `temporary`, the argument not (was `OWN`, by table id).
            (50830, "CallsRecTemp", UNDECIDED),
            // The parameter names another namespace's "UT Tab" (was `OWN`: the canonical id
            // drops the namespace).
            (50830, "CallsRecNs", UNDECIDED),
            // `Rec` of `Lost.Ns."UT Lost Tab"` against an unqualified parameter (was `OWN`: the
            // synthesized `Record "UT Lost Tab"` had lost the namespace).
            (50821, "OnAfterInsert", UNDECIDED),
        ],
    );
}

/// The own object's `F(Integer)` only in builds with `X`, the base's in every build.
const BUILD_TIE: &str = r#"page 50840 "UT Bld Base"
{
    %F(I: Integer)%
}
pageextension 50841 "UT Bld Ext" extends "UT Bld Base"
{
    procedure CallsF()
    begin
#if not X
        F(1);
#endif
    end;

    procedure CallsFX()
    begin
#if X
        F(1);
#endif
    end;

#if X
    @F(I: Integer)@
#endif
}
"#;

/// Reviews r2 (sol 4a): the call's build is read before the own object's procedure hides the
/// base's with the same parameters, so the tie never drops the one copy the call's build has.
#[test]
fn the_calls_build_is_read_before_the_own_object_hides_the_base() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("82", "UT Bld", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Bld.al"), &expand(BUILD_TIE));
    check(
        &ws,
        &[
            // Without `X` only the base's `F` exists (was `OWN`, a routine not in the build).
            (50841, "CallsF", TABLE),
            // With `X` both: the own one hides the base's.
            (50841, "CallsFX", OWN),
        ],
    );
}

/// A table, an extension of it with `F(Decimal)`, `G()` and `S(Decimal)`, and a sibling
/// extension in the same app with `S(Integer)`; the table has `F(Integer)` and `G(Integer)`.
const TABLE_SET: &str = r#"table 50880 "UT Set Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
    %F(I: Integer)%
    %G(I: Integer)%
}
tableextension 50881 "UT Set Ext" extends "UT Set Tab"
{
    procedure CallsFJ()
    var
        J: Integer;
    begin
        F(J);
    end;

    procedure CallsF1()
    begin
        F(1);
    end;

    procedure CallsG1()
    begin
        G(1);
    end;

    procedure CallsSJ()
    var
        J: Integer;
    begin
        S(J);
    end;

    @F(D: Decimal)@
    @G@
    @S(D: Decimal)@
}
tableextension 50882 "UT Set Sib" extends "UT Set Tab"
{
    %S(I: Integer)%
}
"#;

/// Reviews r2 (sol 4c): a table extension's own object, base table and sibling extensions are
/// one overload set (SCOPES.md "After sol's review"), as a page extension's are: the best fit
/// takes the call, wherever it is declared.
#[test]
fn a_table_extension_own_base_and_siblings_are_one_overload_set() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(&ws.join("app.json"), &app_json("83", "UT TSet", "", &[]));
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Set.al"), &expand(TABLE_SET));
    check(
        &ws,
        &[
            // The base's `F(Integer)` fits an `Integer` variable exactly, the own `F(Decimal)`
            // by conversion (was `OWN`).
            (50881, "CallsFJ", TABLE),
            // A literal `1`: the overload pick does not rank the two fits, so it is never the
            // own one alone (was `OWN`).
            (50881, "CallsF1", UNDECIDED),
            // The own `G()` does not stop the search for the base's `G(Integer)`.
            (50881, "CallsG1", TABLE),
            // The sibling's `S(Integer)` fits exactly, the own `S(Decimal)` by conversion (was
            // `OWN`).
            (50881, "CallsSJ", TABLE),
        ],
    );
}

/// Two whole-report `#if` copies whose request pages name two tables, `GetValue` returning an
/// `Integer` in one and a `Text` in the other; `P(Integer)` writes the own log, `P(Text)` the
/// table log.
const REPORT_COPIES: &str = r#"table 50860 "UT Rq A"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
    procedure GetValue(): Integer
    begin
        exit(1);
    end;
}
table 50861 "UT Rq B"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
    procedure GetValue(): Text
    begin
        exit('a');
    end;
}
#if CLEAN
report 50862 "UT Rq Copies"
{
    requestpage
    {
        SourceTable = "UT Rq A";
    }
    procedure CallsP()
    begin
        P(GetValue());
    end;

    @P(I: Integer)@
    %P(T: Text)%
}
#else
report 50862 "UT Rq Copies"
{
    requestpage
    {
        SourceTable = "UT Rq B";
    }
    procedure CallsP()
    begin
        P(GetValue());
    end;

    @P(I: Integer)@
    %P(T: Text)%
}
#endif
"#;

/// Reviews r2 (sol 5): a call's argument typed by a bare call reads the request page of the
/// copy that holds the routine, not the first copy of the object's id: each copy's `CallsP`
/// takes its own `P`, so the routine writes both logs (was `"no yes"`: both copies read
/// "UT Rq A", an `Integer`).
#[test]
fn each_copy_of_a_report_types_its_calls_with_its_own_request_page() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(
        &ws.join("app.json"),
        &app_json("84", "UT RqCopies", "", &[]),
    );
    write(&ws.join("src/Tables.al"), TABLES);
    write(&ws.join("src/Rq.al"), &expand(REPORT_COPIES));
    check(&ws, &[(50862, "CallsP", "yes yes")]);
}

/// An extension of D's page (which declares nothing): `F(Decimal)` given a literal, `G(Integer)`
/// given an `Integer` variable, `H()`.
const OLD_BASE: &str = r#"pageextension 50890 "UT Old Ext" extends "UT Dep Base"
{
    procedure CallsF1()
    begin
        F(1);
    end;

    procedure CallsGJ()
    var
        J: Integer;
    begin
        G(J);
    end;

    procedure CallsH()
    begin
        H();
    end;

    @F(D: Decimal)@
    @G(N: Integer)@
    @H@
}
"#;

/// Reviews r2 (sol 6): a base whose app is loaded below the version the workspace requires may
/// gain a better overload in the version that runs, so the own hit stands only as over a base
/// not known (ENG-613's rule): with no arguments, or as the one exact candidate. Only the base's
/// app itself being too old counts: a dependency of the base's app that is missing cannot extend
/// the base object (a cycle), so the base is known and the answer definite.
#[test]
fn a_base_below_the_required_version_is_not_known() {
    // (D's version required, D's own dependency missing, CallsF1)
    for (version, d_dep_missing, f1) in [
        ("1.0.0.0", false, OWN),
        ("2.0.0.0", false, UNDECIDED),
        ("1.0.0.0", true, OWN),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ws = dep_workspace(dir.path(), &[dep("20", "UT D", version)], false);
        if d_dep_missing {
            // Precondition: D declares "UT Gone D", which no source or package holds.
            write(
                &dir.path().join("d/app.json"),
                &app_json("20", "UT D", "", &[dep("36", "UT Gone D", "1.0.0.0")]),
            );
        }
        write(&ws.join("src/Old.al"), &expand(OLD_BASE));
        check(
            &ws,
            &[
                (50890, "CallsF1", f1),
                (50890, "CallsGJ", OWN),
                (50890, "CallsH", OWN),
            ],
        );
    }
}

const SYM_N: &str = "59500000-0000-4000-8000-000000000152";

/// Reviews r2 (Fable N1): a symbol page's `SourceTable` written as a name is read whole. A dot
/// in a quoted name is the name's (`"UT Sym. Tab"` is that table: was `Tab`, no table, so the
/// extension's `TabProc()` read undecided); a value written qualified names no table, so the
/// place cannot be searched (was: its last segment, "UT Sym. Tab", a definite answer).
#[test]
fn a_symbol_page_source_table_written_by_name_is_read_whole() {
    for (value, abi, unknown) in [
        (r#"\"UT Sym. Tab\""#, 1, serde_json::json!({})),
        (
            r#"Other.Ns.\"UT Sym. Tab\""#,
            0,
            serde_json::json!({"receiverOutOfClosure": 1}),
        ),
    ] {
        symbol_page_source_table_case(value, abi, unknown);
    }
}

/// One case of [`a_symbol_page_source_table_written_by_name_is_read_whole`]: symbol page "UT
/// Sym Base" with `SourceTable` `value` (JSON-escaped), table "UT Sym. Tab" with `TabProc`.
fn symbol_page_source_table_case(value: &str, abi: u64, unknown: serde_json::Value) {
    let symbols = format!(
        r#"{{"RuntimeVersion":"15.0","Tables":[{{"Id":50500,"Name":"UT Sym. Tab","Fields":[{{"Id":1,"Name":"Code","TypeDefinition":{{"Name":"Code"}}}}],"Methods":[{{"Name":"TabProc","Parameters":[]}}]}}],"Pages":[{{"Id":50501,"Name":"UT Sym Base","Properties":[{{"Name":"SourceTable","Value":"{value}"}}]}}],"AppId":"{SYM_N}","Name":"UT Sym N","Publisher":"t","Version":"1.0.0.0"}}"#
    );
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let n = format!(r#"{{"id":"{SYM_N}","name":"UT Sym N","publisher":"t","version":"1.0.0.0"}}"#);
    write(&ws.join("app.json"), &app_json("85", "UT Sym NW", "", &[n]));
    write_symbol_app(
        &ws.join(".alpackages/t_UT Sym N_1.0.0.0.app"),
        SYM_N,
        "UT Sym N",
        "1.0.0.0",
        &symbols,
    );
    write(
        &ws.join("src/W.al"),
        r#"pageextension 50895 "UT N Ext" extends "UT Sym Base"
{
    procedure CallsTab()
    begin
        TabProc();
    end;
}
"#,
    );
    let e = edges(&ws);
    assert_eq!(e.abi, abi, "{value}: the table's symbol-only `TabProc`");
    assert_eq!(e.unknown_by_reason, unknown, "{value}");
}
