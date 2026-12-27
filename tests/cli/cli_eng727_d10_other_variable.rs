//! ENG-727: a loop whose current row is moved ahead in the walked key through ANOTHER record
//! variable meets that row again (BC 28.4, eng726-find F8: 1501 iterations over 300 rows, stopped
//! only by the probe's limit). The test asserts the exact set of routines d10 fires on, with why.

use std::process::Command;

const DETECTOR: &str = "d10-self-modifying-loop,d10-key-unknown,d10-writes-unknown";

const SOURCE: &str = r#"table 50860 "O Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
        field(3; Status; Option) { OptionMembers = Open,Closed; }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
        key(ByStatus; Status, Amount) { }
    }

    procedure OnlyClosed()
    begin
        SetFilter(Status, '%1', Status::Closed);
    end;
}
table 50862 "O Other"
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
table 50863 "O Pair"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; A; Decimal) { }
        field(3; B; Decimal) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAB; A, B) { }
    }
}
codeunit 50861 "O Loops"
{
    // ENG-736's own-record finding: of two own advances the first drives the loop (review r2).
    procedure TwoAdvances()
    var
        R: Record "O Row";
        S: Record "O Other";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() and S.FindSet() then
            repeat
                R.Amount += 1000;
                R.Modify();
            until (R.Next() = 0) or (S.Next() = 0);
    end;

    // Quiet (review r2).
    // A receiver in parentheses still switches the company.
    procedure ParenCompany()
    var
        R, R2 : Record "O Row";
    begin
        (R2).ChangeCompany('Other');
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // `Init` resets the changed field before the `Modify`.
    procedure InitAfterChange()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2 := R;
                R2.Amount += 1000;
                R2.Init();
                R2.Modify();
            until R.Next() = 0;
    end;

    // The leading key field moves behind; the later one does not decide the order.
    procedure LeadingBehind()
    var
        R, R2 : Record "O Pair";
    begin
        R.SetCurrentKey(A, B);
        if R.FindSet() then
            repeat
                R2 := R;
                R2.A -= 1;
                R2.B := 5;
                R2.Modify();
            until R.Next() = 0;
    end;

    // `Next(1)` walks forwards, so `-=` moves the row behind.
    procedure NextOneBehind()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2 := R;
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next(1) = 0;
    end;

    // Fires: the row moves ahead, or the engine cannot tell where.
    procedure GetAhead()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Given the row before the loop: it is the loop's row on the first pass.
    procedure GetBeforeLoop()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then begin
            R2.Get(R."No.");
            repeat
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
        end;
    end;

    // One change, two Modify: one finding, on the first.
    procedure ModifiedTwice()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure CopiedAhead()
    var
        R, "R 2" : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                "R 2" := R;
                "R 2".Amount += 1.5;
                "R 2".Modify();
            until R.Next() = 0;
    end;

    procedure Validated()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Validate(Amount, 5);
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure MinusNegative()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= -1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure DescendingDown()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        R.Ascending(false);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure DirectionResets()
    var
        R, R2 : Record "O Row";
    begin
        R.Ascending(false);
        R.Reset();
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure Backwards()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindLast() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next(-1) = 0;
    end;

    // Quiet: walking backwards, `+=` moves the row behind.
    procedure BackwardsUp()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindLast() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next(-1) = 0;
    end;

    // The direction unknown: the loop walks both ways.
    procedure BackwardsAndForwards()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindLast() then
            repeat
                if R.Next(-1) <> 0 then begin
                    R2.Get(R."No.");
                    R2.Amount += 1000;
                    R2.Modify();
                end;
            until R.Next(2) = 0;
    end;

    // `Next(2)` walks forwards too.
    procedure ByTwo()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next(2) = 0;
    end;

    // Quiet: moved behind.
    procedure ByTwoDown()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next(2) = 0;
    end;

    procedure FilterRange()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Status);
        R.SetRange(Status, R.Status::Open, R.Status::Closed);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Status := R2.Status::Closed;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure FilterLifted()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Status);
        R.SetRange(Status, R.Status::Open);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R.SetRange(Status);
                R2.Status := R2.Status::Closed;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure SecondFieldToo()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Status, Amount);
        R.SetRange(Status, R.Status::Open);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Status := R2.Status::Open;
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure OnSomePaths(Raise: Boolean)
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                if Raise then
                    R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure InInnerLoop()
    var
        R, R2 : Record "O Row";
        i: Integer;
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                for i := 1 to 2 do begin
                    R2.Get(R."No.");
                    R2.Amount += 1000;
                    R2.Modify();
                end;
            until R.Next() = 0;
    end;

    procedure RenamedAhead()
    var
        R, R2 : Record "O Row";
    begin
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Rename(R2."No." + 'X');
            until R.Next() = 0;
    end;

    // Another `Next` in the body does not hide the loop's own advance (review r1, sol).
    procedure UnrelatedNext()
    var
        R, R2 : Record "O Row";
        S: Record "O Other";
    begin
        R.SetCurrentKey(Amount);
        S.FindSet();
        if R.FindSet() then
            repeat
                S.Next();
                R2 := R;
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // `Init` keeps the primary key: still the loop's row (review r1, sol).
    procedure InitKeepsKey()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2 := R;
                R2.Init();
                R2.Amount := R.Amount + 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Quiet.
    // A loop over a parameter: the caller's filters are not in view, and the renamed row may
    // leave them (ENG-822).
    procedure RenamedGivenRows(var Given: Record "O Row"; Suffix: Text[3])
    var
        Again: Record "O Row";
    begin
        Given.FindSet();
        repeat
            Again.Get(Given."No.");
            Again.Rename(Again."No." + Suffix);
        until Given.Next() = 0;
    end;

    // A table procedure sets a filter on the loop: which one is not in view.
    procedure RenamedClosedRows()
    var
        Again, Walk : Record "O Row";
        Count: Integer;
    begin
        Walk.OnlyClosed();
        Walk.FindSet();
        repeat
            Count += 1;
            Again.Get(Walk."No.");
            Again.Rename('C' + Format(Count));
        until Walk.Next() = 0;
    end;

    // The loop filters a primary-key field to one value: the renamed row may leave it.
    procedure RenamedSingleRow()
    var
        Again, Walk : Record "O Row";
    begin
        Walk.SetRange("No.", 'A1');
        Walk.FindSet();
        repeat
            Again.Get(Walk."No.");
            Again.Rename('B1');
        until Walk.Next() = 0;
    end;

    // The second change takes the first back behind the loop (review r1, sol).
    procedure UndoneBeforeModify()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2 := R;
                R2.Amount += 1000;
                R2.Amount -= 2000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Another company's row with the same key (review r1, sol and Opus).
    procedure OtherCompany()
    var
        R, R2 : Record "O Row";
    begin
        R2.ChangeCompany('Other');
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // A Delete after the change: the row goes, nothing moves (review r1, sol).
    procedure DeletedAfterChange()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2 := R;
                R2.Amount += 1000;
                R2.Delete();
            until R.Next() = 0;
    end;

    procedure RenamedElsewhere(No: Code[20])
    var
        R, R2 : Record "O Row";
    begin
        if R.FindSet() then
            repeat
                R2.Get(No);
                R2.Rename(No + 'X');
            until R.Next() = 0;
    end;

    procedure Behind()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure DescendingUp()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        R.Ascending(false);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure LeavesFilter()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Status);
        R.SetRange(Status, R.Status::Open);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Status := R2.Status::Closed;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure SameValue()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Status);
        R.SetRange(Status, R.Status::Open);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Status := R2.Status::Open;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure PlainField()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Note := 'x';
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure AnotherRow(No: Code[20])
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(No);
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Another table with the same key: its rows are not the loop's.
    procedure OtherTable()
    var
        R: Record "O Row";
        O: Record "O Other";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                O.Get(R."No.");
                O.Amount += 1000;
                O.Modify();
            until R.Next() = 0;
    end;

    procedure LoadedAgain()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.FindLast();
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure OtherBranch(Raise: Boolean)
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                if Raise then begin
                    R2.Amount += 1000;
                    exit;
                end;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure NewKey()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2 := R;
                R2."No." := 'X';
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure Cleared()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                Clear(R2);
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure LoopMovedOn()
    var
        R, R2 : Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2 := R;
                if R.Next() = 0 then
                    exit;
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    procedure TemporaryOther()
    var
        R: Record "O Row";
        T: Record "O Row" temporary;
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                T := R;
                T.Amount += 1000;
                T.Modify();
            until R.Next() = 0;
    end;

    procedure PrimaryKeyWalk()
    var
        R, R2 : Record "O Row";
    begin
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // The loop's own record: `Ascending` before the loop no longer hides the key.
    procedure OwnDescendingPlain()
    var
        R: Record "O Row";
    begin
        R.SetCurrentKey(Amount);
        R.Ascending(false);
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;
}
"#;

