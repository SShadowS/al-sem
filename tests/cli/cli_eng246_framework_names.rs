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

    // Reported (d37; Fable r1 F1): a bare FindFirst on the table's own record after a bare Validate discards the
    // validated value, even with a local named Rec declared.
    procedure F1bValidateThenOwnFind()
    var
        Rec: Record "S Other";
    begin
        Validate(V, 1);
        if FindFirst() then;
    end;

    // Silent (d37; F1): the local's Get resets nothing of the table's own record, which its caller persists.
    procedure F1aValidateThenLocalGet()
    var
        Rec: Record "S Other";
    begin
        Validate(V, 1);
        Rec.Get(1);
    end;

    // Silent (d37; Fable r1 F8): assigning the local named Rec puts nothing of the table's own record in a new
    // state, so the caller still persists the validated value.
    procedure F1cValidateThenLocalAssign()
    var
        Rec: Record "S Main";
        Other: Record "S Main";
    begin
        Validate(V, 1);
        Rec := Other;
    end;

    procedure FilterLocalRec()
    var
        Rec: Record "S Main";
    begin
        Rec.SetRange(V, 1);
    end;

    procedure FilterOwn()
    begin
        SetRange(V, 1);
    end;

    // Fable r2 N4 (the load half of F3): LoadShadow's bare Get loads the table's own record, the caller's, beside a
    // local named Rec; LoadLocal loads only its local.
    procedure LoadShadow()
    var
        Rec: Record "S Other";
    begin
        Get(1);
    end;

    procedure LoadLocal()
    var
        Rec: Record "S Main";
    begin
        Rec.Get(1);
    end;

    // Silent (d33; Fable r1 F7): a local named Rec, or xRec, whose table does not resolve is not this table's own
    // record, so no "S Main" bulk delete is claimed (the honest answer is "table not resolved", as for any local).
    procedure WipeUnresolvedLocalRec()
    var
        Rec: Record "Dep Table Not Loaded";
    begin
        Rec.DeleteAll();
    end;

    procedure WipeUnresolvedLocalXRec()
    var
        xRec: Record "Dep Table Not Loaded";
    begin
        xRec.DeleteAll();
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

// Fable r1 F5: the IsTemporary guard is on a local named Rec, not on the table's own record: "S Guarded" has no
// temporary contract.
table 50608 "S Guarded"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    var
        Rec: Record "S Other" temporary;
    begin
        if not Rec.IsTemporary() then
            Error('x');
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

    procedure SetMain(var M: Record "S Main")
    begin
        M.Validate(V, 9);
    end;

    // Reported (d33; F5): an unfiltered DeleteAll on a physical table.
    procedure WipeGuarded()
    var
        G: Record "S Guarded";
    begin
        G.DeleteAll();
    end;

    // Reported (d33; Fable r1 F8): FilterLocalRec filters its local named Rec, not its own record, so M stays
    // unfiltered for the DeleteAll.
    procedure WipeAfterLocalFilter()
    var
        M: Record "S Main";
    begin
        M.FilterLocalRec();
        M.DeleteAll();
    end;

    // Silent (d21; N4): LoadShadow loaded M.
    procedure ReadAfterShadowLoad()
    var
        M: Record "S Main";
    begin
        M.LoadShadow();
        M.TestField(V);
    end;

    // Reported (d21), the control: LoadLocal loads its own local, not M.
    procedure ReadAfterLocalLoad()
    var
        M: Record "S Main";
    begin
        M.LoadLocal();
        M.TestField(V);
    end;

    // Silent (d33), the control: FilterOwn filters its own record, the caller's M.
    procedure WipeAfterOwnFilter()
    var
        M: Record "S Main";
    begin
        M.FilterOwn();
        M.DeleteAll();
    end;
}

