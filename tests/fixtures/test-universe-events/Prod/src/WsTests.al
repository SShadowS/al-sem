codeunit 53020 "TUE WS Tests"
{
    Subtype = Test;

    [IntegrationEvent(false, false)]
    procedure OnT()
    begin
    end;

    procedure RaiseH()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnH();
    end;

    procedure RaiseU()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnU();
    end;

    [Test]
    procedure WsCallsH()
    begin
        RaiseH();
    end;

    [Test]
    procedure WsCallsD()
    var
        Post: Codeunit "TUE Post";
    begin
        Post.RaiseD();
    end;
}
