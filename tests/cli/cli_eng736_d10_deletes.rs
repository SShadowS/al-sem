//! ENG-736: a loop that only reads and deletes a routine's own local record is safe whatever key it
//! walks (S4, T10); a `Delete`'s own triggers and subscribers (D1, D4, D5), a change between the
//! retrieval and the loop (D8), and a record name quoted in one place only are seen. Measured on
//! BC 28.4: /work/.al-sem/engine-notes/eng736/probe/RESULTS.md.
//!
//! One workspace; each routine of codeunit "N Loops" is one row. The test asserts the exact set of
//! routines d10 fires on, each with why, and the skip counters.

use std::process::Command;

const DETECTOR: &str = "d10-self-modifying-loop";

const SOURCE: &str = r#"table 50850 "N Row"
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

    procedure RaiseAmount()
    begin
        Amount := Amount + 1000;
    end;
}
// Its key names a field the table does not have: the walked key is never known.
table 50858 "N Bad Key"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "Missing No.") { Clustered = true; }
    }
}
// OnDelete writes a field of the key.
table 50851 "N Del"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }

    trigger OnDelete()
    begin
        Amount := Amount + 1000;
    end;
}
// A delete subscriber writes a field of the key.
table 50852 "N Sub"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
// OnDelete does more than the engine reads of it.
table 50853 "N Del Calls"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }

    trigger OnDelete()
    begin
        Other();
    end;

    local procedure Other()
    begin
    end;
}
// OnDelete writes a field of the key, and then does more.
table 50854 "N Del Both"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }

    trigger OnDelete()
    begin
        Amount := Amount + 1000;
        Other();
    end;

    local procedure Other()
    begin
    end;
}
// Its delete subscriber takes the record by value.
table 50857 "N Val"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
codeunit 50855 "N Subscriber"
{
    [EventSubscriber(ObjectType::Table, Database::"N Val", 'OnBeforeDeleteEvent', '', false, false)]
    local procedure OnBeforeDeleteVal(Rec: Record "N Val")
    begin
        Rec.Amount := Rec.Amount + 1000;
    end;

    [EventSubscriber(ObjectType::Table, Database::"N Sub", 'OnBeforeDeleteEvent', '', false, false)]
    local procedure OnBeforeDelete(var Rec: Record "N Sub")
    begin
        Rec.Amount := Rec.Amount + 1000;
    end;
}
codeunit 50856 "N Loops"
{
    var
        G: Record "N Row";

    // ---- must NOT fire ----

    // The key comes from a helper: not known, and not needed.
    procedure HelperKeyDelete()
    var
        R: Record "N Row";
    begin
        SetKey(R);
        R.SetRange(Note, 'old');
        if R.FindSet(true) then
            repeat
                R.Delete();
            until R.Next() = 0;
    end;

    // The key comes from another record.
    procedure CopiedKeyDelete(var Other: Record "N Row")
    var
        R: Record "N Row";
    begin
        R.Copy(Other);
        if not R.FindSet(true) then
            exit;
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    procedure QuotedDelete()
    var
        "Cust Rec": Record "N Row";
    begin
        SetKey("Cust Rec");
        if "Cust Rec".FindSet(true) then
            repeat
                "Cust Rec".Delete();
            until "Cust Rec".Next() = 0;
    end;

    // Changed, then read again before the loop: the change is gone.
    procedure RetrievedAgain()
    var
        R: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        R.FindFirst();
        R.Amount := R.Amount + 1000;
        if R.FindSet(true) then
            repeat
                R.Delete();
            until R.Next() = 0;
    end;

    // Changed, then put back.
    procedure Restored()
    var
        R: Record "N Row";
        Saved: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        R.FindSet(true);
        Saved := R;
        R.Amount := R.Amount + 1000;
        R := Saved;
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    // A field of another record has the variable's name.
    procedure SameNameAsField(var Other: Record "N Row")
    var
        Note: Record "N Row";
    begin
        SetKey(Note);
        Note.FindSet(true);
        Other.Note := 'x';
        repeat
            Note.Delete();
        until Note.Next() = 0;
    end;

    // The path that changes the record never reaches the loop.
    procedure ChangedThenExit()
    var
        R: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        if not R.FindSet(true) then begin
            R.Amount := 0;
            R.Insert();
            exit;
        end;
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    procedure ChangedInCaseThenExit(Stop: Boolean)
    var
        R: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        R.FindSet(true);
        case Stop of
            true:
                begin
                    R.Amount := 0;
                    exit;
                end;
        end;
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    // D3: no trigger runs.
    procedure DeleteWithoutTrigger()
    var
        D: Record "N Del";
    begin
        D.SetCurrentKey(Amount);
        if D.FindSet(true) then
            repeat
                D.Delete(false);
            until D.Next() = 0;
    end;

    // The subscriber changes its own copy.
    procedure ByValueSubscriber()
    var
        V: Record "N Val";
    begin
        V.SetCurrentKey(Amount);
        if V.FindSet(true) then
            repeat
                V.Delete();
            until V.Next() = 0;
    end;

    // Quiet, but what OnDelete's own call does is not read: deleteCodeUnread.
    procedure DeleteCallsOn()
    var
        D: Record "N Del Calls";
    begin
        if D.FindSet(true) then
            repeat
                D.Delete(true);
            until D.Next() = 0;
    end;

    // ---- must fire ----

    // Code that is not given a global, or a parameter, may still change it.
    procedure GlobalDelete()
    begin
        if G.FindSet(true) then
            repeat
                G.Delete();
            until G.Next() = 0;
    end;

    procedure ParamDelete(var R: Record "N Row")
    begin
        if R.FindSet(true) then
            repeat
                R.Delete();
            until R.Next() = 0;
    end;

    procedure TriggerKey()
    var
        D: Record "N Del";
    begin
        D.SetCurrentKey(Amount);
        if D.FindSet(true) then
            repeat
                D.Delete(true);
            until D.Next() = 0;
    end;

    procedure SubscriberKey()
    var
        S: Record "N Sub";
    begin
        S.SetCurrentKey(Amount);
        if S.FindSet(true) then
            repeat
                S.Delete();
            until S.Next() = 0;
    end;

    procedure TriggerWritesThenCalls()
    var
        B: Record "N Del Both";
    begin
        B.SetCurrentKey(Amount);
        if B.FindSet(true) then
            repeat
                B.Delete(true);
            until B.Next() = 0;
    end;

    // The trigger changes a field, so the key must be known.
    procedure TriggerHelperKey()
    var
        D: Record "N Del";
    begin
        SetDelKey(D);
        if D.FindSet(true) then
            repeat
                D.Delete(true);
            until D.Next() = 0;
    end;

    procedure ChangedBeforeLoop()
    var
        R: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then begin
            R.Amount := R.Amount + 1000;
            repeat
                R.Delete();
            until R.Next() = 0;
        end;
    end;

    // The key is chosen on a path that leaves: the loop walks the primary key (review r2, sol).
    procedure KeyOnExitingPath(Preview: Boolean)
    var
        R: Record "N Row";
    begin
        if Preview then begin
            R.SetCurrentKey(Amount);
            R.FindFirst();
            exit;
        end;
        R.FindSet(true);
        R.Amount := R.Amount + 1000;
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    // An outer loop leaves out the load: pass 1 leaves, pass 2 reloads (review r2, sol).
    procedure ChangedBeforeOuterLoop()
    var
        R: Record "N Row";
        Pass: Integer;
    begin
        R.SetCurrentKey(Amount);
        R.FindSet(true);
        R.Amount := R.Amount + 1000;
        for Pass := 1 to 2 do begin
            repeat
                if Pass = 1 then
                    break;
                R.Delete();
            until R.Next() = 0;
            if Pass = 1 then
                R.FindSet(true);
        end;
    end;

    // A change after `R := Saved` still counts (review r2, Opus).
    procedure ChangedAfterRestore()
    var
        R: Record "N Row";
        Saved: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        R.FindSet(true);
        Saved := R;
        R := Saved;
        R.Amount := R.Amount + 1000;
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    // The quoted record name on the change before the loop (review r2, Opus).
    procedure QuotedChangedBefore()
    var
        "Cust. Rec": Record "N Row";
    begin
        "Cust. Rec".SetCurrentKey(Amount);
        if "Cust. Rec".FindSet(true) then begin
            "Cust. Rec".Amount := "Cust. Rec".Amount + 1000;
            repeat
                "Cust. Rec".Delete();
            until "Cust. Rec".Next() = 0;
        end;
    end;

    // One of two `Next` in the arms of a ternary runs: one step (review r2, sol).
    procedure NextInTernaryArms(Flag: Boolean)
    var
        R: Record "N Row";
    begin
        if R.FindSet(true) then
            repeat
                R.Delete();
            until Flag ? (R.Next() = 0) : (R.Next() = 0);
    end;

    // The same, with a key that is not known.
    procedure ChangedHelperKey()
    var
        R: Record "N Row";
    begin
        SetKey(R);
        if R.FindSet(true) then begin
            R.Amount := R.Amount + 1000;
            repeat
                R.Delete();
            until R.Next() = 0;
        end;
    end;

    // `break` leaves the first loop before the FindFirst of its `until` (review, sol and Opus).
    procedure BrokenOff()
    var
        R: Record "N Row";
    begin
        R.FindSet(true);
        repeat
            Bump(R);
            if R.Note = 'x' then
                break;
        until R.FindFirst();
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    // The change comes after the inner loop, and before its second pass (review, Opus).
    procedure ChangedByOuterLoop(var Other: Record "N Row")
    var
        R: Record "N Row";
    begin
        R.FindSet(true);
        repeat
            repeat
                R.Delete();
            until R.Next() = 0;
            Bump(R);
        until Other.Next() = 0;
    end;

    // The call runs after the FindSet in its argument (review, sol).
    procedure CallAroundFind()
    var
        R: Record "N Row";
    begin
        if BumpAfter(R, R.FindSet(true)) then
            repeat
                R.Delete();
            until R.Next() = 0;
    end;

    // The statement tree leaves out a call in a `case` label (review r2, sol).
    procedure CallInCaseLabel()
    var
        R: Record "N Row";
    begin
        if R.FindSet(true) then
            repeat
                case true of
                    BumpAndTrue(R):
                        R.Delete();
                end;
            until R.Next() = 0;
    end;

    // The write after the expected error never runs (review r2, sol).
    procedure ChangedAfterExpectedError()
    var
        R: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        R.FindSet(true);
        asserterror begin
            Error('expected');
            R.Amount += 1000;
        end;
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    // The walk does not see through `asserterror`.
    procedure ChangedInAssertError()
    var
        R: Record "N Row";
    begin
        R.FindSet(true);
        asserterror Bump(R);
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    procedure WithInLoop()
    var
        R: Record "N Row";
    begin
        SetKey(R);
        if R.FindSet(true) then
            repeat
                with R do
                    Amount := 1;
                R.Delete();
            until R.Next() = 0;
    end;

    procedure AssignedInLoop(var Other: Record "N Row")
    var
        R: Record "N Row";
    begin
        SetKey(R);
        if R.FindSet(true) then
            repeat
                R := Other;
                R.Delete();
            until R.Next() = 0;
    end;

    procedure TwoSteps()
    var
        R: Record "N Row";
    begin
        if R.FindSet(true) then
            repeat
                R.Delete();
            until (R.Next() = 0) or (R.Next() = 0);
    end;

    // Only the Delete runs the trigger: one finding, not a second one on the Modify.
    procedure DeleteOrModify()
    var
        D: Record "N Del";
    begin
        D.SetCurrentKey(Amount);
        if D.FindSet(true) then
            repeat
                if D."No." = 'x' then
                    D.Delete(true)
                else
                    D.Modify();
            until D.Next() = 0;
    end;

    // No retrieval on every path: what the record holds is not known.
    procedure NoRetrieval(Again: Boolean)
    var
        R: Record "N Row";
    begin
        SetKey(R);
        if Again then
            R.FindSet(true);
        repeat
            R.Delete();
        until R.Next() = 0;
    end;

    // No Find on any path, and the key is not known.
    procedure NeverFound()
    var
        B: Record "N Bad Key";
    begin
        repeat
            B.Delete();
        until B.Next() = 0;
    end;

    // The same with a Find: quiet whatever the key.
    procedure FoundBadKey()
    var
        B: Record "N Bad Key";
    begin
        if B.FindSet(true) then
            repeat
                B.Delete();
            until B.Next() = 0;
    end;

    // `with` hides a procedure of the table that changes the record.
    procedure WithTableProcedure()
    var
        R: Record "N Row";
    begin
        if R.FindSet(true) then
            repeat
                with R do
                    RaiseAmount();
                R.Delete();
            until R.Next() = 0;
    end;

    procedure EvaluateInLoop()
    var
        R: Record "N Row";
    begin
        SetKey(R);
        if R.FindSet(true) then
            repeat
                Evaluate(R.Amount, '1');
                R.Delete();
            until R.Next() = 0;
    end;

    // Whether GetBySystemId moves the loop is not measured: not "only read and deleted".
    procedure SystemIdInLoop(Id: Guid)
    var
        R: Record "N Row";
    begin
        SetKey(R);
        if R.FindSet(true) then
            repeat
                R.GetBySystemId(Id);
                R.Delete();
            until R.Next() = 0;
    end;

    // One variable, quoted in one place only.
    procedure QuotedKey()
    var
        Cust: Record "N Row";
    begin
        "Cust".SetCurrentKey(Amount);
        if Cust.FindSet(true) then
            repeat
                Cust.Amount := Cust.Amount + 1;
                Cust.Modify();
            until Cust.Next() = 0;
    end;

    procedure QuotedNext()
    var
        Cust: Record "N Row";
    begin
        Cust.SetCurrentKey(Amount);
        if Cust.FindSet(true) then
            repeat
                Cust.Amount := Cust.Amount + 1;
                Cust.Modify();
            until "Cust".Next() = 0;
    end;

    procedure QuotedArgument()
    var
        Cust: Record "N Row";
    begin
        SetKey("Cust");
        if Cust.FindSet(true) then
            repeat
                Cust.Amount := Cust.Amount + 1;
                Cust.Modify();
            until Cust.Next() = 0;
    end;

    procedure QuotedDotArgument()
    var
        "Cust. Rec": Record "N Row";
    begin
        SetKey("Cust. Rec");
        if "Cust. Rec".FindSet(true) then
            repeat
                "Cust. Rec".Amount := "Cust. Rec".Amount + 1;
                "Cust. Rec".Modify();
            until "Cust. Rec".Next() = 0;
    end;

    local procedure SetKey(var R: Record "N Row")
    begin
        R.SetCurrentKey(Amount);
    end;

    local procedure Bump(var R: Record "N Row")
    begin
        R.Amount := R.Amount + 1000;
    end;

    local procedure BumpAndTrue(var R: Record "N Row"): Boolean
    begin
        R.Amount := R.Amount + 1000;
        exit(true);
    end;

    local procedure BumpAfter(var R: Record "N Row"; Found: Boolean): Boolean
    begin
        R.Amount := R.Amount + 1000;
        exit(Found);
    end;

    local procedure SetDelKey(var D: Record "N Del")
    begin
        D.SetCurrentKey(Amount);
    end;
}
"#;

