// Every test reports through Error('MEASURED ...') (red by design), or fails with BC's own error when the error is
// the answer. Each test seeds its own rows first. "rows" = the stored V of T rows 1 and 2 (and 99 if present) read
// through a fresh variable after the operation.
codeunit 71740 "P187 Tests"
{
    Subtype = Test;
    // Windows Cronus's runner applies restrictive test permissions otherwise (Insert on "P187 T" refused).
    TestPermissions = Disabled;

    local procedure Seed()
    var
        T: Record "P187 T";
        B: Record "P187 B";
        L: Record "P187 L";
        C: Codeunit "P187 Counter";
    begin
        T.DeleteAll();
        B.DeleteAll();
        L.DeleteAll();
        T.K := 1;
        T.V := 10;
        T.Insert();
        T.K := 2;
        T.V := 20;
        T.Insert();
        B.K := 1;
        B.V := 100;
        B.Insert();
        AddL(1, 1, 1);
        AddL(2, 1, 2);
        AddL(3, 2, 4);
        C.Reset();
    end;

    local procedure AddL(E: Integer; K: Integer; A: Decimal)
    var
        L: Record "P187 L";
    begin
        L.EntryNo := E;
        L.K := K;
        L.Amount := A;
        L.Insert();
    end;

    local procedure Rows(): Text
    var
        T: Record "P187 T";
        S: Text;
    begin
        if T.FindSet() then
            repeat
                S += StrSubstNo('r%1=%2 ', T.K, T.V);
            until T.Next() = 0;
        exit(S);
    end;

    // P1: Init, set an existing key, Modify. Error, or overwrite with the init values?
    [Test]
    procedure P1_InitExistingKeyModify()
    var
        R: Record "P187 T";
    begin
        Seed();
        R.Init();
        R.K := 1;
        R.Modify();
        Error('MEASURED P1 Modify ok; rows %1', Rows());
    end;

    // P1b: Get, Init, Modify: does Init keep the row (key) and blank the rest?
    [Test]
    procedure P1b_GetInitModify()
    var
        R: Record "P187 T";
    begin
        Seed();
        R.Get(1);
        R.Init();
        Error('MEASURED P1b after Init K=%1 V=%2; %3', R.K, R.V, ModifyAndRows(R));
    end;

    local procedure ModifyAndRows(var R: Record "P187 T"): Text
    begin
        R.Modify();
        exit('Modify ok; rows ' + Rows());
    end;

    // P3: a key that does not exist, never loaded, Modify.
    [Test]
    procedure P3_MissingKeyModify()
    var
        R: Record "P187 T";
    begin
        Seed();
        R.K := 99;
        R.V := 9;
        R.Modify();
        Error('MEASURED P3 Modify ok; rows %1', Rows());
    end;

    // P18: d11's core shape: an existing key set by hand, no Init, never loaded, Modify.
    [Test]
    procedure P18_KeyByHandModify()
    var
        R: Record "P187 T";
    begin
        Seed();
        R.K := 1;
        R.V := 55;
        R.Modify();
        Error('MEASURED P18 Modify ok; rows %1', Rows());
    end;

    // P19: Clear, then Modify (key 0: no such row).
    [Test]
    procedure P19_ClearModify()
    var
        R: Record "P187 T";
    begin
        Seed();
        R.Get(1);
        Clear(R);
        Error('MEASURED P19 after Clear K=%1 V=%2; %3', R.K, R.V, ModifyAndRows(R));
    end;

    // P19b: Clear on a loaded record, set the key back, Modify.
    [Test]
    procedure P19b_ClearKeyBackModify()
    var
        R: Record "P187 T";
    begin
        Seed();
        R.Get(1);
        Clear(R);
        R.K := 1;
        Error('MEASURED P19b %1', ModifyAndRows(R));
    end;

    // P20: reads after Init: TestField on a field Init left at its init value, and CalcFields.
    [Test]
    procedure P20_InitTestField()
    var
        R: Record "P187 T";
    begin
        Seed();
        R.Init();
        R.V := 5;
        R.TestField(V);
        R.TestField(V, 5);
        Error('MEASURED P20 TestField ok after Init');
    end;

    [Test]
    procedure P20b_InitCalcFields()
    var
        R: Record "P187 T";
        Before: Text;
        After: Decimal;
    begin
        Seed();
        R.Init();
        R.CalcFields(F);
        Before := StrSubstNo('Init K=%1 CalcFields F=%2', R.K, R.F);
        After := CalcF(R, 1);
        Error('MEASURED P20b %1; key 1 then F=%2', Before, After);
    end;

    local procedure CalcF(var R: Record "P187 T"; K: Integer): Decimal
    begin
        R.K := K;
        R.CalcFields(F);
        exit(R.F);
    end;

    // P4: GetTable of a never-loaded record (key set by hand), then RecordRef.Modify.
    [Test]
    procedure P4_GetTableUnloadedModify()
    var
        E: Record "P187 T";
        RR: RecordRef;
    begin
        Seed();
        E.K := 1;
        E.V := 77;
        RR.GetTable(E);
        RR.Modify();
        Error('MEASURED P4 RR.Modify ok; rows %1', Rows());
    end;

    // P4b: GetTable of a record with no key at all (K = 0, no such row), then RecordRef.Modify.
    [Test]
    procedure P4b_GetTableEmptyModify()
    var
        E: Record "P187 T";
        RR: RecordRef;
    begin
        Seed();
        RR.GetTable(E);
        RR.Modify();
        Error('MEASURED P4b RR.Modify ok; rows %1', Rows());
    end;

    // P5: TransferFields into A; which row does A.Modify write? Source B: loaded (K=1 V=100) or never loaded
    // (K=2 V=200 set by hand; B has no row 2). InitPrimaryKeyFields default (true) and false.
    [Test]
    procedure P5a_LoadedA_TransferLoadedB()
    var
        A: Record "P187 T";
        B: Record "P187 B";
    begin
        Seed();
        A.Get(2);
        B.Get(1);
        A.TransferFields(B);
        Error('MEASURED P5a A.K=%1 A.V=%2; %3', A.K, A.V, ModifyAndRows(A));
    end;

    [Test]
    procedure P5b_LoadedA_TransferUnloadedB()
    var
        A: Record "P187 T";
        B: Record "P187 B";
    begin
        Seed();
        A.Get(1);
        B.K := 2;
        B.V := 200;
        A.TransferFields(B);
        Error('MEASURED P5b A.K=%1 A.V=%2; %3', A.K, A.V, ModifyAndRows(A));
    end;

    [Test]
    procedure P5c_LoadedA_TransferLoadedB_KeepKey()
    var
        A: Record "P187 T";
        B: Record "P187 B";
    begin
        Seed();
        A.Get(2);
        B.Get(1);
        A.TransferFields(B, false);
        Error('MEASURED P5c A.K=%1 A.V=%2; %3', A.K, A.V, ModifyAndRows(A));
    end;

    [Test]
    procedure P5d_LoadedA_TransferUnloadedB_KeepKey()
    var
        A: Record "P187 T";
        B: Record "P187 B";
    begin
        Seed();
        A.Get(2);
        B.K := 7;
        B.V := 300;
        A.TransferFields(B, false);
        Error('MEASURED P5d A.K=%1 A.V=%2; %3', A.K, A.V, ModifyAndRows(A));
    end;

    [Test]
    procedure P5e_UnloadedA_TransferLoadedB()
    var
        A: Record "P187 T";
        B: Record "P187 B";
    begin
        Seed();
        B.Get(1);
        A.TransferFields(B);
        Error('MEASURED P5e A.K=%1 A.V=%2; %3', A.K, A.V, ModifyAndRows(A));
    end;

    [Test]
    procedure P5f_UnloadedA_TransferLoadedB_KeepKey()
    var
        A: Record "P187 T";
        B: Record "P187 B";
    begin
        Seed();
        A.K := 2;
        B.Get(1);
        A.TransferFields(B, false);
        Error('MEASURED P5f A.K=%1 A.V=%2; %3', A.K, A.V, ModifyAndRows(A));
    end;

    // P6: Copy and := from a loaded or never-loaded source of the same table, then Modify.
    [Test]
    procedure P6a_CopyLoaded()
    var
        A: Record "P187 T";
        B: Record "P187 T";
    begin
        Seed();
        B.Get(2);
        A.Copy(B);
        A.V := 21;
        Error('MEASURED P6a %1', ModifyAndRows(A));
    end;

    [Test]
    procedure P6b_CopyUnloaded()
    var
        A: Record "P187 T";
        B: Record "P187 T";
    begin
        Seed();
        B.K := 1;
        B.V := 66;
        A.Copy(B);
        Error('MEASURED P6b %1', ModifyAndRows(A));
    end;

    [Test]
    procedure P6c_AssignLoaded()
    var
        A: Record "P187 T";
        B: Record "P187 T";
    begin
        Seed();
        B.Get(2);
        A := B;
        A.V := 22;
        Error('MEASURED P6c %1', ModifyAndRows(A));
    end;

    [Test]
    procedure P6d_AssignUnloaded()
    var
        A: Record "P187 T";
        B: Record "P187 T";
    begin
        Seed();
        B.K := 1;
        B.V := 67;
        A := B;
        Error('MEASURED P6d %1', ModifyAndRows(A));
    end;

    // P6e: := from a never-loaded source with a key that has no row.
    [Test]
    procedure P6e_AssignUnloadedMissingKey()
    var
        A: Record "P187 T";
        B: Record "P187 T";
    begin
        Seed();
        A.Get(1);
        B.K := 98;
        A := B;
        Error('MEASURED P6e %1', ModifyAndRows(A));
    end;

    // P7: what a failed, tested Get leaves in a loaded record.
    [Test]
    procedure P7_FailedGetKeepsRecord()
    var
        A: Record "P187 T";
        Before: Text;
    begin
        Seed();
        A.Get(1);
        A.V := 11;
        Before := StrSubstNo('K=%1 V=%2', A.K, A.V);
        if not A.Get(99) then;
        Error('MEASURED P7 before %1 after K=%2 V=%3', Before, A.K, A.V);
    end;

    // P8 (ENG-181): a case over `true` with call patterns: is the second pattern evaluated when the first matches?
    [Test]
    procedure P8a_CaseTruePatterns()
    var
        C: Codeunit "P187 Counter";
        Hit: Integer;
    begin
        Seed();
        case true of
            F1(true):
                Hit := 1;
            F2(true):
                Hit := 2;
        end;
        Error('MEASURED P8a hit=%1 calls=%2', Hit, C.GetLog());
    end;

    // P8b: one branch with two patterns, the first matching.
    [Test]
    procedure P8b_CaseTwoPatterns()
    var
        C: Codeunit "P187 Counter";
        Hit: Integer;
    begin
        Seed();
        case true of
            F1(true), F2(true):
                Hit := 1;
        end;
        Error('MEASURED P8b hit=%1 calls=%2', Hit, C.GetLog());
    end;

    // P8c: the first pattern false: are later patterns evaluated in order, and does evaluation stop at the match?
    [Test]
    procedure P8c_CaseFirstFalse()
    var
        C: Codeunit "P187 Counter";
        Hit: Integer;
    begin
        Seed();
        case true of
            F1(false):
                Hit := 1;
            F2(true):
                Hit := 2;
            F3(true):
                Hit := 3;
        end;
        Error('MEASURED P8c hit=%1 calls=%2', Hit, C.GetLog());
    end;

    local procedure F1(Res: Boolean): Boolean
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump('F1');
        exit(Res);
    end;

    local procedure F2(Res: Boolean): Boolean
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump('F2');
        exit(Res);
    end;

    local procedure F3(Res: Boolean): Boolean
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump('F3');
        exit(Res);
    end;

    // P9: a by-var record changed inside asserterror before the error: is the variable change kept? The row?
    [Test]
    procedure P9_AssertErrorByVar()
    var
        R: Record "P187 T";
    begin
        Seed();
        R.Get(1);
        asserterror ChangeAndFail(R);
        Error('MEASURED P9 var K=%1 V=%2; rows %3', R.K, R.V, Rows());
    end;

    local procedure ChangeAndFail(var R: Record "P187 T")
    begin
        R.V := 5;
        R.Modify();
        R.Get(2);
        Error('boom');
    end;

    // P10: CalcSums and CalcFields on never-loaded records, unfiltered and filtered.
    [Test]
    procedure P10_CalcOnUnloaded()
    var
        L1: Record "P187 L";
        L2: Record "P187 L";
        T1: Record "P187 T";
        T2: Record "P187 T";
    begin
        Seed();
        L1.CalcSums(Amount);
        L2.SetRange(K, 1);
        L2.CalcSums(Amount);
        T1.CalcFields(F);
        T2.SetRange(K, 2);
        T2.CalcFields(F);
        Error('MEASURED P10 CalcSums unfiltered=%1 filtered K=1=%2; CalcFields K=0 F=%3, filter K=2 (K still %4) F=%5',
            L1.Amount, L2.Amount, T1.F, T2.K, T2.F);
    end;

    // P14: a codeunit instance seeded by a procedure, then CU.Run(); and Codeunit.Run on the id.
    [Test]
    procedure P14_SeedThenRun()
    var
        CU: Codeunit "P187 Run CU";
        C: Codeunit "P187 Counter";
    begin
        Seed();
        CU.Seed();
        CU.Run();
        Codeunit.Run(Codeunit::"P187 Run CU");
        Error('MEASURED P14 %1', C.GetLog());
    end;

    // P15: a by-value RecordRef loaded in the callee, then read and modified by the caller; control: a by-value
    // Record.
    [Test]
    procedure P15a_ByValueRecordRef()
    var
        RR: RecordRef;
        FR: FieldRef;
        KR: FieldRef;
    begin
        Seed();
        RR.Open(Database::"P187 T");
        LoadRR(RR);
        KR := RR.Field(1);
        FR := RR.Field(2);
        Error('MEASURED P15a caller K=%1 V=%2', Format(KR.Value), Format(FR.Value));
    end;

    [Test]
    procedure P15b_ByValueRecordRefModify()
    var
        RR: RecordRef;
        FR: FieldRef;
    begin
        Seed();
        RR.Open(Database::"P187 T");
        LoadRR(RR);
        FR := RR.Field(2);
        FR.Value := 12;
        RR.Modify();
        Error('MEASURED P15b RR.Modify ok; rows %1', Rows());
    end;

    [Test]
    procedure P15c_ByValueRecord()
    var
        R: Record "P187 T";
    begin
        Seed();
        LoadR(R);
        Error('MEASURED P15c caller K=%1 V=%2', R.K, R.V);
    end;

    // P15d-h (ENG-243, Fable r1 F1): the callee, not the caller, opens or replaces the by-value RecordRef.
    // P15d: the caller never opens RR; the callee opens and loads it. Does the caller see an open, loaded RR?
    [Test]
    procedure P15d_CalleeOpens()
    var
        RR: RecordRef;
    begin
        Seed();
        OpenLoadRR(RR);
        Error('MEASURED P15d caller open=%1', RecRefState(RR));
    end;

    // P15e: as P15d, then the caller writes a field and modifies.
    [Test]
    procedure P15e_CalleeOpensThenModify()
    var
        RR: RecordRef;
        FR: FieldRef;
    begin
        Seed();
        OpenLoadRR(RR);
        FR := RR.Field(2);
        FR.Value := 13;
        RR.Modify();
        Error('MEASURED P15e RR.Modify ok; rows %1', Rows());
    end;

    // P15f: the caller opens RR; the callee assigns another, loaded RecordRef to its parameter.
    [Test]
    procedure P15f_CalleeReassigns()
    var
        RR: RecordRef;
    begin
        Seed();
        RR.Open(Database::"P187 T");
        ReassignRR(RR);
        Error('MEASURED P15f caller %1', RecRefState(RR));
    end;

    // P15g: the caller opens RR on table B; the callee closes it, opens it on T and loads.
    [Test]
    procedure P15g_CalleeClosesReopens()
    var
        RR: RecordRef;
    begin
        Seed();
        RR.Open(Database::"P187 B");
        ReopenLoadRR(RR);
        Error('MEASURED P15g caller %1', RecRefState(RR));
    end;

    // P15h: the caller opens RR on table B; the callee clears it, opens it on T and loads.
    [Test]
    procedure P15h_CalleeClearsReopens()
    var
        RR: RecordRef;
    begin
        Seed();
        RR.Open(Database::"P187 B");
        ClearLoadRR(RR);
        Error('MEASURED P15h caller %1', RecRefState(RR));
    end;

    local procedure ClearLoadRR(R: RecordRef)
    begin
        Clear(R);
        R.Open(Database::"P187 T");
        R.FindFirst();
    end;

    local procedure RecRefState(RR: RecordRef): Text
    var
        KR: FieldRef;
        FR: FieldRef;
    begin
        if RR.Number = 0 then
            exit('not open');
        KR := RR.Field(1);
        FR := RR.Field(2);
        exit(StrSubstNo('table=%1 K=%2 V=%3', RR.Number, Format(KR.Value), Format(FR.Value)));
    end;

    local procedure OpenLoadRR(R: RecordRef)
    begin
        R.Open(Database::"P187 T");
        R.FindFirst();
    end;

    local procedure ReassignRR(R: RecordRef)
    var
        Other: RecordRef;
    begin
        Other.Open(Database::"P187 T");
        Other.FindLast();
        R := Other;
    end;

    local procedure ReopenLoadRR(R: RecordRef)
    begin
        R.Close();
        R.Open(Database::"P187 T");
        R.FindFirst();
    end;

    local procedure LoadRR(RR: RecordRef)
    begin
        RR.FindFirst();
    end;

    local procedure LoadR(R: Record "P187 T")
    begin
        R.FindFirst();
    end;

    // P16: Message, Format and StrSubstNo of a record leave it unchanged (an unsaved field change survives).
    [Test]
    [HandlerFunctions('MsgHandler')]
    procedure P16_FormatLeavesRecord()
    var
        A: Record "P187 T";
        S: Text;
    begin
        Seed();
        A.Get(1);
        A.V := 42;
        Message('%1', A);
        S := Format(A);
        S := StrSubstNo('%1', A);
        Error('MEASURED P16 after Message/Format/StrSubstNo K=%1 V=%2 (Format gave %3)', A.K, A.V, S);
    end;

    [MessageHandler]
    procedure MsgHandler(Msg: Text[1024])
    begin
    end;

    // P21: a TryFunction that loads a by-var record, then raises: the caller's record after a tested false.
    [Test]
    procedure P21_TryFunctionLoadThenRaise()
    var
        R: Record "P187 T";
        Ok: Boolean;
    begin
        Seed();
        Ok := TryLoadFail(R);
        Error('MEASURED P21 returned %1; caller K=%2 V=%3', Ok, R.K, R.V);
    end;

    [TryFunction]
    local procedure TryLoadFail(var R: Record "P187 T")
    begin
        R.Get(2);
        Error('fail after load');
    end;
}
