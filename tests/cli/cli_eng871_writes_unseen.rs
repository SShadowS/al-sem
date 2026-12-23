//! ENG-871: d10 on another app's table. A write the engine read decides first; what is left only
//! because that app's triggers and subscribers are not seen has its own opt-in id.

use std::process::Command;

const ALL_IDS: &str =
    "d10-self-modifying-loop,d10-key-unknown,d10-writes-unseen,d10-writes-unknown";
const MORE: &str = "More fields may change: the engine cannot see this table's triggers and subscribers: the table belongs to another app.";

const DEP: &str = r#"table 70020 "E871 Other"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Note; Text[50]) { }
        field(3; Status; Integer) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByStatus; Status) { }
    }
}
"#;

const DEP_SYMBOLS: &str = r#"{"AppId":"e8040871-0000-4000-8000-0000000000cb","Name":"E871 Other App","Publisher":"t","Version":"1.0.0.0",
"Tables":[{"Id":70020,"Name":"E871 Other","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code[20]"}},{"Id":2,"Name":"Note","TypeDefinition":{"Name":"Text[50]"}},{"Id":3,"Name":"Status","TypeDefinition":{"Name":"Integer"}}],"Keys":[{"Name":"PK","FieldNames":["No."]},{"Name":"ByStatus","FieldNames":["Status"]}]}]}"#;

const SOURCE: &str = r#"table 50872 "E871 Own"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
    trigger OnModify()
    begin
        Tell();
    end;

    local procedure Tell()
    begin
    end;
}
codeunit 50873 "E871 Cases"
{
    // Only code of the other app may move the row.
    procedure Plain()
    var
        R: Record "E871 Other";
    begin
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Only a subscriber may move these two rows ([`VALIDATES`]).
    procedure StatusPlain()
    var
        R: Record "E871 Other";
    begin
        R.SetCurrentKey(Status);
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    procedure StatusDelete()
    var
        R: Record "E871 Other";
    begin
        R.SetCurrentKey(Status);
        if R.FindSet() then
            repeat
                R.Delete();
            until R.Next() = 0;
    end;

    // The write of the walked field is read before and after the operation whose code is not seen.
    procedure KeyFirst()
    var
        R: Record "E871 Other";
    begin
        R.SetCurrentKey(Status);
        if R.FindSet() then
            repeat
                R.Status := 1;
                R.Modify();
            until R.Next() = 0;
    end;

    procedure KeyByValidate()
    var
        R: Record "E871 Other";
    begin
        R.SetCurrentKey(Status);
        if R.FindSet() then
            repeat
                R.Validate(Note, 'x');
                R.Validate(Status, 1);
                R.Modify();
            until R.Next() = 0;
    end;

    procedure PrimaryKey()
    var
        R: Record "E871 Other";
    begin
        if R.FindSet() then
            repeat
                R."No." := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    procedure AllPlain()
    var
        R: Record "E871 Other";
    begin
        if R.FindSet() then
            repeat
                R.ModifyAll(Note, 'x');
            until R.Next() = 0;
    end;

    procedure AllFiltered()
    var
        R: Record "E871 Other";
    begin
        R.SetRange(Status, 0);
        if R.FindSet() then
            repeat
                R.ModifyAll(Status, 1);
            until R.Next() = 0;
    end;

    // A reset in the loop is a reason of its own, wherever it stands.
    procedure InitBefore()
    var
        R: Record "E871 Other";
    begin
        if R.FindSet() then
            repeat
                R.Init();
                R.Modify();
            until R.Next() = 0;
    end;

    procedure InitAfter()
    var
        R: Record "E871 Other";
    begin
        if R.FindSet() then
            repeat
                R.Modify();
                R.Init();
            until R.Next() = 0;
    end;

    // The key is not known either: that comes first.
    procedure CallersKey(var R: Record "E871 Other")
    begin
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // The workspace's own table: its trigger is seen, and makes a call.
    procedure OwnTable()
    var
        R: Record "E871 Own";
    begin
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify(true);
            until R.Next() = 0;
    end;
}
"#;

/// A workspace subscriber of the other app's event that makes a call: read, but it names no write.
const SUBSCRIBER: &str = r#"codeunit 50874 "E871 Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"E871 Other", 'OnBeforeModifyEvent', '', false, false)]
    local procedure OnBefore(var Rec: Record "E871 Other")
    begin
        Tell();
    end;

    local procedure Tell()
    begin
    end;
}
"#;

/// Workspace subscribers that validate the walked field.
const VALIDATES: &str = r#"codeunit 50874 "E871 Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"E871 Other", 'OnBeforeModifyEvent', '', false, false)]
    local procedure OnBeforeModify(var Rec: Record "E871 Other")
    begin
        Rec.Validate(Status, 1);
    end;

    [EventSubscriber(ObjectType::Table, Database::"E871 Other", 'OnBeforeDeleteEvent', '', false, false)]
    local procedure OnBeforeDelete(var Rec: Record "E871 Other")
    begin
        Rec.Validate(Status, 1);
    end;
}
"#;

