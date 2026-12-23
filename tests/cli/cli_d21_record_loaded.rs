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

    // Silent for d11: the platform hands `OnNewRecord` a new, initialised record (ENG-179 (iii)). A Modify, since
    // d11 judges no Validate (ENG-185; re-proved 2026-12-08: `is_new_record_rec` off reports it).
    trigger OnNewRecord(BelowxRec: Boolean)
    begin
        Modify();
    end;

    // Reported: a page trigger that runs before any record is loaded is not covered.
    trigger OnOpenPage()
    begin
        Rec.TestField(V);
        OpenCheck();
    end;

    // Silent (the "may" rule): a page procedure only `OnOpenPage` calls is still caller-owned; a
    // rule reporting it (tried in sol r1-r3) also reported pages that do have a row (Fable r3:
    // a helper loading `Rec` first, another routine filling it, a page extension, a field
    // expression, `CurrPage.SetRecord`, a loop's next pass). The exact answer is ENG-240.
    local procedure OpenCheck()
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

    // Silent for d21 and d11 (sol r1): the record-change triggers run on the page's current record.
    trigger OnModifyRecord(): Boolean
    begin
        Rec.TestField(V);
        Rec.Validate(V, 2);
        exit(true);
    end;

    trigger OnInsertRecord(BelowxRec: Boolean): Boolean
    begin
        Rec.TestField(V);
        Rec.Validate(V, 3);
        exit(true);
    end;

    trigger OnDeleteRecord(): Boolean
    begin
        Rec.TestField(V);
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
/// `TransferFields` counted as own evidence fails `TransferOwn`. sol r1-r2 (2026-11-28): each of
/// `OnModifyRecord`, `OnInsertRecord`, `OnDeleteRecord` left out of the platform-loaded page
/// triggers fails its own row; a `Rec :=` anywhere in the routine voiding a copy fails
/// `ReplaceAfter`; `NeverRuns` off fails `DeadRead`. `OpenCheck` pins the "may" decision (Fable
/// r3; an `OnOpenPage` rule reporting it is ENG-240's). Each restored, passes.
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
            "OnOpenPage",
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

const GUARDS_SOURCE: &str = r#"table 50530 "G Entry"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
        field(3; W; Integer) { }
        field(4; Total; Integer) { FieldClass = FlowField; CalcFormula = sum("G Entry".V where(K = field(K))); }
    }
    keys { key(PK; K) { } }
}

codeunit 50531 "G Guards"
{
    local procedure F(N: Integer): Integer
    begin
        exit(N);
    end;

    // Reported: the path walk gives up on a ternary whose outer alternative a nested one splits;
    // a walk that gave up says nothing about the read after it, which runs.
    procedure GaveUpRead(B: Boolean; C: Boolean)
    var
        A: Record "G Entry";
        X: Integer;
    begin
        X := B ? F(3) + (C ? F(1) : F(2)) : F(4);
        A.TestField(V);
    end;

    // Reported: the walk's tree holds no case pattern, so the walk never met the read; it runs.
    procedure PatternRead()
    var
        A: Record "G Entry";
    begin
        case true of
            A.CalcFields(Total):
                exit;
        end;
    end;
}

page 50532 "G Page"
{
    SourceTable = "G Entry";

    // Silent for d3 and d37: the record-change triggers run on the page's current record, and
    // the platform then modifies, inserts or deletes it.
    trigger OnModifyRecord(): Boolean
    var
        X: Integer;
    begin
        Rec.Validate(V, 1);
        Rec.Get(Rec.K);
        X := Rec.W;
        exit(true);
    end;

    trigger OnInsertRecord(BelowxRec: Boolean): Boolean
    var
        X: Integer;
    begin
        Rec.Validate(V, 2);
        Rec.Get(Rec.K);
        X := Rec.W;
        exit(true);
    end;

    trigger OnDeleteRecord(): Boolean
    var
        X: Integer;
    begin
        Rec.Validate(V, 3);
        Rec.Get(Rec.K);
        X := Rec.W;
        exit(true);
    end;

    // Reported by d3 and d37 (the control): `OnClosePage` is no record-change trigger.
    trigger OnClosePage()
    var
        X: Integer;
    begin
        Rec.Validate(V, 4);
        Rec.Get(Rec.K);
        X := Rec.W;
    end;
}
"#;

/// Fable r4 N3 on ENG-179: the guards of `may_load::op_never_runs` and the record-change
/// triggers' effect on d3 and d37, each pinned through `alsem analyze`.
///
/// Discrimination (2026-11-28): `op_never_runs` without its `!w.gave_up` guard fails
/// `GaveUpRead` (silent: a walk that gave up marks the rest of the routine seen and reaches no
/// state); without its `w.seen.contains(..)` guard fails `PatternRead` (silent: the read the tree
/// does not hold read as one no path reaches); each of `OnModifyRecord`, `OnInsertRecord`,
/// `OnDeleteRecord` left out of `PAGE_TRIGGERS_REC_LOADED` fails its own row for d3 and d37 both.
/// Each restored, passes.
#[test]
fn never_runs_guards_and_record_change_triggers() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e179e179-0000-4000-8000-000000000180","name":"E179G","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/g.al"), GUARDS_SOURCE).unwrap();
    let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    // One comparison, so a break shows its effect on every detector at once.
    let got = [
        "d21-read-without-load",
        "d37-validate-without-persist",
        "d3-missing-setloadfields",
    ]
    .map(|d| (d, reported(t.path(), d)));
    assert_eq!(
        got,
        [
            ("d21-read-without-load", set(&["GaveUpRead", "PatternRead"])),
            ("d37-validate-without-persist", set(&["OnClosePage"])),
            ("d3-missing-setloadfields", set(&["OnClosePage"])),
        ]
    );
}
