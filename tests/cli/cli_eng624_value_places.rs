//! ENG-624: a parens-less bare name (`if GuiAllowed then`) is a member of the routine's
//! implicit record before it is the platform's, in every place the call search reads
//! (`receiver::implicit_rec_of`): a `TableNo` codeunit's `OnRun`, a report's or XMLport's
//! request page, and a report dataitem whose own table lacks the name (alc goes on to the
//! request page). The binding step named only a page's, a table's and a dataitem's record, so
//! in the other places the name read as the platform's and the table's procedure, which
//! writes, was dropped: prove said `no`. Older than ENG-595 (checked on 86c21aa18).

use std::path::Path;
use std::process::Command;

/// The table whose procedure takes the name (`{PROC}`: the procedure, or nothing in a control).
const TABLES: &str = r#"table 50000 "UT Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
{PROC}
}
table 50001 "UT Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50002 "UT Item"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
"#;

const PROC: &str = r#"
    procedure GuiAllowed(): Boolean
    var
        Log: Record "UT Log";
    begin
        Log.Insert();
        exit(true);
    end;
"#;

/// Each holder's object (`{CALL}`: the bare call) and the routine that calls.
const HOLDERS: [(&str, &str, &str); 6] = [
    (
        "TableNo OnRun",
        "OnRun",
        r#"codeunit 50150 "UT Run"
{
    TableNo = "UT Tab";
    trigger OnRun()
    begin
        if {CALL} then
            exit;
    end;
}
"#,
    ),
    (
        "report request page",
        "P",
        r#"report 50170 "UT Report"
{
    dataset
    {
        dataitem(D; "UT Item") { }
    }
    requestpage
    {
        SourceTable = "UT Tab";
    }
    procedure P()
    begin
        if {CALL} then
            exit;
    end;
}
"#,
    ),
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
                if {CALL} then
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
        "XMLport request page",
        "P",
        r#"xmlport 50180 "UT Xml"
{
    schema
    {
        textelement(Root) { }
    }
    requestpage
    {
        SourceTable = "UT Tab";
    }
    procedure P()
    begin
        if {CALL} then
            exit;
    end;
}
"#,
    ),
    // Read right before ENG-624 too: kept as a row, since its record now comes from the same list.
    (
        "page SourceTable",
        "P",
        r#"page 50160 "UT Page"
{
    SourceTable = "UT Tab";
    procedure P()
    begin
        if {CALL} then
            exit;
    end;
}
"#,
    ),
    // Opus r1 P3-1: two whole-object `#if` copies of a page whose `SourceTable`s differ. The
    // routine's own copy's `SourceTable` is read now (it was the merged node's, none).
    (
        "page copies with two SourceTables",
        "P",
        r#"#if CLEAN
page 50161 "UT Page If"
{
    SourceTable = "UT Tab";
    procedure P()
    begin
        if {CALL} then
            exit;
    end;
}
#else
page 50161 "UT Page If"
{
    SourceTable = "UT Item";
    procedure P()
    begin
        if {CALL} then
            exit;
    end;
}
#endif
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
        r#"{"id":"62462462-0000-4000-8000-000000000624","name":"E624","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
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

/// The RecordRef flow (ENG-191): `GuiAllowed` is one of its pure names, so a misbound call read
/// as the platform's was also read as running no user code. Here R is kept (`Keep`), then the
/// `TableNo` table's `GuiAllowed` runs, which may re-point R, so the guard after it decides
/// nothing. `{PROC}`/`{CALL}` as in [`HOLDERS`].
const KEPT_RECREF: &str = r#"codeunit 50190 "UT Kept"
{
    TableNo = "UT Tab";
    trigger OnRun()
    var
        R: RecordRef;
        E: Record "UT Item";
    begin
        R.GetTable(E);
        Keep(R);
        if {CALL} then;
        Guarded(R);
    end;

    local procedure Keep(X: RecordRef)
    begin
    end;

    local procedure Guarded(var A: RecordRef)
    var
        Log: Record "UT Log";
    begin
        if A.Number <> Database::"UT Tab" then
            exit;
        Log.Insert();
    end;
}
"#;

/// The table's procedure for [`KEPT_RECREF`]: it writes nothing itself.
const PROC_NO_WRITE: &str = r#"
    procedure GuiAllowed(): Boolean
    begin
        exit(true);
    end;
"#;

#[test]
fn a_misbound_parensless_name_is_no_pure_call_for_a_kept_recordref() {
    let source = |proc: &str| {
        format!(
            "{}{}",
            TABLES.replace("{PROC}", proc),
            KEPT_RECREF.replace("{CALL}", "GuiAllowed")
        )
    };
    // Control: the platform's `GuiAllowed` runs no user code, so the guard holds.
    assert_eq!(answer(&source(""), "OnRun"), "no", "control");
    assert_ne!(
        answer(&source(PROC_NO_WRITE), "OnRun"),
        "no",
        "the table's GuiAllowed may re-point the kept R"
    );
}

/// Sol r1 P1: the dataitem's table lacks the name, the request page's has a FIELD of it, and a
/// table extension whose `#if` copies extend two tables (it may extend `UT Item` too) declares
/// `GuiAllowed`, which writes. The search cannot pass the dataitem's table for the request page's
/// field. `{EXT}`: the extension, or nothing in the control.
const UNSEEN_FIRST_PLACE: &str = r#"table 50003 "UT Req"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; GuiAllowed; Boolean) { }
    }
    keys { key(PK; Code) { } }
}
table 50004 "UT Other"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
report 50172 "UT Report Unseen"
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
        SourceTable = "UT Req";
    }
}
{EXT}"#;

