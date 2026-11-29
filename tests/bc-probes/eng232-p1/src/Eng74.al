// ENG-74: what CurrReport.Skip / Break / Quit do, per trigger, called directly in the trigger and from a helper
// procedure. A processing-only report with two data items over PP Row traces every trigger it enters and, after each
// call, whether the code after it ran ("after-<call>"); each trigger also traces after its helper call
// ("after-act-<trigger>"), so a helper's call ending its calling trigger shows. PP Trace's mode picks the trigger
// and the call:
// - "<call>-<trigger>": the call made in the helper Act, trigger one of prereport, pre1 (D1's OnPreDataItem), agr1
//   (D1's OnAfterGetRecord, first row only), post1 (D1's OnPostDataItem);
// - "d<call>-<trigger>": the call made directly in the trigger (agr1, pre1, prereport);
// - "helper-skip-agr1": a report procedure that calls Skip, from D1's OnAfterGetRecord;
// - "shadow-skip-agr1": `CurrReport.Skip()` on a local named CurrReport of a codeunit type.
// ExternalSkip / ExternalBreak / ExternalQuit are called through a report variable with no run.
// A second report nests D2 under D1 ("PP Rep Nested"): Break and Quit in the inner data item, Skip and Break on a
// parent row.
report 71678 "PP Rep"
{
    ProcessingOnly = true;
    UseRequestPage = false;

    dataset
    {
        dataitem(D1; "PP Row")
        {
            DataItemTableView = sorting(K);

            trigger OnPreDataItem()
            begin
                Tr('pre1');
                case Mode() of
                    'dbreak-pre1':
                        begin
                            CurrReport.Break();
                            Tr('after-dbreak');
                        end;
                    'dquit-pre1':
                        begin
                            CurrReport.Quit();
                            Tr('after-dquit');
                        end;
                end;
                Act('pre1');
                Tr('after-act-pre1');
            end;

            trigger OnAfterGetRecord()
            begin
                Tr('agr1:' + Format(D1.K));
                if D1.K = 1 then begin
                    case Mode() of
                        'helper-skip-agr1':
                            begin
                                HelperSkip();
                                Tr('after-helper');
                            end;
                        'dskip-agr1':
                            begin
                                CurrReport.Skip();
                                Tr('after-dskip');
                            end;
                        'dbreak-agr1':
                            begin
                                CurrReport.Break();
                                Tr('after-dbreak');
                            end;
                        'dquit-agr1':
                            begin
                                CurrReport.Quit();
                                Tr('after-dquit');
                            end;
                        'shadow-skip-agr1':
                            begin
                                ShadowSkip();
                                Tr('after-shadow');
                            end;
                        else begin
                            Act('agr1');
                            Tr('after-act-agr1');
                        end;
                    end;
                end;
            end;

            trigger OnPostDataItem()
            begin
                Tr('post1');
                Act('post1');
                Tr('after-act-post1');
            end;
        }
        dataitem(D2; "PP Row")
        {
            DataItemTableView = sorting(K);

            trigger OnPreDataItem()
            begin
                Tr('pre2');
            end;

            trigger OnAfterGetRecord()
            begin
                Tr('agr2:' + Format(D2.K));
            end;

            trigger OnPostDataItem()
            begin
                Tr('post2');
            end;
        }
    }

    trigger OnPreReport()
    begin
        Tr('prereport');
        if Mode() = 'dquit-prereport' then begin
            CurrReport.Quit();
            Tr('after-dquit');
        end;
        Act('prereport');
        Tr('after-act-prereport');
    end;

    trigger OnPostReport()
    begin
        Tr('postreport');
    end;

    local procedure Mode(): Text
    var
        T: Codeunit "PP Trace";
    begin
        exit(T.GetMode());
    end;

    local procedure Tr(Step: Text)
    var
        T: Codeunit "PP Trace";
    begin
        T.Add(Step);
    end;

    local procedure Act(Where: Text)
    begin
        case Mode() of
            'skip-' + Where:
                begin
                    CurrReport.Skip();
                    Tr('after-skip');
                end;
            'break-' + Where:
                begin
                    CurrReport.Break();
                    Tr('after-break');
                end;
            'quit-' + Where:
                begin
                    CurrReport.Quit();
                    Tr('after-quit');
                end;
        end;
    end;

    local procedure HelperSkip()
    begin
        Tr('helper');
        CurrReport.Skip();
        Tr('after-skip-in-helper');
    end;

    // A local named CurrReport of a codeunit type with its own Skip (alc accepts it,
    // ../eng232-currreport/src/LocalCodeunitVar.al): which Skip runs?
    local procedure ShadowSkip()
    var
        CurrReport: Codeunit "PP Fake CurrReport";
    begin
        CurrReport.Skip();
        Tr('after-shadow-skip');
    end;

    // Called from outside any trigger through a report variable, with no run (ENG-74's review asked for it).
    procedure ExternalSkip()
    begin
        CurrReport.Skip();
    end;

    procedure ExternalBreak()
    begin
        CurrReport.Break();
    end;

    procedure ExternalQuit()
    begin
        CurrReport.Quit();
    end;
}

