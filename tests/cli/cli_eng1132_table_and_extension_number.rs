//! ENG-1132: a table and a table extension are different kinds of objects, so one app may give both
//! the same number. In an app loaded without source the table then got the extension's fields.

use std::process::Command;

const CORE_GUID: &str = "51515151-0000-4000-8000-000000000051";

const SOURCE: &str = r#"table 50101 Log { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50100 C
{
    // `Row.Status` is a Text: the overload that writes runs.
    procedure Go()
    var
        X: Record Row;
    begin
        Post(X.Status);
    end;

    local procedure Post(V: Text)
    var
        L: Record Log;
    begin
        L.Insert();
    end;

    local procedure Post(V: Boolean)
    begin
    end;

    // `Row` has no field `Modify`: this is the record's own method.
    procedure Op()
    var
        X: Record Row;
    begin
        if X.Modify then;
    end;
}
"#;

/// `Core` holds table 50200 `Row` and a table extension with the number `ext_number`. The
/// extension's fields: a Boolean `Status`, and one named `Modify`.
fn symbols(ext_number: i64) -> String {
    format!(
        r#"{{"RuntimeVersion":"13.0",
"Tables":[{{"Id":50200,"Name":"Row","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}},{{"Id":2,"Name":"Status","TypeDefinition":{{"Name":"Text[50]"}}}}],"Keys":[{{"Name":"PK","FieldNames":["K"]}}]}}],
"TableExtensions":[{{"Id":{ext_number},"Name":"CustExt","TargetObject":"Customer","Fields":[{{"Id":50100,"Name":"Status","TypeDefinition":{{"Name":"Boolean"}}}},{{"Id":50101,"Name":"Modify","TypeDefinition":{{"Name":"Boolean"}}}}]}}],
"AppId":"{CORE_GUID}","Name":"Core","Publisher":"probe","Version":"1.0.0.0"}}"#
    )
}

fn workspace(ext_number: i64) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"00001132-0000-4000-8000-000000000001","name":"W1132","publisher":"t","version":"1.0.0.0","runtime":"13.0","dependencies":[{{"id":"{CORE_GUID}","name":"Core","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), SOURCE).unwrap();
    crate::symbol_app::write_symbol_app(
        &t.path().join(".alpackages/probe_Core_1.0.0.0.app"),
        CORE_GUID,
        "Core",
        "1.0.0.0",
        &symbols(ext_number),
    );
    t
}

/// The `answer:` line of `alsem prove <ws> <routine> <question>`.
fn prove(ws: &tempfile::TempDir, routine: &str, question: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(ws.path())
        .args([routine, question, "--format", "human", "--deterministic"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("utf-8")
        .lines()
        .find(|l| l.starts_with("answer:"))
        .unwrap_or_default()
        .to_string()
}

/// The table's own fields pick the overload and tell a field from a record method, whatever the
/// extension's number. The second row (another number) is the control: it was right before.
/// Break (2026-12-26): find the fields by number alone in `abi_table_fields` -> both answers of the
/// first row are `no`. Fails; restored, it passes.
#[test]
fn a_symbol_table_keeps_its_own_fields_beside_an_extension_of_its_number() {
    let mut wrong = Vec::new();
    for ext_number in [50200, 50201] {
        let ws = workspace(ext_number);
        for (routine, question) in [("C.Go", "writes-table:Log"), ("C.Op", "writes-table:Row")] {
            let a = prove(&ws, routine, question);
            if !a.starts_with("answer: yes") {
                wrong.push(format!("{ext_number} {routine} {question}: {a}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
