// A report-trigger local named CurrReport of a codeunit type that has its own Skip, Break and Quit: does
// `CurrReport.Skip()` then call the codeunit (shadowing the report's own CurrReport)?
codeunit 71705 "PP Fake CurrReport"
{
    procedure Skip()
    begin
    end;

    procedure Break()
    begin
    end;

    procedure Quit()
    begin
    end;
}

report 71706 "PP CurrReport Codeunit Local"
{
    ProcessingOnly = true;

    trigger OnPreReport()
    var
        CurrReport: Codeunit "PP Fake CurrReport";
    begin
        CurrReport.Skip();
        CurrReport.Break();
        CurrReport.Quit();
    end;
}
