// A procedure parameter named CurrReport, in a report: by value of a codeunit type with its own Skip, and by var.
// Does alc accept it, and does `CurrReport.Skip()` then bind to the parameter?
codeunit 71707 "PP Fake CurrReport Param"
{
    procedure Skip()
    begin
    end;
}

report 71708 "PP CurrReport Param"
{
    ProcessingOnly = true;

    local procedure ByValue(CurrReport: Codeunit "PP Fake CurrReport Param")
    begin
        CurrReport.Skip();
    end;

    local procedure ByVar(var CurrReport: Codeunit "PP Fake CurrReport Param")
    begin
        CurrReport.Skip();
    end;
}
