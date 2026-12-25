//! ENG-1056: a write behind `if R.Number <> Database::"T" then exit;` is no firm `yes` when the
//! only thing that passes the check is that the engine lost which table `R` holds.

use std::path::Path;
use std::process::Command;

const TABLES: &str = r#"table 50101 "LT Entry" { fields { field(1; K; Integer) { } } }
table 50102 "LT Doc" { fields { field(1; K; Integer) { } } }
table 50103 "LT Log" { fields { field(1; K; Integer) { } } }
"#;

/// `Relate` reads a field of `F` into a filter on `M`: code the flow does not follow, after which
/// `F` may hold anything.
const LOST: &str = r#"codeunit 50110 "LT Lost"
{
    procedure FromEntry()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        LogDoc(R);
    end;

    procedure EntryNotLost()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        LogDoc(R);
    end;

    procedure DocAfterLost()
    var
        Entry: Record "LT Entry";
        Doc: Record "LT Doc";
        R: RecordRef;
        D: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        LogDoc(R);
        D.GetTable(Doc);
        LogDoc(D);
    end;

    // The insert that surely runs writes no table: `Temp` is temporary.
    procedure TemporaryAndLost()
    var
        Entry: Record "LT Entry";
        Temp: Record "LT Log" temporary;
        R: RecordRef;
    begin
        Temp.Insert();
        R.GetTable(Entry);
        Relate(R);
        LogDoc(R);
    end;

    procedure CallerChooses(var R: RecordRef)
    begin
        LogDoc(R);
    end;

    // `L` and `R` only pass through calls that read them: nothing joins them.
    procedure OtherRecordFilled()
    var
        Entry: Record "LT Entry";
        Doc: Record "LT Doc";
        R: RecordRef;
        L: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(L);
        Relate(R);
        L.GetTable(Doc);
        LogDoc(R);
    end;

    // The same between two parameters: some caller might pass one record twice, this one does not.
    procedure OtherParameterFilled()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
        L: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        FillSecond(R, L);
    end;

    local procedure FillSecond(var F: RecordRef; var G: RecordRef)
    var
        Doc: Record "LT Doc";
    begin
        G.GetTable(Doc);
        LogDoc(F);
    end;

    procedure JoinedHereFilled()
    var
        Entry: Record "LT Entry";
        Doc: Record "LT Doc";
        R: RecordRef;
        L: RecordRef;
    begin
        R.GetTable(Entry);
        L := (R);
        Relate(R);
        L.GetTable(Doc);
        LogDoc(R);
    end;

    local procedure Relate(var F: RecordRef)
    var
        M: RecordRef;
        N: Integer;
    begin
        M.Open(N);
        SetLink(M, 1, F, 1);
    end;

    local procedure SetLink(var M: RecordRef; I: Integer; var F: RecordRef; J: Integer)
    var
        P: FieldRef;
        Q: FieldRef;
    begin
        P := M.Field(I);
        Q := F.Field(J);
        P.SetRange(Q.Value());
    end;

    local procedure LogDoc(var F: RecordRef)
    var
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Log.Insert();
        Commit();
    end;
}
"#;

