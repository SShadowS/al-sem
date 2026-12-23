//! ENG-191: a bare call of a pure platform function (`StrSubstNo`, `CopyStr`, …) runs
//! no user code and keeps no argument, so it no longer ends what is known about a RecordRef that
//! may be kept elsewhere (ENG-159's sound rule). Every other bare call still does: `Format` (its
//! one-argument form on a field with `AutoFormatType` raises `OnResolveAutoFormat`, measured on
//! BC 28.4, /work/.al-sem/engine-notes/eng191-probe/RESULTS.md), `Message`, a procedure, and a
//! pure function's name the resolver does not bind to the platform: one a declaration takes, one
//! a base object that is not loaded may declare, and one nobody asks it about (ENG-585).

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50000 "PA Doc"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    // A bare call's target in a page over this table (the implicit `Rec`), not in codeunit PA.
    procedure CopyStr(S: Text): Text
    begin
        exit(S);
    end;
}
// Another codeunit's procedure is a bare call's target only inside that codeunit.
codeunit 50011 "PA Other"
{
    procedure CopyStr(S: Text; P: Integer; L: Integer): Text
    begin
        exit(S);
    end;

    // Reached bare only through `with H do` (Fable r2 on ENG-191): it reopens R physical.
    procedure Evaluate(var R: RecordRef)
    begin
        R.Close();
        R.Open(Database::"PA Log");
    end;
}
// ENG-191 r3: an interface call inside a pure function's argument is still user code.
interface "PA Namer"
{
    procedure GetName(): Text;
}
codeunit 50012 "PA Namer Impl" implements "PA Namer"
{
    procedure GetName(): Text
    begin
        exit('x');
    end;
}
table 50001 "PA Entry"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50002 "PA Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
page 50020 "PA Card"
{
    SourceTable = "PA Doc";

    procedure RootTableShadowed()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VTableShadowed(R);
    end;

    local procedure VTableShadowed(var A: RecordRef)
    var
        Log: Record "PA Log";
        T: Text;
    begin
        T := CopyStr('abc');
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;
}
codeunit 50010 "PA"
{
    // Controls (BC 28.4: clearing an open page variable runs its close triggers).
    procedure RootClearPage()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VClearPage(R);
    end;

    procedure RootClearAll()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VClearAll(R);
    end;

    local procedure VClearPage(var A: RecordRef)
    var
        Log: Record "PA Log";
        P: Page "PA Card";
    begin
        Clear(P);
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    // Old runtime `with`: the bare `Evaluate` is PA Other's, so the `Insert` may reach the
    // physical PA Log (the temp pass must not take the temporary `Open` for it).
    procedure RootWith()
    var
        R: RecordRef;
        H: Codeunit "PA Other";
    begin
        R.Open(Database::"PA Log", true);
        with H do
            Evaluate(R);
        R.Insert();
    end;

    local procedure VClearAll(var A: RecordRef)
    var
        Log: Record "PA Log";
    begin
        ClearAll();
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    // Each root puts R on PA Entry and hands it to a victim. The victim's A is a parameter: a
    // caller or a store may hold its record, so a place that may run user code before the guard
    // may move it to PA Doc (ENG-159), and the write to PA Log becomes reachable.
    procedure RootStrSubstNo()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VStrSubstNo(R);
    end;

    procedure RootEvaluate()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VEvaluate(R);
    end;

    // Review r3: `StrSubstNo` is pure, but the interface call in its argument (written without
    // parentheses) may run user code, so the guard after it decides nothing. Twin: with `()`.
    procedure RootIfaceArgParenless()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VIfaceArgParenless(R);
    end;

    procedure RootIfaceArgCall()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VIfaceArgCall(R);
    end;

    procedure RootFormat()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VFormat(R);
    end;

    // sol r1 (BC 28.4, engine-notes/eng191-round): `Round` with its precision omitted raises
    // GetDefaultRoundingPrecision and OnReadRounding, so AL code runs; with one it raises none,
    // but the resolver is not asked about `Round`, so that call stays a place too (ENG-585).
    procedure RootRoundDefault()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VRoundDefault(R);
    end;

    procedure RootRoundPrecision()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VRoundPrecision(R);
    end;

    procedure RootMessage()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VMessage(R);
    end;

    procedure RootProcedure()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VProcedure(R);
    end;

    procedure RootShadowed()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VShadowed(R);
    end;

    // A local R handed to a pure function is not kept by it, so the procedure after it cannot
    // reach R's record.
    procedure RootLocalPassed()
    var
        R: RecordRef;
        E: Record "PA Entry";
        T: Text;
    begin
        R.GetTable(E);
        T := StrSubstNo('%1', R);
        Nop();
        Guarded(R);
    end;

    // Control: a local R handed to a procedure may be kept by it.
    procedure RootLocalKept()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        Keep(R);
        Nop();
        Guarded(R);
    end;

    local procedure Guarded(var A: RecordRef)
    var
        Log: Record "PA Log";
    begin
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    // `Clear(R)` is user code and rebinds R (r3: `Clear` is off the pure list; ENG-622 tracks a
    // pure `Clear` of a record): the write reaches PA Log. A control only: the temp pass reads the
    // last bind before the `Insert`, so this row does not pin the rebind on its own (sol r3).
    procedure RootTempAfterClear()
    var
        R: RecordRef;
    begin
        R.Open(Database::"PA Log");
        R.Insert();
        Clear(R);
        R.Open(Database::"PA Log", true);
    end;

    local procedure VStrSubstNo(var A: RecordRef)
    var
        Log: Record "PA Log";
        T: Text;
    begin
        T := StrSubstNo('%1 %2', 1, CopyStr('ab', 1, 1));
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure VIfaceArgParenless(var A: RecordRef)
    var
        Log: Record "PA Log";
        Namer: Interface "PA Namer";
        T: Text;
    begin
        T := StrSubstNo('%1', Namer.GetName);
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure VIfaceArgCall(var A: RecordRef)
    var
        Log: Record "PA Log";
        Namer: Interface "PA Namer";
        T: Text;
    begin
        T := StrSubstNo('%1', Namer.GetName());
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure VEvaluate(var A: RecordRef)
    var
        Log: Record "PA Log";
        T: Text;
        I: Integer;
    begin
        Evaluate(I, '1');
        T := LowerCase(T) + UpperCase(T);
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    // Controls: each call may run user code.
    local procedure VFormat(var A: RecordRef)
    var
        Log: Record "PA Log";
        T: Text;
    begin
        T := Format(1);
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure VRoundDefault(var A: RecordRef)
    var
        Log: Record "PA Log";
        D: Decimal;
    begin
        D := Round(1.234);
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure VRoundPrecision(var A: RecordRef)
    var
        Log: Record "PA Log";
        D: Decimal;
    begin
        D := Round(1.234, 0.01);
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure VMessage(var A: RecordRef)
    var
        Log: Record "PA Log";
    begin
        Message('x');
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure VProcedure(var A: RecordRef)
    var
        Log: Record "PA Log";
    begin
        Nop();
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    // `SelectStr` is declared below: the bare call is that procedure, not the platform's.
    local procedure VShadowed(var A: RecordRef)
    var
        Log: Record "PA Log";
        T: Text;
    begin
        T := SelectStr(1, 'a,b');
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure SelectStr(N: Integer; S: Text): Text
    begin
        exit(S);
    end;

    local procedure Nop()
    begin
    end;

    local procedure Keep(X: RecordRef)
    begin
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

/// Writes `root/ws` (`deps`: the app.json dependencies, `""` for none) and returns its routine
/// inventory.
fn workspace(root: &Path, deps: &str, source: &str) -> serde_json::Value {
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"19119119-0000-4000-8000-000000000191","name":"E191","publisher":"t","version":"1.0.0.0","dependencies":[{deps}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), source).unwrap();
    alsem(
        root,
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    )
}

