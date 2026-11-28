// ENG-61 (L28): which operations open a write transaction (Database.IsInWriteTransaction), and does a checked
// Codeunit.Run start after each? Each "Wtx" test reports the flag; each "Run" test then runs PP Noop checked and
// reports Ok, or fails with BC's own error. Every test has its own variables. A red test is expected.
codeunit 71675 "PP Eng61"
{
    Subtype = Test;

    local procedure Seed()
    var
        R: Record "PP Row";
    begin
        R.K := 1;
        R.Name := 'seed';
        R.Insert();
    end;

    [Test]
    procedure Wtx01_Baseline()
    var
        R: Record "PP Row";
        AtStart: Boolean;
        AfterRead: Boolean;
        AfterInsert: Boolean;
    begin
        AtStart := Database.IsInWriteTransaction();
        if R.FindFirst() then;
        AfterRead := Database.IsInWriteTransaction();
        R.K := 2;
        R.Insert();
        AfterInsert := Database.IsInWriteTransaction();
        Error('MEASURED wtx baseline: start=%1 after-plain-read=%2 after-insert=%3', AtStart, AfterRead, AfterInsert);
    end;

    [Test]
    procedure Wtx02_FindSetTrue()
    var
        R: Record "PP Row";
    begin
        if R.FindSet(true) then;
        Error('MEASURED wtx findset(true) on an empty table: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx03_LockTable()
    var
        R: Record "PP Row";
        AfterLock: Boolean;
    begin
        R.LockTable();
        AfterLock := Database.IsInWriteTransaction();
        if R.FindFirst() then;
        Error('MEASURED wtx locktable: after-locktable=%1 after-read=%2', AfterLock, Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx04_UpdLock()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::UpdLock;
        if R.FindFirst() then;
        Error('MEASURED wtx updlock read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx05_RepeatableRead()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::RepeatableRead;
        if R.FindFirst() then;
        Error('MEASURED wtx repeatableread read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx06_IsolatedStorage()
    begin
        IsolatedStorage.Set('pp-probe', 'v', DataScope::Module);
        Error('MEASURED wtx isolatedstorage.set: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx07_LogMessage()
    begin
        Session.LogMessage('PP0001', 'probe', Verbosity::Normal, DataClassification::SystemMetadata, TelemetryScope::ExtensionPublisher, 'k', 'v');
        Error('MEASURED wtx session.logmessage: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx08_MediaImport()
    var
        R: Record "PP Row";
        OS: OutStream;
        IS: InStream;
    begin
        R.K := 3;
        R.Data.CreateOutStream(OS);
        OS.WriteText('not really an image');
        R.Data.CreateInStream(IS);
        if R.Pic.ImportStream(IS, 'probe') <> R.Pic.MediaId then;
        Error('MEASURED wtx media.importstream on an uninserted record: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx09_FindSetTrueOnRows()
    var
        R: Record "PP Row";
    begin
        Seed();
        // Seed inserted, so a write is pending; this one only shows FindSet(true) runs.
        if R.FindSet(true) then;
        Error('MEASURED wtx findset(true) after a seed insert: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Run01_Baseline()
    begin
        Error('MEASURED run checked, nothing before: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run02_AfterInsert()
    var
        R: Record "PP Row";
    begin
        R.K := 10;
        R.Insert();
        Error('MEASURED run checked after insert: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run03_AfterFindSetTrue()
    var
        R: Record "PP Row";
    begin
        if R.FindSet(true) then;
        Error('MEASURED run checked after findset(true): ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run04_AfterLockTable()
    var
        R: Record "PP Row";
    begin
        R.LockTable();
        if R.FindFirst() then;
        Error('MEASURED run checked after locktable+read: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run05_AfterUpdLock()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::UpdLock;
        if R.FindFirst() then;
        Error('MEASURED run checked after updlock read: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run06_AfterRepeatableRead()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::RepeatableRead;
        if R.FindFirst() then;
        Error('MEASURED run checked after repeatableread read: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run07_AfterIsolatedStorage()
    begin
        IsolatedStorage.Set('pp-probe2', 'v', DataScope::Module);
        Error('MEASURED run checked after isolatedstorage.set: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run08_AfterLogMessage()
    begin
        Session.LogMessage('PP0002', 'probe', Verbosity::Normal, DataClassification::SystemMetadata, TelemetryScope::ExtensionPublisher, 'k', 'v');
        Error('MEASURED run checked after session.logmessage: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run09_UncheckedAfterInsert()
    var
        R: Record "PP Row";
    begin
        R.K := 11;
        R.Insert();
        Codeunit.Run(Codeunit::"PP Noop");
        Error('MEASURED run UNCHECKED after insert: returned, wtx=%1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Run10_OuterAroundInnerPending()
    var
        Ok: Boolean;
    begin
        // The inner codeunit inserts, then runs PP Noop checked inside its own write transaction.
        Ok := Codeunit.Run(Codeunit::"PP Inner Pending");
        Error('MEASURED run checked around an inner checked run with a write pending: outer ok=%1 last error=%2', Ok, GetLastErrorText());
    end;

    [Test]
    procedure Run11_CheckedRunThatWrites()
    var
        Ok: Boolean;
    begin
        Ok := Codeunit.Run(Codeunit::"PP Writer");
        Error('MEASURED run checked of a writer: ok=%1 wtx-after=%2', Ok, Database.IsInWriteTransaction());
    end;
}