/// `R` starts on an Entry. A bind that runs only once `R` already holds a Doc must not be what
/// makes `R` hold one.
const LOOPS: &str = r#"codeunit 50112 "LT Loops"
{
    procedure LostOnce()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        LogAndPutBack(R);
    end;

    procedure LostInLoop()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Relate(R);
            LogDoc(R);
        end;
    end;

    procedure LostAndPutBack()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Relate(R);
            LogAndPutBack(R);
        end;
    end;

    procedure PutBackOnly()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Nop();
            LogAndPutBack(R);
        end;
    end;

    procedure TwoTables()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Relate(R);
            DocToLog(R);
            LogToDoc(R);
            LogDoc(R);
        end;
    end;

    procedure TwoTablesNothingLost()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            DocToLog(R);
            LogToDoc(R);
            LogDoc(R);
        end;
    end;

    // Without a loop, only the routine that binds behind a check gives it away.
    procedure PutBackOnce()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        LogToDocOrStay(R);
        LogDoc(R);
    end;

    local procedure LogToDocOrStay(var F: RecordRef)
    var
        Doc: Record "LT Doc";
    begin
        case F.Number of
            Database::"LT Doc":
                F.GetTable(Doc);
        end;
    end;

    procedure CallsItself()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        Again(R, 3);
    end;

    procedure KeptInAnother()
    var
        Entry: Record "LT Entry";
        Holder: Codeunit "LT Holder";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Relate(R);
            DocToLog(R);
            LogToDoc(R);
            Holder.Keep(R);
            Holder.LogKept();
        end;
    end;

    procedure FilledInLoop()
    var
        Entry: Record "LT Entry";
        Doc: Record "LT Doc";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Relate(R);
            R.GetTable(Doc);
            LogAndPutBack(R);
        end;
    end;

    local procedure Again(var F: RecordRef; N: Integer)
    begin
        if N = 0 then
            exit;
        PutBack(F);
        Again(F, N - 1);
        LogDoc(F);
    end;

    local procedure Nop()
    begin
    end;

    local procedure PutBack(var F: RecordRef)
    var
        Doc: Record "LT Doc";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        F.GetTable(Doc);
    end;

    local procedure DocToLog(var F: RecordRef)
    var
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        F.GetTable(Log);
    end;

    local procedure LogToDoc(var F: RecordRef)
    var
        Doc: Record "LT Doc";
    begin
        if F.Number <> Database::"LT Log" then
            exit;
        F.GetTable(Doc);
    end;

    local procedure LogAndPutBack(var F: RecordRef)
    var
        Doc: Record "LT Doc";
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        F.SetTable(Doc);
        Log.Insert();
        F.GetTable(Doc);
    end;

    local procedure LogDoc(var F: RecordRef)
    var
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Log.Insert();
    end;

    local procedure Relate(var F: RecordRef)
    var
        M: RecordRef;
        N: Integer;
    begin
        M.Open(N);
        SetLink(M, 1, F, 1);
    end;

    local procedure SetLink(var M: RecordRef; I: Integer; var F: RecordRef; J: Integer)
    var
        P: FieldRef;
        Q: FieldRef;
    begin
        P := M.Field(I);
        Q := F.Field(J);
        P.SetRange(Q.Value());
    end;
}

codeunit 50113 "LT Holder"
{
    var
        Kept: RecordRef;

    procedure Keep(var F: RecordRef)
    begin
        Kept := F;
    end;

    procedure LogKept()
    begin
        LogIt(Kept);
    end;

    local procedure LogIt(var F: RecordRef)
    var
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Log.Insert();
    end;
}
"#;

/// The checked record sits in a global of another codeunit, plain or `SingleInstance`. (The
/// routine's own global: ENG-1067.)
const GLOBALS: &str = r#"codeunit 50120 "LT Globals"
{
    procedure PutBackByAnother()
    var
        Entry: Record "LT Entry";
        Holder: Codeunit "LT Puts Back";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Lose(R, I);
            Holder.Keep(R);
            Holder.PutBack();
            Holder.LogKept();
        end;
    end;

    procedure KeptInSingle()
    var
        Entry: Record "LT Entry";
        Holder: Codeunit "LT Single";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Lose(R, I);
            Holder.Keep(R);
            Holder.PutBack();
            Holder.LogKept();
        end;
    end;

    procedure FilledByAnother()
    var
        Entry: Record "LT Entry";
        Holder: Codeunit "LT Fills";
        R: RecordRef;
        I: Integer;
    begin
        R.GetTable(Entry);
        for I := 1 to 3 do begin
            Lose(R, I);
            Holder.Keep(R);
            Holder.Fill();
            Holder.LogKept();
        end;
    end;

    // The holder checks nothing before it fills: this routine does.
    procedure FilledBehindACheck()
    var
        Entry: Record "LT Entry";
        Holder: Codeunit "LT Fills";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Lose(R, 1);
        Holder.Keep(R);
        case R.Number of
            Database::"LT Doc":
                Holder.Fill();
        end;
        Holder.LogKept();
    end;

    // BC writes in these three: the check around the holder's calls passes for a Doc.
    procedure HandedOnBehindAGuard()
    var
        Doc: Record "LT Doc";
        R: RecordRef;
    begin
        R.GetTable(Doc);
        HandOnDoc(R);
    end;

    procedure HandOnDoc(var F: RecordRef)
    var
        Holder: Codeunit "LT Fills";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Holder.Keep(F);
        Holder.LogKept();
    end;

    procedure HandedOnInACase()
    var
        Doc: Record "LT Doc";
        Holder: Codeunit "LT Fills";
        R: RecordRef;
    begin
        R.GetTable(Doc);
        case R.Number of
            Database::"LT Doc":
                begin
                    Holder.Keep(R);
                    Holder.LogKept();
                end;
        end;
    end;

    // The check sits on a parameter that never holds a Doc.
    procedure FilledBelow()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        FillIfDoc(R);
    end;

    local procedure FillIfDoc(var F: RecordRef)
    var
        Holder: Codeunit "LT Fills";
    begin
        case F.Number of
            Database::"LT Doc":
                Holder.Fill();
        end;
        Holder.LogKept();
    end;

    // Every table is known and `Kept` holds none but the Doc, which is never kept (Opus).
    procedure KeptBehindACheck()
    var
        Entry: Record "LT Entry";
        Doc: Record "LT Doc";
        R: RecordRef;
        D: RecordRef;
        Holder: Codeunit "LT Keeps";
    begin
        R.GetTable(Entry);
        D.GetTable(Doc);
        Holder.SaveOwn();
        case R.Number of
            Database::"LT Doc":
                Holder.KeepOwn(D);
        end;
    end;

    // The same two with every table known: the check still rests on itself.
    procedure FilledNothingLost()
    var
        Entry: Record "LT Entry";
        Holder: Codeunit "LT Fills";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Holder.Keep(R);
        case R.Number of
            Database::"LT Doc":
                Holder.Fill();
        end;
        Holder.LogKept();
    end;

    procedure TwoStepsNothingLost()
    var
        Entry: Record "LT Entry";
        Holder: Codeunit "LT Two Steps";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Holder.Keep(R);
        Holder.PutBack();
        Holder.LogKept();
    end;

    procedure PutBackInTwoSteps()
    var
        Entry: Record "LT Entry";
        Holder: Codeunit "LT Two Steps";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Lose(R, 1);
        Holder.Keep(R);
        Holder.PutBack();
        Holder.LogKept();
    end;

    local procedure Lose(var F: RecordRef; N: Integer)
    begin
        F.Open(N);
    end;
}

