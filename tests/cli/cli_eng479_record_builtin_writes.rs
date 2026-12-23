//! ENG-479: the Record/RecordRef builtins that write were missing from the
//! record-operation table (`record_ops::record_op_type`), so the body walk saw an
//! ordinary call and nothing was pending at a checked `Codeunit.Run`. Measured on
//! BC 28.4 (probe in the CHANGELOG's ENG-479 entry): `AddLink`, `CopyLinks`,
//! `DeleteLink` and `DeleteLinks` write the Record Link table, on a temporary
//! record too, except `CopyLinks` onto a temporary target; `Truncate` deletes
//! the receiver's own rows. Each is a write pending at a checked run, in the
//! workspace (a variable, a call's result, a base object's protected var) and in
//! dependency code.

use std::path::Path;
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

    procedure TempRecRefAddLinkThenRun()
    var
        RR: RecordRef;
    begin
        RR.Open(Database::"E479 Row", true);
        RR.AddLink('x');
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

    procedure DeleteLinksThenRun()
    var
        R: Record "E479 Row";
    begin
        R.Get(1);
        R.DeleteLinks();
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

    procedure TempTruncateThenRun()
    var
        T: Record "E479 Row" temporary;
    begin
        T.Truncate();
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure CallResultAddLinkThenRun()
    begin
        GetRow().AddLink('x');
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure CallResultModifyThenRun()
    begin
        GetRow().Modify();
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    procedure CallResultTruncateThenRun()
    begin
        GetRow().Truncate();
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;

    local procedure GetRow() R: Record "E479 Row"
    begin
        R.Get(1);
    end;

    procedure AddLinkInLoop()
    var
        R: Record "E479 Row";
    begin
        if R.FindSet() then
            repeat
                R.AddLink('x');
            until R.Next() = 0;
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
page 54793 "E479 Page"
{
    SourceTable = "E479 Row";

    protected var
        BaseRec: Record "E479 Row";
}
pageextension 54794 "E479 Page Ext" extends "E479 Page"
{
    procedure ProtectedAddLinkThenRun()
    begin
        BaseRec.AddLink('x');
        if Codeunit.Run(Codeunit::"E479 Worker") then;
    end;
}
"#;

const DEP_GUID: &str = "e479e479-0000-4000-8000-0000000004d0";

const DEP_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Tables":[{"Id":70479,"Name":"E479D Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}],"Codeunits":[{"Id":70480,"Name":"E479D Writer","Methods":[{"Name":"AddLinkIt","Parameters":[]},{"Name":"TruncateIt","Parameters":[]}]}],"AppId":"e479e479-0000-4000-8000-0000000004d0","Name":"E479Dep","Publisher":"probe","Version":"1.0.0.0"}"#;

const DEP_SOURCE: &str = r#"table 70479 "E479D Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 70480 "E479D Writer"
{
    procedure AddLinkIt()
    var
        R: Record "E479D Row";
    begin
        if R.Get(1) then;
        R.AddLink('x');
    end;

    procedure TruncateIt()
    var
        R: Record "E479D Row";
    begin
        R.Truncate();
    end;
}
"#;

const DEP_WS: &str = r#"codeunit 54795 "E479 Dep Worker"
{
    trigger OnRun()
    begin
    end;
}
codeunit 54796 "E479 Dep Ops"
{
    procedure DepAddLinkThenRun()
    var
        W: Codeunit "E479D Writer";
    begin
        W.AddLinkIt();
        if Codeunit.Run(Codeunit::"E479 Dep Worker") then;
    end;

    procedure DepTruncateThenRun()
    var
        W: Codeunit "E479D Writer";
    begin
        W.TruncateIt();
        if Codeunit.Run(Codeunit::"E479 Dep Worker") then;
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

/// A workspace whose dependency (with its source) does the writes.
fn dependency_workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"e479e479-0000-4000-8000-0000000004aa","name":"E479Ws","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{DEP_GUID}","name":"E479Dep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), DEP_WS).unwrap();
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/probe_E479Dep_1.0.0.0.app"),
        DEP_GUID,
        "E479Dep",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/Dep.al", DEP_SOURCE)],
        "",
    );
    t
}