tableextension 50607 "S Main Ext" extends "S Main"
{
    // Silent (d39), the control: SaveOwnExt's bare Modify persists the record SetMain left dirty.
    trigger OnAfterInsert()
    var
        Cu: Codeunit "S Cu";
    begin
        Cu.SetMain(Rec);
        SaveOwnExt();
    end;

    // Silent (d39; Fable r1 F3): the same with a local named Rec in the callee; its bare Modify is still the
    // table's own record.
    trigger OnAfterModify()
    var
        Cu: Codeunit "S Cu";
    begin
        Cu.SetMain(Rec);
        SaveShadowExt();
    end;

    procedure SaveOwnExt()
    begin
        Modify();
    end;

    procedure SaveShadowExt()
    var
        Rec: Record "S Other";
    begin
        Modify();
    end;
}

page 50602 "S Page"
{
    SourceTable = "S Main";

    // Reported (d21 TestField; d37 Validate, never persisted; d11 judges no Validate since ENG-185): a local
    // named Rec of another table is not the row the platform loaded.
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

    // Reported (d21; Fable r1 F4): a named return value Rec is the name's referent (alc: `Rec.X` binds to it), and
    // it is never loaded.
    procedure PageRetRead() Rec: Record "S Other"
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

    // Silent: a bare DeleteAll works on the page's own, temporary record, even with a local named Rec declared.
    procedure TempBareWithLocalRec()
    var
        Rec: Record "S Other";
    begin
        DeleteAll();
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
        .args(["--detector", detector])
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
                set(&["CuLocalRecRecord", "TblLocalRecModify"])
            ),
            ("d20-unreachable-after-exit", set(&["OnPostReport"])),
            (
                "d21-read-without-load",
                set(&[
                    "OnAfterGetRecord",
                    "OnInsertRecord",
                    "PageLocalRec",
                    "PageRetRead",
                    "ReadAfterLocalLoad",
                    "TblLocalRecRead"
                ])
            ),
            (
                "d33-unfiltered-bulk-write",
                set(&["OnOpenPage", "WipeAfterLocalFilter", "WipeGuarded"])
            ),
            (
                "d37-validate-without-persist",
                set(&["F1bValidateThenOwnFind", "OnAfterGetRecord"])
            ),
            (
                "d39-record-left-dirty-across-chain",
                set(&["DirtyLocalRec", "DirtyLocalRecNoSave", "OnNewRecord"])
            ),
        ]
    );
}

const RECEIVER_SOURCE: &str = r#"table 50610 "Q Other"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

table 50611 "Q Row"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Name; Text[30]) { }
    }
    keys { key(PK; K) { } }

    procedure Touch()
    begin
        Name := 'x';
        Modify();
    end;

    // The bare Touch() runs on this table's own record (the caller's), never on the temporary local named Rec.
    procedure CallerTempLocalRec()
    var
        Rec: Record "Q Other" temporary;
    begin
        Touch();
    end;
}
"#;

/// ENG-246 (the id-shape audit's ir_walk finding): a bare call's receiver temp state is the implicit record's, so
/// the write Touch makes reaches CallerTempLocalRec as the caller's receiver (`parameter-dependent(rec)`), not as
/// the temporary local's (which would hide it as a temporary write).
#[test]
fn a_bare_call_runs_on_the_implicit_record_not_a_declared_rec() {
    use al_sem::engine::l4::effect_query_cli::run_query_effects_pipeline;
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e2460000-0000-4000-8000-000000000247","name":"E246R","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/q.al"), RECEIVER_SOURCE).unwrap();
    let inputs = al_sem::program::inputs::WorkspaceInputs::read(&ws, &crate::fingerprint_needs());
    let r = run_query_effects_pipeline(&inputs, "Q Row.CallerTempLocalRec", "t", true, true)
        .expect("query effects runs");
    assert_eq!(r.exit_code, 0, "{}", r.json_text);
    assert!(
        r.json_text.contains("parameter-dependent(rec)"),
        "the write is the caller's receiver's:\n{}",
        r.json_text
    );
}

const TABLENO_SOURCE: &str = r#"table 50630 "R Main"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

table 50631 "R Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

