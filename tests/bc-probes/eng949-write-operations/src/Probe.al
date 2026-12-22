// ENG-949 / ENG-262 / ENG-263 (5): which operations open a write transaction.
// Each test starts from a commit, so nothing is open. W_* reads IsInWriteTransaction, R_* runs a codeunit
// CHECKED after the operation (refused while a write is open). Red tests carry the data.
table 71890 "P949 Row"
{
    InherentPermissions = RIMD;
    InherentEntitlements = RIMD;
    fields { field(1; K; Code[20]) { } field(2; A; Integer) { } }
    keys { key(PK; K) { } }
}

table 71891 "P949 Copy"
{
    InherentPermissions = RIMD;
    InherentEntitlements = RIMD;
    fields { field(1; K; Code[20]) { } field(2; A; Integer) { } }
    keys { key(PK; K) { } }
}

table 71892 "P949 Install Log"
{
    InherentPermissions = RIMD;
    InherentEntitlements = RIMD;
    fields { field(1; K; Integer) { } field(2; T; Text[250]) { } }
    keys { key(PK; K) { } }
}

codeunit 71890 "P949 Noop"
{
    trigger OnRun()
    begin
    end;
}

// ENG-953: a "before" subscriber whose only write is inside a checked run, read from the trigger after it.
table 71893 "P949 Host"
{
    InherentPermissions = RIMD;
    InherentEntitlements = RIMD;
    fields
    {
        field(1; K; Code[20]) { }
        field(2; "Long Field"; Code[20])
        {
            trigger OnValidate()
            var
                S: Codeunit "P949 State";
            begin
                S.InTrigger();
            end;
        }
    }
    keys { key(PK; K) { } }
}

codeunit 71893 "P949 State"
{
    SingleInstance = true;

    var
        Mode: Text;
        Seen: Text;

    procedure Start(NewMode: Text)
    begin
        Mode := NewMode;
        Seen := '';
    end;

    procedure GetMode(): Text
    begin
        exit(Mode);
    end;

    procedure Add(T: Text)
    begin
        Seen += T;
    end;

    procedure Result(): Text
    begin
        exit(Seen);
    end;

    procedure InTrigger()
    var
        Open: Boolean;
        Ok: Boolean;
    begin
        Open := Database.IsInWriteTransaction();
        Ok := Codeunit.Run(Codeunit::"P949 Noop");
        Seen += StrSubstNo(' trigger: open=%1 run ok=%2', Open, Ok);
    end;
}

codeunit 71894 "P949 Write Ok"
{
    trigger OnRun()
    var
        R: Record "P949 Row";
    begin
        R.K := 'RUN';
        R.Insert();
    end;
}

codeunit 71895 "P949 Write Fail"
{
    trigger OnRun()
    var
        R: Record "P949 Row";
    begin
        R.K := 'RUN';
        R.Insert();
        Error('stop');
    end;
}

codeunit 71896 "P949 Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"P949 Host", 'OnBeforeValidateEvent', 'Long Field', false, false)]
    local procedure OnBeforeF()
    var
        R: Record "P949 Row";
        S: Codeunit "P949 State";
        Ok: Boolean;
    begin
        case S.GetMode() of
            'run-ok', 'run-ok-write':
                Ok := Codeunit.Run(Codeunit::"P949 Write Ok");
            'run-fail', 'run-fail-write':
                Ok := Codeunit.Run(Codeunit::"P949 Write Fail");
        end;
        if S.GetMode() in ['write', 'run-ok-write', 'run-fail-write'] then begin
            R.K := 'SUB';
            R.Insert();
        end;
        S.Add(StrSubstNo('sub: run ok=%1 open=%2;', Ok, Database.IsInWriteTransaction()));
    end;
}

// DataTransfer runs only in install and upgrade code.
codeunit 71891 "P949 Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        R: Record "P949 Row";
        L: Record "P949 Install Log";
        Rows: DataTransfer;
        Flds: DataTransfer;
        T: Text;
    begin
        R.K := 'I1';
        if R.Insert() then;
        T := StrSubstNo('after insert=%1', Database.IsInWriteTransaction());
        Commit();
        T += StrSubstNo(' | after commit=%1', Database.IsInWriteTransaction());
        Rows.SetTables(Database::"P949 Row", Database::"P949 Copy");
        Rows.AddFieldValue(R.FieldNo(K), R.FieldNo(K));
        T += StrSubstNo(' | set up=%1', Database.IsInWriteTransaction());
        Rows.CopyRows();
        T += StrSubstNo(' | copyrows=%1', Database.IsInWriteTransaction());
        Commit();
        T += StrSubstNo(' | after commit=%1', Database.IsInWriteTransaction());
        Flds.SetTables(Database::"P949 Row", Database::"P949 Copy");
        Flds.AddJoin(R.FieldNo(K), R.FieldNo(K));
        Flds.AddConstantValue(7, R.FieldNo(A));
        Flds.CopyFields();
        T += StrSubstNo(' | copyfields=%1', Database.IsInWriteTransaction());
        Commit();
        L.K := 1;
        L.T := CopyStr(T, 1, 250);
        if not L.Insert() then
            L.Modify();
    end;
}

