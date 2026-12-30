//! G20: `alsem prove … throws-error` sees implicit runtime errors.
//!
//! A record lookup whose Boolean is discarded raises an error when no record
//! matches, and `TestField` / `FieldError` raise one when they fail. For a
//! routine with only such a statement (`T.Get('A');`), `throws-error` answered
//! `no` with no evidence. They are now `error-implicit` facts
//! (`ERROR_IMPLICIT` effects), counted by `throws-error` only: the ordering
//! engine and the detectors keep reading `error-throw` as an explicit `Error`.
//!
//! Each routine of one temp workspace is asked through the real binary. The
//! guarded forms are controls.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50180 "G20 T"
{
    fields { field(1; Code; Code[20]) { } field(2; Name; Text[50]) { } }
    keys { key(PK; Code) { } }
}
codeunit 50181 "G20 Errors"
{
    procedure UnguardedGet()
    var
        T: Record "G20 T";
    begin
        T.Get('A');
    end;

    procedure UnguardedFindSet()
    var
        T: Record "G20 T";
    begin
        T.FindSet();
    end;

    procedure TestFieldCall()
    var
        T: Record "G20 T";
    begin
        T.TestField(Name);
    end;

    procedure FieldErrorCall()
    var
        T: Record "G20 T";
    begin
        T.FieldError(Name);
    end;

    procedure GuardedGet(): Boolean
    var
        T: Record "G20 T";
    begin
        if T.Get('A') then
            exit(true);
        exit(false);
    end;

    procedure GuardedFindSet()
    var
        T: Record "G20 T";
    begin
        if T.FindSet() then
            repeat
            until T.Next() = 0;
    end;

    procedure HttpGet()
    var
        Client: HttpClient;
        Response: HttpResponseMessage;
    begin
        Client.Get('https://example.com', Response);
    end;

    // G50: a discarded Boolean result: a failed parse raises an error.
    procedure EvaluateStatement(VersionText: Text): Integer
    var
        Major: Integer;
    begin
        Evaluate(Major, VersionText);
        exit(Major);
    end;

    procedure EvaluateChecked(VersionText: Text): Integer
    var
        Major: Integer;
    begin
        if Evaluate(Major, VersionText) then
            exit(Major);
    end;

    procedure ReadJsonStatement(JsonText: Text)
    var
        Json: JsonObject;
    begin
        Json.ReadFrom(JsonText);
    end;

    // G52: an Evaluate that provably cannot fail raises nothing: the text is
    // constant (no translation changes it) and parses for the target's type.
    procedure EvaluateLockedGuidLabel(): Guid
    var
        Id: Guid;
        IdTok: Label '{457b9abe-1a23-4971-b2eb-7ec91a699cb1}', Locked = true;
    begin
        Evaluate(Id, IdTok);
        exit(Id);
    end;

    procedure EvaluateGuidLiteral(): Guid
    var
        Id: Guid;
    begin
        Evaluate(Id, '{457B9ABE-1A23-4971-B2EB-7EC91A699CB1}');
        exit(Id);
    end;

    procedure EvaluateIntegerLiteral(): Integer
    var
        N: Integer;
    begin
        Evaluate(N, '-42');
        exit(N);
    end;

    // G52 controls: each may fail, or nothing proves it cannot.
    // A global label: another `#if` arm may declare it with another text, and
    // nothing here counts the global's declarations.
    procedure EvaluateGlobalLockedInteger(): Integer
    var
        N: Integer;
    begin
        Evaluate(N, SevenTok);
        exit(N);
    end;

    // A global target declared Guid in one arm and Integer in the other.
    procedure EvaluateIntoPreprocGlobal()
    begin
        Evaluate(PreprocId, '{457b9abe-1a23-4971-b2eb-7ec91a699cb1}');
    end;

    // A locked local declared in one arm only: in the other arm the name is
    // the unlocked global label below.
    procedure EvaluateLocalInOneArm(): Guid
    var
        Id: Guid;
#if CLEAN99
        ShadowTok: Label '{457b9abe-1a23-4971-b2eb-7ec91a699cb1}', Locked = true;
#endif
    begin
        Evaluate(Id, ShadowTok);
        exit(Id);
    end;

    procedure EvaluateUnlockedGuidLabel(): Guid
    var
        Id: Guid;
        IdTxt: Label '{457b9abe-1a23-4971-b2eb-7ec91a699cb1}';
    begin
        Evaluate(Id, IdTxt);
        exit(Id);
    end;

    procedure EvaluateLockedTextIntoGuid(): Guid
    var
        Id: Guid;
        IdTok: Label 'not-a-guid', Locked = true;
    begin
        Evaluate(Id, IdTok);
        exit(Id);
    end;

    procedure EvaluateUnbracedGuid(): Guid
    var
        Id: Guid;
    begin
        Evaluate(Id, '457b9abe-1a23-4971-b2eb-7ec91a699cb1');
        exit(Id);
    end;

    procedure EvaluateIntegerOverflow(): Integer
    var
        N: Integer;
    begin
        Evaluate(N, '99999999999');
        exit(N);
    end;

    procedure EvaluateDateLiteral(): Date
    var
        D: Date;
    begin
        Evaluate(D, '2020-01-01');
        exit(D);
    end;

    procedure EvaluatePreprocLabel(): Guid
    var
        Id: Guid;
#if CLEAN99
        IdTok: Label '{457b9abe-1a23-4971-b2eb-7ec91a699cb1}', Locked = true;
#else
        IdTok: Label 'not-a-guid', Locked = true;
#endif
    begin
        Evaluate(Id, IdTok);
        exit(Id);
    end;

    var
        SevenTok: Label '7', Locked = true;
        ShadowTok: Label '{457b9abe-1a23-4971-b2eb-7ec91a699cb1}';
#if CLEAN99
        PreprocId: Guid;
#else
        PreprocId: Integer;
#endif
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

/// The record writes and `Find` in statement position, as `Get` above: AL's
/// `[Ok :=] Rec.Modify()` raises an error when it fails and its Boolean is
/// not consumed. The field trigger's bare `Modify();` is the same write on the
/// implicit `Rec`: it raises an error too, though it names no record.
const WRITES_SOURCE: &str = r#"table 50190 "G20W T"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Name; Text[50])
        {
            trigger OnValidate()
            begin
                Modify();
            end;
        }
    }
    keys { key(PK; Code) { } }
}
codeunit 50191 "G20W Writes"
{
    procedure UnguardedInsert()
    var
        T: Record "G20W T";
    begin
        T.Insert();
    end;

    procedure UnguardedModify()
    var
        T: Record "G20W T";
    begin
        T.Modify(true);
    end;

    procedure UnguardedDelete()
    var
        T: Record "G20W T";
    begin
        T.Delete();
    end;

    procedure UnguardedRename()
    var
        T: Record "G20W T";
    begin
        T.Rename('B');
    end;

    procedure UnguardedFind()
    var
        T: Record "G20W T";
    begin
        T.Find('-');
    end;

    procedure GuardedInsert(): Boolean
    var
        T: Record "G20W T";
    begin
        exit(T.Insert());
    end;

    procedure GuardedModify()
    var
        T: Record "G20W T";
    begin
        if not T.Modify() then
            exit;
    end;

    procedure AssignedDelete()
    var
        T: Record "G20W T";
        Ok: Boolean;
    begin
        Ok := T.Delete();
    end;

    procedure StatementSetOps()
    var
        T: Record "G20W T";
    begin
        T.DeleteAll();
        T.ModifyAll(Name, 'X');
        T.Init();
    end;
}
"#;