#[test]
fn d10_reports_the_row_another_variable_moves_ahead() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7270727-0000-4000-8000-0000000000aa","name":"ENG727","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/o.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args(["--detector", DETECTOR, "--format", "json", "--scope", "all"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    // (routine, the field and the loop's record named by the text)
    let mut got: Vec<(String, String)> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let rc = f["rootCause"].as_str().unwrap();
            let name = rc.split_whitespace().next().unwrap_or_default();
            let why = if rc.contains(" renames ") && rc.contains("may not end") {
                let driver = rc.split("the loop over ").nth(1).unwrap();
                format!("Rename {}", driver.split(' ').next().unwrap())
            } else if rc.contains("may not end") {
                let field = rc.split("after changing ").nth(1).unwrap();
                let driver = rc.split("the loop over ").nth(1).unwrap();
                format!(
                    "{} {}",
                    field.split(',').next().unwrap(),
                    driver.split(' ').next().unwrap()
                )
            } else {
                rc.to_string()
            };
            let why = match f["detector"].as_str().unwrap() {
                "d10-self-modifying-loop" => why,
                other => format!("{other} {why}"),
            };
            (name.to_string(), why)
        })
        .collect();
    got.sort();
    // The own-record finding has its own text (ENG-736); only that it fires is pinned here.
    let own = got.iter().filter(|(n, _)| n == "TwoAdvances").count();
    assert_eq!(own, 1, "{got:?}");
    got.retain(|(n, _)| n != "TwoAdvances");
    let mut want: Vec<(String, String)> = [
        ("GetAhead", "Amount R"),
        ("GetBeforeLoop", "Amount R"),
        ("ModifiedTwice", "Amount R"),
        ("CopiedAhead", "Amount R"),
        ("Validated", "Amount R"),
        ("MinusNegative", "Amount R"),
        ("DescendingDown", "Amount R"),
        ("DirectionResets", "Amount R"),
        ("Backwards", "Amount R"),
        ("BackwardsAndForwards", "d10-key-unknown Amount R"),
        ("ByTwo", "Amount R"),
        ("FilterRange", "Status R"),
        ("SecondFieldToo", "Amount R"),
        ("OnSomePaths", "Amount R"),
        ("InInnerLoop", "Amount R"),
        ("FilterLifted", "Status R"),
        ("RenamedAhead", "Rename R"),
        ("UnrelatedNext", "Amount R"),
        ("InitKeepsKey", "Amount R"),
    ]
    .into_iter()
    .map(|(n, k)| (n.to_string(), k.to_string()))
    .collect();
    want.sort();
    assert_eq!(got, want);
}