table 50632 "R Other"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    var
        L: Record "R Log";
    begin
        L.Insert();
    end;
}

// In OnRun, Rec (and a bare Insert) is the record handed to Codeunit.Run, "R Main", not the global named Rec
// (alc 18.0.41; the global is Rec only in the codeunit's other routines).
codeunit 50633 "R Run Bare"
{
    TableNo = "R Main";

    var
        Rec: Record "R Other";

    trigger OnRun()
    begin
        Insert(true);
    end;
}

// The same with `Rec.Insert(true)`.
codeunit 50634 "R Run Member"
{
    TableNo = "R Main";

    var
        Rec: Record "R Other";

    trigger OnRun()
    begin
        Rec.Insert(true);
    end;
}

table 50635 "R Arg Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

// Fable r2 N1: `Take(Rec)` passes the run record (alc 18.0.41: AL0133 against the "R Other" overload alone), so the
// "R Main" overload runs: an insert into "R Arg Log", never the "R Other" overload's DeleteAll.
codeunit 50636 "R Run Arg"
{
    TableNo = "R Main";

    var
        Rec: Record "R Other" temporary;

    trigger OnRun()
    begin
        Take(Rec);
    end;

    procedure Take(var A: Record "R Main")
    var
        L: Record "R Arg Log";
    begin
        L.Insert();
    end;

    procedure Take(var O: Record "R Other")
    begin
        O.DeleteAll();
    end;
}

// Fable r3 R1: `this.Rec` is the global (alc 18.0.41 compiles `this.Rec` against "R Other"), so the "R Other"
// overload runs: a DeleteAll on "R Other", never the run record's overload and its insert into "R Arg Log".
codeunit 50637 "R This Arg"
{
    TableNo = "R Main";

    var
        Rec: Record "R Other";

    trigger OnRun()
    begin
        Take(this.Rec);
    end;

    procedure Take(var A: Record "R Main")
    var
        L: Record "R Arg Log";
    begin
        L.Insert();
    end;

    procedure Take(var O: Record "R Other")
    begin
        O.DeleteAll();
    end;
}

table 50638 "R Work Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 50639 "R Helper"
{
    procedure Work()
    var
        L: Record "R Work Log";
    begin
        L.Insert();
    end;
}

// Fable r3 R1: `this.Rec.Work()` calls the global codeunit's procedure.
codeunit 50640 "R This Cu"
{
    TableNo = "R Main";

    var
        Rec: Codeunit "R Helper";

    trigger OnRun()
    begin
        this.Rec.Work();
    end;
}

table 50641 "R Sub Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

// Fable r3 R3: a temporary global `Rec` does not make the run record's Insert temporary, so a subscriber that exits
// on a temporary record still runs: its insert into "R Sub Log" is an effect.
codeunit 50642 "R Temp Member"
{
    TableNo = "R Main";

    var
        Rec: Record "R Other" temporary;

    trigger OnRun()
    begin
        Rec.Insert(true);
    end;
}

// Fable r4 S1: a record operation on `this.Rec` is the global's: "R Other"'s OnInsert (its write into "R Log"),
// never the run record's subscriber (its write into "R Sub Log"); with a temporary global too.
codeunit 50644 "R This Op"
{
    TableNo = "R Main";

    var
        Rec: Record "R Other";

    trigger OnRun()
    begin
        this.Rec.Insert(true);
    end;
}

codeunit 50645 "R This Temp Op"
{
    TableNo = "R Main";

    var
        Rec: Record "R Other" temporary;

    trigger OnRun()
    begin
        this.Rec.Insert(true);
    end;
}

// Fable r5 T1: the same with the receiver in parentheses (alc 18.0.41 binds `(this.Rec)` to the global too).
codeunit 50646 "R This Paren Op"
{
    TableNo = "R Main";

    var
        Rec: Record "R Other";

    trigger OnRun()
    begin
        (this.Rec).Insert(true);
    end;
}

table 50647 "R Other Sub Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

