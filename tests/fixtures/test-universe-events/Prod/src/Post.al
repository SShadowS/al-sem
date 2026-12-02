codeunit 53001 "TUE Post"
{
    var
        Events: Codeunit "TUE Events";

    procedure Post()
    begin
        Events.OnA();
    end;

    procedure RaiseD()
    begin
        Events.OnD();
    end;

    procedure PostE()
    begin
        Events.OnE();
    end;

    procedure RaiseI()
    begin
        Events.OnI();
    end;

    procedure RaiseK()
    begin
        Events.OnK();
    end;

    procedure RaiseL()
    begin
        Events.OnL();
    end;

    procedure RaiseP1()
    begin
        Events.OnP();
    end;

    procedure RaiseP2()
    begin
        Events.OnP();
    end;

    procedure CallF(I: Interface "TUE IF")
    begin
        I.OnF();
    end;

    procedure CallF2()
    var
        H: Boolean;
    begin
        Events.OnF2(H);
    end;

    // A call on a receiver whose type the engine cannot resolve (a missing package's codeunit):
    // unresolved, bounded by its name, so a named hub expands it to every `OnS`/`OnS2`.
    procedure CallsS()
    var
        X: Codeunit "TUE Missing";
    begin
        X.OnS();
    end;

    procedure CallsS2()
    var
        X: Codeunit "TUE Missing";
    begin
        X.OnS2();
    end;

    procedure QL1()
    begin
        QL2();
    end;

    procedure QL2()
    begin
        QL3();
    end;

    procedure QL3()
    begin
        Codeunit.Run(Codeunit::"TUE QRunner");
    end;
}

codeunit 53002 "TUE Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"TUE Events", 'OnE', '', false, false)]
    local procedure OnEHandler()
    var
        Post: Codeunit "TUE Post";
    begin
        Post.PostE();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"TUE Events", 'OnZ', '', false, false)]
    local procedure OnZHandler()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnG();
    end;
}

codeunit 53004 "TUE Library"
{
    Subtype = Normal;

    procedure RaiseH2()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnH2();
    end;
}

codeunit 53018 "TUE JRunner"
{
    trigger OnRun()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnJ();
    end;
}

codeunit 53019 "TUE QRunner"
{
    trigger OnRun()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnQ();
    end;
}