// A codeunit with its own Skip, for the shadowed-CurrReport shape.
codeunit 71681 "PP Fake CurrReport"
{
    procedure Skip()
    var
        T: Codeunit "PP Trace";
    begin
        T.Add('fake-skip');
    end;
}

// D2 nested under D1: D2's rows run once per D1 row. Break or Quit on D2's first row of D1's first row; Skip or
// Break on D1's first row.
report 71680 "PP Rep Nested"
{
    ProcessingOnly = true;
    UseRequestPage = false;

    dataset
    {
        dataitem(D1; "PP Row")
        {
            DataItemTableView = sorting(K);

            dataitem(D2; "PP Row")
            {
                DataItemTableView = sorting(K);

                trigger OnAfterGetRecord()
                begin
                    Tr('agr2:' + Format(D1.K) + '.' + Format(D2.K));
                    if (D1.K = 1) and (D2.K = 1) then
                        case Mode() of
                            'break-inner':
                                begin
                                    CurrReport.Break();
                                    Tr('after-break');
                                end;
                            'quit-inner':
                                begin
                                    CurrReport.Quit();
                                    Tr('after-quit');
                                end;
                        end;
                end;

                trigger OnPostDataItem()
                begin
                    Tr('post2:' + Format(D1.K));
                end;
            }

            trigger OnAfterGetRecord()
            begin
                Tr('agr1:' + Format(D1.K));
                // Skip on a parent row: does its nested item still run for that row?
                if D1.K = 1 then
                    case Mode() of
                        'skip-outer':
                            begin
                                CurrReport.Skip();
                                Tr('after-skip');
                            end;
                        'break-outer':
                            begin
                                CurrReport.Break();
                                Tr('after-break');
                            end;
                    end;
            end;

            trigger OnPostDataItem()
            begin
                Tr('post1');
            end;
        }
    }

    trigger OnPostReport()
    begin
        Tr('postreport');
    end;

    local procedure Mode(): Text
    var
        T: Codeunit "PP Trace";
    begin
        exit(T.GetMode());
    end;

    local procedure Tr(Step: Text)
    var
        T: Codeunit "PP Trace";
    begin
        T.Add(Step);
    end;
}

