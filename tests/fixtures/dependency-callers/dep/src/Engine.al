table 52900 "CF Dep Entry"
{
    fields
    {
        field(1; "Entry No."; Integer)
        {
        }
    }

    trigger OnInsert()
    var
        Engine: Codeunit "CF Engine";
    begin
        Engine.Process();
    end;
}

codeunit 52901 "CF Engine"
{
    procedure Process()
    begin
        Prepare();
        OnAfterRun();
    end;

    local procedure Prepare()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnAfterRun()
    begin
    end;
}