codeunit 50124 "LT Two Steps"
{
HOLDER
    procedure PutBack()
    begin
        case Kept.Number of
            Database::"LT Doc":
                PutDoc();
        end;
    end;

    local procedure PutDoc()
    var
        Doc: Record "LT Doc";
    begin
        Kept.GetTable(Doc);
    end;
}

codeunit 50121 "LT Puts Back"
{
HOLDER
    procedure PutBack()
    var
        Doc: Record "LT Doc";
    begin
        case Kept.Number of
            Database::"LT Doc":
                Kept.GetTable(Doc);
        end;
    end;
}

codeunit 50122 "LT Single"
{
    SingleInstance = true;

HOLDER
    procedure PutBack()
    var
        Doc: Record "LT Doc";
    begin
        case Kept.Number of
            Database::"LT Doc":
                Kept.GetTable(Doc);
        end;
    end;
}

codeunit 50129 "LT Keeps"
{
    var
        Kept: RecordRef;

    procedure KeepOwn(var F: RecordRef)
    begin
        Kept := F;
    end;

    // No insert: that may run user code, after which `Kept` counts as anything.
    procedure SaveOwn()
    begin
        if Kept.Number <> Database::"LT Doc" then
            exit;
        Commit();
    end;
}

codeunit 50123 "LT Fills"
{
HOLDER
    procedure Fill()
    var
        Doc: Record "LT Doc";
    begin
        Kept.GetTable(Doc);
    end;

    // Nobody calls it: `Fill` stays a real route.
    procedure FillBehindACheck()
    var
        Doc: Record "LT Doc";
    begin
        case Kept.Number of
            Database::"LT Doc":
                Kept.GetTable(Doc);
        end;
    end;
}
"#;