// Fable r5 T3: "R Other"'s subscriber, which exits on a temporary record: it runs for the plain global's insert and
// not for the temporary global's (the temp guard reads the global).
codeunit 50648 "R Other Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"R Other", 'OnAfterInsertEvent', '', false, false)]
    local procedure S(var Rec: Record "R Other"; RunTrigger: Boolean)
    var
        L: Record "R Other Sub Log";
    begin
        if Rec.IsTemporary() then
            exit;
        L.Insert();
    end;
}

codeunit 50643 "R Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"R Main", 'OnAfterInsertEvent', '', false, false)]
    local procedure S(var Rec: Record "R Main"; RunTrigger: Boolean)
    var
        L: Record "R Sub Log";
    begin
        if Rec.IsTemporary() then
            exit;
        L.Insert();
    end;
}
"#;

/// ENG-246 (Fable r1 F6): the resolver binds a `TableNo` codeunit's `OnRun` `Rec`, and its bare record operations,
/// to the `TableNo` record even beside a global named `Rec`: the effects are an insert into "R Main", never "R Other"'s
/// trigger or its write into "R Log".
#[test]
fn a_tableno_on_run_rec_is_the_run_record_beside_a_global_rec() {
    use al_sem::engine::l4::effect_query_cli::run_query_effects_pipeline;
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e2460000-0000-4000-8000-000000000251","name":"E246T","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/r.al"), TABLENO_SOURCE).unwrap();
    let inputs = al_sem::program::inputs::WorkspaceInputs::read(&ws, &crate::fingerprint_needs());
    let effects = |routine: &str| {
        let r = run_query_effects_pipeline(&inputs, routine, "t", true, true)
            .expect("query effects runs");
        assert_eq!(r.exit_code, 0, "{routine}: {}", r.json_text);
        r.json_text
    };
    for routine in ["R Run Bare.OnRun", "R Run Member.OnRun"] {
        let j = effects(routine);
        assert!(
            j.contains("R Main"),
            "{routine}: the insert is R Main's:\n{j}"
        );
        assert!(
            !j.contains("R Other") && !j.contains("R Log"),
            "{routine}: no trigger or write of the global's table:\n{j}"
        );
    }
    // Fable r2 N1: the argument is typed as the run record too.
    let j = effects("R Run Arg.OnRun");
    assert!(j.contains("R Arg Log"), "the R Main overload runs:\n{j}");
    assert!(!j.contains("R Other"), "not the global's overload:\n{j}");
    // Fable r3 R1: `this.Rec` is the global, as an argument and as a receiver.
    let j = effects("R This Arg.OnRun");
    assert!(j.contains("R Other"), "the global's overload runs:\n{j}");
    assert!(
        !j.contains("R Arg Log"),
        "not the run record's overload:\n{j}"
    );
    let j = effects("R This Cu.OnRun");
    assert!(
        j.contains("R Work Log"),
        "the global codeunit's Work runs:\n{j}"
    );
    // Fable r3 R3: the temp guard reads the run record, not the temporary global.
    let j = effects("R Temp Member.OnRun");
    assert!(
        j.contains("R Sub Log"),
        "the subscriber's insert stays:\n{j}"
    );
    // Fable r4 S1: a record operation on `this.Rec` is the global's.
    for routine in [
        "R This Op.OnRun",
        "R This Paren Op.OnRun",
        "R This Temp Op.OnRun",
    ] {
        let j = effects(routine);
        assert!(
            j.contains("R Log"),
            "{routine}: R Other's OnInsert runs:\n{j}"
        );
        assert!(
            !j.contains("\"R Sub Log"),
            "{routine}: not the run record's subscriber:\n{j}"
        );
        // Fable r5 T3: the temp guard reads the global: its subscriber runs only for a physical global.
        let physical = routine != "R This Temp Op.OnRun";
        assert_eq!(
            j.contains("R Other Sub Log"),
            physical,
            "{routine}: R Other's subscriber runs only for a physical record:\n{j}"
        );
    }
}