codeunit 71679 "PP Eng74"
{
    Subtype = Test;

    local procedure SeedRows(N: Integer)
    var
        R: Record "PP Row";
        I: Integer;
    begin
        for I := 1 to N do begin
            R.Init();
            R.K := I;
            R.Insert();
        end;
    end;

    local procedure RunMode(NewMode: Text): Text
    var
        T: Codeunit "PP Trace";
    begin
        SeedRows(3);
        T.Reset(NewMode);
        Report.Run(Report::"PP Rep", false, false);
        exit(T.Get());
    end;

    local procedure RunNested(NewMode: Text): Text
    var
        T: Codeunit "PP Trace";
    begin
        SeedRows(2);
        T.Reset(NewMode);
        Report.Run(Report::"PP Rep Nested", false, false);
        exit(T.Get());
    end;

    [Test]
    procedure R00_NoCall()
    begin
        Error('MEASURED report none: %1', RunMode('none'));
    end;

    [Test]
    procedure R01_SkipAgr()
    begin
        Error('MEASURED report skip-agr1: %1', RunMode('skip-agr1'));
    end;

    [Test]
    procedure R02_BreakAgr()
    begin
        Error('MEASURED report break-agr1: %1', RunMode('break-agr1'));
    end;

    [Test]
    procedure R03_QuitAgr()
    begin
        Error('MEASURED report quit-agr1: %1', RunMode('quit-agr1'));
    end;

    [Test]
    procedure R04_SkipPre()
    begin
        Error('MEASURED report skip-pre1: %1', RunMode('skip-pre1'));
    end;

    [Test]
    procedure R05_BreakPre()
    begin
        Error('MEASURED report break-pre1: %1', RunMode('break-pre1'));
    end;

    [Test]
    procedure R06_QuitPre()
    begin
        Error('MEASURED report quit-pre1: %1', RunMode('quit-pre1'));
    end;

    [Test]
    procedure R07_BreakPost()
    begin
        Error('MEASURED report break-post1: %1', RunMode('break-post1'));
    end;

    [Test]
    procedure R08_QuitPost()
    begin
        Error('MEASURED report quit-post1: %1', RunMode('quit-post1'));
    end;

    [Test]
    procedure R09_SkipPreReport()
    begin
        Error('MEASURED report skip-prereport: %1', RunMode('skip-prereport'));
    end;

    [Test]
    procedure R10_BreakPreReport()
    begin
        Error('MEASURED report break-prereport: %1', RunMode('break-prereport'));
    end;

    [Test]
    procedure R11_QuitPreReport()
    begin
        Error('MEASURED report quit-prereport: %1', RunMode('quit-prereport'));
    end;

    [Test]
    procedure R12_HelperSkip()
    begin
        Error('MEASURED report helper-skip-agr1: %1', RunMode('helper-skip-agr1'));
    end;

    [Test]
    procedure R13_ExternalSkip()
    var
        Rep: Report "PP Rep";
        T: Codeunit "PP Trace";
    begin
        T.Reset('none');
        Rep.ExternalSkip();
        Error('MEASURED report external skip (no run): returned, trace=%1', T.Get());
    end;

    [Test]
    procedure R13b_ExternalBreak()
    var
        Rep: Report "PP Rep";
        T: Codeunit "PP Trace";
    begin
        T.Reset('none');
        Rep.ExternalBreak();
        Error('MEASURED report external break (no run): returned, trace=%1', T.Get());
    end;

    [Test]
    procedure R13c_ExternalQuit()
    var
        Rep: Report "PP Rep";
        T: Codeunit "PP Trace";
    begin
        T.Reset('none');
        Rep.ExternalQuit();
        Error('MEASURED report external quit (no run): returned, trace=%1', T.Get());
    end;

    [Test]
    procedure R14_SkipPost()
    begin
        Error('MEASURED report skip-post1: %1', RunMode('skip-post1'));
    end;

    [Test]
    procedure R15_DirectSkipAgr()
    begin
        Error('MEASURED report dskip-agr1: %1', RunMode('dskip-agr1'));
    end;

    [Test]
    procedure R16_DirectBreakAgr()
    begin
        Error('MEASURED report dbreak-agr1: %1', RunMode('dbreak-agr1'));
    end;

    [Test]
    procedure R17_DirectQuitAgr()
    begin
        Error('MEASURED report dquit-agr1: %1', RunMode('dquit-agr1'));
    end;

    [Test]
    procedure R18_DirectBreakPre()
    begin
        Error('MEASURED report dbreak-pre1: %1', RunMode('dbreak-pre1'));
    end;

    [Test]
    procedure R19_DirectQuitPre()
    begin
        Error('MEASURED report dquit-pre1: %1', RunMode('dquit-pre1'));
    end;

    [Test]
    procedure R20_DirectQuitPreReport()
    begin
        Error('MEASURED report dquit-prereport: %1', RunMode('dquit-prereport'));
    end;

    [Test]
    procedure R21_ShadowedCurrReportSkip()
    begin
        Error('MEASURED report shadow-skip-agr1: %1', RunMode('shadow-skip-agr1'));
    end;

    [Test]
    procedure N00_NestedNone()
    begin
        Error('MEASURED nested none: %1', RunNested('none'));
    end;

    [Test]
    procedure N01_NestedBreakInner()
    begin
        Error('MEASURED nested break-inner: %1', RunNested('break-inner'));
    end;

    [Test]
    procedure N02_NestedQuitInner()
    begin
        Error('MEASURED nested quit-inner: %1', RunNested('quit-inner'));
    end;

    [Test]
    procedure N03_NestedSkipOuter()
    begin
        Error('MEASURED nested skip-outer (D1 row 1): %1', RunNested('skip-outer'));
    end;

    [Test]
    procedure N04_NestedBreakOuter()
    begin
        Error('MEASURED nested break-outer (D1 row 1): %1', RunNested('break-outer'));
    end;
}