fn analyze(extra_source: Option<&str>, detectors: &str) -> serde_json::Value {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e8040871-0000-4000-8000-0000000000ca","name":"E871b","publisher":"t","version":"1.0.0.0",
            "dependencies":[{"id":"e8040871-0000-4000-8000-0000000000cb","name":"E871 Other App","publisher":"t","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("E871.al"), SOURCE).unwrap();
    if let Some(s) = extra_source {
        std::fs::write(dir.path().join("Extra.al"), s).unwrap();
    }
    crate::symbol_app::write_source_app(
        &dir.path().join(".alpackages/t_E871 Other App_1.0.0.0.app"),
        "e8040871-0000-4000-8000-0000000000cb",
        "E871 Other App",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/Other.al", DEP)],
        "",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "--detector", detectors, "--format", "json"])
        .arg(dir.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

/// (routine, id without `d10-`, what the text says)
fn rows(v: &serde_json::Value) -> Vec<(String, String, &'static str)> {
    let mut got: Vec<_> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let text = f["rootCause"].as_str().unwrap();
            let says = [
                ("after changing Status, a field of the key", "Status"),
                ("after changing No., a primary key field", "No."),
                ("runs ModifyAll on Status", "ModifyAll Status"),
                ("which key the loop walks", "key"),
                ("the record is reset or copied in the loop", "reset"),
                ("a trigger or subscriber it runs makes calls", "calls"),
                (
                    "but other code may (a trigger or subscriber it runs changes the record beyond",
                    "beyond",
                ),
                (
                    "but other code may (the engine cannot see this table's",
                    "unseen",
                ),
            ]
            .into_iter()
            .find(|(t, _)| text.contains(t))
            .unwrap_or_else(|| panic!("{text}"))
            .1;
            // Only a finding that names a write says that there may be more.
            let names = ["Status", "No.", "ModifyAll Status"].contains(&says);
            assert_eq!(text.ends_with(MORE), names, "{text}");
            (
                text.split(' ').next().unwrap().to_string(),
                f["detector"].as_str().unwrap()["d10-".len()..].to_string(),
                says,
            )
        })
        .collect();
    got.sort();
    got
}

const DEFAULT: &str = "self-modifying-loop";
const UNSEEN: &str = "writes-unseen";

/// ENG-994. Break: `Risk::detector` without its `WritesUnknown` arm -> these three have the
/// default id, and the default run's line says 4.
const UNKNOWN: &str = "writes-unknown";

/// Every operation has one finding, under one of the four ids.
fn want() -> Vec<(String, String, &'static str)> {
    let mut want: Vec<_> = [
        ("Plain", UNSEEN, "unseen"),
        ("StatusPlain", UNSEEN, "unseen"),
        ("KeyFirst", DEFAULT, "Status"),
        ("KeyByValidate", DEFAULT, "Status"),
        ("KeyByValidate", DEFAULT, "Status"),
        ("KeyByValidate", DEFAULT, "Status"),
        ("PrimaryKey", DEFAULT, "No."),
        ("AllPlain", UNSEEN, "unseen"),
        ("AllFiltered", DEFAULT, "ModifyAll Status"),
        ("InitBefore", UNKNOWN, "reset"),
        ("InitAfter", UNKNOWN, "reset"),
        ("CallersKey", "key-unknown", "key"),
        ("OwnTable", UNKNOWN, "calls"),
    ]
    .into_iter()
    .map(|(r, d, s)| (r.to_string(), d.to_string(), s))
    .collect();
    want.sort();
    want
}

#[test]
fn a_write_that_was_read_decides_before_code_that_was_not() {
    assert_eq!(rows(&analyze(None, ALL_IDS)), want());
}

/// On another app's table only a write that was read keeps the default id. The text names the
/// workspace's own subscriber.
#[test]
fn a_subscriber_that_makes_calls_does_not_keep_the_default() {
    let mut want = want();
    for (_, _, says) in want.iter_mut().filter(|w| w.2 == "unseen") {
        *says = "calls";
    }
    want.sort();
    assert_eq!(rows(&analyze(Some(SUBSCRIBER), ALL_IDS)), want);
}

/// A subscriber's `Validate` is a write that was read: of the field, whatever else it runs.
#[test]
fn a_subscriber_that_validates_the_walked_field_keeps_the_default() {
    let mut want = want();
    want.retain(|(r, _, _)| r != "StatusPlain");
    for (_, _, says) in want.iter_mut().filter(|w| w.2 == "unseen") {
        *says = "beyond";
    }
    for r in ["StatusPlain", "StatusDelete"] {
        want.push((r.to_string(), DEFAULT.to_string(), "Status"));
    }
    want.sort();
    assert_eq!(rows(&analyze(Some(VALIDATES), ALL_IDS)), want);
}

#[test]
fn the_default_run_counts_each_id_it_left_out() {
    let v = analyze(None, "d10-self-modifying-loop");
    let text = v.to_string();
    assert!(
        text.contains(
            "7 writes to the row a loop stands on not reported, where rows may be skipped or \
             visited again: 1 where the engine cannot see which key the loop walks, or in which \
             direction (--detector d10-key-unknown lists them); 3 where the engine cannot see all \
             code that runs on the record's table, mostly another app's (--detector \
             d10-writes-unseen lists them); 3 where the engine cannot see which fields change \
             (--detector d10-writes-unknown lists them)."
        ),
        "{text}"
    );
    // With one of them on, only the others are left out.
    let text = analyze(None, "d10-self-modifying-loop,d10-key-unknown").to_string();
    assert!(
        text.contains("6 writes to the row a loop") && !text.contains("in which direction (--"),
        "{text}"
    );
}
