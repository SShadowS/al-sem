// ENG-74: what CurrReport.Skip / Break / Quit do, per trigger and from a helper procedure. A processing-only report
// with two data items over PP Row traces every trigger it enters and, after each call, whether the code after it ran
// ("after-<call>"). PP Trace's mode picks the trigger and the call: "<call>-<trigger>", trigger one of prereport,
// pre1 (D1's OnPreDataItem), agr1 (D1's OnAfterGetRecord, first row only), post1 (D1's OnPostDataItem), and
// "helper-skip-agr1" (a report procedure that calls Skip, from D1's OnAfterGetRecord).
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
                Act('pre1');
            end;

            trigger OnAfterGetRecord()
            begin
                Tr('agr1:' + Format(D1.K));
                if D1.K = 1 then begin
                    if Mode() = 'helper-skip-agr1' then begin
                        HelperSkip();
                        Tr('after-helper');
                    end else
                        Act('agr1');
                end;
            end;

            trigger OnPostDataItem()
            begin
                Tr('post1');
                Act('post1');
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
        Act('prereport');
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

    // Called from outside any trigger through a report variable (ENG-74's review asked for it).
    procedure ExternalSkip()
    begin
        CurrReport.Skip();
    end;
}

codeunit 71679 "PP Eng74"
{
    Subtype = Test;

    local procedure RunMode(NewMode: Text): Text
    var
        R: Record "PP Row";
        T: Codeunit "PP Trace";
        I: Integer;
    begin
        for I := 1 to 3 do begin
            R.Init();
            R.K := I;
            R.Insert();
        end;
        T.Reset(NewMode);
        Report.Run(Report::"PP Rep", false, false);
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
}
