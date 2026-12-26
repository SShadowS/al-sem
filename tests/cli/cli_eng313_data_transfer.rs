//! ENG-313: `DataTransfer.CopyRows` and `CopyFields` write the table that `SetTables` named. That
//! call is not read, so whether a given table is written is `unknown`: never `no`, and never `yes`
//! (the copy may find no row).

use serde_json::Value;
use std::process::Command;

const SOURCE: &str = r#"table 50100 "DT Source" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50101 "DT Target" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50102 "DT Own" { procedure CopyRows() begin end; }
codeunit 50103 "DT Copy"
{
    procedure Rows()
    var
        DT: DataTransfer;
    begin
        DT.SetTables(Database::"DT Source", Database::"DT Target");
        DT.AddFieldValue(1, 1);
        DT.CopyRows();
    end;

    procedure Fields()
    var
        DT: DataTransfer;
    begin
        DT.SetTables(Database::"DT Source", Database::"DT Target");
        DT.AddFieldValue(1, 1);
        DT.CopyFields();
    end;

    procedure LowerCase()
    var
        DT: datatransfer;
    begin
        DT.copyrows();
    end;

    procedure ViaCall()
    begin
        Rows();
    end;

    procedure SetUpOnly()
    var
        DT: DataTransfer;
    begin
        DT.SetTables(Database::"DT Source", Database::"DT Target");
        DT.AddFieldValue(1, 1);
    end;

    procedure AfterError()
    var
        DT: DataTransfer;
    begin
        Error('x');
        DT.CopyRows();
    end;

    procedure OwnCopyRows()
    var
        Own: Codeunit "DT Own";
    begin
        Own.CopyRows();
    end;

    procedure OwnCopyFields()
    begin
        CopyFields(1);
        this.CopyFields(1);
    end;

    local procedure CopyFields(K: Integer)
    begin
    end;

    procedure CopyThenLeaf()
    begin
        Rows();
        Leaf();
    end;

    local procedure Leaf()
    begin
    end;

    procedure CopyInTry() begin if TryCopy() then; end;
    [TryFunction] local procedure TryCopy() begin Rows(); end;
    procedure InsertInTry() begin if TryInsert() then; end;
    [TryFunction] local procedure TryInsert() begin Insert(); end;
    procedure CopyThenRun() begin Fields(); if Codeunit.Run(Codeunit::"DT Run") then; end;
    procedure InsertThenRun() begin Insert(); if Codeunit.Run(Codeunit::"DT Run") then; end;
    local procedure Insert() var T: Record "DT Target"; begin T.Insert(); end;
}
codeunit 50106 "DT Run" { trigger OnRun() begin end; }
codeunit 50104 "DT Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        DT: DataTransfer;
    begin
        DT.CopyRows();
    end;
}
page 50105 "DT Api"
{
    PageType = API;
    SourceTable = "DT Target";
    APIPublisher = 'a'; APIGroup = 'b'; APIVersion = 'v1.0'; EntityName = 'e'; EntitySetName = 'es';
    layout { area(Content) { repeater(R) { field(k; Rec.K) { } } } }

    [ServiceEnabled]
    procedure DoCopy()
    var
        DT: DataTransfer;
    begin
        DT.CopyRows();
    end;
}
"#;

/// Runs `alsem` on a workspace that holds `SOURCE`; `.` in `args` is that workspace.
fn alsem(args: &[&str]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"31300000-0000-0000-0000-000000000313","name":"DT","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("a.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .current_dir(dir.path())
        .args(args)
        .args(["--format", "json"])
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

/// "`<routine>: <answer> <what blocks it>`" of `prove <routine> <question..>`.
fn prove(routine: &str, question: &[&str]) -> String {
    let name = format!("DT Copy::{routine}");
    let doc = alsem(&[&["prove", ".", &name], question].concat());
    let result = &doc["payload"]["result"];
    let blockers: Vec<&str> = result["blockedBy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| b["kind"].as_str())
        .collect();
    format!(
        "{routine}: {} {}",
        result["answer"].as_str().unwrap_or("-"),
        blockers.join(",")
    )
}

/// Breaks: no fact for the copy: the first four rows are `no`. The method compared as written:
/// `LowerCase` is `no`. A fact for every call on a `DataTransfer`: `SetUpOnly` is `unknown`.
#[test]
fn a_data_transfer_copy_may_write_any_table() {
    let rows: Vec<String> = [
        "Rows",
        "Fields",
        "LowerCase",
        "ViaCall",
        "SetUpOnly",
        "AfterError",
        "OwnCopyRows",
        "OwnCopyFields",
    ]
    .into_iter()
    .map(|routine| prove(routine, &["writes-table:DT Target"]))
    .collect();
    assert_eq!(
        rows,
        [
            "Rows: unknown unknown-table-write",
            "Fields: unknown unknown-table-write",
            "LowerCase: unknown unknown-table-write",
            "ViaCall: unknown unknown-table-write",
            "SetUpOnly: no ",
            "AfterError: no ",
            "OwnCopyRows: no ",
            "OwnCopyFields: no ",
        ]
    );
}

/// A copy behind a call may leave a write pending. (After a copy in the caller's own body the
/// answer is still a wrong `no`: open, see the CHANGELOG, so it is not pinned here.)
///
/// Breaks: no fact for the copy: `no`.
#[test]
fn a_copy_behind_a_call_may_leave_a_write_pending() {
    assert_eq!(
        prove("Leaf", &["callers-have-pending-writes", "--no-dependents"]),
        "Leaf: unknown effects-incomplete"
    );
}

/// In workspace code no error rests on a copy: neither "a write in a try call is refused" nor "a checked
/// run fails while a write is pending". The copy's own error is missed (ENG-1165), so the `no` names it
/// as not checked. The inserts are the control.
///
/// Break (2026-12-26): `is_data_transfer_copy` always false: both copy rows are `yes`.
#[test]
fn no_error_rests_on_a_copy() {
    let rows = ["CopyInTry", "InsertInTry", "CopyThenRun", "InsertThenRun"].map(|routine| {
        let name = format!("DT Copy::{routine}");
        let doc = alsem(&["prove", ".", &name, "throws-error"]);
        let result = &doc["payload"]["result"];
        let copy = result["notChecked"]["calls"]
            .to_string()
            .contains("DT.Copy");
        format!(
            "{routine}: {} {copy}",
            result["answer"].as_str().unwrap_or("-")
        )
    });
    assert_eq!(
        rows,
        [
            "CopyInTry: no true",
            "InsertInTry: yes false",
            "CopyThenRun: no true",
            "InsertThenRun: yes false",
        ]
    );
}

/// The default policy reports a copy as any write to a table that is not known: the CHANGELOG names
/// both rules, because the high one can fail a check that passed.
///
/// Breaks: no fact for the copy: no finding.
#[test]
fn the_default_policy_reports_a_copy_in_an_api_page_and_an_install_codeunit() {
    let doc = alsem(&["policy", "check", "."]);
    let mut found: Vec<String> = doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let text = |key: &str| f[key].as_str().unwrap_or("-");
            format!("{} {}", text("detector"), text("severity"))
        })
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            "policy-exposed-root-no-direct-ledger-write high",
            "policy-install-codeunit-no-business-data-writes medium",
        ]
    );
}