const RULES_SOURCE: &str = r#"table 50620 "H Other"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    keys { key(PK; K) { } }
}

table 50621 "H Main"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    keys { key(PK; K) { } }

    // The bare TestField and the bare V are this table's own record (BC 28.4, tests/bc-probes/eng246-bare-rec), not
    // the local named Rec of "H Other".
    trigger OnInsert()
    var
        Rec: Record "H Other";
    begin
        TestField(V);
        if V = 0 then
            Error('V must be set');
    end;
}
"#;

/// ENG-246 (Fable r1 F2): `explain`'s intent rules give a bare `TestField(F)` and a bare field the object's own
/// record's table, never a declared `Rec`'s.
#[test]
fn explain_rules_bind_a_bare_check_to_the_implicit_record() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e2460000-0000-4000-8000-000000000250","name":"E246H","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/h.al"), RULES_SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "explain",
            "ws",
            "--routine",
            "\"H Main\".OnInsert",
            "--format",
            "json",
        ])
        .current_dir(t.path())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}; stderr: {}", String::from_utf8_lossy(&out.stderr)));
    // Every "table" a rule names.
    fn tables(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(o) => {
                if o.contains_key("recordVar")
                    && let Some(t) = o.get("table").and_then(|t| t.as_str())
                {
                    out.push(t.to_string());
                }
                o.values().for_each(|x| tables(x, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| tables(x, out)),
            _ => {}
        }
    }
    let mut got = Vec::new();
    tables(&v, &mut got);
    assert!(
        !got.is_empty(),
        "precondition: the rules name a table:\n{v}"
    );
    assert!(got.iter().all(|t| t == "H Main"), "{got:?}\n{v}");
}

const FIELDERROR_SOURCE: &str = r#"table 50650 "E T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 50651 "E Fake"
{
    procedure FieldError()
    begin
    end;
}

codeunit 50652 "E Caller"
{
    // A local named Rec of a codeunit type: its FieldError is that codeunit's procedure, which raises nothing.
    procedure ShadowFieldError()
    var
        Rec: Codeunit "E Fake";
    begin
        Rec.FieldError();
    end;

    // The control: FieldError on a record raises an error.
    procedure RealFieldError()
    var
        Rec: Record "E T";
    begin
        Rec.FieldError(K);
    end;
}

// Fable r2 N1: in a TableNo codeunit's OnRun, Rec is the run record even beside a global Rec of a codeunit type.
codeunit 50653 "E Run"
{
    TableNo = "E T";

    var
        Rec: Codeunit "E Fake";

    trigger OnRun()
    begin
        Rec.FieldError(K);
    end;
}
"#;

fn alsem_json(cwd: &Path, args: &[&str]) -> serde_json::Value {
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

/// ENG-246 (Fable r1 F11): `Rec.FieldError` is a raising record method only when `Rec` is a record; a declared `Rec`
/// of a codeunit type with its own `FieldError` procedure is an ordinary call (`prove … throws-error`).
#[test]
fn field_error_raises_only_on_a_record_named_rec() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e2460000-0000-4000-8000-000000000253","name":"E246E","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/e.al"), FIELDERROR_SOURCE).unwrap();
    let inv = alsem_json(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id_of = |name: &str| -> String {
        inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: routine {name} is in the inventory"))["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let answer = |name: &str| -> serde_json::Value {
        alsem_json(
            t.path(),
            &[
                "prove",
                "ws",
                &id_of(name),
                "throws-error",
                "--deterministic",
            ],
        )["payload"]["result"]["answer"]
            .clone()
    };
    assert_eq!(answer("RealFieldError"), "yes", "the control");
    assert_eq!(answer("ShadowFieldError"), "no");
    assert_eq!(
        answer("OnRun"),
        "yes",
        "a TableNo OnRun's Rec is the run record"
    );
}

/// The receiver-form matrix (orchestrator, after Fable r4 and r5 each found one more spelling of `this.Rec`): in a
/// `TableNo = "M Main"` codeunit's `OnRun` beside a global `Rec: Record "M Other"`, each receiver form is one routine,
/// and each arm that reads a receiver is observed: record-operation edges and the temp guard (query effects: whose
/// `OnInsert` and whose temporary-exiting subscriber run), argument typing (`Take` overloads), the semantic d-rules
/// (`analyze` d33 on `DeleteAll`). The table of forms and arms, with the cells no fixture can reach, is in the task
/// notes (`red-proofs-r3r4.md`).
const MATRIX_SOURCE: &str = r#"table 50660 "M Main"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    trigger OnInsert()
    var
        L: Record "M Main Log";
    begin
        L.Insert();
    end;
}

table 50661 "M Other"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    trigger OnInsert()
    var
        L: Record "M Other Log";
    begin
        L.Insert();
    end;
}

