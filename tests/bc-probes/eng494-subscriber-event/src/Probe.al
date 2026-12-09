codeunit 71760 "P494 Log"
{
    SingleInstance = true;

    var
        Hits: Text;

    procedure Hit(Tag: Text)
    begin
        Hits += Tag + ';';
    end;

    procedure Get(): Text
    begin
        exit(Hits);
    end;

    procedure Reset()
    begin
        Hits := '';
    end;
}

codeunit 71761 "P494 Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnA()
    begin
    end;

    procedure RaiseA()
    begin
        OnA();
    end;
}

// The subscriber attribute first, the event attribute closest to the routine.
codeunit 71762 "P494 Both"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"P494 Pub", 'OnA', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnB()
    begin
    end;
}

// The event attribute first, the subscriber attribute closest to the routine.
codeunit 71763 "P494 Both2"
{
    [IntegrationEvent(false, false)]
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"P494 Pub", 'OnA', '', false, false)]
    local procedure OnB2()
    begin
    end;
}

codeunit 71764 "P494 Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"P494 Pub", 'OnA', '', false, false)]
    local procedure A()
    var
        Log: Codeunit "P494 Log";
    begin
        Log.Hit('A');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"P494 Both", 'OnB', '', false, false)]
    local procedure H()
    var
        Log: Codeunit "P494 Log";
    begin
        Log.Hit('H');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"P494 Both2", 'OnB2', '', false, false)]
    local procedure H2()
    var
        Log: Codeunit "P494 Log";
    begin
        Log.Hit('H2');
    end;
}

// T02: a direct call of a procedure that is both. T03: a var argument passed through it.
codeunit 71766 "P494 PPub"
{
    [IntegrationEvent(false, false)]
    procedure OnP(var X: Integer)
    begin
    end;

    procedure RaiseP(var X: Integer)
    begin
        OnP(X);
    end;
}

codeunit 71767 "P494 PBoth"
{
    procedure CallDirect(var X: Integer)
    begin
        OnQ(X);
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"P494 PPub", 'OnP', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnQ(var X: Integer)
    begin
    end;
}

codeunit 71768 "P494 PSub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"P494 PBoth", 'OnQ', '', false, false)]
    local procedure Q(var X: Integer)
    var
        Log: Codeunit "P494 Log";
    begin
        Log.Hit('Q' + Format(X));
        X := 99;
    end;
}

codeunit 71765 "P494 Test"
{
    Subtype = Test;

    [Test]
    procedure T01_RaiseA()
    var
        Pub: Codeunit "P494 Pub";
        Log: Codeunit "P494 Log";
    begin
        // A = the control subscriber ran; H / H2 = OnB / OnB2, run as OnA's subscribers, raised their own event.
        Log.Reset();
        Pub.RaiseA();
        Error('MEASURED hits=%1', Log.Get());
    end;

    [Test]
    procedure T02_CallDirect()
    var
        Both: Codeunit "P494 PBoth";
        Log: Codeunit "P494 Log";
        X: Integer;
    begin
        // Q7 = calling OnQ directly raised it with X = 7; x=99 = Q's write came back.
        Log.Reset();
        X := 7;
        Both.CallDirect(X);
        Error('MEASURED hits=%1 x=%2', Log.Get(), X);
    end;

    [Test]
    procedure T03_PassThrough()
    var
        Pub: Codeunit "P494 PPub";
        Log: Codeunit "P494 Log";
        X: Integer;
    begin
        // Q5 = OnQ, run as OnP's subscriber, raised OnQ with OnP's X; x=99 = Q's write reached OnP's raiser.
        Log.Reset();
        X := 5;
        Pub.RaiseP(X);
        Error('MEASURED hits=%1 x=%2', Log.Get(), X);
    end;
}