#[test]
fn throws_error_sees_statement_record_writes() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"20202020-0000-4000-8000-000000000021","name":"G20W","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/Writes.al"), WRITES_SOURCE).unwrap();

    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id_of = |name: &str| -> String {
        inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: routine {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let prove = |name: &str| -> serde_json::Value {
        alsem(
            t.path(),
            &[
                "prove",
                "ws",
                &id_of(name),
                "throws-error",
                "--deterministic",
            ],
        )["payload"]["result"]
            .clone()
    };

    for (routine, excerpt) in [
        // A bare op on the implicit record is named for `Rec`.
        ("OnValidate", "Rec.Modify"),
        ("UnguardedInsert", "T.Insert"),
        ("UnguardedModify", "T.Modify"),
        ("UnguardedDelete", "T.Delete"),
        ("UnguardedRename", "T.Rename"),
        ("UnguardedFind", "T.Find"),
    ] {
        let r = prove(routine);
        assert_eq!(r["answer"], "yes", "{routine}: {r}");
        let evidence: Vec<(&str, &str)> = r["evidence"]
            .as_array()
            .unwrap_or_else(|| panic!("{routine}: no evidence: {r}"))
            .iter()
            .map(|e| {
                (
                    e["type"].as_str().unwrap_or(""),
                    e["evidence"]["excerpt"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert!(
            evidence
                .iter()
                .any(|(t, x)| *t == "ERROR_IMPLICIT" && x.starts_with(excerpt)),
            "{routine}: the evidence must be an ERROR_IMPLICIT at {excerpt:?}: {evidence:?}"
        );
    }
    for routine in [
        "GuardedInsert",
        "GuardedModify",
        "AssignedDelete",
        "StatementSetOps",
    ] {
        let r = prove(routine);
        assert_eq!(r["answer"], "no", "{routine} raises no implicit error: {r}");
    }
}

#[test]
fn throws_error_sees_implicit_runtime_errors() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"20202020-0000-4000-8000-000000000020","name":"G20","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/Errors.al"), SOURCE).unwrap();

    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id_of = |name: &str| -> String {
        inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: routine {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let prove = |name: &str| -> serde_json::Value {
        alsem(
            t.path(),
            &[
                "prove",
                "ws",
                &id_of(name),
                "throws-error",
                "--deterministic",
            ],
        )["payload"]["result"]
            .clone()
    };

    for (routine, excerpt) in [
        ("UnguardedGet", "T.Get"),
        ("UnguardedFindSet", "T.FindSet"),
        ("TestFieldCall", "T.TestField"),
        ("FieldErrorCall", "T.FieldError"),
        ("EvaluateStatement", "Evaluate"),
        ("ReadJsonStatement", "Json.ReadFrom"),
        // ENG-345: no network, and the result is discarded (measured on BC 28.4).
        ("HttpGet", "Client.Get"),
        ("EvaluateUnlockedGuidLabel", "Evaluate"),
        ("EvaluateLockedTextIntoGuid", "Evaluate"),
        ("EvaluateUnbracedGuid", "Evaluate"),
        ("EvaluateIntegerOverflow", "Evaluate"),
        ("EvaluateDateLiteral", "Evaluate"),
        ("EvaluatePreprocLabel", "Evaluate"),
        ("EvaluateGlobalLockedInteger", "Evaluate"),
        ("EvaluateIntoPreprocGlobal", "Evaluate"),
        ("EvaluateLocalInOneArm", "Evaluate"),
    ] {
        let r = prove(routine);
        assert_eq!(r["answer"], "yes", "{routine}: {r}");
        let evidence: Vec<(&str, &str)> = r["evidence"]
            .as_array()
            .unwrap_or_else(|| panic!("{routine}: no evidence: {r}"))
            .iter()
            .map(|e| {
                (
                    e["type"].as_str().unwrap_or(""),
                    e["evidence"]["excerpt"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert!(
            evidence
                .iter()
                .any(|(t, x)| *t == "ERROR_IMPLICIT" && x.starts_with(excerpt)),
            "{routine}: the evidence must be an ERROR_IMPLICIT at {excerpt:?}: {evidence:?}"
        );
    }
    for routine in [
        "GuardedGet",
        "GuardedFindSet",
        "EvaluateChecked",
        "EvaluateLockedGuidLabel",
        "EvaluateGuidLiteral",
        "EvaluateIntegerLiteral",
    ] {
        let r = prove(routine);
        assert_eq!(r["answer"], "no", "{routine} raises no implicit error: {r}");
    }
}
