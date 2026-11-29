// Refused by alc (AL0161, "'<method>()' is inaccessible due to its protection level"): a local report variable named
// CurrReport compiles, but Skip, Break and Quit are not callable on it, in a report trigger or in a codeunit.
report 71701 "PP CurrReport Local"
{
    ProcessingOnly = true;

    trigger OnPreReport()
    var
        CurrReport: Report "PP CurrReport Local";
    begin
        CurrReport.Skip();
        CurrReport.Break();
        CurrReport.Quit();
    end;
}

codeunit 71702 "PP CurrReport Codeunit"
{
    procedure Use()
    var
        CurrReport: Report "PP CurrReport Local";
    begin
        CurrReport.Skip();
        CurrReport.Break();
        CurrReport.Quit();
    end;
}