codeunit 71892 "P949 Tests"
{
    Subtype = Test;
    TestPermissions = Disabled;

    var
        TaskId: Guid;

    local procedure Seed()
    var
        R: Record "P949 Row";
    begin
        R.DeleteAll();
        R.K := 'A';
        R.Insert();
        IsolatedStorage.Set('p949', 'v', DataScope::Module);
        if not NumberSequence.Exists('P949') then
            NumberSequence.Insert('P949');
        if NumberSequence.Exists('P949N') then
            NumberSequence.Delete('P949N');
        Commit();
    end;

    local procedure Op(Which: Text)
    var
        R: Record "P949 Row";
        T: Record "P949 Row" temporary;
        N: BigInteger;
    begin
        case Which of
            'nothing':
                ;
            'get':
                R.Get('A');
            'insert':
                begin
                    R.K := 'B';
                    R.Insert();
                end;
            'modify':
                begin
                    R.Get('A');
                    R.A := 1;
                    R.Modify();
                end;
            'modify-unchanged':
                begin
                    R.Get('A');
                    R.Modify();
                end;
            'modifyall':
                R.ModifyAll(A, 2);
            'modifyall-no-rows':
                begin
                    R.SetRange(K, 'NONE');
                    R.ModifyAll(A, 2);
                end;
            'delete':
                begin
                    R.Get('A');
                    R.Delete();
                end;
            'deleteall':
                R.DeleteAll();
            'deleteall-no-rows':
                begin
                    R.SetRange(K, 'NONE');
                    R.DeleteAll();
                end;
            'truncate':
                R.Truncate();
            'rename':
                begin
                    R.Get('A');
                    R.Rename('Z');
                end;
            'rename-same-key':
                begin
                    R.Get('A');
                    R.Rename('A');
                end;
            'temp-insert':
                begin
                    T.K := 'B';
                    T.Insert();
                end;
            'temp-rename':
                begin
                    T.K := 'B';
                    T.Insert();
                    T.Rename('Z');
                end;
            'temp-locktable':
                begin
                    T.LockTable();
                    if T.FindFirst() then;
                end;
            'temp-findset-true':
                if T.FindSet(true) then;
            'storage-delete':
                IsolatedStorage.Delete('p949', DataScope::Module);
            'storage-delete-missing':
                if IsolatedStorage.Delete('p949-none', DataScope::Module) then;
            'storage-setencrypted':
                IsolatedStorage.SetEncrypted('p949', 'w', DataScope::Module);
            'storage-get-contains':
                if IsolatedStorage.Contains('p949', DataScope::Module) then;
            'createtask':
                // Not ready, so it never starts; cancelled below.
                TaskId := TaskScheduler.CreateTask(Codeunit::"P949 Noop", 0, false, CompanyName(), CurrentDateTime() + 86400000);
            'numberseq-next':
                N := NumberSequence.Next('P949');
            'numberseq-current':
                N := NumberSequence.Current('P949');
            'numberseq-insert':
                NumberSequence.Insert('P949N');
            else
                Error('no such operation %1', Which);
        end;
    end;

    local procedure W(Which: Text)
    var
        AtStart: Boolean;
        After: Boolean;
    begin
        Seed();
        AtStart := Database.IsInWriteTransaction();
        Op(Which);
        After := Database.IsInWriteTransaction();
        Cancel();
        Error('MEASURED W %1: start=%2 after=%3', Which, AtStart, After);
    end;

    local procedure RunAfter(Which: Text)
    var
        Ok: Boolean;
    begin
        Seed();
        Op(Which);
        Ok := Codeunit.Run(Codeunit::"P949 Noop");
        Cancel();
        Error('MEASURED R %1: ok=%2', Which, Ok);
    end;

    local procedure Cancel()
    begin
        if IsNullGuid(TaskId) then
            exit;
        if TaskScheduler.CancelTask(TaskId) then;
        Clear(TaskId);
        Commit();
    end;

    [Test] procedure W_Nothing() begin W('nothing'); end;
    [Test] procedure W_Get() begin W('get'); end;
    [Test] procedure W_Insert() begin W('insert'); end;
    [Test] procedure W_Modify() begin W('modify'); end;
    [Test] procedure W_ModifyUnchanged() begin W('modify-unchanged'); end;
    [Test] procedure W_ModifyAll() begin W('modifyall'); end;
    [Test] procedure W_ModifyAllNoRows() begin W('modifyall-no-rows'); end;
    [Test] procedure W_Delete() begin W('delete'); end;
    [Test] procedure W_DeleteAll() begin W('deleteall'); end;
    [Test] procedure W_DeleteAllNoRows() begin W('deleteall-no-rows'); end;
    [Test] procedure W_Truncate() begin W('truncate'); end;
    [Test] procedure W_Rename() begin W('rename'); end;
    [Test] procedure W_RenameSameKey() begin W('rename-same-key'); end;
    [Test] procedure W_TempInsert() begin W('temp-insert'); end;
    [Test] procedure W_TempRename() begin W('temp-rename'); end;
    [Test] procedure W_StorageDelete() begin W('storage-delete'); end;
    [Test] procedure W_StorageDeleteMissing() begin W('storage-delete-missing'); end;
    [Test] procedure W_StorageSetEncrypted() begin W('storage-setencrypted'); end;
    [Test] procedure W_StorageContains() begin W('storage-get-contains'); end;
    [Test] procedure W_CreateTask() begin W('createtask'); end;
    [Test] procedure W_NumberSeqNext() begin W('numberseq-next'); end;
    [Test] procedure W_NumberSeqCurrent() begin W('numberseq-current'); end;
    [Test] procedure W_NumberSeqInsert() begin W('numberseq-insert'); end;

    [Test] procedure R_Nothing() begin RunAfter('nothing'); end;
    [Test] procedure R_Insert() begin RunAfter('insert'); end;
    [Test] procedure R_Modify() begin RunAfter('modify'); end;
    [Test] procedure R_Delete() begin RunAfter('delete'); end;
    [Test] procedure R_Rename() begin RunAfter('rename'); end;
    [Test] procedure R_TempInsert() begin RunAfter('temp-insert'); end;
    [Test] procedure R_TempRename() begin RunAfter('temp-rename'); end;
    [Test] procedure R_TempLockTable() begin RunAfter('temp-locktable'); end;
    [Test] procedure R_TempFindSetTrue() begin RunAfter('temp-findset-true'); end;
    [Test] procedure R_StorageDelete() begin RunAfter('storage-delete'); end;
    [Test] procedure R_StorageSetEncrypted() begin RunAfter('storage-setencrypted'); end;
    [Test] procedure R_CreateTask() begin RunAfter('createtask'); end;
    [Test] procedure R_NumberSeqNext() begin RunAfter('numberseq-next'); end;
    [Test] procedure R_NumberSeqInsert() begin RunAfter('numberseq-insert'); end;

    [Test] procedure S_Nothing() begin Sub('nothing'); end;
    [Test] procedure S_Write() begin Sub('write'); end;
    [Test] procedure S_RunOk() begin Sub('run-ok'); end;
    [Test] procedure S_RunFail() begin Sub('run-fail'); end;
    [Test] procedure S_RunOkWrite() begin Sub('run-ok-write'); end;
    [Test] procedure S_RunFailWrite() begin Sub('run-fail-write'); end;

    local procedure Sub(Mode: Text)
    var
        H: Record "P949 Host" temporary;
        R: Record "P949 Row";
        S: Codeunit "P949 State";
    begin
        Seed();
        S.Start(Mode);
        H.Validate("Long Field", 'X');
        Error('MEASURED S %1: %2 kept row=%3', Mode, S.Result(), R.Get('RUN'));
    end;

    // ENG-262: an error rolls a rename back, a commit keeps it.
    [Test]
    procedure X_RenameRollsBack()
    var
        R: Record "P949 Row";
        AfterError: Boolean;
    begin
        Seed();
        asserterror RenameAndFail();
        AfterError := R.Get('Z');
        R.Get('A');
        R.Rename('Z');
        Commit();
        asserterror Error('x');
        Error('MEASURED X rename: kept after an error=%1, kept after commit and an error=%2', AfterError, R.Get('Z'));
    end;

    local procedure RenameAndFail()
    var
        R: Record "P949 Row";
    begin
        R.Get('A');
        R.Rename('Z');
        Error('stop');
    end;

    [Test]
    procedure X_DataTransferAtInstall()
    var
        L: Record "P949 Install Log";
    begin
        if L.Get(1) then;
        Error('MEASURED X datatransfer: %1', L.T);
    end;

    [Test]
    procedure X_DataTransferOutsideInstall()
    begin
        Seed();
        asserterror Copy();
        Error('MEASURED X datatransfer outside install: %1', GetLastErrorText());
    end;

    local procedure Copy()
    var
        R: Record "P949 Row";
        Rows: DataTransfer;
    begin
        Rows.SetTables(Database::"P949 Row", Database::"P949 Copy");
        Rows.AddFieldValue(R.FieldNo(K), R.FieldNo(K));
        Rows.CopyRows();
        Error('ran, open=%1', Database.IsInWriteTransaction());
    end;
}