/// Whether routine `name` of `root/ws` writes `PA Log`, by `prove`.
fn answer(root: &Path, inv: &serde_json::Value, name: &str) -> String {
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["routineName"] == name)
        .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))["stableRoutineId"]
        .as_str()
        .unwrap()
        .to_string();
    alsem(
        root,
        &["prove", "ws", &id, "writes-table:PA Log", "--deterministic"],
    )["payload"]["result"]["answer"]
        .as_str()
        .unwrap()
        .to_string()
}

/// A page extension whose base page is in an app that is not loaded.
const UNLOADED_BASE: &str = r#"table 50000 "PA Doc"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50001 "PA Entry"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50002 "PA Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
pageextension 50021 "PA Ext" extends "PA Unloaded Page"
{
    procedure Root()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        Victim(R);
    end;

    local procedure Victim(var A: RecordRef)
    var
        Log: Record "PA Log";
        T: Text;
    begin
        T := CopyStr('abc');
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;
}
"#;

/// sol r2 on ENG-191: the base page may declare a protected `CopyStr(S: Text)`, which may move A's
/// record, so the write is never ruled out. Was `yes`; since ENG-595/ENG-613 (master b726db336)
/// a bare call in an extension whose base is not loaded is unresolved (`ReceiverOutOfClosure`),
/// so `prove` answers `unknown`: still not `no`, and more honest (the base's procedure is not
/// known). This row now pins the resolver's side. `pure_global` taking an undecided call as the
/// platform's reads `unknown` here too, so `RootTableShadowed` holds that guard (r3 proof).
#[test]
fn a_name_an_unloaded_base_may_declare_is_a_user_code_place() {
    let t = tempfile::tempdir().unwrap();
    let inv = workspace(
        t.path(),
        r#"{"id":"19119119-0000-4000-8000-0000000001b0","name":"PA Base","publisher":"t","version":"1.0.0.0"}"#,
        UNLOADED_BASE,
    );
    assert_eq!(answer(t.path(), &inv, "Root"), "unknown");
}