/// d50's findings on the workspace at `ws`: (routine, root cause).
fn d50(ws: &Path) -> Vec<(String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            ws.to_str().unwrap(),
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

/// How a d50 cause names the Record Link table when the workspace loads no
/// `System` symbols (the table is not in the model).
const RECORD_LINK: &str = "2000000068";

/// Each writing builtin leaves a write pending at the checked run: the link
/// family's on the Record Link table (a temporary record's and a temporary
/// RecordRef's too), `Truncate`'s on the record's own table, also on a call's
/// result and on a base page's protected var. `CopyLinks` onto a temporary
/// target and `Truncate` of a temporary record write nothing, and reads
/// (`HasLinks`, `ReadPermission`) and `Consistent` write nothing.
/// Breaks (2026-12-07), each failed here and passed once restored: drop
/// `addlink` from `record_op_type` -> `AddLinkThenRun` has no finding (and the
/// contract test names `Record::addlink`); drop `AddLink` from
/// `link_write_ignores_temp` -> `TempAddLinkThenRun` has none; add `CopyLinks`
/// to it -> `TempCopyLinksThenRun` has one; leave the table out of
/// `record_link_operation` -> `AddLinkThenRun` names `(E479 Row)`; drop
/// `Truncate` from `table_commit::map_op` -> `TruncateThenRun` has none.
/// Review r1 (Fable F1, F8), see the CHANGELOG for their breaks.
#[test]
fn every_writing_record_builtin_is_pending_at_a_checked_run() {
    let t = workspace(SOURCE);
    let fs = d50(t.path());
    for r in [
        "AddLinkThenRun",
        "TempAddLinkThenRun",
        "TempRecRefAddLinkThenRun",
        "CopyLinksThenRun",
        "RecRefDeleteLinksThenRun",
        "DeleteLinksThenRun",
        "DeleteLinkThenRun",
        "CallResultAddLinkThenRun",
        "ProtectedAddLinkThenRun",
    ] {
        let c = cause(&fs, r).unwrap_or_else(|| panic!("{r}: no d50 finding in {fs:?}"));
        assert!(c.contains(RECORD_LINK), "{r}: {c}");
    }
    // A call's result's operation sits at its call site (d50 missed even
    // `GetRow().Modify()` before ENG-479).
    for r in [
        "TruncateThenRun",
        "CallResultTruncateThenRun",
        "CallResultModifyThenRun",
    ] {
        let c = cause(&fs, r).unwrap_or_else(|| panic!("{r}: no d50 finding in {fs:?}"));
        assert!(c.contains("(E479 Row)"), "{r}: {c}");
    }
    for r in [
        "TempCopyLinksThenRun",
        "TempTruncateThenRun",
        "ReadsThenRun",
    ] {
        assert!(cause(&fs, r).is_none(), "{r}: {fs:?}");
    }
}

/// A dependency's `AddLink` and `Truncate` (read from its source) are pending
/// at the workspace's checked run after the call.
/// Break (2026-12-07): see the CHANGELOG's ENG-479 entry.
#[test]
fn a_dependency_write_is_pending_at_a_checked_run() {
    let t = dependency_workspace();
    let fs = d50(t.path());
    let c = cause(&fs, "DepAddLinkThenRun").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(c.contains(RECORD_LINK), "{c}");
    let c = cause(&fs, "DepTruncateThenRun").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(c.contains("E479D Row"), "{c}");
}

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
    // ENG-464: a write on a call's result sits at its call site for the trap
    // search too. Break: insert the operation's own id in `build_pending_writes`'
    // write sites (not its call site's) -> no verdict.
    assert_eq!(
        verdicts("Codeunit \"E479 Ops\"::CallResultAddLinkThenRun"),
        ["escapes-if-write-pending"]
    );
}

