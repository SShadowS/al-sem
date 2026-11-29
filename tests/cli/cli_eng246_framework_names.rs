//! ENG-246: a framework name (`Rec`, `xRec`, `CurrReport`, ...) may be the name of a local or a parameter (alc 18.0.41
//! compiles every shape below; ENG-232's `tests/bc-probes/eng232-currreport` and BC 28.4 run R21). The engine's
//! readers must ask what the name binds to, never its text.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50600 "S Other"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
        field(3; W; Integer) { }
    }
    keys { key(PK; K) { } }
}

table 50601 "S Main"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
    }
    keys { key(PK; K) { } }

    // Reported (d11): a local named Rec, of another table, never loaded.
    procedure TblLocalRecModify()
    var
        Rec: Record "S Other";
    begin
        Rec.V := 1;
        Rec.Modify();
    end;

    // Reported (d21): the same, read.
    procedure TblLocalRecRead()
    var
        Rec: Record "S Other";
    begin
        Rec.TestField(V);
    end;

    // Silent: the table's own Rec is the caller's record.
    procedure TblOwnRecModify()
    begin
        Rec.V := 1;
        Rec.Modify();
    end;

    // Reported (d39): the local named Rec, of another table, is left dirty by SetV; SaveOwn, a bare call to this
    // table's own procedure, persists the table's Rec, not the local.
    procedure DirtyLocalRec()
    var
        Rec: Record "S Other";
    begin
        Rec.Get(1);
        SetV(Rec);
        SaveOwn();
    end;

    // Silent: a bare field write, a bare Modify and a bare TestField work on the table's own record, the caller's,
    // even with a local named Rec declared (BC 28.4, tests/bc-probes/eng246-bare-rec: only `Rec.X` names the local).
    procedure BareOwnWithLocalRec()
    var
        Rec: Record "S Other";
    begin
        V := 1;
        Modify();
        TestField(V);
    end;

    // Reported (d39), the control: the same without the bare call.
    procedure DirtyLocalRecNoSave()
    var
        Rec: Record "S Other";
    begin
        Rec.Get(1);
        SetV(Rec);
    end;

    local procedure SetV(var O: Record "S Other")
    begin
        O.Validate(V, 5);
    end;

    local procedure SaveOwn()
    begin
        Modify();
    end;
}

codeunit 50604 "S Fake"
{
    procedure Quit()
    begin
    end;

    procedure Modify()
    begin
    end;
}

codeunit 50605 "S Cu"
{
    // Silent: a local named Rec of a codeunit type; `Rec.Modify()` is that codeunit's procedure, no record write.
    procedure CuLocalRecCodeunit()
    var
        Rec: Codeunit "S Fake";
    begin
        Rec.Modify();
    end;

    // Reported (d11), the control: a local named Rec of a record type, never loaded.
    procedure CuLocalRecRecord()
    var
        Rec: Record "S Other";
    begin
        Rec.V := 1;
        Rec.Modify();
    end;

    procedure SetV(var O: Record "S Other")
    begin
        O.Validate(V, 7);
    end;
}