/// Discrimination (2026-11-23, each break then restored, green): `may_run_user_code` without the
/// pure functions (a bare call always user code) fails `RootStrSubstNo` (`yes`); `Format` in
/// `PURE_GLOBALS` fails `RootFormat` (`no`); the program's own `SelectStr` not shadowing the list
/// fails `RootShadowed` (`no`); `may_keep_argument` without the pure functions fails
/// `RootLocalPassed` (`yes`). 2026-12-13: `pure_global` taking an undecided call as the platform's
/// fails `RootTableShadowed` (`unknown`; proved again 2026-12-14 on master b726db336, where the
/// unloaded base's test reads `unknown` either way); taking a declared one fails
/// `RootShadowed` (`no`). `RootWith` is held by the readers' own handling of a routine with a
/// `with` (opaque to names), not by `pure_global`.
#[test]
fn a_pure_platform_function_is_no_user_code_place() {
    let t = tempfile::tempdir().unwrap();
    let inv = workspace(t.path(), "", SOURCE);
    let answer = |name: &str| answer(t.path(), &inv, name);
    for root in [
        "RootFormat",
        "RootMessage",
        "RootProcedure",
        "RootShadowed",
        "RootClearPage",
        "RootClearAll",
        "RootTableShadowed",
        "RootRoundDefault",
        "RootRoundPrecision",
        "RootIfaceArgCall",
        "RootIfaceArgParenless",
    ] {
        assert_eq!(answer(root), "yes", "control: {root}");
    }
    // `Keep` may have kept R and `Nop` may move it, but nothing names PA Doc: not `no`, and no
    // firm `yes` either (ENG-1056).
    assert_eq!(answer("RootLocalKept"), "unknown", "control");
    for root in ["RootStrSubstNo", "RootEvaluate", "RootLocalPassed"] {
        assert_eq!(answer(root), "no", "{root}");
    }
    assert_ne!(
        answer("RootTempAfterClear"),
        "no",
        "control: the physical Insert before Clear writes PA Log"
    );
    assert_ne!(
        answer("RootWith"),
        "no",
        "under a `with` a bare name may be the receiver's procedure"
    );
}

/// The tables shared by the review r3 rows: both may declare a bare call's `CopyStr`.
const R3_TABLES: &str = r#"table 50000 "PA Doc"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    procedure CopyStr(S: Text): Text
    begin
        exit(S);
    end;
}
table 50003 "PA Other Doc"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    procedure CopyStr(S: Text): Text
    begin
        exit(S);
    end;
}
table 50001 "PA Entry"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50002 "PA Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
"#;

/// Review r3 (a): the page's `SourceTable` differs between `#if` arms. Either arm's table may
/// take the bare `CopyStr`, so it is no platform call (ENG-595: the place cannot be searched).
/// The helpers are called as `this.X(R)`: in this page every BARE name is undecided (either table
/// may declare it), which would end the row before the pure name is reached.
const R3_COND_SOURCE_TABLE: &str = r#"page 50020 "PA Card"
{
#if CLEAN
    SourceTable = "PA Doc";
#else
    SourceTable = "PA Other Doc";
#endif

    procedure Root()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        this.Victim(R);
    end;

    procedure RootNoCall()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        this.Guarded(R);
    end;

    local procedure Victim(var A: RecordRef)
    var
        Log: Record "PA Log";
        T: Text;
    begin
        T := CopyStr('abc');
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;

    local procedure Guarded(var A: RecordRef)
    var
        Log: Record "PA Log";
    begin
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
    end;
}
"#;

/// Review r3 (a), on master after ENG-595: a bare pure name that a table of the routine's implicit
/// record may declare never counts as the platform's. The control has no call and must answer
/// `no` (else the row shows nothing). The row pins the OUTCOME: the call is binding-undecided, an
/// `Unknown` edge in the cone (ENG-382), so prove says `unknown` whatever `pure_global` decides
/// (checked 2026-12-14: Root stays `unknown` with `pure_global` taking any binding).
/// `pure_global`'s own Undecided check is pinned by `RootTableShadowed`.
///
/// Review r3 (b), a `TableNo` codeunit's `OnRun`, has no row here: the guard needs a `var`
/// RecordRef parameter (an inline guard on a local is not read), and the implicit `TableNo` record
/// exists only in `OnRun`, which takes none. ENG-595's `(50150, "OnRun", TABLE)` row in
/// `cli_eng595_places` pins that the bare name binds to the `TableNo` table there, and
/// `pure_global` takes only a `Platform` binding (`RootShadowed` above).
#[test]
fn a_pure_name_an_implicit_record_may_declare_stays_user_code() {
    let case = |source: &str, name: &str| {
        let t = tempfile::tempdir().unwrap();
        let inv = workspace(t.path(), "", &format!("{R3_TABLES}{source}"));
        answer(t.path(), &inv, name)
    };
    assert_eq!(
        case(R3_COND_SOURCE_TABLE, "RootNoCall"),
        "no",
        "control (a)"
    );
    assert_ne!(
        case(R3_COND_SOURCE_TABLE, "Root"),
        "no",
        "(a) #if SourceTable"
    );
}
