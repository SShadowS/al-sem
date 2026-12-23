//! ENG-735: `RecRef.GetTable(R)` copies the loop's record and does not change its key (BC 28.4,
//! Linux and Windows Cronus: the eng735 and eng736 probes), so d10 judges such a loop by its key.
//! The copy still moves the loop's row when the RecordRef writes it (probe R1: 1501 iterations
//! over 300 rows), so a receiver that may write keeps the key unknown. The test asserts the exact
//! set of routines d10 fires on, with why.
//!
//! Discrimination (2026-12-21), each break alone, each restored and passing again:
//! - a whole record given to a platform method read as changed again (the ENG-735 arm off):
//!   fails `GetTableSafe` (it fires, `key?`) and `GetTableKeyWrite` (`key?` for `key`);
//! - the compiler's table not asked (`may_write_ref_arg` read as false): fails `SetTableBack`;
//! - the receiver's own writes not read: fails `GetTableThenModify`;
//! - a receiver that is no local read as local: fails `GetTableGlobal`;
//! - a receiver passed to a call not read: fails `GetTablePassed`;
//! - a receiver copied into another variable not read: fails `GetTableCopied`.

use std::process::Command;

/// The default d10 id and the opt-in ones for an unknown key (ENG-833) or unknown fields (ENG-994).
const DETECTOR: &str = "d10-self-modifying-loop,d10-key-unknown,d10-writes-unknown";

const SOURCE: &str = r#"table 50870 "G Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
        field(3; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
codeunit 50871 "G Loops"
{
    var
        GlobalRR: RecordRef;

    procedure Keep(var RR: RecordRef)
    begin
    end;

    // The copy alone: the key is known and Note is in no key.
    procedure GetTableSafe()
    var
        R: Record "G Row";
        RR: RecordRef;
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                RR.GetTable(R);
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // The copy alone, and a real key change through the loop's own record: judged by its key.
    procedure GetTableKeyWrite()
    var
        R: Record "G Row";
        RR: RecordRef;
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                RR.GetTable(R);
                R.Amount := R.Amount + 1;
                R.Modify();
            until R.Next() = 0;
    end;

    // SetTable writes the record: the compiler's table says so.
    procedure SetTableBack()
    var
        R: Record "G Row";
        RR: RecordRef;
    begin
        R.SetCurrentKey(Amount);
        RR.Open(50870);
        if R.FindSet(true) then
            repeat
                RR.SetTable(R);
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    procedure GetTableThenModify()
    var
        R: Record "G Row";
        RR: RecordRef;
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                RR.GetTable(R);
                RR.Modify();
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    procedure GetTableGlobal()
    var
        R: Record "G Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                GlobalRR.GetTable(R);
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    procedure GetTablePassed()
    var
        R: Record "G Row";
        RR: RecordRef;
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                RR.GetTable(R);
                Keep(RR);
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    procedure GetTableCopied()
    var
        R: Record "G Row";
        RR: RecordRef;
        RR2: RecordRef;
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                RR.GetTable(R);
                RR2 := RR;
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;
}
"#;

#[test]
fn gettable_copies_and_a_receiver_that_may_write_keeps_the_key_unknown() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7350735-0000-4000-8000-0000000000aa","name":"ENG735","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/g.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args(["--detector", DETECTOR, "--format", "json", "--scope", "all"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let mut got: Vec<(String, &str)> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let rc = f["rootCause"].as_str().unwrap();
            let why = if rc.contains("cannot see which key") {
                "key?"
            } else if rc.contains("a field of the key the loop walks")
                || rc.contains("a field of a key the loop may walk")
            {
                "key"
            } else {
                "other"
            };
            (
                rc.split_whitespace().next().unwrap_or_default().to_string(),
                why,
            )
        })
        .collect();
    got.sort();
    let mut want: Vec<(String, &str)> = [
        ("GetTableKeyWrite", "key"),
        ("SetTableBack", "key?"),
        ("GetTableThenModify", "key?"),
        ("GetTableGlobal", "key?"),
        ("GetTablePassed", "key?"),
        ("GetTableCopied", "key?"),
    ]
    .into_iter()
    .map(|(n, k)| (n.to_string(), k))
    .collect();
    want.sort();
    assert_eq!(got, want);
}
