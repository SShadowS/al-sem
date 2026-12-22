//! G33: a routine that takes a record as a `Variant`, reads its table with
//! `RecRef.GetTable(Variant)` and branches on `case RecRef.Number of
//! Database::"T": …` runs a branch only for the table its caller passes, so
//! `prove` follows the table per call path (`literal_reach`'s table frame).
//! Base Application's `ApprovalsMgmt.PreventDeletingRecordWithOpenApprovalEntry`
//! has this shape: called from a Requisition Line's `OnDelete` with its own
//! `Rec`, its `Gen. Journal Batch` branch (into the workflow engine) cannot run,
//! and on Continia DO every chain from `Sales-Calc. Discount` to a `Cust. Ledger
//! Entry` write went through it.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50390 "TG Line"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    trigger OnDelete()
    var
        Approvals: Codeunit "TG Approvals";
    begin
        Approvals.Prevent(Rec);
    end;
}
table 50391 "TG Batch"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50392 "TG Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
codeunit 50393 "TG Approvals"
{
    procedure Prevent(Variant: Variant)
    var
        RecRef: RecordRef;
    begin
        RecRef.GetTable(Variant);
        case RecRef.Number of
            Database::"TG Batch":
                WriteLog();
            else
                OnElseCase(RecRef, Variant);
        end;
    end;

    procedure PreventInLoop(Variant: Variant)
    var
        RecRef: RecordRef;
        i: Integer;
    begin
        RecRef.GetTable(Variant);
        for i := 1 to 2 do
            case RecRef.Number of
                Database::"TG Batch":
                    WriteLog();
                else
                    OnElseCase(RecRef, Variant);
            end;
    end;

    [IntegrationEvent(false, false)]
    local procedure OnElseCase(var RecRef: RecordRef; Variant: Variant)
    begin
    end;

    local procedure WriteLog()
    var
        Log: Record "TG Log";
    begin
        Log.Code := 'X';
        Log.Insert();
    end;
}
codeunit 50394 "TG Callers"
{
    procedure DeleteLine()
    var
        Line: Record "TG Line";
    begin
        Line.Get('A');
        Line.Delete(true);
    end;

    procedure PreventBatch()
    var
        Batch: Record "TG Batch";
        Approvals: Codeunit "TG Approvals";
    begin
        Approvals.Prevent(Batch);
    end;

    procedure PreventLineInLoop()
    var
        Line: Record "TG Line";
        Approvals: Codeunit "TG Approvals";
    begin
        Approvals.PreventInLoop(Line);
    end;
}
"#;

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

#[test]
fn a_branch_on_the_passed_records_table_runs_only_for_that_table() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"39393939-0000-4000-8000-000000000039","name":"TG","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let prove = |name: &str| -> serde_json::Value {
        let id = inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string();
        alsem(
            t.path(),
            &["prove", "ws", &id, "writes-table:TG Log", "--deterministic"],
        )["payload"]["result"]
            .clone()
    };
    // Precondition: the batch branch writes the log.
    let batch = prove("PreventBatch");
    assert_eq!(batch["answer"], "yes", "precondition: {batch}");

    // The line passes itself: the batch branch cannot run. The `else` branch
    // passes RecRef on (an event may rebind it), but only after the branch
    // is chosen.
    let line = prove("DeleteLine");
    assert_eq!(line["answer"], "no", "{line}");

    // In a loop, the event may rebind RecRef before the case runs again.
    let looped = prove("PreventLineInLoop");
    assert_eq!(looped["answer"], "yes", "{looped}");
}

/// The same inside a dependency, seen from the workspace: rule B groups the
/// dependency's writes at the boundary call, so a group resource is dropped
/// when every operation that writes it cannot run (`dead_group_resources`).
#[test]
fn a_dead_branch_inside_a_dependency_drops_its_group_resource() {
    let lib = |passed: &str| {
        format!(
            r#"codeunit 10 "Dep Lib"
{{
    procedure Outer()
    var
        Cust: Record Customer;
        Other: Record "Dep Batch";
    begin
        Prevent({passed});
    end;

    procedure Prevent(Variant: Variant)
    var
        RecRef: RecordRef;
    begin
        RecRef.GetTable(Variant);
        case RecRef.Number of
            Database::"Dep Batch":
                WriteCust();
        end;
    end;

    local procedure WriteCust()
    var
        Cust: Record Customer;
    begin
        Cust.Insert();
    end;

    [IntegrationEvent(false, false)]
    procedure OnDepEvent()
    begin
    end;
}}

table 12 "Dep Batch"
{{
    fields {{ field(1; Code; Code[20]) {{ }} }}
}}
"#
        )
    };
    let prove = |passed: &str| -> serde_json::Value {
        let t = tempfile::tempdir().unwrap();
        crate::dep_dispatch_fixture::write_own_lib(t.path(), "", &lib(passed));
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("prove")
            .arg(t.path())
            .args(["CallChain", "writes-table:Customer", "--deterministic"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))["payload"]
            ["result"]
            .clone()
    };
    // Precondition: passing a Dep Batch record writes Customer, as a group.
    let live = prove("Other");
    assert_eq!(live["answer"], "yes", "precondition: {live}");
    assert!(
        live["evidence"][0]["detail"]["boundary"].is_string(),
        "precondition: a boundary group: {live}"
    );
    // Passing a Customer: the branch cannot run.
    let dead = prove("Cust");
    assert_eq!(dead["answer"], "no", "{dead}");
}

