//! G40 / G41: `prove … writes-table:<name>` answered a decided `no` for writes
//! plainly in the code.
//!
//! - G40: a table extension numbered like a real table of the same app took the
//!   table's display name in the snapshot's identity table, so the table's name
//!   matched none of its writes. A name or number no table has now fails the
//!   question instead of answering `no`. The table's name holds a period, which
//!   must not be read as `<object>.<member>`.
//! - G41: a bare `Modify(true)` / `Validate(…)` in a report dataitem trigger
//!   operates on the dataitem's record.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50700 "TN Rates p.Day"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50701 "TN Other"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Flag; Boolean)
        {
            trigger OnValidate()
            var
                Plan: Record "TN Rates p.Day";
            begin
                Plan.DeleteAll();
            end;
        }
    }
    keys { key(PK; Code) { } }
}
tableextension 50700 "TN Other Ext" extends "TN Other"
{
    fields { field(50700; Extra; Code[20]) { } }
}
codeunit 50702 "TN Writers"
{
    procedure ClearPlan()
    var
        Plan: Record "TN Rates p.Day";
    begin
        Plan.DeleteAll();
    end;
}
report 50703 "TN Recheck Other"
{
    ProcessingOnly = true;

    dataset
    {
        dataitem(Other; "TN Other")
        {
            trigger OnAfterGetRecord()
            begin
                Validate(Flag, true);
                Modify(true);
            end;
        }
    }
}
"#;

fn alsem(cwd: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap()
}

fn json(out: &std::process::Output, args: &str) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn writes_table_names_resolve_and_an_unknown_name_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"40404040-0000-4000-8000-000000000040","name":"TN","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let inv = json(
        &alsem(
            t.path(),
            &["fingerprint", "ws", "--inventory-only", "--format", "json"],
        ),
        "fingerprint",
    );
    let id_of = |name: &str| -> String {
        inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let prove = |routine: &str, question: &str| -> std::process::Output {
        alsem(
            t.path(),
            &["prove", "ws", &id_of(routine), question, "--deterministic"],
        )
    };
    let answer = |routine: &str, question: &str| -> String {
        let out = prove(routine, question);
        json(&out, question)["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };

    // G40: the table's own name and number both find the DeleteAll, though
    // tableextension 50700 shares the table's number.
    assert_eq!(answer("ClearPlan", "writes-table:50700"), "yes");
    assert_eq!(answer("ClearPlan", "writes-table:TN Rates p.Day"), "yes");
    // ENG-1366: a space around the name is no other table (a `no` if only the look-up drops it).
    assert_eq!(answer("ClearPlan", "writes-table:TN Rates p.Day "), "yes");

    // G40: no table of that name: an error, never a `no`.
    let unknown = prove("ClearPlan", "writes-table:TN No Such Table");
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("unknown table 'TN No Such Table'"),
        "{unknown:?}"
    );

    // G41: the dataitem trigger's bare Modify writes its record, and its bare
    // Validate runs the field trigger (which deletes the plan).
    assert_eq!(answer("OnAfterGetRecord", "writes-table:TN Other"), "yes");
    assert_eq!(
        answer("OnAfterGetRecord", "writes-table:TN Rates p.Day"),
        "yes"
    );
}

/// ENG-1366: `throws-error --table` finds its table as `writes-table` does, and refuses an unknown one in
/// the same words.
/// DISCRIMINATION: without the site's table id the number rows of `Raises` say `no` and the one of `Tries` no `yes`;
/// without the check in `prove` the unknown names and the unknown number answer.
#[test]
fn throws_error_finds_its_table_by_name_or_number_and_refuses_an_unknown_one() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"40404040-0000-4000-8000-000000001366","name":"TN","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("a.al"),
        r#"table 50401 Bin
{
    fields { field(1; No; Integer) { } }
    keys { key(PK; No) { } }
}
table 50403 Shelf
{
    fields { field(1; No; Integer) { } }
    keys { key(PK; No) { } }
}
codeunit 50402 Asker
{
    Access = Internal;

    procedure Raises()
    var
        B: Record Bin;
    begin
        B.FieldError(No);
    end;

    procedure Tests()
    var
        B: Record Bin;
    begin
        B.TestField(No);
    end;

    procedure Tries()
    begin
        if Put() then;
    end;

    [TryFunction]
    local procedure Put()
    var
        B: Record Bin;
    begin
        if not B.Insert() then;
    end;
}
"#,
    )
    .unwrap();
    let ask = |routine: &str, question: &[&str]| {
        let args = [&["prove", "ws", routine], question, &["--format", "json"]].concat();
        alsem(t.path(), &args)
    };
    for routine in ["Asker::Raises", "Asker::Tests"] {
        for (table, want) in [
            ("Bin", "yes"),
            ("bin ", "yes"),
            ("50401", "yes"),
            ("Shelf", "no"),
            ("50403", "no"),
        ] {
            let out = ask(routine, &["throws-error", "--table", table]);
            let got = &json(&out, table)["payload"]["result"]["answer"];
            assert_eq!(got, want, "{routine} --table {table}");
        }
    }
    // A tested write inside a try call raises the platform's refusal, if the caller has a write pending.
    let tried = |table: &str| {
        let out = ask("Asker::Tries", &["throws-error", "--table", table]);
        json(&out, table)["payload"]["result"]["answer"].clone()
    };
    assert_eq!(tried("Bin"), "yes");
    assert_eq!(tried("50401"), tried("Bin"));
    assert_eq!(tried("50403"), tried("Shelf"));
    assert_ne!(tried("50403"), "yes");
    for table in ["Bim", "50499"] {
        let why = |question: &[&str]| {
            let out = ask("Asker::Raises", question);
            assert_eq!(out.status.code(), Some(1), "{table}: {out:?}");
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(said.contains(&format!("unknown table '{table}'")), "{said}");
            said.rsplit_once("': ").unwrap().1.trim().to_string()
        };
        let errors = why(&["throws-error", "--table", table]);
        assert_eq!(errors, why(&[&format!("writes-table:{table}")]));
        assert!(errors.contains("no table of the loaded apps"), "{errors}");
    }
}