/// With the `System` symbols loaded, `R.AddLink()` and `RL.Insert()` on a
/// `Record "Record Link"` write ONE table: the model's id of Record Link is the
/// id the link family's writes carry (Fable r1 F6).
/// Break (2026-12-07): see the CHANGELOG's ENG-479 entry.
#[test]
fn a_link_write_and_a_record_link_insert_are_one_table() {
    const SYSTEM: &str = "8874ed3a-0643-4247-9ced-7a7002f7135d";
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"e479e479-0000-4000-8000-0000000004ab","name":"E479Sys","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{SYSTEM}","name":"System","publisher":"Microsoft","version":"28.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        t.path().join("src/a.al"),
        r#"table 54797 "E479 S Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54798 "E479 S Ops"
{
    procedure BothWrites()
    var
        R: Record "E479 S Row";
        RL: Record "Record Link";
    begin
        R.Get(1);
        R.AddLink('x');
        RL.Insert();
    end;
}
"#,
    )
    .unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":2000000068,"Name":"Record Link","Fields":[{{"Id":1,"Name":"Link ID","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{SYSTEM}","Name":"System","Publisher":"Microsoft","Version":"28.0.0.0"}}"#
    );
    crate::symbol_app::write_symbol_app(
        &t.path().join(".alpackages/Microsoft_System_28.0.0.0.app"),
        SYSTEM,
        "System",
        "28.0.0.0",
        &symbols,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "digest",
            t.path().to_str().unwrap(),
            "--routine",
            "BothWrites",
            "--deterministic",
            "--format",
            "json",
            "--schema",
            "2",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let inserts: Vec<(String, String)> = v["payload"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|e| e["effects"].as_array().cloned().unwrap_or_default())
        .filter(|f| f["type"] == "DB_INSERT")
        .map(|f| {
            (
                f["detail"]["resourceId"].as_str().unwrap_or("").to_string(),
                f["detail"]["resourceDisplay"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
            )
        })
        .collect();
    let want = format!("{SYSTEM}/table/2000000068");
    assert!(
        !inserts.is_empty() && inserts.iter().all(|(id, _)| *id == want),
        "{inserts:?}"
    );
    // Both writes are in it: the AddLink's evidence too, not the Insert alone.
    let text = v["payload"]["entries"].to_string();
    assert!(text.contains("AddLink"), "{text}");
}

/// Fable r1 delta: an operation on a call's result and its trigger.
const TRIGGERS: &str = r#"
table 54800 "E479T Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    begin
        if Codeunit.Run(Codeunit::"E479T Worker") then;
    end;
}
table 54801 "E479U Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 54802 "E479V Row"
{
    fields
    {
        field(1; K; Integer)
        {
            trigger OnValidate()
            var
                L: Record "E479V Log";
            begin
                L.Insert();
            end;
        }
    }
    keys { key(PK; K) { } }
}
table 54803 "E479V Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 54807 "E479W Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 54808 "E479X Tmp"
{
    TableType = Temporary;
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54804 "E479T Worker"
{
    trigger OnRun()
    begin
    end;
}
codeunit 54805 "E479T Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"E479U Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure RunsAfterInsert(var Rec: Record "E479U Row"; RunTrigger: Boolean)
    begin
        if Codeunit.Run(Codeunit::"E479T Worker") then;
    end;
}
codeunit 54806 "E479T Ops"
{
    procedure InsertRunsInTrigger()
    begin
        GetT().Insert(true);
    end;

    // sol r2: a write after the target, and a write a `Commit()` cleared
    // before it, are not pending at the run inside OnInsert.
    procedure InsertThenLaterModify()
    begin
        GetT().Insert(true);
        GetW().Modify();
    end;

    procedure CommittedThenInsert()
    begin
        GetW().Modify();
        Commit();
        GetT().Insert(true);
    end;

    // sol r2: CopyLinks onto a record of a temporary table writes nothing.
    procedure TempTableCopyLinksThenRun()
    var
        S: Record "E479V Log";
    begin
        GetX().CopyLinks(S);
        if Codeunit.Run(Codeunit::"E479T Worker") then;
    end;

    // sol r2: a RecordRef result's link write.
    procedure RecRefResultAddLinkThenRun()
    begin
        GetRef().AddLink('x');
        if Codeunit.Run(Codeunit::"E479T Worker") then;
    end;

    local procedure GetW() R: Record "E479W Row"
    begin
    end;

    local procedure GetX() R: Record "E479X Tmp"
    begin
    end;

    local procedure GetRef() RR: RecordRef
    begin
    end;

    procedure InsertThenSubscriberRuns()
    begin
        GetU().Insert(true);
    end;

    procedure ValidateWritesThenRun()
    begin
        GetV().Validate(K, 1);
        if Codeunit.Run(Codeunit::"E479T Worker") then;
    end;

    local procedure GetT() R: Record "E479T Row"
    begin
    end;

    local procedure GetU() R: Record "E479U Row"
    begin
    end;

    local procedure GetV() R: Record "E479V Row"
    begin
    end;
}
"#;