/// MCP output wave 2, W2-0c (design §3.1, raw versus refined): a group
/// whose refined membership drops a resource describes the refined list it
/// prints. The dependency's `Outer` inserts a `Dep Batch` (live) and, only
/// for a `Dep Batch` argument, a `Customer`; passed a Customer, the group
/// lists one resource, so `detail.resourceCount` is 1, `detail.resources`
/// names only `Dep Batch`, and `detail.resourcesOriginalCount` keeps the raw
/// 2. Break: leaving `resourceCount` at the raw count.
#[test]
fn a_refined_group_counts_the_list_it_prints() {
    let lib = r#"codeunit 10 "Dep Lib"
{
    procedure Outer()
    var
        Cust: Record Customer;
        Other: Record "Dep Batch";
    begin
        Other.Insert();
        Prevent(Cust);
    end;

    procedure Prevent(Variant: Variant)
    var
        RecRef: RecordRef;
    begin
        RecRef.GetTable(Variant);
        case RecRef.Number of
            Database::"Dep Batch":
                WriteCust();
        end;
    end;

    local procedure WriteCust()
    var
        Cust: Record Customer;
    begin
        Cust.Insert();
    end;

    [IntegrationEvent(false, false)]
    procedure OnDepEvent()
    begin
    end;
}

table 12 "Dep Batch"
{
    fields { field(1; Code; Code[20]) { } }
}
"#;
    let t = tempfile::tempdir().unwrap();
    crate::dep_dispatch_fixture::write_own_lib(t.path(), "", lib);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(t.path())
        .args(["CallChain", "writes-table:Dep Batch", "--deterministic"])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let r: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let r = &r["payload"]["result"];
    assert_eq!(r["answer"], "yes", "{r}");
    let ev = &r["evidence"][0];
    assert!(
        ev["detail"]["boundary"].is_string(),
        "precondition: a group: {r}"
    );
    let listed = ev["resources"].as_array().expect("the refined list").len();
    assert_eq!(listed, 1, "Customer is not reached: {ev}");
    assert_eq!(ev["detail"]["resourceCount"], listed.to_string(), "{ev}");
    assert_eq!(ev["detail"]["resources"], "Dep Batch", "{ev}");
    assert_eq!(ev["detail"]["resourcesOriginalCount"], "2", "{ev}");
}

/// G48/G46/G44: a boundary group whose crossing into the dependency cannot
/// run is dropped whole, its event and COMMIT facts included, not only its
/// table resources. The workspace calls `Dep Lib.Outer()` (which raises
/// `OnDepEvent` and commits) only past `if RecRef.Number <> Database::Customer
/// then exit;` (Continia DO: `CDO File.CalcSalesDisc`'s `Sales-Calc. Discount`
/// run, reached with a posted service document, PRNT-QUEU-006.c8).
#[test]
fn a_boundary_group_behind_a_dead_crossing_is_dropped_whole() {
    const LIB: &str = r#"codeunit 10 "Dep Lib"
{
    procedure Outer()
    begin
        OnDepEvent();
        Commit();
    end;

    [IntegrationEvent(false, false)]
    procedure OnDepEvent()
    begin
    end;
}
"#;
    const GUARDED: &str = r#"codeunit 50180 "Ws Guarded"
{
    procedure FromCust(var Cust: Record Customer)
    var
        RecRef: RecordRef;
    begin
        RecRef.GetTable(Cust);
        Guarded(RecRef);
    end;

    procedure FromFlag(var Flag: Record "Ws Flag")
    var
        RecRef: RecordRef;
    begin
        RecRef.GetTable(Flag);
        Guarded(RecRef);
    end;

    local procedure Guarded(var RecRef: RecordRef)
    var
        Lib: Codeunit "Dep Lib";
    begin
        if RecRef.Number <> Database::Customer then
            exit;
        Lib.Outer();
    end;
}
"#;
    let t = tempfile::tempdir().unwrap();
    crate::dep_dispatch_fixture::write_own_lib(t.path(), GUARDED, LIB);
    let prove = |routine: &str, question: &str| -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("prove")
            .arg(t.path())
            .args([routine, question, "--deterministic"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))["payload"]
            ["result"]
            .clone()
    };
    for question in ["publishes-event:OnDepEvent", "may-commit"] {
        // Precondition: through a Customer the group runs.
        let live = prove("FromCust", question);
        assert_eq!(live["answer"], "yes", "precondition: {question}: {live}");
        assert!(
            live["evidence"][0]["detail"]["boundary"].is_string(),
            "precondition: {question}: a boundary group: {live}"
        );
        // Through a Ws Flag the crossing cannot run.
        let dead = prove("FromFlag", question);
        assert_ne!(dead["answer"], "yes", "{question}: {dead}");
    }
}

