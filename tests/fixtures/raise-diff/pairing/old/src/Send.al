// ENG-253 raise view, cases 6, 7 and 8 (old side). On the new side:
// (a) `SendSig` gets a parameter (paired automatically);
// (b) `Send` moves from `RD Old Home` to `RD New Home`;
// (c) the page action `SetToHandled` is renamed `SetHandled`;
// and `GoesInternal`, a public procedure here (a root), becomes internal (a
// root on the old side only) and stops raising `OnInternal`.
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

codeunit 50202 "RD Old Home"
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
    procedure SendSig()
    var
        H: Codeunit "RD Helper";
    begin
        H.RaiseSend();
    end;

    procedure GoesInternal()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnInternal();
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
            action(SetToHandled)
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