/// A call's result's `Insert(true)` whose own `OnInsert` does the checked run
/// is the run's target: BC runs `OnInsert` before the row is written, so
/// nothing is pending there. The same insert before an `OnAfterInsertEvent`
/// subscriber's run has written: pending. A call's result's `Validate`
/// whose `OnValidate` writes another table leaves that write pending at a run
/// after it (its trigger cone counts).
/// Breaks (2026-12-07): the delta's mapping (targets asked with the call
/// site's id) -> `OnInsert` names E479T Row; the forward loops without
/// `before` -> `ValidateWritesThenRun` has no finding. Each fails; restored,
/// it passes. ENG-830 (2026-12-21): `transaction_spans_once::loop_of` without
/// the call-site mapping (`target-not-in-tree`, the span read over each whole
/// body) -> `OnInsert` names E479T Row; restored, it passes.
#[test]
fn a_call_results_operation_is_a_target_and_its_trigger_counts() {
    let t = workspace(TRIGGERS);
    let fs = d50(t.path());
    assert!(
        !fs.iter().any(|(_, c)| c.contains("E479T Row")),
        "the insert whose OnInsert runs the codeunit is not pending there: {fs:?}"
    );
    let c = cause(&fs, "RunsAfterInsert").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(c.contains("E479U Row"), "{c}");
    let c = cause(&fs, "ValidateWritesThenRun").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(c.contains("E479V Log"), "{c}");
    // sol r2: the Modify after the insert, or committed before it, is not
    // pending at the run inside OnInsert.
    assert!(
        !fs.iter().any(|(_, c)| c.contains("E479W Row")),
        "a write after the target or before a Commit is not pending: {fs:?}"
    );
    // sol r2: CopyLinks onto a temporary table's record writes nothing.
    assert!(cause(&fs, "TempTableCopyLinksThenRun").is_none(), "{fs:?}");
    // sol r2: a RecordRef result's AddLink writes Record Link.
    let c = cause(&fs, "RecRefResultAddLinkThenRun").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(c.contains(RECORD_LINK), "{c}");
}

/// sol r3: a table procedure named like a link builtin (`procedure
/// DeleteLinks()`, exactly the platform's types) hides it (alc AL0524; ENG-173):
/// the call runs the procedure only, and deletes no link, on a call's result or
/// a variable. The table's `AddLink`, which it does not declare, still writes.
/// Break (2026-12-07): drop the `platform_may_run` arm in `full.rs` ->
/// `CallResultShadowedThenRun` has a Record Link finding.
#[test]
fn a_table_procedure_that_hides_a_link_builtin_writes_no_link() {
    let t = workspace(
        r#"
table 54860 "E479S Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure DeleteLinks()
    begin
    end;
}
codeunit 54861 "E479S Worker"
{
    trigger OnRun()
    begin
    end;
}
codeunit 54862 "E479S Ops"
{
    procedure CallResultShadowedThenRun()
    begin
        GetS().DeleteLinks();
        if Codeunit.Run(Codeunit::"E479S Worker") then;
    end;

    procedure VariableShadowedThenRun()
    var
        R: Record "E479S Row";
    begin
        R.DeleteLinks();
        if Codeunit.Run(Codeunit::"E479S Worker") then;
    end;

    procedure CallResultAddLinkThenRun()
    begin
        GetS().AddLink('x');
        if Codeunit.Run(Codeunit::"E479S Worker") then;
    end;

    local procedure GetS() R: Record "E479S Row"
    begin
    end;
}
"#,
    );
    let fs = d50(t.path());
    assert!(cause(&fs, "CallResultShadowedThenRun").is_none(), "{fs:?}");
    assert!(cause(&fs, "VariableShadowedThenRun").is_none(), "{fs:?}");
    let c = cause(&fs, "CallResultAddLinkThenRun").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(c.contains(RECORD_LINK), "{c}");
}

