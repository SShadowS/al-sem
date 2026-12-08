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

/// DISCRIMINATION (2026-12-08, each break restored and green): `shares_argument` without its RecordRef arm
/// reports `ByValueRecordRefLoaded` and `ByValueRecordRefTwoHops` (and `gap_eng187_pin_today`'s
/// `ByValueRecordRef`); `shares_argument` true for every by-value parameter drops `ByValueRecordCopy`.
/// Fable r1 F1, `rebinds_record_ref` (BC P15f-h): always false drops `CalleeReopens` (and, once the
/// reassigning callee loads through `R`, `CalleeReassigns`); its assignment arm off drops `CalleeReassigns`;
/// its `Close` arm off drops `CalleeReopens`; its `Clear` arm off drops `CalleeClears`. (The "always false" run
/// predates `CalleeClears`.) A `Close` arm on record operations was dead (off with the call-site arm on: green;
/// the call-site arm alone off: red) and was deleted. Fable r2: `Clear` limited to bare calls drops
/// `CalleeSystemClears`; the `Close` arm off drops `CalleeReopens` and `CalleeClosesNoParens`.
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
            "CalleeSystemClears"
        ])
    );
}
