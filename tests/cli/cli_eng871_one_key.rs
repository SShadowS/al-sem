//! ENG-871: d10 says "the key the loop walks" only when one key is possible; else "a key the loop may
//! walk". Since ENG-939 a field of a key the loop cannot walk is no finding: `TwoKeys`, `SetAfter`,
//! `OtherTwoKeys`.

use std::process::Command;

const SOURCE: &str = r#"table 50875 "E871 Keys"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
        field(3; Status; Integer) { }
        field(4; Entry; Integer) { }
        field(5; Kind; Integer) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByStatus; Status, Amount) { }
        key(ByEntryKind; Entry, Kind) { }
        key(ByEntryAmount; Entry, Amount) { }
    }
}
codeunit 50876 "E871 One Key"
{
    procedure OneKey()
    var
        R: Record "E871 Keys";
    begin
        R.Reset();
        R.SetCurrentKey(Status);
        if R.FindSet() then
            repeat
                R.Amount := 1;
                R.Modify();
            until R.Next() = 0;
    end;

    procedure OneKeySetTwice(B: Boolean)
    var
        R: Record "E871 Keys";
    begin
        R.SetCurrentKey(Status);
        if B then
            R.SetCurrentKey(Status, Amount);
        if R.FindSet() then
            repeat
                R.Amount := 1;
                R.Modify();
            until R.Next() = 0;
    end;

    // Two keys start with Entry.
    procedure TwoKeys()
    var
        R: Record "E871 Keys";
    begin
        R.SetCurrentKey(Entry);
        if R.FindSet() then
            repeat
                R.Amount := 1;
                R.Modify();
            until R.Next() = 0;
    end;

    // The key with Status is set after the loop.
    procedure SetAfter()
    var
        R: Record "E871 Keys";
    begin
        if R.FindSet() then
            repeat
                R.Status := 1;
                R.Modify();
            until R.Next() = 0;
        R.SetCurrentKey(Status);
    end;

    procedure SetInBranch(B: Boolean)
    var
        R: Record "E871 Keys";
    begin
        if B then
            R.SetCurrentKey(Status);
        if R.FindSet() then
            repeat
                R.Status := 1;
                R.Modify();
            until R.Next() = 0;
    end;

    procedure ResetAfter(B: Boolean)
    var
        R: Record "E871 Keys";
    begin
        R.SetCurrentKey(Status);
        if B then
            R.Reset();
        if R.FindSet() then
            repeat
                R.Status := 1;
                R.Modify();
            until R.Next() = 0;
    end;

    procedure OtherOneKey()
    var
        R: Record "E871 Keys";
        S: Record "E871 Keys";
    begin
        R.SetCurrentKey(Status);
        if R.FindSet() then
            repeat
                S.Get(R."No.");
                S.Status := 9;
                S.Modify();
            until R.Next() = 0;
    end;

    procedure OtherSetInBranch(B: Boolean)
    var
        R: Record "E871 Keys";
        S: Record "E871 Keys";
    begin
        R.SetCurrentKey(Entry);
        if B then
            R.SetCurrentKey(Status);
        if R.FindSet() then
            repeat
                S.Get(R."No.");
                S.Status := 9;
                S.Modify();
            until R.Next() = 0;
    end;

    procedure OtherTwoKeys()
    var
        R: Record "E871 Keys";
        S: Record "E871 Keys";
    begin
        R.SetCurrentKey(Entry);
        if R.FindSet() then
            repeat
                S.Get(R."No.");
                S.Amount := 9;
                S.Modify();
            until R.Next() = 0;
    end;
}
"#;

#[test]
fn the_text_is_firm_only_for_one_possible_key() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e8040871-0000-4000-8000-0000000000da","name":"E871c","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("E871.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            "--detector",
            "d10-self-modifying-loop",
            "--format",
            "json",
        ])
        .arg(dir.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let mut got: Vec<(&str, &str)> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let text = f["rootCause"].as_str().unwrap();
            let says = [
                "a field of the key the loop walks: Next()",
                "a field of a key the loop may walk: if it walks that key, Next()",
                "a field of the key the loop over R walks",
                "a field of a key the loop over R may walk",
            ]
            .into_iter()
            .find(|t| text.contains(t))
            .unwrap_or("other");
            (text.split(' ').next().unwrap(), says)
        })
        .collect();
    got.sort_unstable();
    let firm = "a field of the key the loop walks: Next()";
    let may = "a field of a key the loop may walk: if it walks that key, Next()";
    assert_eq!(
        got,
        [
            ("OneKey", firm),
            ("OneKeySetTwice", firm),
            ("OtherOneKey", "a field of the key the loop over R walks"),
            (
                "OtherSetInBranch",
                "a field of a key the loop over R may walk",
            ),
            ("ResetAfter", may),
            ("SetInBranch", may),
        ]
    );
}