page 50602 "S Page"
{
    SourceTable = "S Main";

    // Reported (d21 TestField; d11 and d37 Validate, never persisted): a local named Rec of another table is not
    // the row the platform loaded.
    trigger OnAfterGetRecord()
    var
        Rec: Record "S Other";
    begin
        Rec.TestField(V);
        Rec.Validate(V, 1);
    end;

    // Reported (d3): a local named Rec, read with Get, one field used, no SetLoadFields.
    trigger OnModifyRecord(): Boolean
    var
        Rec: Record "S Other";
        X: Integer;
    begin
        Rec.Get(1);
        X := Rec.W;
        exit(true);
    end;

    // Reported (d21): a local named xRec of another table, never loaded.
    trigger OnInsertRecord(BelowxRec: Boolean): Boolean
    var
        xRec: Record "S Other";
    begin
        xRec.TestField(V);
        exit(true);
    end;

    // Silent: the page's own Rec, in a platform-loaded trigger.
    trigger OnAfterGetCurrRecord()
    begin
        Rec.TestField(V);
        Rec.Validate(V, 2);
    end;

    // Silent: a local named Rec of a codeunit type; its Modify is the codeunit's, no record operation.
    trigger OnOpenPage()
    var
        Rec: Codeunit "S Fake";
    begin
        Rec.Modify();
    end;

    // Reported (d39): a local named Rec of another table, left dirty by a helper, is not the record the page
    // writes after OnNewRecord.
    trigger OnNewRecord(BelowxRec: Boolean)
    var
        Rec: Record "S Other";
        Cu: Codeunit "S Cu";
    begin
        Rec.Get(1);
        Cu.SetV(Rec);
    end;

    // Reported (d21): a page procedure's local named Rec of another table.
    procedure PageLocalRec()
    var
        Rec: Record "S Other";
    begin
        Rec.TestField(V);
    end;

    // Silent: a page procedure's own Rec is the page's current record.
    procedure PageOwnRec()
    begin
        Rec.TestField(V);
    end;
}

page 50606 "S Temp Page"
{
    SourceTable = "S Main";
    SourceTableTemporary = true;

    // Reported (d33): a local named Rec of a physical table; its DeleteAll is a real, unfiltered bulk delete.
    trigger OnOpenPage()
    var
        Rec: Record "S Other";
    begin
        Rec.DeleteAll();
    end;

    // Silent: the page's own Rec is temporary.
    trigger OnClosePage()
    begin
        Rec.DeleteAll();
    end;
}

report 50603 "S Rep"
{
    ProcessingOnly = true;

    // Silent (d20): CurrReport is a local codeunit whose Quit returns; the Message runs.
    trigger OnPreReport()
    var
        CurrReport: Codeunit "S Fake";
    begin
        CurrReport.Quit();
        Message('runs');
    end;

    // Reported (d20): the report's own CurrReport.Quit ends the trigger.
    trigger OnPostReport()
    begin
        CurrReport.Quit();
        Message('never');
    end;

    // Silent (d20): a by-var parameter named CurrReport.
    local procedure ParamQuit(var CurrReport: Codeunit "S Fake")
    begin
        CurrReport.Quit();
        Message('runs too');
    end;
}
"#;

fn reported(dir: &Path, detector: &str) -> BTreeSet<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "ws", "--single-app", "--format", "json"])
        .current_dir(dir)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}; stderr: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == detector)
        .map(|f| {
            f["primaryLocation"]["routineName"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// Every reader in one comparison, so a break shows its effect on each detector.
#[test]
fn framework_names_bind_before_they_count() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e2460000-0000-4000-8000-000000000246","name":"E246","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    let detectors = [
        "d3-missing-setloadfields",
        "d11-modify-without-get",
        "d20-unreachable-after-exit",
        "d21-read-without-load",
        "d33-unfiltered-bulk-write",
        "d37-validate-without-persist",
        "d39-record-left-dirty-across-chain",
    ];
    let got = detectors.map(|d| (d, reported(t.path(), d)));
    assert_eq!(
        got,
        [
            ("d3-missing-setloadfields", set(&["OnModifyRecord"])),
            (
                "d11-modify-without-get",
                set(&["CuLocalRecRecord", "OnAfterGetRecord", "TblLocalRecModify"])
            ),
            ("d20-unreachable-after-exit", set(&["OnPostReport"])),
            (
                "d21-read-without-load",
                set(&[
                    "OnAfterGetRecord",
                    "OnInsertRecord",
                    "PageLocalRec",
                    "TblLocalRecRead"
                ])
            ),
            ("d33-unfiltered-bulk-write", set(&["OnOpenPage"])),
            ("d37-validate-without-persist", set(&["OnAfterGetRecord"])),
            (
                "d39-record-left-dirty-across-chain",
                set(&["DirtyLocalRec", "DirtyLocalRecNoSave", "OnNewRecord"])
            ),
        ]
    );
}
