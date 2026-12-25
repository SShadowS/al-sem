//! ENG-1092 across apps: a dependency's `local` procedure inserts into its `var` parameter, and a
//! subscriber that exits first thing for a temporary record runs only when some caller hands it a stored
//! one. A caller in a dependency routine the workspace never reaches is not in the model.

use std::process::Command;

const GUID: &str = "10920000-0000-4000-8000-000000000001";

/// `prove Watch::Go may-commit`, where `other` is the body of the dependency's `Other` and `Go` runs
/// `calls`. Only the subscriber commits.
fn answer(other: &str, calls: &str) -> String {
    prove(["Watch::Go", "may-commit"], other, calls)
}

fn prove(ask: [&str; 2], other: &str, calls: &str) -> String {
    let lib = format!(
        r#"table 70200 "Row"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}
table 70201 "Log"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}
codeunit 70201 "Lister"
{{
    procedure Temporary()
    var
        TempRow: Record "Row" temporary;
        Log: Record "Log";
    begin
        Log.Insert();
        Fill(TempRow);
    end;

    procedure Itself()
    var
        TempRow: Record "Row" temporary;
        Log: Record "Log";
    begin
        Log.Insert();
        TempRow.Insert();
    end;

    procedure Other()
    var
        Row: Record "Row";
        TempRow: Record "Row" temporary;
    begin
        {other}
    end;

    local procedure Fill(var Row: Record "Row" temporary)
    begin
        Row.Insert();
    end;

    local procedure Quiet(var Row: Record "Row" temporary)
    begin
    end;
}}
"#
    );
    let t = tempfile::tempdir().unwrap();
    let field = r#"[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code"}}]"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70200,"Name":"Row","Fields":{field}}},{{"Id":70201,"Name":"Log","Fields":{field}}}],"Codeunits":[{{"Id":70201,"Name":"Lister","Methods":[{{"Name":"Temporary","Parameters":[]}},{{"Name":"Itself","Parameters":[]}},{{"Name":"Other","Parameters":[]}}]}}],"AppId":"{GUID}","Name":"Lib","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/probe_Lib_1.0.0.0.app"),
        GUID,
        "Lib",
        "1.0.0.0",
        &symbols,
        &[("src/Lib.al", &lib)],
        "",
    );
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"10920000-0000-4000-8000-0000000000aa","name":"Ws","publisher":"probe","version":"1.0.0.0","runtime":"13.0","dependencies":[{{"id":"{GUID}","name":"Lib","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    let ws = format!(
        r#"codeunit 50100 "Watch"
{{
    procedure Go()
    var
        L: Codeunit "Lister";
    begin
        {calls}
    end;

    [EventSubscriber(ObjectType::Table, Database::"Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsert(var Rec: Record "Row"; RunTrigger: Boolean)
    begin
        if Rec.IsTemporary() then
            exit;
        Commit();
    end;
}}
"#
    );
    std::fs::write(t.path().join("Ws.al"), ws).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(t.path())
        .args(ask)
        .args(["--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
    let r = &v["payload"]["result"];
    r["answer"].as_str().unwrap_or_else(|| panic!("{v}")).into()
}

/// Break: `callers_left_out` always empty fails the last row alone.
#[test]
fn a_left_out_caller_may_hand_over_a_stored_record() {
    let (one, both) = ("L.Temporary();", "L.Temporary(); L.Other();");
    assert_eq!(answer("Quiet(TempRow);", one), "no", "one caller");
    assert_eq!(answer("Fill(TempRow);", both), "no", "two, both temporary");
    assert_ne!(answer("Fill(Row);", both), "no", "one of them stored");
    assert_ne!(answer("Fill(Row);", one), "no", "that one not loaded");
}

/// The questions about a routine's callers walk another graph. Break: without `exits_for_its_record`, the
/// second answer is a firm `yes`, for a write no caller has pending when the subscriber does something.
#[test]
fn the_callers_of_the_subscriber_are_asked_the_same() {
    let ask = ["Watch::AfterInsert", "callers-have-pending-writes"];
    let answers = [
        ("Quiet(TempRow);", "L.Itself();"),
        ("Fill(TempRow);", "L.Temporary(); L.Other();"),
        ("Fill(Row);", "L.Temporary(); L.Other();"),
    ]
    .map(|(other, calls)| prove(ask, other, calls));
    assert_eq!(answers, ["unknown", "unknown", "yes"]);
}
