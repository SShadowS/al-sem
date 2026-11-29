// ENG-61 (L28): which operations open a write transaction (Database.IsInWriteTransaction), and does a checked
// Codeunit.Run start after each? Each "Wtx" test reports the flag; each "Run" test then runs PP Noop checked and
// reports Ok, or fails with BC's own error. Every test has its own variables. A red test is expected.
//
// Commits are read back, not inferred from the flag: `asserterror` rolls the transaction back to the last commit,
// so a row that survives it was committed (Run13 is the control: an uncommitted row does not survive it).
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

    // The control for Wtx08: the same Blob writes and reads, no Media import.
    [Test]
    procedure Wtx09_BlobOnly()
    var
        R: Record "PP Row";
        OS: OutStream;
        IS: InStream;
        S: Text;
    begin
        R.K := 4;
        R.Data.CreateOutStream(OS);
        OS.WriteText('not really an image');
        R.Data.CreateInStream(IS);
        IS.ReadText(S);
        Error('MEASURED wtx blob write+read on an uninserted record (no media): %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx10_TempFindSetTrue()
    var
        R: Record "PP Row" temporary;
    begin
        R.K := 5;
        R.Insert();
        if R.FindSet(true) then;
        Error('MEASURED wtx temporary record insert + findset(true): %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx11_TempLockTable()
    var
        R: Record "PP Row" temporary;
    begin
        R.LockTable();
        if R.FindFirst() then;
        Error('MEASURED wtx temporary record locktable + read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx12_UpdLockNoRead()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::UpdLock;
        Error('MEASURED wtx readisolation := updlock, no read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx13_ReadCommitted()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::ReadCommitted;
        if R.FindFirst() then;
        Error('MEASURED wtx readcommitted read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx14_ReadUncommitted()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::ReadUncommitted;
        if R.FindFirst() then;
        Error('MEASURED wtx readuncommitted read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx15_UpdLockOnRows()
    var
        R: Record "PP Row";
        AfterSeed: Boolean;
    begin
        // The seed is committed first, so the UpdLock read finds a row with no write pending.
        Seed();
        Commit();
        AfterSeed := Database.IsInWriteTransaction();
        R.ReadIsolation := IsolationLevel::UpdLock;
        if R.FindFirst() then;
        Error('MEASURED wtx updlock read of a committed row: after-commit=%1 after-read=%2 found=%3', AfterSeed, Database.IsInWriteTransaction(), R.K);
    end;

    // The "No" controls again on a table that has a row: Wtx15 committed row 1, and the runner isolates per codeunit,
    // so the tests after it find it (each reports what it found).
    [Test]
    procedure Wtx16_ReadsOfACommittedRow()
    var
        Plain: Record "PP Row";
        RC: Record "PP Row";
        RU: Record "PP Row";
        AfterPlain: Boolean;
        AfterRC: Boolean;
    begin
        if Plain.FindFirst() then;
        AfterPlain := Database.IsInWriteTransaction();
        RC.ReadIsolation := IsolationLevel::ReadCommitted;
        if RC.FindFirst() then;
        AfterRC := Database.IsInWriteTransaction();
        RU.ReadIsolation := IsolationLevel::ReadUncommitted;
        if RU.FindFirst() then;
        Error('MEASURED wtx reads of a committed row: plain=%1 (found %2) readcommitted=%3 (found %4) readuncommitted=%5 (found %6)',
            AfterPlain, Plain.K, AfterRC, RC.K, Database.IsInWriteTransaction(), RU.K);
    end;

    [Test]
    procedure Wtx17_TempUpdLock()
    var
        R: Record "PP Row" temporary;
    begin
        R.K := 6;
        R.Insert();
        R.ReadIsolation := IsolationLevel::UpdLock;
        if R.FindFirst() then;
        Error('MEASURED wtx temporary record insert + updlock read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx18_TempRepeatableRead()
    var
        R: Record "PP Row" temporary;
    begin
        R.K := 7;
        R.Insert();
        R.ReadIsolation := IsolationLevel::RepeatableRead;
        if R.FindFirst() then;
        Error('MEASURED wtx temporary record insert + repeatableread read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx19_RepeatableReadNoRead()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::RepeatableRead;
        Error('MEASURED wtx readisolation := repeatableread, no read: %1', Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Wtx20_TempUpdLockNoRead()
    var
        R: Record "PP Row" temporary;
    begin
        R.ReadIsolation := IsolationLevel::UpdLock;
        Error('MEASURED wtx temporary record readisolation := updlock, no read: %1', Database.IsInWriteTransaction());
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
        T: Codeunit "PP Trace";
    begin
        T.Reset('none');
        R.K := 11;
        R.Insert();
        Codeunit.Run(Codeunit::"PP Noop");
        Error('MEASURED run UNCHECKED after insert: returned, trace=%1 wtx=%2', T.Get(), Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Run10_OuterAroundInnerPending()
    var
        Check: Record "PP Row";
        Ok: Boolean;
    begin
        // The inner codeunit inserts row 901, then runs PP Noop checked inside its own write transaction.
        Ok := Codeunit.Run(Codeunit::"PP Inner Pending");
        Error('MEASURED run checked around an inner checked run with a write pending: outer ok=%1 row-901-kept=%2 last error=%3',
            Ok, Check.Get(901), GetLastErrorText());
    end;

    [Test]
    procedure Run11_CheckedRunThatWrites()
    var
        Check: Record "PP Row";
        Ok: Boolean;
        WtxAfter: Boolean;
    begin
        Ok := Codeunit.Run(Codeunit::"PP Writer");
        WtxAfter := Database.IsInWriteTransaction();
        asserterror Error('PP rollback');
        Error('MEASURED run checked of a writer: ok=%1 wtx-after=%2 row-902-after-a-rollback=%3', Ok, WtxAfter, Check.Get(902));
    end;

    [Test]
    procedure Run12_AfterMediaImport()
    var
        R: Record "PP Row";
        OS: OutStream;
        IS: InStream;
    begin
        R.K := 12;
        R.Data.CreateOutStream(OS);
        OS.WriteText('not really an image');
        R.Data.CreateInStream(IS);
        if R.Pic.ImportStream(IS, 'probe') <> R.Pic.MediaId then;
        Error('MEASURED run checked after media.importstream: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run14_AfterUpdLockNoRead()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::UpdLock;
        Error('MEASURED run checked after readisolation := updlock, no read: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    [Test]
    procedure Run15_AfterRepeatableReadNoRead()
    var
        R: Record "PP Row";
    begin
        R.ReadIsolation := IsolationLevel::RepeatableRead;
        Error('MEASURED run checked after readisolation := repeatableread, no read: ok=%1', Codeunit.Run(Codeunit::"PP Noop"));
    end;

    // The control for every commit read-back: a row inserted and not committed does not survive `asserterror`.
    [Test]
    procedure Run13_RollbackControl()
    var
        R: Record "PP Row";
        Check: Record "PP Row";
    begin
        R.K := 903;
        R.Insert();
        asserterror Error('PP rollback');
        Error('MEASURED rollback control: uncommitted row-903-after-a-rollback=%1', Check.Get(903));
    end;

    [TryFunction]
    local procedure TryInsert(K: Integer)
    var
        R: Record "PP Row";
    begin
        R.K := K;
        R.Insert();
    end;

    // The server's DisableWriteInsideTryFunctions, as it acts: may a [TryFunction] write?
    [Test]
    procedure Set01_WriteInsideTryFunction()
    var
        Check: Record "PP Row";
        Ok: Boolean;
    begin
        Ok := TryInsert(904);
        Error('MEASURED write inside a try function: ok=%1 row-904=%2 last error=%3', Ok, Check.Get(904), GetLastErrorText());
    end;

    // The test runner's isolation, as it acts: Set02 inserts and passes (a green test); Set03 runs after it and looks
    // for the row.
    [Test]
    procedure Set02_InsertAndPass()
    var
        R: Record "PP Row";
    begin
        R.K := 990;
        R.Insert();
    end;

    [Test]
    procedure Set03_SeeTheLastTestsRow()
    var
        Check: Record "PP Row";
    begin
        Error('MEASURED isolation between tests: row-990-from-the-test-before=%1 wtx-at-start=%2', Check.Get(990), Database.IsInWriteTransaction());
    end;
}
