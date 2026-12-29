//! ENG-719 phase 1: d68 (an existence check that reads a row; use IsEmpty) and d69 (FindFirst
//! before a `repeat .. until Next() = 0` loop; use FindSet).
//!
//! One workspace; each routine of codeunit "E Checks" is one row. Each test asserts the exact set
//! of routines its detector fires on (the finding text starts with the routine's name) and one
//! skip counter.

use std::collections::BTreeSet;
use std::process::Command;

const D68: &str = "d68-existence-check-reads-row";
const D69: &str = "d69-findfirst-before-next-loop";

const SOURCE: &str = r#"table 50719 "E Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys { key(PK; "No.") { Clustered = true; } }
}
codeunit 50720 "E Checks"
{
    var
        G: Record "E Row";

    // ---- d68 fires ----

    procedure IfFindFirstExit(): Boolean
    var
        R: Record "E Row";
    begin
        R.SetRange(Name, 'x');
        if R.FindFirst() then
            exit(true);
        exit(false);
    end;

    procedure NotFindSetExit()
    var
        R: Record "E Row";
    begin
        if not R.FindSet() then
            exit;
        Message('none');
    end;

    procedure ExitFindFirst(): Boolean
    var
        R: Record "E Row";
    begin
        exit(R.FindFirst());
    end;

    // ENG-1226: a division beside it runs no code.
    procedure ExitFindFirstAndDivision(N: Integer): Boolean
    var
        R: Record "E Row";
    begin
        exit(R.FindFirst() and (7 / N > 1));
    end;

    procedure FindMinus()
    var
        R: Record "E Row";
    begin
        if R.Find('-') then
            Message('some');
    end;

    // ---- d68 does not fire ----

    procedure ReadAfter()
    var
        R: Record "E Row";
    begin
        if R.FindFirst() then
            if R.Name = '' then
                exit;
    end;

    procedure ReturnRec(): Record "E Row"
    var
        R: Record "E Row";
    begin
        if R.FindFirst() then
            exit(R);
    end;

    procedure PassedByValue()
    var
        R: Record "E Row";
    begin
        if R.FindFirst() then
            Use(R);
    end;

    local procedure Use(Rec: Record "E Row")
    begin
    end;

    procedure WholeCopy()
    var
        R: Record "E Row";
        Other: Record "E Row";
    begin
        if R.FindFirst() then
            Other := R;
    end;

    procedure FindEquals(): Boolean
    var
        R: Record "E Row";
    begin
        R."No." := 'A';
        if R.Find('=') then
            exit(true);
    end;

    procedure FindNoArg(): Boolean
    var
        R: Record "E Row";
    begin
        if R.Find() then
            exit(true);
    end;

    procedure ParamRecord(R: Record "E Row"): Boolean
    begin
        if R.FindFirst() then
            exit(true);
    end;

    procedure GlobalRecord(): Boolean
    begin
        if G.FindFirst() then
            exit(true);
    end;

    procedure TempRecord(): Boolean
    var
        R: Record "E Row" temporary;
    begin
        if R.FindFirst() then
            exit(true);
    end;

    procedure ReadInLoop(): Integer
    var
        R: Record "E Row";
        I: Integer;
        Total: Integer;
    begin
        for I := 1 to 3 do begin
            if I > 1 then
                if R.Name = '' then
                    Total := Total + 1;
            if not R.FindFirst() then
                R.SetRange(Name, 'y');
        end;
        exit(Total);
    end;

    procedure CopyAfter()
    var
        R: Record "E Row";
        R2: Record "E Row";
    begin
        if R.FindFirst() then
            R2.Copy(R);
    end;

    procedure WithBody(): Boolean
    var
        R: Record "E Row";
        Other: Record "E Row";
    begin
        with Other do
            Message(Name);
        if R.FindFirst() then
            exit(true);
    end;

    // ---- d69 fires ----

    procedure BareFindFirstLoop(): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        R.FindFirst();
        repeat
            Total := Total + 1;
        until R.Next() = 0;
        exit(Total);
    end;

    procedure IfFindFirstLoop(): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        if R.FindFirst() then
            repeat
                Total := Total + 1;
            until R.Next() = 0;
        exit(Total);
    end;

    // ENG-1226: a division beside it runs no code.
    procedure IfFindFirstOrDivisionLoop(N: Integer): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        if R.FindFirst() or (7 / N > 1) then
            repeat
                Total := Total + 1;
            until R.Next() = 0;
        exit(Total);
    end;

    // ---- d69 does not fire ----

    procedure FindSetLoop(): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        if R.FindSet() then
            repeat
                Total := Total + 1;
            until R.Next() = 0;
        exit(Total);
    end;

    procedure OtherRecordLoop(): Integer
    var
        R: Record "E Row";
        R2: Record "E Row";
        Total: Integer;
    begin
        R2.FindFirst();
        repeat
            Total := Total + 1;
        until R.Next() = 0;
        exit(Total);
    end;

    procedure OtherBranchLoop(Flag: Boolean): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        if Flag then
            R.FindFirst();
        repeat
            Total := Total + 1;
        until R.Next() = 0;
        exit(Total);
    end;

    procedure LoopNotWholeBranch(): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        if R.FindFirst() then begin
            Total := 1;
            repeat
                Total := Total + 1;
            until R.Next() = 0;
        end;
        exit(Total);
    end;

    // Triage (CDO): the loop re-filters its own record; FindFirst and FindSet are not shown
    // equivalent, so d69 stays quiet (skip `loopRepositions`).
    procedure RefilterInLoop(): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        R.FindFirst();
        repeat
            Total := Total + 1;
            if Total > 3 then
                R.SetRecFilter();
        until R.Next() = 0;
        exit(Total);
    end;

    // The found branch holds more than the loop, after it: not "exactly the loop".
    procedure LoopThenMore(): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        if R.FindFirst() then begin
            repeat
                Total := Total + 1;
            until R.Next() = 0;
            Total := Total * 2;
        end;
        exit(Total);
    end;

    procedure NotExhaustingLoop(): Integer
    var
        R: Record "E Row";
        Total: Integer;
    begin
        R.FindFirst();
        repeat
            Total := Total + 1;
        until R.Next() = 1;
        exit(Total);
    end;

    procedure TempLoop(): Integer
    var
        R: Record "E Row" temporary;
        Total: Integer;
    begin
        if R.FindFirst() then
            repeat
                Total := Total + 1;
            until R.Next() = 0;
        exit(Total);
    end;
}
"#;