/// ENG-470 (for ENG-464): dependency code passes its RecordRef to a platform function
/// (`GetUrl`) before it hands it to a guarded procedure. The platform function cannot rebind it,
/// so the write behind the guard for a `Dep Batch` still cannot run for a `Customer`. The call
/// has no target and `keeps_unresolved` does not name it (as it does `StrSubstNo`), so only the
/// snapshot's builtin sites say that it is the platform's. Break: `RecRefFlow::new` gets no
/// builtin site -> `Cust` is no longer `no`.
#[test]
fn a_platform_call_in_a_dependency_keeps_the_table_of_its_argument() {
    let answer = |passed: &str| -> serde_json::Value {
        let lib = format!(
            r#"codeunit 10 "Dep Lib"
{{
    procedure Outer()
    var
        Cust: Record Customer;
        Other: Record "Dep Batch";
        RecRef: RecordRef;
        Note: Text;
    begin
        RecRef.GetTable({passed});
        Note := GetUrl(ClientType::Web, CompanyName(), ObjectType::Page, 22, RecRef);
        Guarded(RecRef);
    end;

    local procedure Guarded(var RecRef: RecordRef)
    var
        Cust: Record Customer;
    begin
        if RecRef.Number <> Database::"Dep Batch" then
            exit;
        Cust.Insert();
    end;
}}

table 12 "Dep Batch"
{{
    fields {{ field(1; Code; Code[20]) {{ }} }}
}}
"#
        );
        let t = tempfile::tempdir().unwrap();
        crate::dep_dispatch_fixture::write_own_lib(t.path(), "", &lib);
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("prove")
            .arg(t.path())
            .args(["CallChain", "writes-table:Customer", "--deterministic"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))["payload"]
            ["result"]["answer"]
            .clone()
    };
    assert_eq!(
        [answer("Other"), answer("Cust")],
        ["yes", "no"],
        "(a Dep Batch passes the guard, a Customer does not)"
    );
}

/// The cone keeps ONE fact per kind per root (the nearest), so an effect's
/// merged origins are that representative's. Here the nearer write (in a
/// recursive routine, guarded by a literal `false`) cannot run, and the
/// farther one can: the guarded search must not drop the effect for its dead
/// representative (it answered a false `no`).
#[test]
fn a_dead_representative_does_not_hide_a_live_write_of_the_same_kind() {
    const SOURCE: &str = r#"table 50800 "RP T"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
codeunit 50801 "RP"
{
    procedure Root()
    begin
        Near(false, 3);
        Far1();
    end;

    procedure NearOnly()
    begin
        Near(false, 3);
    end;

    local procedure Near(Write: Boolean; N: Integer)
    var
        T: Record "RP T";
    begin
        if Write then
            T.Insert();
        if N > 0 then
            Near(Write, N - 1);
    end;

    local procedure Far1()
    begin
        Far2();
    end;

    local procedure Far2()
    var
        T: Record "RP T";
    begin
        T.Insert();
    end;
}
"#;
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"52525252-0000-4000-8000-000000000052","name":"RP","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let prove = |routine: &str| -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("prove")
            .arg(&ws)
            .args([routine, "writes-table:RP T", "--deterministic"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))["payload"]
            ["result"]
            .clone()
    };
    // Precondition: the literal `false` alone does cut the guarded write.
    let near = prove("NearOnly");
    assert_eq!(near["answer"], "no", "precondition: {near}");
    // Far2's write runs.
    let root = prove("Root");
    assert_eq!(root["answer"], "yes", "{root}");
}
