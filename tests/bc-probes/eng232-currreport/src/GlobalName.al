// Refused by alc (AL0155): a report global named CurrReport collides with the report's own CurrReport.
report 71690 "PP CurrReport Global"
{
    ProcessingOnly = true;

    var
        CurrReport: Integer;

    trigger OnPreReport()
    begin
        CurrReport := 1;
    end;
}
