//! ENG-604: a field named `"Qty ""A"""` lost its own `OnValidate` trigger, so
//! `prove … may-commit` on `R.Validate("Qty ""A""", 1)` answered a definite
//! `no`. The validate side read `""` as `"` (the field's real name, `Qty "A"`,
//! as alc names it), while the trigger's member key kept the IR's `""`.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50800 "F Log"
{
    fields
    {
        field(1; A; Integer) { }
        field(2; "Qty ""A"""; Integer) { trigger OnValidate() begin Commit(); end; }
        field(3; B; Integer) { trigger OnValidate() begin Commit(); end; }
        field(4; "Qty ""C"""; Integer) { }
        field(5; "Qty ""D"""; Integer) { }
        field(6; "Q""""E"; Integer) { }
    }
    keys { key(PK; A) { } }
}
codeunit 50802 "F Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"F Log", 'OnAfterValidateEvent', 'Qty "D"', false, false)]
    local procedure QtyDAfterValidate(var Rec: Record "F Log")
    begin
        Commit();
    end;
    [EventSubscriber(ObjectType::Table, Database::"F Log", 'OnAfterValidateEvent', 'Q""E', false, false)]
    local procedure QEAfterValidate(var Rec: Record "F Log")
    begin
        Commit();
    end;
}
codeunit 50801 "F Root"
{
    procedure ValQuoted()
    var R: Record "F Log";
    begin
        R.Validate("Qty ""A""", 1);
    end;
    procedure ValB()
    var R: Record "F Log";
    begin
        R.Validate(B, 1);
    end;
    procedure ValFieldRef()
    var
        R: Record "F Log";
        RRef: RecordRef;
        FRef: FieldRef;
    begin
        RRef.GetTable(R);
        FRef := RRef.Field(R.FieldNo("Qty ""A"""));
        FRef.Validate(1);
    end;
    procedure ValQuotedNoTrigger()
    var R: Record "F Log";
    begin
        R.Validate("Qty ""C""", 1);
    end;
    procedure ValFieldRefTwoQuotes()
    var
        R: Record "F Log";
        RRef: RecordRef;
        FRef: FieldRef;
    begin
        RRef.GetTable(R);
        FRef := RRef.Field(R.FieldNo("Q""""E"));
        FRef.Validate(1);
    end;
    procedure ValQuotedSubscriber()
    var R: Record "F Log";
    begin
        R.Validate("Qty ""D""", 1);
    end;
}
"#;

fn alsem(cwd: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap()
}

fn json(out: &std::process::Output, args: &str) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// The quoted field's own trigger commits: `yes`, as for the plain field B,
/// whether `Validate` names the field or a FieldRef bound by `FieldNo` does.
/// A quoted field with no trigger stays `no`, so the match is the field's own,
/// not any quoted name. A quoted field with no trigger whose
/// `OnAfterValidateEvent` subscriber (element `'Qty "D"'`) commits is `yes`. A
/// FieldRef on a field whose real name holds `""` (`"Q""""E"`, element
/// `'Q""E'`; alc compiles it) reaches its committing subscriber: the field is
/// read once.
///
/// DISCRIMINATION (2026-12-16): `applicability::is_member_named` comparing the
/// member as the IR spells it (no unescape) fails the `ValQuoted` row (`no`).
/// DISCRIMINATION (2026-12-16): `full.rs` giving `Decided.field` unescaped
/// (the model then reads it a second time) fails the `ValFieldRefTwoQuotes` row.
#[test]
fn a_quoted_field_keeps_its_own_validate_trigger() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"58358358-0000-4000-8000-000000000604","name":"F","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let inv = json(
        &alsem(
            t.path(),
            &["fingerprint", "ws", "--inventory-only", "--format", "json"],
        ),
        "fingerprint",
    );
    let id_of = |name: &str| -> String {
        inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let answer = |routine: &str| -> String {
        let out = alsem(
            t.path(),
            &[
                "prove",
                "ws",
                &id_of(routine),
                "may-commit",
                "--deterministic",
            ],
        );
        json(&out, routine)["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };

    assert_eq!(
        answer("ValB"),
        "yes",
        "precondition: a plain field's trigger"
    );
    assert_eq!(answer("ValQuoted"), "yes");
    assert_eq!(answer("ValFieldRef"), "yes");
    assert_eq!(answer("ValQuotedNoTrigger"), "no");
    assert_eq!(answer("ValQuotedSubscriber"), "yes");
    assert_eq!(answer("ValFieldRefTwoQuotes"), "yes");
}