/// Why d10 fired, from its finding text: `key` (a field of the key the loop walks), `key?` (the
/// key not known), `next` (an extra advance).
fn kind(rc: &str) -> &'static str {
    if (rc.contains("a field of the key the loop walks")
        || rc.contains("a field of a key the loop may walk"))
        && rc.contains("after changing")
    {
        "key"
    } else if rc.contains("cannot see which key") {
        "key?"
    } else if rc.contains("also runs Next") {
        "next"
    } else {
        "other"
    }
}

#[test]
fn d10_reads_what_a_delete_loop_changes() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7360736-0000-4000-8000-0000000000aa","name":"ENG736","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/n.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args([
            "--detector",
            "d10-self-modifying-loop,d10-key-unknown,d10-writes-unknown",
        ])
        .args(["--format", "json", "--scope", "all"])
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
            let name = rc.split_whitespace().next().unwrap_or_default();
            // ENG-833, ENG-994: a loop whose key is unknown, or whose changed fields are, has an
            // opt-in id, and only such a loop.
            let id = if kind(rc) == "key?" {
                "d10-key-unknown"
            } else if rc.contains("cannot see which fields change") {
                "d10-writes-unknown"
            } else {
                DETECTOR
            };
            assert_eq!(f["detector"], id, "{rc}");
            (name.to_string(), kind(rc))
        })
        .collect();
    got.sort();
    let mut want: Vec<(String, &str)> = [
        ("GlobalDelete", "key?"),
        ("ParamDelete", "key?"),
        ("TriggerKey", "key"),
        ("SubscriberKey", "key"),
        ("TriggerWritesThenCalls", "key"),
        ("TriggerHelperKey", "key?"),
        ("ChangedBeforeLoop", "key"),
        ("ChangedAfterRestore", "key"),
        ("QuotedChangedBefore", "key"),
        ("ChangedHelperKey", "key?"),
        ("BrokenOff", "key?"),
        ("CallInCaseLabel", "key?"),
        ("NeverFound", "key?"),
        ("WithTableProcedure", "other"),
        ("ChangedByOuterLoop", "key?"),
        ("CallAroundFind", "key?"),
        ("ChangedInAssertError", "key?"),
        ("WithInLoop", "key?"),
        ("AssignedInLoop", "key?"),
        ("TwoSteps", "next"),
        ("DeleteOrModify", "key"),
        ("QuotedDotArgument", "key?"),
        ("NoRetrieval", "key?"),
        ("EvaluateInLoop", "key?"),
        ("SystemIdInLoop", "key?"),
        ("QuotedKey", "key"),
        ("QuotedNext", "key"),
        ("QuotedArgument", "key?"),
    ]
    .into_iter()
    .map(|(n, k)| (n.to_string(), k))
    .collect();
    want.sort();
    assert_eq!(got, want);

    let stats = v["payload"]["summary"]["detectorStats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["detector"] == DETECTOR)
        .expect("d10 stats");
    let handed_over = got.iter().filter(|(_, k)| *k == "key?").count();
    for (counter, n) in [
        ("measuredSafe", 16),
        ("deleteCodeUnread", 1),
        ("keyUnknownOptIn", handed_over),
    ] {
        assert_eq!(stats["skipped"][counter], n, "{counter}: {stats}");
    }
}
