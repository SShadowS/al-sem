//! ENG-179: d11 and d21 ask ONE question (`detectors::record_loaded`): does this record need a
//! load of its own here? d21 used to lack d11's caller-owned `Rec` (#299), and read `CalcSums`
//! as a read of the current record; on CDO its default-scope findings were mostly those.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50520 "R Entry"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
        field(3; Total; Integer) { FieldClass = FlowField; CalcFormula = sum("R Entry".V where(K = field(K))); }
    }
    keys { key(PK; K) { } }

    // Silent: a table procedure's `Rec` is the caller's record (#299, now d21 too).
    procedure OwnTotal(): Integer
    begin
        CalcFields(Total);
        exit(Total);
    end;

    procedure OwnCheck()
    begin
        TestField(V);
    end;

    // Reported: the procedure replaced `Rec` with a record no path loaded.
    procedure ReplacedRec()
    var N: Record "R Entry";
    begin
        Rec := N;
        TestField(V);
    end;

    // d11 the same way: the caller's record, and a replaced one.
    procedure OwnModify()
    begin
        Modify();
    end;

    procedure LoadSelf()
    begin
        Get(1);
    end;

    procedure NoLoad()
    begin
    end;

    // A user procedure named like the platform's `GetTable`: loads nothing (Fable r1).
    procedure GetTable()
    begin
    end;

    // A LOCAL named `Rec` is not the receiver (Fable r1).
    procedure LocalNamedRec()
    var Rec: Record "R Other";
    begin
        Rec.FindFirst();
    end;
}

table 50525 "R Other" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

codeunit 50526 "R Fake"
{
    // A user procedure named like the platform's `SetTable`: loads nothing (Fable r1).
    procedure SetTable(var R: Record "R Entry")
    begin
    end;
}

page 50521 "R Card"
{
    SourceTable = "R Entry";

    var
        Flag: Boolean;

    // Silent: a page procedure's `Rec` is the page's current record.
    procedure PageTotal(): Integer
    begin
        Rec.CalcFields(Total);
        exit(Rec.Total);
    end;

    // Reported: the procedure replaced the page's `Rec` with a record no path loaded.
    procedure PageReplaced(): Integer
    var N: Record "R Entry";
    begin
        Rec := N;
        Rec.CalcFields(Total);
        exit(Rec.Total);
    end;

    // Silent: a copy of the page's `Rec` (ENG-179 (a)).
    procedure PageCopy(): Integer
    var E: Record "R Entry";
    begin
        E := Rec;
        E.CalcFields(Total);
        exit(E.Total);
    end;

    // Silent for d11: the platform hands `OnNewRecord` a new, initialised record (ENG-179 (iii)).
    trigger OnNewRecord(BelowxRec: Boolean)
    begin
        Validate(V, 1);
    end;

    // Reported: a page trigger that runs before any record is loaded is not covered.
    trigger OnOpenPage()
    begin
        Rec.TestField(V);
        OpenCheck();
        OpenCopy();
        SharedCheck();
        if Flag then begin
            Rec.FindLast();
            exit;
        end;
        BranchCheck();
        Rec.FindFirst();
        LoadedCheck();
    end;

    // Reported (sol r3): the only load before the call is on a branch that exits.
    local procedure BranchCheck()
    begin
        Rec.TestField(V);
    end;

    // Silent (sol r3): its only caller is itself, so no known caller runs before a row; a page
    // that loaded its row may call it.
    procedure SelfCheck(Recurse: Boolean)
    begin
        if Recurse then
            SelfCheck(false);
        Rec.TestField(V);
    end;

    // Reported (sol r1): a page procedure only `OnOpenPage` calls has no loaded row either.
    local procedure OpenCheck()
    begin
        Rec.TestField(V);
    end;

    // Reported (sol r2): nor has a copy of its `Rec`.
    local procedure OpenCopy()
    var E: Record "R Entry";
    begin
        E := Rec;
        E.TestField(V);
    end;

    // Silent (sol r2): `OnOpenPage` calls it, but an action does too (the page's row).
    local procedure SharedCheck()
    begin
        Rec.TestField(V);
    end;

    // Silent (sol r2): `OnOpenPage` loaded `Rec` before the call.
    local procedure LoadedCheck()
    begin
        Rec.TestField(V);
    end;

    // Silent (sol r2): the copy is of the page's row; `Rec := N` after it does not void it.
    procedure ReplaceAfter()
    var
        E: Record "R Entry";
        N: Record "R Entry";
    begin
        E := Rec;
        E.TestField(V);
        Rec := N;
    end;

    actions
    {
        area(Processing)
        {
            action(Check)
            {
                trigger OnAction()
                begin
                    SharedCheck();
                end;
            }
        }
    }

    // Silent for d21 and d11 (sol r1): the record-change triggers run on the page's current record.
    trigger OnModifyRecord(): Boolean
    begin
        Rec.TestField(V);
        Rec.Validate(V, 2);
        exit(true);
    end;
}

