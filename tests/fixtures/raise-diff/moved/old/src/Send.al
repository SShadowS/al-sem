// ENG-253 raise view, case 2 (old side): `Helper A` raises `OnX`, `Helper B`
// raises nothing; `Send` calls both. The helpers are named `RaiseA` and
// `RaiseB`, and both are called `Go` too, so a bare `--entry Go` is ambiguous.
codeunit 50200 "RD Events"
{
    [IntegrationEvent(false, false)]
    procedure OnX()
    begin
    end;
}

codeunit 50201 "RD Helper A"
{
    procedure RaiseA()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnX();
    end;

    procedure Go()
    begin
    end;
}

codeunit 50203 "RD Helper B"
{
    procedure RaiseB()
    begin
    end;

    procedure Go()
    begin
    end;
}

codeunit 50202 "RD Send"
{
    procedure Send()
    var
        A: Codeunit "RD Helper A";
        B: Codeunit "RD Helper B";
    begin
        A.RaiseA();
        B.RaiseB();
    end;
}