/// Something known that is not the write asked about must not vouch for the lost one.
const VOUCH: &str = r#"codeunit 50130 "LT Vouch"
{
    // The check on the lost `G` must not give `F` its table.
    procedure SecondRecordLost()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
        G: RecordRef;
    begin
        R.GetTable(Entry);
        G.GetTable(Entry);
        Relate(R);
        Relate(G);
        Step(R, G);
    end;

    local procedure Step(var F: RecordRef; var G: RecordRef)
    var
        Doc: Record "LT Doc";
    begin
        case G.Number of
            Database::"LT Doc":
                F.GetTable(Doc);
        end;
        LogDoc(F);
    end;

    // The insert that surely runs is on a temporary record, through a parameter.
    procedure TemporaryByCall()
    var
        Entry: Record "LT Entry";
        TempLog: Record "LT Log" temporary;
        R: RecordRef;
    begin
        Put(TempLog);
        R.GetTable(Entry);
        Relate(R);
        LogDoc(R);
    end;

    procedure PhysicalByCall()
    var
        Entry: Record "LT Entry";
        Log: Record "LT Log";
        R: RecordRef;
    begin
        Put(Log);
        R.GetTable(Entry);
        Relate(R);
        LogDoc(R);
    end;

    // The caller may pass a temporary record, so its insert alone decides nothing.
    procedure CallersRecord(var Buf: Record "LT Log")
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        Buf.Insert();
        R.GetTable(Entry);
        Relate(R);
        LogDoc(R);
    end;

    local procedure Put(var L: Record "LT Log")
    begin
        L.Insert();
    end;

    // The commit that surely runs is ignored.
    procedure IgnoredCommit()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        Quiet();
        R.GetTable(Entry);
        Relate(R);
        CommitDoc(R);
    end;

    [CommitBehavior(CommitBehavior::Ignore)]
    local procedure Quiet()
    begin
        DoCommit();
    end;

    local procedure DoCommit()
    begin
        Commit();
    end;

    local procedure CommitDoc(var F: RecordRef)
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        DoCommit();
    end;

    // The commit that surely runs is a real one; only a Doc's is an error.
    procedure CommitIsError()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        DoCommit();
        R.GetTable(Entry);
        Relate(R);
        StrictDoc(R);
    end;

    local procedure StrictDoc(var F: RecordRef)
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Strict();
    end;

    [CommitBehavior(CommitBehavior::Error)]
    local procedure Strict()
    begin
        DoCommit();
    end;

    // One insert behind an event: on a temporary record it surely runs, on a real one only for a
    // table that is lost.
    procedure TemporaryByEvent()
    var
        Entry: Record "LT Entry";
        TempLog: Record "LT Log" temporary;
        R: RecordRef;
    begin
        OnPut(Entry, TempLog);
        R.GetTable(Entry);
        Relate(R);
        PutForDoc(R);
    end;

    local procedure PutForDoc(var F: RecordRef)
    var
        Entry: Record "LT Entry";
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        OnPut(Entry, Log);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnPut(var E: Record "LT Entry"; var L: Record "LT Log")
    begin
    end;

    // The second error is sure; the first stays out of the evidence.
    procedure ErrorOfTwoCalls()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
        N: Integer;
    begin
        R.GetTable(Entry);
        Relate(R);
        ReadDoc(R);
        Evaluate(N, 'y');
    end;

    // The table lost is another record's: the commit between surely runs.
    procedure CommitOfDocBelow()
    var
        Entry: Record "LT Entry";
        Doc: Record "LT Doc";
        R: RecordRef;
        G: RecordRef;
    begin
        R.GetTable(Doc);
        G.GetTable(Entry);
        Relate(G);
        CommitHere(G);
        SaveTwice(R);
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"LT Vouch", 'OnPut', '', false, false)]
    local procedure PutOnPut(var L: Record "LT Log")
    begin
        L.Insert();
    end;

    // The error that surely runs is caught.
    procedure CaughtError()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        if TryFail() then
            exit;
        R.GetTable(Entry);
        Relate(R);
        FailDoc(R);
    end;

    [TryFunction]
    local procedure TryFail()
    begin
        Fail();
    end;

    local procedure Fail()
    begin
        Error('No');
    end;

    local procedure FailDoc(var F: RecordRef)
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Fail();
    end;

    // A try call's write is refused, and the outer try call does not catch that.
    procedure RefusedWrite()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        if TryOuter(R) then;
    end;

    [TryFunction]
    local procedure TryOuter(var F: RecordRef)
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        if TryInsert() then;
    end;

    [TryFunction]
    local procedure TryInsert()
    var
        Log: Record "LT Log";
    begin
        Log.Insert();
    end;

    // The refused write surely runs; only another one is behind the check.
    procedure RefusedAnyway()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        if TryAnyway() then;
        R.GetTable(Entry);
        Relate(R);
        LogDoc(R);
    end;

    [TryFunction]
    local procedure TryAnyway()
    begin
        if TryInsert() then;
    end;

    // The error is a platform call's: its row names the call only.
    procedure ErrorOfACall()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        ReadDoc(R);
    end;

    local procedure ReadDoc(var F: RecordRef)
    var
        N: Integer;
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Evaluate(N, 'x');
    end;

    // BC writes: the subscriber gets a Doc.
    procedure DocByEvent()
    var
        Doc: Record "LT Doc";
        R: RecordRef;
    begin
        R.GetTable(Doc);
        OnCheck(R);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnCheck(var F: RecordRef)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"LT Vouch", 'OnCheck', '', false, false)]
    local procedure LogOnCheck(var F: RecordRef)
    var
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Log.Insert();
    end;

    procedure CommitBetween()
    var
        Entry: Record "LT Entry";
        A: Record "LT Doc";
        B: Record "LT Doc";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        A.Insert(); // after
        CommitDoc(R);
        B.Insert(); // before
    end;

    // Both inserts sit in a routine the table is lost on the way to.
    procedure CommitBetweenBelow()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        SaveTwice(R);
    end;

    local procedure SaveTwice(var F: RecordRef)
    var
        A: Record "LT Doc";
        B: Record "LT Doc";
    begin
        A.Insert(); // after the first
        CommitHere(F);
        B.Insert(); // before the second
    end;

    // The same commit surely runs, but not between the two inserts.
    procedure CommitBefore()
    var
        Entry: Record "LT Entry";
        A: Record "LT Doc";
        B: Record "LT Doc";
        R: RecordRef;
        D: RecordRef;
    begin
        D.GetTable(B);
        CommitHere(D);
        R.GetTable(Entry);
        Relate(R);
        A.Insert(); // after a commit
        CommitHere(R);
        B.Insert(); // before the end
    end;

    // The same again, with both inserts in a routine the table is lost on the way to.
    procedure CommitBeforeBelow()
    var
        Entry: Record "LT Entry";
        Doc: Record "LT Doc";
        R: RecordRef;
        D: RecordRef;
    begin
        D.GetTable(Doc);
        CommitHere(D);
        R.GetTable(Entry);
        Relate(R);
        SaveTwice(R);
    end;

    local procedure CommitHere(var F: RecordRef)
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Commit();
    end;

    procedure CommitOfDoc()
    var
        A: Record "LT Doc";
        B: Record "LT Doc";
        R: RecordRef;
    begin
        R.GetTable(B);
        A.Insert(); // after a bind
        CommitDoc(R);
        B.Insert(); // before all is saved
    end;

    local procedure Relate(var F: RecordRef)
    var
        M: RecordRef;
        N: Integer;
    begin
        M.Open(N);
        SetLink(M, 1, F, 1);
    end;

    local procedure SetLink(var M: RecordRef; I: Integer; var F: RecordRef; J: Integer)
    var
        P: FieldRef;
        Q: FieldRef;
    begin
        P := M.Field(I);
        Q := F.Field(J);
        P.SetRange(Q.Value());
    end;

    local procedure LogDoc(var F: RecordRef)
    var
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Log.Insert();
    end;
}
"#;

