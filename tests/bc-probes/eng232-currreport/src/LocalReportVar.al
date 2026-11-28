// Refused by alc (AL0161, "'Skip()' is inaccessible due to its protection level"): a local report variable named
// CurrReport compiles, but Skip is not callable on it, in a report trigger or in a codeunit.
report 71691 "PP CurrReport Local"
{
    ProcessingOnly = true;

    trigger OnPreReport()
    var
        CurrReport: Report "PP CurrReport Local";
    begin
        CurrReport.Skip();
    end;
}

codeunit 71692 "PP CurrReport Codeunit"
{
    procedure Use()
    var
        CurrReport: Report "PP CurrReport Local";
    begin
        CurrReport.Skip();
    end;
}
