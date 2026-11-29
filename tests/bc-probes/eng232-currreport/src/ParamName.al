// A procedure parameter named CurrReport, in a report: by value of a codeunit type with its own Skip, Break and Quit,
// and by var. Does alc accept it, so that `CurrReport.Skip()` and the others bind to the parameter?
codeunit 71707 "PP Fake CurrReport Param"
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

report 71708 "PP CurrReport Param"
{
    ProcessingOnly = true;

    local procedure ByValue(CurrReport: Codeunit "PP Fake CurrReport Param")
    begin
        CurrReport.Skip();
        CurrReport.Break();
        CurrReport.Quit();
    end;

    local procedure ByVar(var CurrReport: Codeunit "PP Fake CurrReport Param")
    begin
        CurrReport.Skip();
        CurrReport.Break();
        CurrReport.Quit();
    end;
}