const HOLDER: &str = r#"    var
        Kept: RecordRef;

    procedure Keep(var F: RecordRef)
    begin
        Kept := F;
    end;

    procedure LogKept()
    begin
        LogIt(Kept);
    end;

    local procedure LogIt(var F: RecordRef)
    var
        Log: Record "LT Log";
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Log.Insert();
    end;
"#;

fn workspace(source: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"11111111-1111-1111-1111-111111111056","name":"LT","publisher":"T","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("a.al"), format!("{TABLES}{source}")).unwrap();
    dir
}

fn alsem(ws: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(ws)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn prove(ws: &Path, routine: &str, question: &str) -> serde_json::Value {
    let inv = alsem(
        ws,
        &["fingerprint", ".", "--inventory-only", "--format", "json"],
    );
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["routineName"] == routine)
        .unwrap_or_else(|| panic!("precondition: {routine} is in the inventory"))["stableRoutineId"]
        .as_str()
        .unwrap()
        .to_string();
    let mut args = vec!["prove", ".", &id];
    args.extend(question.split('|'));
    args.push("--deterministic");
    alsem(ws, &args)["payload"]["result"].clone()
}

fn answer(v: &serde_json::Value) -> &str {
    v["answer"].as_str().unwrap_or_else(|| panic!("{v:#}"))
}

/// How many rows a `yes` rests on.
fn evidence(v: &serde_json::Value) -> usize {
    assert_eq!(answer(v), "yes", "{v:#}");
    v["evidence"].as_array().map_or(0, Vec::len)
}

fn lost(v: &serde_json::Value) -> Option<&serde_json::Value> {
    v["blockedBy"]
        .as_array()?
        .iter()
        .find(|b| b["kind"] == "record-table-lost")
}

#[test]
fn a_write_only_a_lost_table_reaches_is_unknown() {
    let ws = workspace(LOST);
    for q in ["writes-table:LT Log", "may-commit"] {
        let v = prove(ws.path(), "FromEntry", q);
        assert_eq!(answer(&v), "unknown", "{q}: {v:#}");
        let b = lost(&v).unwrap_or_else(|| panic!("{q}: {v:#}"));
        // The reason names the table checked for and the statement that loses it.
        assert!(
            b["detail"].as_str().unwrap().contains("\"LT Doc\""),
            "{b:#}"
        );
        // `Relate(R);`, below the three tables: the line counts from 1, the column from 0.
        let at = (&b["anchor"]["line"], &b["anchor"]["column"]);
        assert_eq!(at, (&12.into(), &8.into()), "{b:#}");
    }
}

/// A write to a temporary record is no table write, so it does not make the lost one sure.
#[test]
fn a_temporary_write_does_not_vouch_for_a_lost_one() {
    let ws = workspace(LOST);
    let v = prove(ws.path(), "TemporaryAndLost", "writes-table:LT Log");
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert!(lost(&v).is_some(), "{v:#}");
}