table 50662 "M Main Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50663 "M Other Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50664 "M Main Sub Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50665 "M Other Sub Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50666 "M Arg Main" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50667 "M Arg Other" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

codeunit 50668 "M Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"M Main", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnMain(var Rec: Record "M Main"; RunTrigger: Boolean)
    var
        L: Record "M Main Sub Log";
    begin
        if Rec.IsTemporary() then
            exit;
        L.Insert();
    end;

    [EventSubscriber(ObjectType::Table, Database::"M Other", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnOther(var Rec: Record "M Other"; RunTrigger: Boolean)
    var
        L: Record "M Other Sub Log";
    begin
        if Rec.IsTemporary() then
            exit;
        L.Insert();
    end;
}

codeunit 50669 "M Take"
{
    procedure Take(var A: Record "M Main")
    var
        L: Record "M Arg Main";
    begin
        L.Insert();
    end;

    procedure Take(var O: Record "M Other")
    var
        L: Record "M Arg Other";
    begin
        L.Insert();
    end;
}

// One codeunit per form; `MT` codeunits declare the global temporary.
codeunit 50670 "MP Rec" { TableNo = "M Main"; var Rec: Record "M Other"; trigger OnRun() begin Rec.Insert(true); end; }
codeunit 50671 "MP Bare" { TableNo = "M Main"; var Rec: Record "M Other"; trigger OnRun() begin Insert(true); end; }
codeunit 50672 "MP This" { TableNo = "M Main"; var Rec: Record "M Other"; trigger OnRun() begin this.Rec.Insert(true); end; }
codeunit 50673 "MP Paren" { TableNo = "M Main"; var Rec: Record "M Other"; trigger OnRun() begin (this.Rec).Insert(true); end; }
codeunit 50674 "MP Paren2" { TableNo = "M Main"; var Rec: Record "M Other"; trigger OnRun() begin ((this.Rec)).Insert(true); end; }
codeunit 50675 "MT Rec" { TableNo = "M Main"; var Rec: Record "M Other" temporary; trigger OnRun() begin Rec.Insert(true); end; }
codeunit 50676 "MT This" { TableNo = "M Main"; var Rec: Record "M Other" temporary; trigger OnRun() begin this.Rec.Insert(true); end; }
codeunit 50677 "MT Paren" { TableNo = "M Main"; var Rec: Record "M Other" temporary; trigger OnRun() begin (this.Rec).Insert(true); end; }
codeunit 50678 "MT Paren2" { TableNo = "M Main"; var Rec: Record "M Other" temporary; trigger OnRun() begin ((this.Rec)).Insert(true); end; }
codeunit 50679 "MA Rec" { TableNo = "M Main"; var Rec: Record "M Other"; T: Codeunit "M Take"; trigger OnRun() begin T.Take(Rec); end; }
codeunit 50680 "MA This" { TableNo = "M Main"; var Rec: Record "M Other"; T: Codeunit "M Take"; trigger OnRun() begin T.Take(this.Rec); end; }
codeunit 50681 "MA Paren" { TableNo = "M Main"; var Rec: Record "M Other"; T: Codeunit "M Take"; trigger OnRun() begin T.Take((this.Rec)); end; }
codeunit 50682 "MD Rec" { TableNo = "M Main"; var Rec: Record "M Other"; trigger OnRun() begin Rec.DeleteAll(); end; }

// Outside `OnRun` the codeunit has no implicit record: a var parameter or a local named Rec is that variable.
codeunit 50683 "MV Param"
{
    TableNo = "M Main";
    trigger OnRun() begin end;
    procedure P(var Rec: Record "M Other") begin Rec.Insert(true); end;
    procedure L()
    var
        Rec: Record "M Other";
    begin
        Rec.Insert(true);
    end;
}
"#;

#[test]
fn receiver_form_matrix_in_a_tableno_on_run() {
    use al_sem::engine::l4::effect_query_cli::run_query_effects_pipeline;
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e2460000-0000-4000-8000-000000000254","name":"E246M","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/m.al"), MATRIX_SOURCE).unwrap();
    let inputs = al_sem::program::inputs::WorkspaceInputs::read(&ws, &crate::fingerprint_needs());
    // The tables a routine's effects name, among the logs above.
    let logs = |routine: &str| -> BTreeSet<&'static str> {
        let r = run_query_effects_pipeline(&inputs, routine, "t", true, true)
            .expect("query effects runs");
        assert_eq!(r.exit_code, 0, "{routine}: {}", r.json_text);
        [
            "M Main Log",
            "M Other Log",
            "M Main Sub Log",
            "M Other Sub Log",
            "M Arg Main",
            "M Arg Other",
        ]
        .into_iter()
        .filter(|l| r.json_text.contains(&format!("\"{l}")))
        .collect()
    };
    let set = |v: &[&'static str]| v.iter().copied().collect::<BTreeSet<_>>();
    // The run record: its OnInsert and its (physical-only) subscriber.
    let main = set(&["M Main Log", "M Main Sub Log"]);
    for routine in ["MP Rec.OnRun", "MP Bare.OnRun", "MT Rec.OnRun"] {
        assert_eq!(logs(routine), main, "{routine}: the run record");
    }
    // The global, physical: its OnInsert and its subscriber.
    for routine in ["MP This.OnRun", "MP Paren.OnRun", "MP Paren2.OnRun"] {
        assert_eq!(
            logs(routine),
            set(&["M Other Log", "M Other Sub Log"]),
            "{routine}: the global"
        );
    }
    // The global, temporary: its OnInsert; its temporary-exiting subscriber stays out (the temp guard).
    for routine in ["MT This.OnRun", "MT Paren.OnRun", "MT Paren2.OnRun"] {
        assert_eq!(
            logs(routine),
            set(&["M Other Log"]),
            "{routine}: the temporary global"
        );
    }
    // Argument typing.
    assert_eq!(logs("MA Rec.OnRun"), set(&["M Arg Main"]), "Take(Rec)");
    for routine in ["MA This.OnRun", "MA Paren.OnRun"] {
        assert_eq!(logs(routine), set(&["M Arg Other"]), "{routine}");
    }
    // Outside OnRun: the declared variable.
    for routine in ["MV Param.P", "MV Param.L"] {
        assert_eq!(
            logs(routine),
            set(&["M Other Log", "M Other Sub Log"]),
            "{routine}: the declared Rec"
        );
    }
    // The semantic d-rules: `Rec.DeleteAll()` is an unfiltered bulk delete of the run record's table.
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "ws", "--single-app", "--format", "json"])
        .args(["--detector", "d33-unfiltered-bulk-write"])
        .current_dir(t.path())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let d33: Vec<String> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == "d33-unfiltered-bulk-write")
        .map(|f| format!("{} {}", f["primaryLocation"]["objectName"], f["rootCause"]))
        .collect();
    assert!(
        d33.len() == 1 && d33[0].contains("MD Rec") && d33[0].contains("M Main"),
        "{d33:?}"
    );
}
