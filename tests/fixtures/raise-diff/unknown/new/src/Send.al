// ENG-253 raise view, cases 4 and 5 (new side). `SendK` raises `OnY` with no
// hole: became-known (the old side was unknown, so not "gained"). `SendU` is
// unchanged, holes on both sides: unchanged-unknown. `SendN` still raises `OnY`
// but gains a hole (unchanged-unknown on the new side, never "no change");
// `SendR` still raises `OnY` and loses its hole (unchanged-unknown on the old side).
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
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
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
        Codeunit.Run(Id);
    end;

    procedure SendR(Id: Integer)
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
    end;
}
