// ENG-494: a procedure that is both an event subscriber and an event (BC 28 runs it as both:
// tests/bc-probes/eng494-subscriber-event). Fire -> OnA -> OnB / OnB2 -> H / H2.
codeunit 50000 "Dual Pub"
{
    procedure Fire()
    begin
        OnA();
    end;

    [IntegrationEvent(false, false)]
    procedure OnA()
    begin
    end;
}

// The subscriber attribute first, the event attribute closest to the routine.
codeunit 50001 "Dual Both"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Pub", 'OnA', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnB()
    begin
    end;
}

// The event attribute first, the subscriber attribute closest to the routine.
codeunit 50002 "Dual Both2"
{
    [IntegrationEvent(false, false)]
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Pub", 'OnA', '', false, false)]
    local procedure OnB2()
    begin
    end;
}

codeunit 50003 "Dual Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Both", 'OnB', '', false, false)]
    local procedure H()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Both2", 'OnB2', '', false, false)]
    local procedure H2()
    begin
    end;
}

// A real cycle: OnX and OnY are events that subscribe to each other. RaiseX -> OnX -> OnY -> OnX ...
codeunit 50004 "Dual CycX"
{
    procedure RaiseX()
    begin
        OnX();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual CycY", 'OnY', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnX()
    begin
    end;
}

codeunit 50005 "Dual CycY"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual CycX", 'OnX', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnY()
    begin
    end;
}

// d59: a var Boolean guard on an event; the relay's signature is fixed by OnGate, so only OnGate is the finding.
codeunit 50006 "Dual Gate"
{
    [IntegrationEvent(false, false)]
    procedure OnGate(var IsAllowed: Boolean)
    begin
    end;
}

codeunit 50007 "Dual GateRelay"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Gate", 'OnGate', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnGateRelay(var IsAllowed: Boolean)
    begin
    end;
}

table 50008 "Dual Log"
{
    fields { field(1; "No."; Integer) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}

// d55 / d2: a dual event raised in a loop, its subscriber writing; d54: raised in a TryFunction.
codeunit 50009 "Dual Loop"
{
    procedure Loop()
    var
        i: Integer;
    begin
        for i := 1 to 3 do
            OnL();
    end;

    [TryFunction]
    procedure TryIt()
    begin
        OnL();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Pub", 'OnA', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnL()
    begin
    end;
}

codeunit 50010 "Dual LoopSub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Loop", 'OnL', '', false, false)]
    local procedure HL()
    var
        Log: Record "Dual Log";
    begin
        Log."No." := 1;
        Log.Insert();
    end;
}

// d2 through a relay: OnA's subscriber OnL is an event, raised each time OnA is, and OnL's subscriber HL writes.
codeunit 50011 "Dual RelayLoop"
{
    procedure LoopA()
    var
        Pub: Codeunit "Dual Pub";
        i: Integer;
    begin
        for i := 1 to 3 do
            Pub.OnA();
    end;
}

// Two #if arms that subscribe alike share one routine id; only one arm is also an event (d54, d55).
// Here the event arm is the first row.
codeunit 50012 "Dual ArmsEventFirst"
{
    procedure ArmLoop()
    var
        i: Integer;
    begin
        for i := 1 to 3 do
            OnArm();
    end;

    [TryFunction]
    procedure ArmTry()
    begin
        OnArm();
    end;

#if ENG494ARM
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Pub", 'OnA', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnArm()
    begin
    end;
#elif ENG494ARM2
    // This arm is a plain subscriber with a body: d54 walks on through it to OnArmInner.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Pub", 'OnA', '', false, false)]
    local procedure OnArm()
    begin
        OnArmInner();
    end;
#else
    // A last plain arm without that call: d54's evidence cites the arm above, which makes it.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Pub", 'OnA', '', false, false)]
    local procedure OnArm()
    begin
    end;
#endif

    [IntegrationEvent(false, false)]
    local procedure OnArmInner()
    begin
    end;
}

// The same with the arms the other way round: the event arm is the last row.
codeunit 50013 "Dual ArmsEventLast"
{
    procedure ArmLoop()
    var
        i: Integer;
    begin
        for i := 1 to 3 do
            OnArm();
    end;

    [TryFunction]
    procedure ArmTry()
    begin
        OnArm();
    end;

#if ENG494ARM
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Pub", 'OnA', '', false, false)]
    local procedure OnArm()
    begin
    end;
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dual Pub", 'OnA', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure OnArm()
    begin
    end;
#endif
}

// One declaration whose event attribute is conditional: under ENG494EV CondPub is an event (empty body);
// otherwise it is a plain procedure that calls OnCondInner. d54 stops at CondPub (master's rule).
codeunit 50014 "Dual CondAttr"
{
    [TryFunction]
    procedure CondTry()
    begin
        CondPub();
    end;

#if ENG494EV
    [IntegrationEvent(false, false)]
#endif
    local procedure CondPub()
    begin
#if not ENG494EV
        OnCondInner();
#endif
    end;

    [IntegrationEvent(false, false)]
    local procedure OnCondInner()
    begin
    end;
}
