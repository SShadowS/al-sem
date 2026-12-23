//! ENG-243: AL does not copy a RecordRef: a by-value RecordRef parameter shares the caller's record (measured on
//! BC 28.4, `tests/bc-probes/eng187-record-state` P15a/b, and P15d/e where the callee opens it; a by-value
//! `Record` is a copy, P15c). So a user procedure that loads a RecordRef it takes by value loads the caller's,
//! and d11 (Modify without Get) no longer reports the caller's write. A by-value `Record` stays a copy, and so
//! does a RecordRef the callee assigns, closes or clears (P15f-h: the caller's is then as before the call).

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50243 "R Entry"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 50244 "R Mgt"
{
    var
        X: RecordRef;
        G: RecordRef;

    // Reported (sol r2 (2)): a helper may reopen the global after the load.
    procedure GlobalHelperReopens()
    begin
        G.Open(50243);
        Load(G);
        Reopen();
        G.Modify();
    end;

    // Reported (sol r2 (3)): the loading call never runs; the call that runs loads nothing.
    procedure DeadCallText()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        if false then
            Load(RR);
        Touch(RR);
        RR.Modify();
    end;

    // Reported (sol r2 (4)): the callee's fetch is a `case` label no path reaches.
    procedure DeadCaseLabel()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        LoadCaseNever(RR);
        RR.Modify();
    end;

    // Reported (sol r1 (1)): `this.X` is the global RecordRef; the local `X` that shadows it is untouched.
    procedure ThisQualifiedArg()
    var X: Record "R Entry";
    begin
        Load(this.X);
        X.Modify();
    end;

    // Reported (Fable narrow 2): the same in parentheses.
    procedure ThisQualifiedParen()
    var X: Record "R Entry";
    begin
        Load((this.X));
        X.Modify();
    end;

    // Silent (Fable narrow): with no local `X`, `this.X` is `X`, and the `var` callee loads it, as on master.
    procedure ThisUnshadowed()
    begin
        this.X.Open(50243);
        LoadVar(this.X);
        this.X.Modify();
    end;

    // Reported (sol r1 (2)): the callee's fetch never runs.
    procedure UnreachableFetch()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        LoadNever(RR);
        RR.Modify();
    end;

    // Reported (sol r1 (3)): the callee hands its handle on by `var` to one that replaces it.
    procedure NestedVarRebind()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        OuterVar(RR);
        RR.Modify();
    end;

    // Reported (sol r1 (4)): the caller closes and reopens after the loading call.
    procedure CallerReopens()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        Find(RR);
        RR.Close();
        RR.Open(50243);
        RR.Modify();
    end;

    // Reported (sol r1 P2): two by-value hops, the inner one replacing its handle.
    procedure OuterReassigns()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        OuterR(RR);
        RR.Modify();
    end;

    // Silent (sol r1 P2): the callee closes another RecordRef, not its own.
    procedure LoadClosesOther()
    var RR: RecordRef;
    begin
        LoadOtherClose(RR);
        RR.Modify();
    end;

    // Silent (sol r1 P2): a `var` RecordRef shares even when the callee reopens it.
    procedure VarRebinds()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        LoadVarRebind(RR);
        RR.Modify();
    end;

    // Silent: `Load` loads the RecordRef it shares with the caller.
    procedure ByValueRecordRefLoaded()
    var RR: RecordRef;
    begin
        Load(RR);
        RR.Modify();
    end;

    // Silent: two hops, each by value.
    procedure ByValueRecordRefTwoHops()
    var RR: RecordRef;
    begin
        Outer(RR);
        RR.Modify();
    end;

    // Silent: a `var` RecordRef, as before.
    procedure VarRecordRefLoaded()
    var RR: RecordRef;
    begin
        LoadVar(RR);
        RR.Modify();
    end;

    // Reported: `Touch` loads nothing.
    procedure ByValueRecordRefNotLoaded()
    var RR: RecordRef;
    begin
        Touch(RR);
        RR.Modify();
    end;

    // Silent: P15a's own shape: the caller opens, the callee only finds.
    procedure CallerOpensCalleeFinds()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        Find(RR);
        RR.Modify();
    end;

    // Reported: the callee replaces its handle, then loads through it (P15f: after `R := Other` the
    // caller's RecordRef is as before the call).
    procedure CalleeReassigns()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        Reassign(RR);
        RR.Modify();
    end;

    // Reported: the callee closes and reopens its handle (P15g).
    procedure CalleeReopens()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        Reopen(RR);
        RR.Modify();
    end;

    // Reported: the callee clears and reopens its handle (P15h).
    procedure CalleeClears()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        ClearReopen(RR);
        RR.Modify();
    end;

    // Reported: as `CalleeClears`, spelled `System.Clear(R)` (Fable r2 F1).
    procedure CalleeSystemClears()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        SystemClearReopen(RR);
        RR.Modify();
    end;

    // Reported: as `CalleeReopens`, with `R.Close;` written without parentheses (Fable r2 F3).
    procedure CalleeClosesNoParens()
    var RR: RecordRef;
    begin
        RR.Open(50243);
        ReopenNoParens(RR);
        RR.Modify();
    end;

    // Reported: a by-value `Record` is a copy; the callee's load stays in the callee.
    procedure ByValueRecordCopy()
    var R: Record "R Entry";
    begin
        LoadRec(R);
        R.Modify();
    end;

    local procedure Load(R: RecordRef)
    begin
        R.Open(50243);
        R.FindFirst();
    end;

    local procedure Outer(R: RecordRef)
    begin
        Load(R);
    end;

    local procedure LoadVar(var R: RecordRef)
    begin
        R.Open(50243);
        R.FindFirst();
    end;

    local procedure Touch(R: RecordRef)
    begin
        R.Open(50243);
    end;

    local procedure Find(R: RecordRef)
    begin
        R.FindFirst();
    end;

    local procedure Reassign(R: RecordRef)
    var Other: RecordRef;
    begin
        Other.Open(50243);
        R := Other;
        R.FindFirst();
    end;

    local procedure Reopen(R: RecordRef)
    begin
        R.Close();
        R.Open(50243);
        R.FindFirst();
    end;

    local procedure ClearReopen(R: RecordRef)
    begin
        Clear(R);
        R.Open(50243);
        R.FindFirst();
    end;

    local procedure SystemClearReopen(R: RecordRef)
    begin
        System.Clear(R);
        R.Open(50243);
        R.FindFirst();
    end;

    local procedure ReopenNoParens(R: RecordRef)
    begin
        R.Close;
        R.Open(50243);
        R.FindFirst();
    end;

    local procedure LoadRec(R: Record "R Entry")
    begin
        R.Get(1);
    end;

    local procedure LoadNever(R: RecordRef)
    begin
        if false then
            R.FindFirst();
    end;

    local procedure LoadCaseNever(R: RecordRef)
    begin
        if false then
            case true of
                R.FindFirst():
                    Message('found');
            end;
    end;

    local procedure Reopen()
    begin
        G.Close();
        G.Open(50243);
    end;

    local procedure Touch(R: RecordRef)
    begin
    end;

    local procedure OuterVar(R: RecordRef)
    begin
        ReplaceVar(R);
    end;

    local procedure ReplaceVar(var R: RecordRef)
    begin
        R.Close();
        R.Open(50243);
        R.FindFirst();
    end;

    local procedure OuterR(R: RecordRef)
    begin
        Reassign(R);
    end;

    local procedure LoadOtherClose(R: RecordRef)
    var Other: RecordRef;
    begin
        Other.Open(50243);
        Other.Close();
        R.Open(50243);
        R.FindFirst();
    end;

    local procedure LoadVarRebind(var R: RecordRef)
    begin
        R.Close();
        R.Open(50243);
        R.FindFirst();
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

/// DISCRIMINATION (2026-12-08, each break restored and green): `shares_argument` without its RecordRef arm
/// reports `ByValueRecordRefLoaded` and `ByValueRecordRefTwoHops` (and `gap_eng187_pin_today`'s
/// `ByValueRecordRef`); `shares_argument` true for every by-value parameter drops `ByValueRecordCopy`.
/// Fable r1 F1, `rebinds_record_ref` (BC P15f-h): always false drops `CalleeReopens` (and, once the
/// reassigning callee loads through `R`, `CalleeReassigns`); its assignment arm off drops `CalleeReassigns`;
/// its `Close` arm off drops `CalleeReopens`; its `Clear` arm off drops `CalleeClears`. (The "always false" run
/// predates `CalleeClears`.) A `Close` arm on record operations was dead (off with the call-site arm on: green;
/// the call-site arm alone off: red) and was deleted. Fable r2: `Clear` limited to bare calls drops
/// `CalleeSystemClears`; the `Close` arm off drops `CalleeReopens` and `CalleeClosesNoParens`.
/// sol r1 (2026-12-11, each break restored and green): `binding_source`'s `this.` refusal off drops
/// `ThisQualifiedArg` (1); the summary's `never_run_ids` replaced by an empty set drops `UnreachableFetch` (2);
/// `rebinds_record_ref`'s `var` hand-off arm off drops `NestedVarRebind` (3); `shares_argument`'s caller-side
/// rebind check off drops `CallerReopens` (4); the summary's own sharing gate off drops `OuterReassigns`; the
/// `Close` arm matching any receiver reports `LoadClosesOther`; the `p.is_var` fast path off reports
/// `VarRebinds` and `VarRecordRefLoaded` (the caller hands `RR` on by `var`, now a rebind). Fable narrow: the
/// `this.` refusal made unconditional (no shadow check) reports `ThisUnshadowed`; its test made blind to a
/// leading `(` again drops `ThisQualifiedParen`. sol r2: `shares_argument` sharing a global by value drops
/// `GlobalHelperReopens`; `record_loaded_by_call_before` crediting a call no path runs drops `DeadCallText`;
/// `never_run_ids` keeping an operation outside the tree live in dead code drops `DeadCaseLabel`. (sol r2's
/// named-return input has no row: neither d11 nor d21 judges a named return value, loaded or not.)
#[test]
fn a_by_value_record_ref_shares_the_callers_record() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e243e243-0000-4000-8000-000000000243","name":"E243","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    assert_eq!(
        reported(t.path(), "d11-modify-without-get"),
        set(&[
            "ByValueRecordCopy",
            "ByValueRecordRefNotLoaded",
            "CalleeClears",
            "CalleeClosesNoParens",
            "CalleeReassigns",
            "CalleeReopens",
            "CalleeSystemClears",
            "CallerReopens",
            "DeadCallText",
            "DeadCaseLabel",
            "GlobalHelperReopens",
            "NestedVarRebind",
            "OuterReassigns",
            "ThisQualifiedArg",
            "ThisQualifiedParen",
            "UnreachableFetch"
        ])
    );
}
