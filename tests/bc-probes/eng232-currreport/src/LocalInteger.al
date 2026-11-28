// Accepted by alc: a trigger local or a codeunit global named CurrReport of another type.
report 71693 "PP CurrReport Local Int"
{
    ProcessingOnly = true;

    trigger OnPreReport()
    var
        CurrReport: Integer;
    begin
        CurrReport := 1;
    end;
}

codeunit 71694 "PP CurrReport Global Int"
{
    var
        CurrReport: Integer;

    procedure Use()
    begin
        CurrReport := 1;
    end;
}
