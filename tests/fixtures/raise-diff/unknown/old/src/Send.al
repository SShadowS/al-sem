// ENG-253 raise view, cases 4 and 5 (old side). `SendK` has an unresolved
// call and raises nothing (unknown); `SendU` raises `OnY` beside an
// unresolved call (raises `OnY`, otherwise unknown). `SendN` raises `OnY` with
// no hole (it gains one on the new side); `SendR` raises `OnY` beside a hole
// (it loses the hole on the new side).
codeunit 50200 "RD Events"
{
    [IntegrationEvent(false, false)]
    procedure OnY()
    begin
    end;
}

codeunit 50201 "RD Helper"
{
    procedure Raise()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnY();
    end;
}

codeunit 50202 "RD Send"
{
    procedure SendK()
    begin
        NoSuchProc();
    end;

    procedure SendU()
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
        NoSuchProc();
    end;

    procedure SendN(Id: Integer)
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;

    procedure SendR(Id: Integer)
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
        Codeunit.Run(Id);
    end;
}
