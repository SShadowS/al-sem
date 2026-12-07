// Batch 2 (pages, report, XMLport). Every test reports the trigger log through Error('MEASURED ...').
codeunit 71750 "P187 Tests 2"
{
    Subtype = Test;
    // Windows Cronus's runner applies restrictive test permissions otherwise (Insert on "P187 T" refused).
    TestPermissions = Disabled;

    local procedure Seed(Mode: Text)
    var
        T: Record "P187 T";
        L: Record "P187 L";
        C: Codeunit "P187 Counter";
    begin
        T.DeleteAll();
        L.DeleteAll();
        T.K := 1;
        T.V := 10;
        T.Insert();
        T.K := 2;
        T.V := 20;
        T.Insert();
        AddL(1, 1, 1);
        AddL(2, 1, 2);
        AddL(3, 2, 4);
        C.Reset();
        C.SetMode(Mode);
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

    local procedure Log(): Text
    var
        C: Codeunit "P187 Counter";
    begin
        exit(C.GetLog());
    end;

    // P2: Rec.Modify() in OnNewRecord.
    [Test]
    procedure P2_ModifyInOnNewRecord()
    var
        TP: TestPage "P187 Card";
    begin
        Seed('P2');
        TP.OpenNew();
        Error('MEASURED P2 %1', Log());
    end;

    // P2b: Rec.Modify() in OnInsertRecord (a new record entered on the page, then the page closed).
    [Test]
    procedure P2b_ModifyInOnInsertRecord()
    var
        TP: TestPage "P187 Card";
    begin
        Seed('P2b');
        TP.OpenNew();
        TP.K.SetValue(5);
        TP.V.SetValue(50);
        TP.Close();
        Error('MEASURED P2b %1 | rows %2', Log(), Rows());
    end;

    // P11: Rec in the page extension's field and action triggers, the page on row 1.
    [Test]
    procedure P11_PageExtTriggers()
    var
        TP: TestPage "P187 Card";
        R: Record "P187 T";
    begin
        Seed('');
        R.Get(1);
        TP.OpenEdit();
        TP.GoToRecord(R);
        TP.V.SetValue(33);
        TP.Act.Invoke();
        Error('MEASURED P11 %1', Log());
    end;

    // P12a: CurrPage.SetRecord inside a page procedure on a page variable that is not running.
    [Test]
    procedure P12a_CurrPageSetRecord()
    var
        P: Page "P187 Card";
        R: Record "P187 T";
        Res: Text;
    begin
        Seed('');
        R.Get(2);
        Res := P.SetAndRead(R);
        Error('MEASURED P12a Rec after CurrPage.SetRecord: %1 | %2', Res, Log());
    end;

    // P12b: Page.SetRecord from the caller, then a page procedure reads Rec (page not running).
    [Test]
    procedure P12b_SetRecordThenRead()
    var
        P: Page "P187 Card";
        R: Record "P187 T";
        Res: Text;
    begin
        Seed('');
        R.Get(2);
        P.SetRecord(R);
        Res := P.ReadRec();
        Error('MEASURED P12b Rec after P.SetRecord: %1 | %2', Res, Log());
    end;

    // P13a: Page.Run(Id, LoadedRec).
    [Test]
    procedure P13a_RunWithRecord()
    var
        TP: TestPage "P187 Card";
        R: Record "P187 T";
    begin
        Seed('');
        R.Get(2);
        TP.Trap();
        Page.Run(Page::"P187 Card", R);
        TP.Close();
        Error('MEASURED P13a %1', Log());
    end;

    // P13b: SetRecord, then Run.
    [Test]
    procedure P13b_SetRecordThenRun()
    var
        TP: TestPage "P187 Card";
        P: Page "P187 Card";
        R: Record "P187 T";
    begin
        Seed('');
        R.Get(2);
        P.SetRecord(R);
        TP.Trap();
        P.Run();
        TP.Close();
        Error('MEASURED P13b %1', Log());
    end;

    // P13c: SetTableView on a filter (K = 2), then Run.
    [Test]
    procedure P13c_SetTableViewThenRun()
    var
        TP: TestPage "P187 Card";
        P: Page "P187 Card";
        R: Record "P187 T";
    begin
        Seed('');
        R.SetRange(K, 2);
        P.SetTableView(R);
        TP.Trap();
        P.Run();
        TP.Close();
        Error('MEASURED P13c %1', Log());
    end;

    // P13d: opened with no record.
    [Test]
    procedure P13d_OpenNoRecord()
    var
        TP: TestPage "P187 Card";
    begin
        Seed('');
        TP.OpenView();
        TP.Close();
        Error('MEASURED P13d %1', Log());
    end;

    // P24: OnFindRecord, OnNextRecord, OnQueryClosePage, OnClosePage on a list opened on its rows.
    [Test]
    procedure P24_ListFindNextClose()
    var
        TL: TestPage "P187 List";
    begin
        Seed('');
        TL.OpenView();
        TL.First();
        TL.Next();
        TL.Close();
        Error('MEASURED P24 %1', Log());
    end;

    // P22: report dataitem triggers (no request page).
    [Test]
    procedure P22_ReportDataItems()
    begin
        Seed('');
        Report.Run(Report::"P187 Rep", false);
        Error('MEASURED P22 %1', Log());
    end;

    // P17: the report's request page triggers.
    [Test]
    [HandlerFunctions('ReqHandler')]
    procedure P17_RequestPage()
    begin
        Seed('');
        Report.Run(Report::"P187 Rep", true);
        Error('MEASURED P17 %1', Log());
    end;

    // P17b: the same through RunModal (P17's Report.Run failed with BC's generic "transaction is stopped").
    [Test]
    [HandlerFunctions('ReqHandler')]
    procedure P17b_RequestPageRunModal()
    begin
        Seed('');
        Report.RunModal(Report::"P187 Rep", true);
        Error('MEASURED P17b %1', Log());
    end;

    [RequestPageHandler]
    procedure ReqHandler(var RP: TestRequestPage "P187 Rep")
    begin
        RP.OK().Invoke();
    end;

    // P17c-e: isolate P17's failure (see the reports' comment).
    [Test]
    [HandlerFunctions('ReqHandlerC')]
    procedure P17c_RequestPageNoTriggers()
    begin
        Seed('');
        Report.Run(Report::"P187 Rep C", true);
        Error('MEASURED P17c %1', Log());
    end;

    [Test]
    [HandlerFunctions('ReqHandlerD')]
    procedure P17d_RequestPagePlainTrigger()
    begin
        Seed('');
        Report.Run(Report::"P187 Rep D", true);
        Error('MEASURED P17d %1', Log());
    end;

    [Test]
    procedure P17e_NoRequestPage()
    begin
        Seed('');
        Report.Run(Report::"P187 Rep E", true);
        Error('MEASURED P17e %1', Log());
    end;

    // P17f: as P17d, with the seeding committed first (is it the open write transaction?).
    [Test]
    [HandlerFunctions('ReqHandlerD')]
    procedure P17f_CommitThenRequestPage()
    begin
        Seed('');
        Commit();
        Report.Run(Report::"P187 Rep D", true);
        Error('MEASURED P17f %1', Log());
    end;

    // P17g: P17's own report, seeding committed first.
    [Test]
    [HandlerFunctions('ReqHandler')]
    procedure P17g_CommitThenP17()
    begin
        Seed('');
        Commit();
        Report.Run(Report::"P187 Rep", true);
        Error('MEASURED P17g %1', Log());
    end;

    [RequestPageHandler]
    procedure ReqHandlerC(var RP: TestRequestPage "P187 Rep C")
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump('C handler');
        RP.OK().Invoke();
    end;

    [RequestPageHandler]
    procedure ReqHandlerD(var RP: TestRequestPage "P187 Rep D")
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump('D handler');
        RP.OK().Invoke();
    end;

    // P23: XMLport import of one new row (K = 5) and one row whose key exists (K = 1).
    [Test]
    procedure P23_XmlportImport()
    var
        X: Record "P187 X" temporary;
        OS: OutStream;
        IS: InStream;
    begin
        Seed('');
        X.Data.CreateOutStream(OS);
        OS.WriteText('<Root><T><K>5</K><V>50</V></T></Root>');
        X.Data.CreateInStream(IS);
        Xmlport.Import(Xmlport::"P187 Xml", IS);
        Error('MEASURED P23 %1 | rows %2', Log(), Rows());
    end;
}