/// d61's critical write is a write of the record's own table, the FIRST one
/// after the publisher, and it decides: (sol r2) a link write on the flag's
/// true arm (`if IsHandled then R.AddLink(..) else R.Modify()`) is no critical
/// write, so the bypassed `Modify` is found, as on master; (CDO triage,
/// `CDOReportLayoutManagement`) a "go ahead" flag whose true arm writes
/// (`if Selected then R.Modify() else if Confirm(..) then R.Modify()`) bypasses
/// nothing, so the else arm's `Modify` is no finding.
/// (sol r5) A temporary buffer's `Truncate` on the true arm is no critical write
/// either, so `PostTemp`'s `Modify` is found, as on master.
/// Breaks (2026-12-07): count the link family as critical -> `Post` has no
/// finding; pick the first bypassed write instead of the first write (sol r2's
/// pick) -> `SelectLayout` has one; count `Truncate` as critical -> `PostTemp`
/// has none. Each fails; restored, it passes.
#[test]
fn d61_finds_the_bypassed_write_after_a_true_arm_write() {
    let t = workspace(
        r#"
table 54820 "E479H Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54821 "E479H Events"
{
    [IntegrationEvent(false, false)]
    procedure OnBeforePost(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnSelectLayout(var IsHandled: Boolean)
    begin
    end;
}
codeunit 54822 "E479H Poster"
{
    procedure Post()
    var
        Ev: Codeunit "E479H Events";
        R: Record "E479H Row";
        IsHandled: Boolean;
    begin
        Ev.OnBeforePost(IsHandled);
        if IsHandled then
            R.AddLink('x')
        else
            R.Modify();
    end;

    // sol r5: a temporary buffer's Truncate on the flag's arm is no critical
    // write either (it raises on a temporary record), so the Modify decides.
    procedure PostTemp()
    var
        Ev: Codeunit "E479H Events";
        TempBuffer: Record "E479H Row" temporary;
        Invoice: Record "E479H Row";
        IsHandled: Boolean;
    begin
        Ev.OnBeforePost(IsHandled);
        if IsHandled then
            TempBuffer.Truncate()
        else
            Invoice.Modify();
    end;

    procedure SelectLayout()
    var
        Ev: Codeunit "E479H Events";
        R: Record "E479H Row";
        Selected: Boolean;
    begin
        Ev.OnSelectLayout(Selected);
        if Selected then begin
            R.K := 1;
            R.Modify();
        end else
            if Confirm('Use the default?') then begin
                R.K := 0;
                R.Modify();
            end;
    end;
}
codeunit 54823 "E479H Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E479H Events", 'OnBeforePost', '', false, false)]
    local procedure Handle(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E479H Events", 'OnSelectLayout', '', false, false)]
    local procedure PickLayout(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;
}
"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            t.path().to_str().unwrap(),
            "--detector",
            "d61-ishandled-bypasses-critical-write",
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
    let routines: Vec<&str> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == "d61-ishandled-bypasses-critical-write")
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(routines, ["Post", "PostTemp"], "{v}");
}

/// Every value at key `key` anywhere in `v`.
fn values_at<'a>(v: &'a serde_json::Value, key: &str, out: &mut Vec<&'a serde_json::Value>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, x) in m {
                if k == key {
                    out.push(x);
                }
                values_at(x, key, out);
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| values_at(x, key, out)),
        _ => {}
    }
}

/// sol r2: explain's inherited rules hold before the routine's FIRST write,
/// and an `AddLink` is a write: a check called after it is not inherited (it
/// is when called before it).
/// Break (2026-12-07): `cross_rules::own_writes` with its old write list ->
/// the check after the AddLink is inherited.
#[test]
fn explain_inherits_no_check_called_after_a_link_write() {
    let t = workspace(
        r#"
table 54830 "E479C Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54831 "E479C Ops"
{
    procedure LinkThenCheck()
    var
        R: Record "E479C Row";
    begin
        R.Get(1);
        R.AddLink('x');
        Check(R);
        R.Modify();
    end;

    procedure CheckThenLink()
    var
        R: Record "E479C Row";
    begin
        R.Get(1);
        Check(R);
        R.AddLink('x');
        R.Modify();
    end;

    local procedure Check(var R: Record "E479C Row")
    begin
        if R.K = 0 then
            Error('E479 check');
    end;
}
"#,
    );
    let inherited = |routine: &str| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args([
                "explain",
                t.path().to_str().unwrap(),
                "--routine",
                routine,
                "--format",
                "json",
            ])
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        let mut found = Vec::new();
        values_at(&v, "inherited", &mut found);
        serde_json::Value::Array(found.into_iter().cloned().collect()).to_string()
    };
    assert!(
        inherited("E479C Ops::CheckThenLink").contains("E479 check"),
        "precondition: a check before the first write is inherited"
    );
    let after = inherited("E479C Ops::LinkThenCheck");
    assert!(!after.contains("E479 check"), "{after}");
}