/// Also ENG-718's `overlapsRule` table test's fixture for d68 and d69.
pub(crate) fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7190719-0000-4000-8000-0000000000aa","name":"ENG719","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/e.al"), SOURCE).unwrap();
    t
}

/// `alsem analyze <ws> --detector <d> --format json --scope all`: the routines `detector` fires
/// on, and its `detectorStats` row.
fn run(detector: &str) -> (BTreeSet<String>, serde_json::Value) {
    let t = workspace();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args(["--detector", detector, "--format", "json", "--scope", "all"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let mut names = BTreeSet::new();
    for f in v["payload"]["findings"].as_array().expect("findings") {
        assert_eq!(f["detector"], detector);
        assert_eq!(f["severity"], "low", "{f}");
        let rc = f["rootCause"].as_str().unwrap();
        names.insert(rc.split_whitespace().next().unwrap_or_default().to_string());
    }
    let stats = v["payload"]["summary"]["detectorStats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["detector"] == detector)
        .expect("detector stats")
        .clone();
    (names, stats)
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

/// ENG-719 D68: the exact routines whose existence check never reads the row; the parameter and
/// the global record are counted as `notLocal`.
///
/// Discrimination (2026-12-19; each break alone, failing exactly its rows, restored and passing):
/// the `if`/`while` arm off drops `IfFindFirstExit`, `NotFindSetExit`, `FindMinus`; the `exit`
/// arm off drops `ExitFindFirst`; any `Find` argument accepted fires `FindEquals`, `FindNoArg`;
/// every record local fires `ParamRecord`, `GlobalRecord`; the temp skip off fires `TempRecord`;
/// the `with` skip off fires `WithBody`; field reads ignored fire `ReadAfter` (and `ReadInLoop`);
/// "later" by source order only fires `ReadInLoop`; call sites ignored fire `PassedByValue`;
/// record operations ignored fire `IfFindFirstLoop`, `FindSetLoop`, `LoopNotWholeBranch`; the
/// Copy/TransferFields source ignored fires `CopyAfter`; whole copies ignored fire `WholeCopy`,
/// `ReturnRec`.
#[test]
fn d68_fires_on_existence_checks_never_read() {
    let (got, stats) = run(D68);
    assert_eq!(
        got,
        set(&[
            "ExitFindFirst",
            "ExitFindFirstAndDivision",
            "FindMinus",
            "IfFindFirstExit",
            "NotFindSetExit",
        ])
    );
    assert_eq!(stats["skipped"]["notLocal"], 2, "{stats}");
}

/// ENG-719 D69: the exact routines whose `Next()` loop is started by a `FindFirst` paired by tree
/// parentage; the temporary record is counted as `tempRecord`.
///
/// Discrimination (2026-12-19; each alone, failing exactly its rows, restored and passing): arm
/// (a) off drops `BareFindFirstLoop`; arm (b) off drops `IfFindFirstLoop`; a found branch that
/// only STARTS with the loop accepted fires `LoopThenMore` (added after this break first came back
/// green: `LoopNotWholeBranch`'s extra statement precedes the loop); the same-record check off
/// fires `OtherRecordLoop`; `FindSet` accepted fires `FindSetLoop`; the temp skip off fires
/// `TempLoop`; the loop-repositions guard's member-call arm off fires `RefilterInLoop` (the
/// CDO triage's false positive: `SetRecFilter` mid-loop). Not broken here: "the loop exhausts its record" is `PLoop::exhausting_advance`,
/// pinned by the body walk's own tests (#49/#50), and pairing by line was never written.
#[test]
fn d69_fires_on_findfirst_paired_with_its_loop() {
    let (got, stats) = run(D69);
    assert_eq!(
        got,
        set(&[
            "BareFindFirstLoop",
            "IfFindFirstLoop",
            "IfFindFirstOrDivisionLoop"
        ])
    );
    assert_eq!(stats["skipped"]["tempRecord"], 1, "{stats}");
    assert_eq!(stats["skipped"]["loopRepositions"], 1, "{stats}");
}
