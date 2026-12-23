//! ENG-939: d10 watches the key the loop walks, not every key a `SetCurrentKey` in the routine could
//! select. As measured on BC 28.4 on Linux (engine notes, eng736/probe Q4 and eng939/probe).

use std::process::Command;

const SOURCE: &str = r#"table 50939 "E939 Row"
{
    fields
    {
        field(1; "No."; Integer) { }
        field(2; Amount; Integer) { }
        field(3; Note; Integer) { }
        field(4; Code; Integer) { }
        field(5; Kind; Integer) { }
        field(6; Extra; Integer) { }
        field(7; Status; Integer) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
        key(ByAmountNote; Amount, Note) { }
        key(ByCodeNote; Code, Note) { }
        key(ByCode; Code) { }
        key(ByStatus; Status) { }
    }
}

tableextension 50940 "E939 Row Ext" extends "E939 Row"
{
    keys
    {
        key(ExtAmountKind; Amount, Kind) { }
        key(ExtKindExtra; Kind, Extra) { }
    }
}

table 50942 "E939 Cond"
{
    fields
    {
        field(1; "No."; Integer) { }
        field(2; Amount; Integer) { }
        field(3; Note; Integer) { }
        field(7; Status; Integer) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
#if FEATURE
        key(Old; Note) { }
#endif
        key(ByAmountStatus; Amount, Status) { }
    }
}

table 50943 "E939 Cond Ext Base"
{
    fields
    {
        field(1; "No."; Integer) { }
        field(5; Kind; Integer) { }
        field(7; Status; Integer) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}

tableextension 50944 "E939 Cond Ext" extends "E939 Cond Ext Base"
{
    keys
    {
#if FEATURE
        key(ExtKindStatus; Kind, Status) { }
#endif
    }
}

codeunit 50941 "E939 Loops"
{
    // P1: the first declared key that starts with Amount is (Amount) alone.
    procedure ShortKeyFirst()
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Note := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // P2: here it is (Code, Note).
    procedure LongKeyFirst()
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Code);
        if R.FindSet() then
            repeat
                R.Note := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // E1: the table's own key comes before the extension's (Amount, Kind).
    procedure OwnKeyBeforeExtension()
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Kind := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // E2: no own key starts with Kind, so the extension's (Kind, Extra) is walked.
    procedure ExtensionKeyOnly()
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Kind);
        if R.FindSet() then
            repeat
                R.Extra := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    procedure SetAfterLoop()
    var
        R: Record "E939 Row";
    begin
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
        R.SetCurrentKey(Status);
    end;

    // W5: the outer loop's next pass walks it.
    procedure SetAfterLoopInOuter()
    var
        R: Record "E939 Row";
        i: Integer;
    begin
        for i := 1 to 2 do begin
            if R.FindSet() then
                repeat
                    R.Status := 9;
                    R.Modify();
                until R.Next() = 0;
            R.SetCurrentKey(Status);
        end;
    end;

    // The same, but each pass sets its own key first.
    procedure SetAfterLoopEachPassSets()
    var
        R: Record "E939 Row";
        i: Integer;
    begin
        for i := 1 to 2 do begin
            R.SetCurrentKey(Amount);
            if R.FindSet() then
                repeat
                    R.Status := 9;
                    R.Modify();
                until R.Next() = 0;
            R.SetCurrentKey(Status);
        end;
    end;

    // W3: the second key replaces the first.
    procedure SecondKeyReplaces()
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Status);
        if R.FindSet() then;
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    procedure SecondKeyInBranch(B: Boolean)
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Status);
        if B then
            R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // The break leaves without the `until`, so Status may stand.
    procedure SetInUntil(B: Boolean)
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Status);
        repeat
            if B then
                break;
        until R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // The condition runs before each pass, so every pass walks Amount.
    procedure SetInWhile()
    var
        R: Record "E939 Row";
    begin
        while R.SetCurrentKey(Amount) do begin
            if R.FindSet() then
                repeat
                    R.Status := 9;
                    R.Modify();
                until R.Next() = 0;
            R.SetCurrentKey(Status);
        end;
    end;

    // The bound runs once: the second pass walks Status.
    procedure SetInForBound()
    var
        R: Record "E939 Row";
        i: Integer;
    begin
        for i := 1 to (R.SetCurrentKey(Amount) ? 2 : 3) do begin
            if R.FindSet() then
                repeat
                    R.Status := 9;
                    R.Modify();
                until R.Next() = 0;
            R.SetCurrentKey(Status);
        end;
    end;

    // Only one arm of the ternary sets Amount.
    procedure SetInArm(B: Boolean)
    var
        R: Record "E939 Row";
        Done: Boolean;
    begin
        R.SetCurrentKey(Status);
        Done := B ? R.SetCurrentKey(Amount) : true;
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    procedure SetInArmArgument(B: Boolean)
    var
        R: Record "E939 Row";
        T: Text;
    begin
        R.SetCurrentKey(Status);
        T := B ? Format(R.SetCurrentKey(Amount)) : '';
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // The key that only some builds have is not the one walked.
    procedure OtherKeyInSomeBuild()
    var
        R: Record "E939 Cond";
    begin
        R.SetCurrentKey(Amount, Status);
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // Some build may have the extension's key (Kind, Status).
    procedure ExtensionKeyInSomeBuild()
    var
        R: Record "E939 Cond Ext Base";
    begin
        R.SetCurrentKey(Kind);
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // A later loop that does not hold this one brings no next pass.
    procedure SetBeforeOtherLoop()
    var
        R: Record "E939 Row";
        i: Integer;
        n: Integer;
    begin
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
        R.SetCurrentKey(Status);
        for i := 1 to 2 do
            n += i;
    end;

    // W4: Reset takes the key away.
    procedure ResetTakesKey()
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Status);
        R.Reset();
        if R.FindSet() then
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
    end;

    // W1: a key set after the find is the one Next() follows.
    procedure SetAfterFind()
    var
        R: Record "E939 Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then begin
            R.SetCurrentKey(Status);
            repeat
                R.Status := 9;
                R.Modify();
            until R.Next() = 0;
        end;
    end;
}
"#;

#[test]
fn only_a_field_of_the_key_the_loop_may_walk_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e8040939-0000-4000-8000-0000000000aa","name":"E939","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("E939.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            "--detector",
            "d10-self-modifying-loop,d10-key-unknown,d10-writes-unseen,d10-writes-unknown",
            "--format",
            "json",
        ])
        .arg(dir.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let mut got: Vec<(&str, &str, bool)> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let text = f["rootCause"].as_str().unwrap();
            (
                text.split(' ').next().unwrap(),
                f["detector"].as_str().unwrap(),
                text.contains("the key the loop walks"),
            )
        })
        .collect();
    got.sort_unstable();
    let d10 = "d10-self-modifying-loop";
    // The last column: exactly one key is possible, so the text is firm.
    assert_eq!(
        got,
        [
            ("ExtensionKeyInSomeBuild", "d10-key-unknown", false),
            ("ExtensionKeyOnly", d10, false),
            ("LongKeyFirst", d10, true),
            ("OtherKeyInSomeBuild", d10, true),
            ("SecondKeyInBranch", d10, false),
            ("SetAfterFind", d10, true),
            ("SetAfterLoopInOuter", d10, false),
            ("SetInArm", d10, false),
            ("SetInArmArgument", d10, false),
            ("SetInForBound", d10, false),
            ("SetInUntil", d10, false),
        ]
    );
}
