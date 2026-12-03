// ENG-253 raise view, cases 6, 7 and 8 (new side). See the old side.
codeunit 50200 "RD Events"
{
    [IntegrationEvent(false, false)]
    procedure OnSend()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnHandled()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnInternal()
    begin
    end;
}

codeunit 50201 "RD Helper"
{
    procedure RaiseSend()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnSend();
    end;

    procedure RaiseHandled()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnHandled();
    end;
}

codeunit 50203 "RD New Home"
{
    procedure Send()
    var
        H: Codeunit "RD Helper";
    begin
        H.RaiseSend();
    end;
}

codeunit 50204 "RD Sig"
{
    procedure SendSig(Extra: Integer)
    var
        H: Codeunit "RD Helper";
    begin
        H.RaiseSend();
    end;

    internal procedure GoesInternal()
    begin
    end;
}

table 50210 "RD Log"
{
    fields
    {
        field(1; "Entry No."; Integer)
        {
        }
    }
}

page 50220 "RD Doc Card"
{
    PageType = Card;
    SourceTable = "RD Log";

    actions
    {
        area(Processing)
        {
            action(SetHandled)
            {
                trigger OnAction()
                var
                    H: Codeunit "RD Helper";
                begin
                    H.RaiseHandled();
                end;
            }
        }
    }
}