const UNPLACED_EXT: &str = r#"#if CLEAN
tableextension 50300 "UT Ext" extends "UT Item"
{
    procedure GuiAllowed(): Boolean
    var
        Log: Record "UT Log";
    begin
        Log.Insert();
        exit(true);
    end;
}
#else
tableextension 50300 "UT Ext" extends "UT Other"
{
    procedure GuiAllowed(): Boolean
    var
        Log: Record "UT Log";
    begin
        Log.Insert();
        exit(true);
    end;
}
#endif
"#;

#[test]
fn a_place_an_unseen_procedure_may_extend_ends_the_search() {
    let source = |ext: &str| {
        format!(
            "{}{}",
            TABLES.replace("{PROC}", ""),
            UNSEEN_FIRST_PLACE.replace("{EXT}", ext)
        )
    };
    // Control: the request page's field takes the name; nothing writes.
    assert_eq!(answer(&source(""), "OnAfterGetRecord"), "no", "control");
    assert_eq!(
        answer(&source(UNPLACED_EXT), "OnAfterGetRecord"),
        "unknown",
        "an extension may give the dataitem's table GuiAllowed"
    );
}

/// Sol and Opus r2: the LAST place too. A page over another app's table calls
/// `IsolatedStorage.Contains`; a member site takes the lookup's verdict with no scope check of its
/// own. A declared dependency that is not loaded may extend the table with
/// `procedure IsolatedStorage()`, so the receiver is not the platform's for sure.
#[test]
fn the_last_place_a_missing_dependency_may_extend_is_not_searched() {
    const BASE: &str = r#"{"id":"62400000-0000-4000-8000-0000000000b0","name":"UT Base","publisher":"t","version":"1.0.0.0"}"#;
    const MISSING: &str = r#"{"id":"62400000-0000-4000-8000-0000000000c0","name":"UT Missing","publisher":"t","version":"1.0.0.0"}"#;
    let run = |deps: &[&str]| {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let write = |p: &str, text: &str| {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let app = |guid: &str, name: &str, deps: &[&str]| {
            format!(
                r#"{{"id":"{guid}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{}]}}"#,
                deps.join(",")
            )
        };
        write(
            "ws/app.json",
            &app("62400000-0000-4000-8000-0000000000a0", "UT Ws", deps),
        );
        write("ws/al-sem.dependencies.json", r#"{"sources":["../base"]}"#);
        write(
            "ws/src/Ws.al",
            r#"page 50101 "UT Base Page"
{
    SourceTable = "UT Base Table";

    procedure Root()
    begin
        if IsolatedStorage.Contains('k') then
            exit;
    end;
}
"#,
        );
        write(
            "base/app.json",
            &app("62400000-0000-4000-8000-0000000000b0", "UT Base", &[]),
        );
        write(
            "base/src/Base.al",
            r#"table 50200 "UT Base Table"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50201 "UT Log"
{
    fields { field(1; Id; Integer) { } }
    keys { key(PK; Id) { } }
}
"#,
        );
        alsem(
            root,
            &[
                "prove",
                "ws",
                "UT Base Page::Root",
                "writes-table:UT Log",
                "--deterministic",
            ],
        )["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // Control: every dependency is loaded, so the table's procedures were all seen.
    assert_eq!(run(&[BASE]), "no", "control");
    assert_eq!(
        run(&[BASE, MISSING]),
        "unknown",
        "the missing app may give Base's table a procedure IsolatedStorage"
    );
}

/// Opus r1 P3-3: a place that cannot be searched (the dataitem's table is not found) ends the
/// search: the request page's field does not decide the name.
#[test]
fn a_place_not_found_ends_the_search() {
    let source = |dataitem_table: &str| {
        format!(
            "{}{}",
            TABLES.replace("{PROC}", ""),
            UNSEEN_FIRST_PLACE
                .replace("{EXT}", "")
                .replace(r#"dataitem(D; "UT Item")"#, dataitem_table)
        )
    };
    assert_eq!(
        answer(&source(r#"dataitem(D; "UT Item")"#), "OnAfterGetRecord"),
        "no",
        "control"
    );
    assert_eq!(
        answer(&source(r#"dataitem(D; "UT Missing")"#), "OnAfterGetRecord"),
        "unknown",
        "the dataitem's table is not found"
    );
}

#[test]
fn a_parensless_name_the_implicit_record_declares_is_no_platform_call() {
    // Every holder's three answers, so one run shows each holder (sol r1 P3).
    let mut got = Vec::new();
    for (holder, routine, object) in HOLDERS {
        let source = |proc: &str, call: &str| {
            format!(
                "{}{}",
                TABLES.replace("{PROC}", proc),
                object.replace("{CALL}", call)
            )
        };
        got.push((
            holder,
            // Control: no table declares the name, so it is the platform's, which writes nothing.
            answer(&source("", "GuiAllowed"), routine),
            // The table's procedure may take the name, and it writes `UT Log`: the binding is
            // undecided (ENG-382), so prove says `unknown`.
            answer(&source(PROC, "GuiAllowed"), routine),
            // With parentheses the call search's builtin-collision rule (ENG-266) already says
            // unresolved; a control for the same place, not evidence for ENG-624.
            answer(&source(PROC, "GuiAllowed()"), routine),
        ));
    }
    let want: Vec<_> = HOLDERS
        .iter()
        .map(|(holder, ..)| (*holder, "no", "unknown", "unknown"))
        .collect();
    let got: Vec<_> = got
        .iter()
        .map(|(h, c, p, q)| (*h, c.as_str(), p.as_str(), q.as_str()))
        .collect();
    assert_eq!(
        got, want,
        "(holder, control, parens-less, with parentheses)"
    );
}