/// `--writes-table` of digest and explain is prove's question: the same answer, the same reason.
#[test]
fn digest_and_explain_answer_a_table_question_as_prove_does() {
    let ws = workspace(LOST);
    for (routine, want) in [
        ("FromEntry", "unknown"),
        ("DocAfterLost", "yes"),
        ("EntryNotLost", "no"),
    ] {
        let p = prove(ws.path(), routine, "writes-table:LT Log");
        assert_eq!(answer(&p), want, "{routine}: {p:#}");
        let own = |command: &str, entry: &str| {
            let v = alsem(
                ws.path(),
                &[
                    command,
                    ".",
                    "--routine",
                    routine,
                    "--writes-table",
                    "LT Log",
                    "--format",
                    "json",
                ],
            );
            let a = v.pointer(entry).unwrap_or_else(|| panic!("{v:#}"));
            assert_eq!(answer(a), want, "{command} {routine}: {a:#}");
            let why = |v: &serde_json::Value| lost(v).map(|b| b["detail"].clone());
            assert_eq!(why(a), why(&p), "{command} {routine}");
        };
        own("digest", "/payload/entries/0/tableAnswers/0");
        own("explain", "/cards/0/tableAnswers/0");
    }
}

/// The same for a question about one kind of site: its slice judges the sites itself.
#[test]
fn a_filtered_question_is_unknown_too() {
    let ws = workspace(LOST);
    for (routine, want) in [("FromEntry", "unknown"), ("DocAfterLost", "yes")] {
        let v = prove(ws.path(), routine, "writes-table:LT Log|--op|Insert");
        assert_eq!(answer(&v), want, "{routine}: {v:#}");
        assert_eq!(lost(&v).is_some(), want == "unknown", "{routine}: {v:#}");
    }
}

/// A `yes` must not rest on itself: a bind behind a check for a table counts only when something
/// known passes that check. A loop that really fills `R` with a Doc stays `yes`.
#[test]
fn a_bind_behind_the_check_does_not_pass_the_check() {
    let ws = workspace(LOOPS);
    let mut firm = Vec::new();
    for routine in [
        "LostOnce",
        "LostInLoop",
        "LostAndPutBack",
        "PutBackOnly",
        "TwoTables",
        "TwoTablesNothingLost",
        "PutBackOnce",
        "CallsItself",
        "KeptInAnother",
    ] {
        let v = prove(ws.path(), routine, "writes-table:LT Log");
        if answer(&v) == "yes" {
            firm.push(routine);
        }
    }
    let v = prove(ws.path(), "FilledInLoop", "writes-table:LT Log");
    assert_eq!(answer(&v), "yes", "{v:#}");
    assert!(firm.is_empty(), "a firm yes that rests on itself: {firm:?}");
}

/// The same through a global. A codeunit that binds the table with no check before it is a real
/// route and stays `yes`.
#[test]
fn a_global_put_back_behind_the_check_does_not_pass_the_check() {
    let ws = workspace(&GLOBALS.replace("HOLDER\n", HOLDER));
    let ask = |routine: &str| {
        let v = prove(ws.path(), routine, "writes-table:LT Log");
        (routine.to_string(), answer(&v).to_string())
    };
    let firm: Vec<_> = [
        "PutBackByAnother",
        "KeptInSingle",
        "FilledBehindACheck",
        "PutBackInTwoSteps",
        "FilledNothingLost",
        "TwoStepsNothingLost",
        "FilledBelow",
    ]
    .map(ask)
    .into_iter()
    .filter(|(_, a)| a == "yes")
    .collect();
    let sure = [
        "FilledByAnother",
        "HandedOnBehindAGuard",
        "HandOnDoc",
        "HandedOnInACase",
    ]
    .map(ask);
    let sure_lost: Vec<_> = sure.iter().filter(|(_, a)| a != "yes").collect();
    assert!(
        sure_lost.is_empty(),
        "a sure write: {sure_lost:?}; firm: {firm:?}"
    );
    assert!(firm.is_empty(), "a firm yes that rests on itself: {firm:?}");
    let v = prove(ws.path(), "KeptBehindACheck", "may-commit");
    assert_eq!(answer(&v), "unknown", "{v:#}");
}

