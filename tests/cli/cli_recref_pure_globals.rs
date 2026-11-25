//! ENG-191: a bare call of a pure platform function (`StrSubstNo`, `CopyStr`, `Clear`, …) runs
//! no user code and keeps no argument, so it no longer ends what is known about a RecordRef that
//! may be kept elsewhere (ENG-159's sound rule). Every other bare call still does: `Format` (its
//! one-argument form on a field with `AutoFormatType` raises `OnResolveAutoFormat`, measured on
//! BC 28.4, /work/.al-sem/engine-notes/eng191-probe/RESULTS.md), `Message`, a procedure, and a
//! pure function's name that a routine of the program declares.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50000 "PA Doc"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    // A table's procedure may be a bare call's target anywhere (an implicit `Rec` or `with`).
    procedure Abs(X: Decimal): Decimal
    begin
        exit(X);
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
        D: Decimal;
    begin
        D := Abs(-1);
        if A.Number <> Database::"PA Doc" then
            exit;
        Log.Insert();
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

    procedure RootClearEvaluate()
    var
        R: RecordRef;
        E: Record "PA Entry";
    begin
        R.GetTable(E);
        VClearEvaluate(R);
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
    // GetDefaultRoundingPrecision and OnReadRounding, so AL code runs; with one it raises none.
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

    // `Clear(R)` rebinds R: the temp pass must not give the later temporary `Open` to the
    // physical `Insert` before it (Fable r1 on ENG-191, F1). The write reaches PA Log.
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

    local procedure VClearEvaluate(var A: RecordRef)
    var
        Log: Record "PA Log";
        T: Text;
        I: Integer;
    begin
        Clear(T);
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

/// Discrimination (2026-11-23, each break then restored, green): `may_run_user_code` without the
/// pure functions (a bare call always user code) fails `RootStrSubstNo` (`yes`); `Format` in
/// `PURE_GLOBALS` fails `RootFormat` (`no`); the program's own `SelectStr` not shadowing the list
/// fails `RootShadowed` (`no`); `may_keep_argument` without the pure functions fails
/// `RootLocalPassed` (`yes`); `may_keep_argument` exempting `Clear` too fails
/// `RootTempAfterClear` (`no`); `Clear` pure whatever its argument's type fails `RootClearPage`
/// (`no`); a codeunit's own name shadowing program-wide (`in_object` read as `globals`) fails
/// `RootStrSubstNo` (`yes`, `PA Other` declares `CopyStr`); a table's name shadowing only its own
/// object fails `RootTableShadowed` (`no`). sol r1 (2026-11-25): `round` pure whatever its
/// argument count fails `RootRoundDefault` (`no`). `RootWith` is held by the readers' own handling of a
/// routine with a `with` (opaque to names), not by `pure_global`: a `with` check there made no row
/// fail when removed, so it is not kept.
#[test]
fn a_pure_platform_function_is_no_user_code_place() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"19119119-0000-4000-8000-000000000191","name":"E191","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let answer = |name: &str| -> String {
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
            &["prove", "ws", &id, "writes-table:PA Log", "--deterministic"],
        )["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for root in [
        "RootFormat",
        "RootMessage",
        "RootProcedure",
        "RootShadowed",
        "RootLocalKept",
        "RootClearPage",
        "RootClearAll",
        "RootTableShadowed",
        "RootRoundDefault",
    ] {
        assert_eq!(answer(root), "yes", "control: {root}");
    }
    for root in [
        "RootStrSubstNo",
        "RootClearEvaluate",
        "RootLocalPassed",
        "RootRoundPrecision",
    ] {
        assert_eq!(answer(root), "no", "{root}");
    }
    assert_ne!(
        answer("RootTempAfterClear"),
        "no",
        "Clear rebinds its argument"
    );
    assert_ne!(
        answer("RootWith"),
        "no",
        "under a `with` a bare name may be the receiver's procedure"
    );
}