report 50522 "R Report"
{
    dataset
    {
        dataitem(Entry; "R Entry")
        {
            // Silent: the platform fetched the row.
            trigger OnAfterGetRecord()
            begin
                CalcFields(Total);
                Modify();
            end;
        }
    }
}

// Silent for d11: a `TableNo` codeunit's `OnRun` gets the record the caller handed to
// `Codeunit.Run` (ENG-179 (r2)).
codeunit 50524 "R Run"
{
    TableNo = "R Entry";

    trigger OnRun()
    begin
        Rec.Modify();
    end;
}

codeunit 50523 "R Mgt"
{
    var
        Loaded: Record "R Entry";
        NeverLoaded: Record "R Entry";
        Killed: Record "R Entry";
        ReadFirst: Record "R Entry";
        OnlyCleared: Record "R Entry";
        Assigned: Record "R Entry";
        Passed: Record "R Entry";
        ViaHelper: Record "R Entry";

    procedure SetUp()
    var Src: Record "R Entry";
    begin
        Loaded.Get(1);
        Killed.Get(1);
        Src.Get(1);
        Assigned := Src;
        Hop1(Passed);
    end;

    procedure Reset()
    begin
        Clear(OnlyCleared);
    end;

    // Reported (Fable r1): the routine itself unloads a global another routine loads.
    procedure GlobalKilledHere()
    var L: Record "R Entry";
    begin
        Killed := L;
        Killed.TestField(V);
    end;

    // Reported: a global read before this routine's own load, nothing else loads it.
    procedure GlobalReadThenLoad()
    begin
        ReadFirst.TestField(V);
        ReadFirst.Get(1);
    end;

    // Reported: `Clear` in another routine leaves it empty, not loaded.
    procedure GlobalOnlyCleared()
    begin
        OnlyCleared.TestField(V);
    end;

    // Silent: handing the global to a call (here by value) is no evidence the routine unloaded it;
    // another routine loads it (CDO's Base App `FinChrgMemoIssue.OnRun` shape).
    procedure GlobalHandedThenRead()
    begin
        Inspect(Loaded);
        Loaded.TestField(V);
    end;

    // Silent (Fable r2): another routine copies a local a `var` helper loaded into the global.
    procedure SetViaHelper()
    var L: Record "R Entry";
    begin
        Hop4(L);
        ViaHelper := L;
    end;

    procedure ReadViaHelper()
    begin
        ViaHelper.TestField(V);
    end;

    // Silent (Fable r2): a function result or `TransferFields` here is no evidence that the routine
    // unloaded a global another routine loads.
    procedure AssignFunc()
    begin
        Loaded := MakeOne();
        Loaded.TestField(V);
    end;

    procedure TransferOwn(P: Record "R Entry")
    begin
        Loaded.TransferFields(P);
        Loaded.TestField(V);
    end;

    local procedure MakeOne(): Record "R Entry"
    var R: Record "R Entry";
    begin
        exit(R);
    end;

    // Reported: the routine itself clears it before the read.
    procedure GlobalClearedHere()
    begin
        Clear(Killed);
        Killed.TestField(V);
    end;

    local procedure Inspect(R: Record "R Entry")
    begin
    end;

    // Silent: another routine copies a loaded record into it, or hands it to a by-var loader.
    procedure GlobalAssignedElsewhere()
    begin
        Assigned.TestField(V);
    end;

    procedure GlobalPassedElsewhere()
    begin
        Passed.TestField(V);
    end;

    // Reported (Fable r1): user procedures named `SetTable` / `GetTable` load nothing, and a
    // callee's local named `Rec` is not the receiver.
    procedure FakeSetTable()
    var E: Record "R Entry";
        M: Codeunit "R Fake";
    begin
        M.SetTable(E);
        E.TestField(V);
    end;

    procedure FakeGetTable()
    var E: Record "R Entry";
    begin
        E.GetTable();
        E.TestField(V);
    end;

    procedure LocalRecCallee()
    var E: Record "R Entry";
    begin
        E.LocalNamedRec();
        E.TestField(V);
    end;

    // Silent: a global another routine of the object loads (ENG-179 (c)).
    procedure GlobalElsewhere()
    begin
        Loaded.TestField(V);
    end;

    // Reported: a global nothing in the object ever loads.
    procedure GlobalNever()
    begin
        NeverLoaded.TestField(V);
    end;

    // Silent (sol r2): a read no path reaches never runs.
    procedure DeadRead()
    var C: Record "R Entry";
    begin
        exit;
        C.TestField(V);
    end;

    // Silent: a table procedure called on the record loads its `Rec` (ENG-179 (b)).
    procedure ReceiverLoaded()
    var E: Record "R Entry";
    begin
        E.LoadSelf();
        E.TestField(V);
    end;

    // Silent: a load four calls deep (ENG-179 (i): the summary has no depth bound).
    procedure DeepLoaded()
    var E: Record "R Entry";
    begin
        Hop1(E);
        E.TestField(V);
    end;

    // Reported: a chain that never loads, and a cycle that never loads (the summary ends).
    procedure ChainNoLoad()
    var E: Record "R Entry";
    begin
        NoHop1(E);
        E.TestField(V);
    end;

    procedure CycleNoLoad()
    var E: Record "R Entry";
    begin
        Cyc1(E);
        E.TestField(V);
    end;

    // Reported: a helper that loads ANOTHER record proves nothing for this one (the d21
    // helper-load control `cli_implicit_rec_bindings`'s `D21WrongVar` was, on a table's `Rec`).
    procedure HelperLoadsOther()
    var E, Other: Record "R Entry";
    begin
        Hop4(Other);
        E.TestField(V);
    end;

    // Silent for d11: a `var RecordRef` helper loads it (ENG-179 (r1)); reported: one that only
    // opens it.
    procedure RefFilled()
    var RR: RecordRef;
    begin
        FillRef(RR);
        RR.Modify();
    end;

    procedure RefNotFilled()
    var RR: RecordRef;
    begin
        OpenRef(RR);
        RR.Modify();
    end;

    // Silent for d11: `GetTable` points the RecordRef at a record's row (ENG-179 (r3));
    // reported: `Open` alone loads nothing.
    procedure GetTableLoads(V: Variant)
    var RR: RecordRef;
    begin
        RR.GetTable(V);
        RR.Modify();
    end;

    // Silent: `SetTable` fills the record from the RecordRef's row (the mirror of `GetTable`).
    procedure SetTableLoads(RR: RecordRef)
    var E: Record "R Entry";
    begin
        RR.SetTable(E);
        E.TestField(V);
    end;

    procedure OpenNoLoad()
    var RR: RecordRef;
    begin
        RR.Open(50520);
        RR.Modify();
    end;

    local procedure FillRef(var R: RecordRef)
    begin
        R.Open(50520);
        R.FindFirst();
    end;

    local procedure OpenRef(var R: RecordRef)
    begin
        R.Open(50520);
    end;

    // Silent for d11: a RecordRef parameter is the caller's (ENG-179 (ii)).
    procedure RefParam(RR: RecordRef)
    begin
        RR.Modify();
    end;

    local procedure Hop1(var R: Record "R Entry")
    begin
        Hop2(R);
    end;

    local procedure Hop2(var R: Record "R Entry")
    begin
        Hop3(R);
    end;

    local procedure Hop3(var R: Record "R Entry")
    begin
        Hop4(R);
    end;

    local procedure Hop4(var R: Record "R Entry")
    begin
        R.Get(1);
    end;

    local procedure NoHop1(var R: Record "R Entry")
    begin
        NoHop2(R);
    end;

    local procedure NoHop2(var R: Record "R Entry")
    begin
        R.SetRange(K, 1);
    end;

    local procedure Cyc1(var R: Record "R Entry")
    begin
        Cyc2(R);
    end;

    local procedure Cyc2(var R: Record "R Entry")
    begin
        if R.K > 0 then
            Cyc1(R);
    end;

    // Reported: the table procedure called on it loads nothing.
    procedure ReceiverNoLoad()
    var E: Record "R Entry";
    begin
        E.NoLoad();
        E.TestField(V);
    end;

    // Silent: `CalcSums` totals the filtered set; it reads no current record.
    procedure FilteredSum(): Integer
    var E: Record "R Entry";
    begin
        E.SetRange(K, 1);
        E.CalcSums(V);
        exit(E.V);
    end;

    // Reported: a local no path loaded.
    procedure LocalCheck()
    var E: Record "R Entry";
    begin
        E.TestField(V);
    end;

    procedure LocalTotal(): Integer
    var E: Record "R Entry";
    begin
        E.CalcFields(Total);
        exit(E.Total);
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

/// Discrimination (2026-11-23): d21 not asking the shared answer's caller-owned rule fails it
/// (`OwnTotal`, `OwnCheck` reported); the page-procedure `Rec` rule off fails `PageTotal`; the
/// dataitem `OnAfterGetRecord` rule off fails the report's trigger; `CalcSums` back
/// in d21's reads fails `FilteredSum`; the copy rule not asking about its source fails
/// `PageCopy`; a table procedure on the record that loads its `Rec` not counted as a load fails
/// `ReceiverLoaded`; the object-wide global rule off fails `GlobalElsewhere`; the load summary not
/// propagating to callers fails `DeepLoaded`; a RecordRef parameter not counted as a parameter
/// fails `RefParam` (d11); the `OnNewRecord` rule off fails `OnNewRecord` (d11); a RecordRef
/// argument binding no name (no fallback to its text) fails `RefFilled` (d11); the `TableNo`
/// codeunit `OnRun` rule off fails `OnRun` (d11); `GetTable` not a loader fails `GetTableLoads`
/// (d11); `SetTable` not loading its record argument fails `SetTableLoads`. Fable r1: the global
/// rule overriding the routine's own evidence fails `GlobalKilledHere`; the routine's own touches
/// counted as "elsewhere" fail `GlobalReadThenLoad`; `Clear` counted as a load fails
/// `GlobalOnlyCleared`; the receiver rule without the seeded `Rec` row fails `LocalRecCallee`;
/// platform names matched on a resolved user call fail `FakeSetTable` and `FakeGetTable`; the
/// global index without its assignment arm fails `GlobalAssignedElsewhere`, without its call arm
/// `GlobalPassedElsewhere`; any call handed the global counted as the routine's own evidence
/// fails `GlobalHandedThenRead`; `Clear` not counted as own evidence fails `GlobalClearedHere`.
/// Fable r2: a local loaded through a call counted as never loaded fails `ReadViaHelper`; any
/// assignment (a function result too) counted as own evidence fails `AssignFunc`;
/// `TransferFields` counted as own evidence fails `TransferOwn`. sol r1 (2026-11-28): a page
/// procedure the page's `OnOpenPage` reaches counted as caller-owned fails `OpenCheck`;
/// `OnModifyRecord` left out of the platform-loaded page triggers fails `OnModifyRecord`. sol r2:
/// the copy rule not asking `only_before_a_row` fails `OpenCopy`; a load before the call ignored
/// fails `LoadedCheck`; `any` caller in place of `all` fails `SharedCheck`; a `Rec :=` anywhere
/// in the routine voiding a copy fails `ReplaceAfter`; `NeverRuns` off fails `DeadRead`. sol r3:
/// a load before the call counted by its text alone (the walk not asked) fails `BranchCheck`; a
/// caller cycle with no `OnInit`/`OnOpenPage` root counted as "only before a row" fails
/// `SelfCheck`. Each restored, passes.
#[test]
fn d11_and_d21_share_one_record_loaded_answer() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e179e179-0000-4000-8000-000000000179","name":"E179","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    assert_eq!(
        reported(t.path(), "d21-read-without-load"),
        set(&[
            "ChainNoLoad",
            "CycleNoLoad",
            "FakeGetTable",
            "FakeSetTable",
            "GlobalClearedHere",
            "GlobalKilledHere",
            "GlobalNever",
            "GlobalOnlyCleared",
            "GlobalReadThenLoad",
            "HelperLoadsOther",
            "LocalCheck",
            "LocalRecCallee",
            "LocalTotal",
            "BranchCheck",
            "OnOpenPage",
            "OpenCheck",
            "OpenCopy",
            "PageReplaced",
            "ReceiverNoLoad",
            "ReplacedRec",
        ])
    );
    assert_eq!(
        reported(t.path(), "d11-modify-without-get"),
        set(&["OpenNoLoad", "RefNotFilled"])
    );
}