/// Only what the question asks about, on a known table, makes a lost row sure (Opus on ENG-1056).
#[test]
fn nothing_else_vouches_for_a_lost_row() {
    let ws = workspace(VOUCH);
    let text = format!("{TABLES}{VOUCH}");
    let line = |mark: &str| {
        let at = text.lines().position(|l| l.ends_with(mark));
        format!("a.al:{}", at.expect("precondition: the marked line") + 1)
    };
    let between = |a: &str, b: &str| {
        format!(
            "commit-between|--after|{}|--before|{}",
            line(&format!("// after{a}")),
            line(&format!("// before{b}"))
        )
    };
    let lost = between("", "");
    let below = between(" the first", " the second");
    let earlier = between(" a commit", " the end");
    let sure = between(" a bind", " all is saved");
    let log = "writes-table:LT Log";
    let mut wrong = Vec::new();
    for (routine, question, want) in [
        ("SecondRecordLost", log, "unknown"),
        ("TemporaryByCall", log, "unknown"),
        ("PhysicalByCall", log, "yes"),
        ("IgnoredCommit", "may-commit", "unknown"),
        ("CommitIsError", "throws-error", "unknown"),
        ("TemporaryByEvent", log, "unknown"),
        ("CaughtError", "throws-error", "unknown"),
        ("CallersRecord", log, "unknown"),
        // (Without the filter the outer try call's own refusal answers: ENG-1076.)
        ("RefusedWrite", "throws-error|--op|Insert", "unknown"),
        ("RefusedAnyway", "throws-error|--op|Insert", "yes"),
        ("ErrorOfACall", "throws-error", "unknown"),
        ("DocByEvent", log, "yes"),
        ("CommitBetween", lost.as_str(), "unknown"),
        ("CommitBetween", "commits-on-success-path", "unknown"),
        ("CommitBetweenBelow", below.as_str(), "unknown"),
        ("CommitOfDocBelow", below.as_str(), "yes"),
        ("CommitBeforeBelow", below.as_str(), "unknown"),
        ("CommitBefore", earlier.as_str(), "unknown"),
        ("CommitOfDoc", sure.as_str(), "yes"),
    ] {
        let v = prove(ws.path(), routine, question);
        let got = v["answer"].as_str().unwrap_or("REFUSED");
        if got != want {
            let kinds: Vec<_> = v["blockedBy"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|b| b["kind"].clone())
                .collect();
            wrong.push(format!(
                "{routine} {question}: {got} {kinds:?}, want {want}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let v = prove(ws.path(), "ErrorOfTwoCalls", "throws-error");
    assert_eq!(evidence(&v), 1, "the lost error is no evidence: {v:#}");
}

/// An `Error` straight after the check: its fact names another id than its call does.
const REFUSE: &str = r#"codeunit 50140 "LT Refuse"
{
    procedure EntryRefused()
    var
        Entry: Record "LT Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        RefuseDoc(R);
    end;

    procedure DocRefused()
    var
        Doc: Record "LT Doc";
        R: RecordRef;
    begin
        R.GetTable(Doc);
        RefuseDoc(R);
    end;

    procedure AnyRefused(N: Integer)
    var
        R: RecordRef;
    begin
        R.Open(N);
        RefuseDoc(R);
    end;

    local procedure RefuseDoc(var F: RecordRef)
    begin
        if F.Number <> Database::"LT Doc" then
            exit;
        Error('No');
    end;
}
"#;

#[test]
fn an_error_behind_a_check_runs_only_for_its_table() {
    let ws = workspace(REFUSE);
    for (routine, want) in [
        ("EntryRefused", "no"),
        ("DocRefused", "yes"),
        ("AnyRefused", "unknown"),
    ] {
        let v = prove(ws.path(), routine, "throws-error");
        assert_eq!(answer(&v), want, "{routine}: {v:#}");
    }
}

/// A dependency that loses the table, checks it and writes; `Batch` is written for sure.
const GROUP_LIB: &str = r#"table 21 "Dep Batch" { fields { field(1; Code; Code[20]) { } } }
table 22 "Dep Log" { fields { field(1; Code; Code[20]) { } field(50; Handled; Boolean) { } } }
codeunit 10 "Dep Lib"
{
    procedure Outer()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnDepEvent()
    begin
    end;

    procedure WriteBoth(var F: RecordRef)
    var
        Batch: Record "Dep Batch";
        M: RecordRef;
        N: Integer;
    begin
        Batch.Insert();
        M.Open(N);
        SetLink(M, 1, F, 1);
        LogBatch(F);
    end;

    procedure WriteBatch()
    var
        Batch: Record "Dep Batch";
    begin
        Batch.Insert();
    end;

    procedure WriteAll()
    var
        Batch: Record "Dep Batch";
        Log: Record "Dep Log";
    begin
        Batch.Insert();
        Log.Insert();
        Commit();
    end;

    local procedure SetLink(var M: RecordRef; I: Integer; var F: RecordRef; J: Integer)
    var
        P: FieldRef;
        Q: FieldRef;
    begin
        P := M.Field(I);
        Q := F.Field(J);
        P.SetRange(Q.Value());
    end;

    local procedure LogBatch(var F: RecordRef)
    var
        Log: Record "Dep Log";
    begin
        if F.Number <> Database::"Dep Batch" then
            exit;
        Log.Insert();
        Commit();
    end;
}
"#;

const GROUP: &str = r#"table 50500 "LG Entry" { fields { field(1; K; Integer) { } } }
codeunit 50501 "LG Root"
{
    procedure LostInside()
    var
        Entry: Record "LG Entry";
        Lib: Codeunit "Dep Lib";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Lib.WriteBoth(R);
    end;

    procedure LostBefore()
    var
        Entry: Record "LG Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        AllIfBatch(R);
    end;

    local procedure Relate(var F: RecordRef)
    var
        M: RecordRef;
        N: Integer;
    begin
        M.Open(N);
        SetLink(M, 1, F, 1);
    end;

    // Both dependency routines write `Batch`; only the second surely runs.
    procedure LostAndSure()
    var
        Entry: Record "LG Entry";
        Lib: Codeunit "Dep Lib";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        AllIfBatch(R);
        Lib.WriteBatch();
    end;

    // The same, with the lost call the nearer one.
    procedure LostIsNearer()
    var
        Entry: Record "LG Entry";
        R: RecordRef;
    begin
        SureBelow();
        R.GetTable(Entry);
        Relate(R);
        AllIfBatch(R);
    end;

    local procedure SureBelow()
    begin
        SureFarBelow();
    end;

    local procedure SureFarBelow()
    var
        Lib: Codeunit "Dep Lib";
    begin
        Lib.WriteBatch();
    end;

    local procedure AllIfBatch(var F: RecordRef)
    var
        Lib: Codeunit "Dep Lib";
    begin
        if F.Number <> Database::"Dep Batch" then
            exit;
        Lib.WriteAll();
    end;

    local procedure SetLink(var M: RecordRef; I: Integer; var F: RecordRef; J: Integer)
    var
        P: FieldRef;
        Q: FieldRef;
    begin
        P := M.Field(I);
        Q := F.Field(J);
        P.SetRange(Q.Value());
    end;
}
"#;

/// A dependency's effects stand in one group row: each of its tables is judged by itself.
#[test]
fn a_group_of_a_dependency_is_judged_table_by_table() {
    let dir = tempfile::tempdir().unwrap();
    crate::dep_dispatch_fixture::write_own_lib(dir.path(), GROUP, GROUP_LIB);
    let mut wrong = Vec::new();
    for (routine, question, want) in [
        ("LostInside", "writes-table:Dep Batch", "yes"),
        ("LostInside", "writes-table:Dep Log", "unknown"),
        ("LostInside", "may-commit", "unknown"),
        ("LostBefore", "writes-table:Dep Batch", "unknown"),
        ("LostBefore", "may-commit", "unknown"),
        // The nearer call stands for the table, and its route is not sure: no proof of a `yes`,
        // though `WriteBatch` surely writes it (ENG-1063).
        ("LostIsNearer", "writes-table:Dep Batch", "unknown"),
    ] {
        let v = prove(dir.path(), routine, question);
        if answer(&v) != want || (want == "unknown" && lost(&v).is_none()) {
            wrong.push(format!(
                "{routine} {question}, want {want}: {}",
                v["answer"]
            ));
            wrong.push(v["blockedBy"].to_string());
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let v = prove(dir.path(), "LostAndSure", "writes-table:Dep Batch");
    assert_eq!(evidence(&v), 1, "the lost call is no evidence: {v:#}");
}

/// A table bound through another holder counts for `R` only where the routine joins the two.
#[test]
fn a_bind_counts_for_the_holders_the_routine_joins() {
    let ws = workspace(LOST);
    for (routine, want) in [
        ("OtherRecordFilled", "unknown"),
        ("OtherParameterFilled", "unknown"),
        ("JoinedHereFilled", "yes"),
    ] {
        let v = prove(ws.path(), routine, "writes-table:LT Log");
        assert_eq!(answer(&v), want, "{routine}: {v:#}");
    }
}

/// The doubt decides only where nothing else does: a route on a known table, or on one the
/// root's caller chooses, stays `yes`, and a known other table stays `no`.
#[test]
fn a_known_table_still_decides() {
    let ws = workspace(LOST);
    for (routine, want) in [
        ("EntryNotLost", "no"),
        ("DocAfterLost", "yes"),
        ("CallerChooses", "yes"),
    ] {
        let v = prove(ws.path(), routine, "writes-table:LT Log");
        assert_eq!(answer(&v), want, "{routine}: {v:#}");
        assert!(lost(&v).is_none(), "{routine}: {v:#}");
    }
}
