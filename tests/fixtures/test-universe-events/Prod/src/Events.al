codeunit 53000 "TUE Events"
{
    [IntegrationEvent(false, false)]
    procedure OnA()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnB()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnC()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnC2()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnD()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnE()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnG()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnH()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnH2()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnI()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnI2()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnI3()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnJ()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnK()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnL()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnP()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnQ()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnR()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnS()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnS2()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnU()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnZ()
    begin
    end;

#if CLEAN
    [IntegrationEvent(false, false)]
    procedure OnF2(A: Boolean)
    begin
    end;
#else
    [IntegrationEvent(false, false)]
    procedure OnF2(var A: Boolean)
    begin
    end;
#endif
}

interface "TUE IF"
{
    procedure OnF();
}

codeunit 53003 "TUE FImpl" implements "TUE IF"
{
    [IntegrationEvent(false, false)]
    procedure OnF()
    begin
    end;
}

codeunit 53005 "TUE MImpl" implements "IDep"
{
    [IntegrationEvent(false, false)]
    procedure OnM()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnM2()
    begin
    end;
}
