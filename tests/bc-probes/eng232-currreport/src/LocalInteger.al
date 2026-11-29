// Accepted by alc: a report-trigger local and a codeunit global named CurrReport of another type.
report 71703 "PP CurrReport Local Int"
{
    ProcessingOnly = true;

    trigger OnPreReport()
    var
        CurrReport: Integer;
    begin
        CurrReport := 1;
    end;
}

codeunit 71704 "PP CurrReport Global Int"
{
    var
        CurrReport: Integer;

    procedure Use()
    begin
        CurrReport := 1;
    end;
}
