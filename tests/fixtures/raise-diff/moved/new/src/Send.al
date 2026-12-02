// ENG-253 raise view, case 2 (new side): the raise of `OnX` moved from
// `Helper A` to `Helper B`. `Send` still calls both, so under `--entry Send`
// it raises the same event, and neither helper's dropped/gained row is listed.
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
    begin
    end;

    procedure Go()
    begin
    end;
}

codeunit 50203 "RD Helper B"
{
    procedure RaiseB()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnX();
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
