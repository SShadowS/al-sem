//! ENG-750: a dependency table known only from symbols gets its keys in the model, so d42 drops
//! its primary-key fields from what a callee needs loaded (they are always loaded), as it does for
//! a workspace table. Before, a symbol-only table had no keys: a callee reading the PK made d42
//! fire on a narrow that already sufficed.
//!
//! It also pins the narrow/required comparison on normalized names: a quoted `SetLoadFields`
//! argument covers the same field the callee reads unquoted (every quoted field read as missing
//! before, which was the live-workspace false positive).
//!
//! One workspace; each caller of codeunit "D42 Dep" is one row. The test asserts the exact set of
//! callers d42 fires on, each with the fields it names as missing.

use std::collections::BTreeSet;
use std::process::Command;

const DEP: &str = "e7500750-0000-4000-8000-00000000000a";

const SOURCE: &str = r#"codeunit 50750 "D42 Dep"
{
    // NOT FLAGGED: the callee reads Name and the primary key "No.", which is always loaded.
    procedure NarrowCoversNonKey()
    var
        R: Record "Dep Cust";
    begin
        R.SetLoadFields(Name);
        R.FindFirst();
        ReadsNameAndNo(R);
    end;

    // FLAGGED: the callee also reads Address, which the narrow leaves out.
    procedure NarrowMissesAddress()
    var
        R: Record "Dep Cust";
    begin
        R.SetLoadFields(Name);
        R.FindFirst();
        ReadsNameNoAddress(R);
    end;

    // NOT FLAGGED: the narrow names a quoted field ("Send Code") that the callee reads; the
    // quotes must not make it look missing (the live-workspace false positive).
    procedure NarrowQuotedCovers()
    var
        R: Record "Dep Cust";
    begin
        R.SetLoadFields("Send Code");
        R.FindFirst();
        ReadsSendCode(R);
    end;

    // FLAGGED: the quoted narrow covers "Send Code" but the callee also reads Address.
    procedure NarrowQuotedMisses()
    var
        R: Record "Dep Cust";
    begin
        R.SetLoadFields("Send Code");
        R.FindFirst();
        ReadsSendCodeAddress(R);
    end;

    // NOT FLAGGED: a field whose name holds a quote ("" in source, one " in the symbols): the
    // narrow and the callee name the same field once both read "" as ".
    procedure NarrowEscapedCovers()
    var
        R: Record "Dep Cust";
    begin
        R.SetLoadFields("Ship ""A""");
        R.FindFirst();
        ReadsShipA(R);
    end;

    local procedure ReadsShipA(var C: Record "Dep Cust")
    begin
        Message(C."Ship ""A""" + C."No.");
    end;

    local procedure ReadsSendCode(var C: Record "Dep Cust")
    begin
        Message(C."Send Code" + C."No.");
    end;

    local procedure ReadsSendCodeAddress(var C: Record "Dep Cust")
    begin
        Message(C."Send Code" + C.Address);
    end;

    local procedure ReadsNameAndNo(var C: Record "Dep Cust")
    begin
        Message(C.Name + C."No.");
    end;

    local procedure ReadsNameNoAddress(var C: Record "Dep Cust")
    begin
        Message(C.Name + C."No." + C.Address);
    end;
}
"#;

/// The symbol-only dependency: table "Dep Cust" with its primary key on "No." (enabled), a
/// disabled key, and a secondary key.
fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e7500750-0000-4000-8000-0000000000aa","name":"ENG750","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{DEP}","name":"DepCust750","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/d.al"), SOURCE).unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70750,"Name":"Dep Cust","Fields":[{{"Id":1,"Name":"No.","TypeDefinition":{{"Name":"Code"}}}},{{"Id":2,"Name":"Name","TypeDefinition":{{"Name":"Text"}}}},{{"Id":3,"Name":"Address","TypeDefinition":{{"Name":"Text"}}}},{{"Id":4,"Name":"Send Code","TypeDefinition":{{"Name":"Code"}}}},{{"Id":5,"Name":"Ship \"A\"","TypeDefinition":{{"Name":"Code"}}}}],"Keys":[{{"Name":"Key1","FieldNames":["No."]}},{{"Name":"Key2","FieldNames":["Address"],"Properties":[{{"Name":"Enabled","Value":"0"}}]}},{{"Name":"Key3","FieldNames":["Name"]}}]}}],"AppId":"{DEP}","Name":"DepCust750","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/probe_DepCust750_1.0.0.0.app"),
        DEP,
        "DepCust750",
        "1.0.0.0",
        &symbols,
    );
    t
}

/// Each caller d42 fires on (its finding text starts with the routine's name), with the fields
/// it names as missing (the text between "which reads " and " —").
fn firing(ws: &std::path::Path) -> BTreeSet<(String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(ws)
        .args([
            "--detector",
            "d42-cross-call-wrong-setloadfields",
            "--format",
            "json",
            "--scope",
            "all",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let mut got = BTreeSet::new();
    let mut stack = vec![&v];
    while let Some(x) = stack.pop() {
        match x {
            serde_json::Value::Object(m) => {
                if m.get("detector").and_then(|d| d.as_str())
                    == Some("d42-cross-call-wrong-setloadfields")
                    && let Some(rc) = m.get("rootCause").and_then(|r| r.as_str())
                {
                    let missing = rc
                        .split_once("which reads ")
                        .and_then(|(_, rest)| rest.split_once(" —"))
                        .map(|(m, _)| m.to_string())
                        .unwrap_or_default();
                    got.insert((
                        rc.split_whitespace().next().unwrap_or_default().to_string(),
                        missing,
                    ));
                }
                stack.extend(m.values());
            }
            serde_json::Value::Array(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    got
}

/// ENG-750: the symbol table's primary key "No." is excluded from what the callee needs, so only
/// the caller whose callee reads a third field (Address) fires, naming Address alone.
#[test]
fn d42_excludes_a_symbol_only_tables_primary_key() {
    let t = workspace();
    let want: BTreeSet<(String, String)> = BTreeSet::from([
        ("NarrowMissesAddress".to_string(), "Address".to_string()),
        ("NarrowQuotedMisses".to_string(), "Address".to_string()),
    ]);
    assert_eq!(firing(t.path()), want);
}
