// ENG-253 raise view, case 3 (old side): every `SendX` raises `OnBeforeSend`
// through `RD Helper`. The table's `OnModify` trigger is here so that, on the
// new side, a `RecordRef.Modify(true)` is a hole (an unknown table may run it).
codeunit 50200 "RD Events"
{
    [IntegrationEvent(false, false)]
    procedure OnBeforeSend()
    begin
    end;
}

codeunit 50201 "RD Helper"
{
    procedure Raise()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnBeforeSend();
    end;
}

interface "RD IGo"
{
    procedure Go();
}

table 50210 "RD Log"
{
    fields
    {
        field(1; "Entry No."; Integer)
        {
        }
    }

    trigger OnModify()
    begin
    end;
}

codeunit 50202 "RD Send"
{
    procedure SendB()
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;

    procedure SendF(V: Variant)
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;

    procedure SendD(Id: Integer)
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;

    procedure SendE(I: Interface "RD IGo")
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;

    procedure SendC()
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;

    procedure SendG(var R: RecordRef)
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;

    procedure SendH()
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;
}
