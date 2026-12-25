codeunit 53100 "Pe Target"
{
    Access = Internal;

    procedure Check(Amount: Decimal)
    begin
        if Amount < 0 then
            Error('The amount must not be negative.');
    end;
}