/// sol r2: a field-guarded `RR.Truncate()` writes only a table with the field
/// (G36's guard, `field_guard`, reads the one class table's own-table writes).
/// Break (2026-12-07): `field_guard`'s old write list -> `unknown`.
#[test]
fn a_field_guarded_truncate_writes_only_tables_with_the_field() {
    let t = workspace(
        r#"
table 54840 "E479G Doc"
{
    fields { field(1; K; Integer) { } field(50; Handled; Boolean) { } }
    keys { key(PK; K) { } }
}
table 54841 "E479G Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54842 "E479G Ops"
{
    procedure TruncateGuarded(var RR: RecordRef)
    begin
        if not RR.FieldExist(50) then
            exit;
        RR.Truncate();
    end;
}
"#,
    );
    let answer = |table: &str| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("prove")
            .arg(t.path())
            .args([
                "TruncateGuarded",
                &format!("writes-table:{table}"),
                "--deterministic",
            ])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        v["payload"]["result"]["answer"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(answer("E479G Doc"), "yes");
    assert_eq!(answer("E479G Log"), "no");
}

/// sol r2: `prove … callers-have-pending-writes` names the caller's own
/// `AddLink` as the pending write before the call.
/// Break (2026-12-07): `callers_context`'s old write list -> the evidence
/// names no `AddLink`.
#[test]
fn callers_pending_writes_name_the_link_write() {
    let t = workspace(
        r#"
table 54850 "E479P Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54851 "E479P Ops"
{
    procedure Caller()
    var
        R: Record "E479P Row";
    begin
        R.Get(1);
        R.AddLink('x');
        Target();
    end;

    procedure Target()
    begin
    end;
}
"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(t.path())
        .args([
            "E479P Ops::Target",
            "callers-have-pending-writes",
            "--deterministic",
        ])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    assert_eq!(v["payload"]["result"]["answer"], "yes", "{v}");
    assert!(v.to_string().contains("AddLink on"), "{v}");
}

/// d1 (a database operation in a loop) rates an `AddLink` in a loop as a write:
/// `high`, as every write (Fable r1 F4: it read its own write list).
/// Break (2026-12-07): see the CHANGELOG's ENG-479 entry.
#[test]
fn d1_rates_a_link_write_in_a_loop_as_a_write() {
    let t = workspace(SOURCE);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            t.path().to_str().unwrap(),
            "--detector",
            "d1-db-op-in-loop",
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
    let link: Vec<String> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| {
            f["primaryLocation"]["routineName"] == "AddLinkInLoop"
                && f["rootCause"].as_str().unwrap_or("").contains("AddLink")
        })
        .map(|f| f["severity"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(link, ["medium"], "{v}");
}

/// `digest` lists the link write as an insert into Record Link, and
/// `Truncate` as a delete of the record's own table.
/// Break (2026-12-07): drop the five from `op_classification::classify_op`
/// -> see the CHANGELOG's ENG-479 entry.
#[test]
fn digest_lists_the_link_write_and_the_truncate() {
    let t = workspace(SOURCE);
    let effects = |routine: &str| -> Vec<(String, String)> {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args([
                "digest",
                t.path().to_str().unwrap(),
                "--routine",
                routine,
                "--deterministic",
                "--format",
                "json",
                "--schema",
                "2",
            ])
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        v["payload"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|e| e["effects"].as_array().cloned().unwrap_or_default())
            .map(|f| {
                (
                    f["type"].as_str().unwrap_or("").to_string(),
                    f["detail"]["resourceId"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    };
    let add = effects("AddLinkThenRun");
    assert!(
        add.iter()
            .any(|(ty, id)| ty == "DB_INSERT" && id.ends_with("/table/2000000068")),
        "{add:?}"
    );
    let truncate = effects("TruncateThenRun");
    assert!(
        truncate
            .iter()
            .any(|(ty, id)| ty == "DB_DELETE" && id.ends_with("/table/54790")),
        "{truncate:?}"
    );
}
