//! ENG-479: the Record/RecordRef builtins that write were missing from the
//! record-operation table (`record_ops::record_op_type`), so the body walk saw an
//! ordinary call and nothing was pending at a checked `Codeunit.Run`. Measured on
//! BC 28.4 (probe in the CHANGELOG's ENG-479 entry): `AddLink`, `CopyLinks`,
//! `DeleteLink` and `DeleteLinks` write the Record Link table, on a temporary
//! record too, except `CopyLinks` onto a temporary target; `Truncate` deletes
//! the receiver's own rows. Each is a write pending at a checked run.

use std::process::Command;

const D50: &str = "d50-checked-run-implicit-commit";

const SOURCE: &str = r#"
table 54790 "E479 Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54791 "E479 Worker"
{
    trigger OnRun()
    begin
    end;
}
codeunit 54792 "E479 Ops"
{
    procedure AddLinkThenRun()
    var
        R: Record "E479 Row";
    begin
        R.Get(1);
        R.AddLink('x');
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure TempAddLinkThenRun()
    var
        T: Record "E479 Row" temporary;
    begin
        T.K := 1;
        T.Insert();
        T.AddLink('x');
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure CopyLinksThenRun()
    var
        R: Record "E479 Row";
        S: Record "E479 Row";
    begin
        R.Get(1);
        S.Get(2);
        R.CopyLinks(S);
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure TempCopyLinksThenRun()
    var
        T: Record "E479 Row" temporary;
        S: Record "E479 Row";
    begin
        S.Get(2);
        T.CopyLinks(S);
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure RecRefDeleteLinksThenRun()
    var
        RR: RecordRef;
    begin
        RR.Open(Database::"E479 Row");
        RR.FindFirst();
        RR.DeleteLinks();
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure DeleteLinkThenRun()
    var
        R: Record "E479 Row";
    begin
        R.Get(1);
        R.DeleteLink(7);
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure TruncateThenRun()
    var
        R: Record "E479 Row";
    begin
        R.Truncate();
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure ReadsThenRun()
    var
        R: Record "E479 Row";
    begin
        R.Get(1);
        if R.HasLinks() then;
        if R.ReadPermission() then;
        R.Consistent(true);
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;
}
"#;

fn workspace(source: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e479e479-0000-4000-8000-0000000004a9","name":"E479","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), source).unwrap();
    t
}

/// d50's findings: (routine, root cause).
fn d50(source: &str) -> Vec<(String, String)> {
    let t = workspace(source);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            t.path().to_str().unwrap(),
            "--detector",
            D50,
            "--format",
            "json",
            "--deterministic",
            "--scope",
            "all",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == D50)
        .map(|f| {
            (
                f["primaryLocation"]["routineName"]
                    .as_str()
                    .unwrap()
                    .to_string(),
                f["rootCause"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn cause<'a>(fs: &'a [(String, String)], routine: &str) -> Option<&'a str> {
    fs.iter()
        .find(|(r, _)| r == routine)
        .map(|(_, c)| c.as_str())
}

/// Each writing builtin leaves a write pending at the checked run: the link
/// family's on the Record Link table (a temporary record's too), `Truncate`'s
/// on the record's own table. `CopyLinks` onto a temporary target writes
/// nothing, and reads (`HasLinks`, `ReadPermission`) and `Consistent` write
/// nothing.
/// Breaks (2026-12-07), each failed here and passed once restored: drop
/// `addlink` from `record_op_type` -> `AddLinkThenRun` has no finding (and the
/// contract test names `Record::addlink`); drop `AddLink` from
/// `link_write_ignores_temp` -> `TempAddLinkThenRun` has none; add `CopyLinks`
/// to it -> `TempCopyLinksThenRun` has one; leave the table out of
/// `record_link_operation` -> `AddLinkThenRun` names `(E479 Row)`; drop
/// `Truncate` from `table_commit::map_op` -> `TruncateThenRun` has none.
#[test]
fn every_writing_record_builtin_is_pending_at_a_checked_run() {
    let fs = d50(SOURCE);
    for r in [
        "AddLinkThenRun",
        "TempAddLinkThenRun",
        "CopyLinksThenRun",
        "RecRefDeleteLinksThenRun",
        "DeleteLinkThenRun",
    ] {
        let c = cause(&fs, r).unwrap_or_else(|| panic!("{r}: no d50 finding in {fs:?}"));
        assert!(c.contains(RECORD_LINK), "{r}: {c}");
    }
    let c = cause(&fs, "TruncateThenRun").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(c.contains("(E479 Row)"), "{c}");
    assert!(cause(&fs, "TempCopyLinksThenRun").is_none(), "{fs:?}");
    assert!(cause(&fs, "ReadsThenRun").is_none(), "{fs:?}");
}

/// How a d50 cause names the Record Link table when the workspace loads no
/// `System` symbols (the table is not in the model).
const RECORD_LINK: &str = "2000000068";

/// The trap search (`prove … throws-error`) reads the same write: the checked
/// run after an `AddLink` may raise its own error.
/// Break (2026-12-07): drop `addlink` from `record_op_type` -> no
/// `escapes-if-write-pending` verdict. Fails; restored, it passes.
#[test]
fn the_trap_search_sees_the_link_write() {
    let t = workspace(SOURCE);
    let verdicts = |routine: &str| -> Vec<String> {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args([
                "prove",
                t.path().to_str().unwrap(),
                routine,
                "throws-error",
                "--format",
                "json",
            ])
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        v["payload"]["result"]["evidence"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["trap"]["kind"] == "checked-run-pending-write")
            .map(|e| e["trap"]["verdict"].as_str().unwrap_or("").to_string())
            .collect()
    };
    assert_eq!(
        verdicts("Codeunit \"E479 Ops\"::AddLinkThenRun"),
        ["escapes-if-write-pending"]
    );
    assert!(
        verdicts("Codeunit \"E479 Ops\"::ReadsThenRun").is_empty(),
        "reads leave nothing pending"
    );
}
