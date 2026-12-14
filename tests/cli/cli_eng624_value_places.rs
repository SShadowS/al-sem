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
const HOLDERS: [(&str, &str, &str); 5] = [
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

#[test]
fn a_parensless_name_the_implicit_record_declares_is_no_platform_call() {
    for (holder, routine, object) in HOLDERS {
        let source = |proc: &str, call: &str| {
            format!(
                "{}{}",
                TABLES.replace("{PROC}", proc),
                object.replace("{CALL}", call)
            )
        };
        // Control: no table declares the name, so it is the platform's, which writes nothing.
        assert_eq!(
            answer(&source("", "GuiAllowed"), routine),
            "no",
            "control: {holder}"
        );
        // The table's procedure may take the name, and it writes `UT Log`.
        assert_ne!(
            answer(&source(PROC, "GuiAllowed"), routine),
            "no",
            "{holder}, parens-less"
        );
        assert_ne!(
            answer(&source(PROC, "GuiAllowed()"), routine),
            "no",
            "{holder}, with parentheses"
        );
    }
}
