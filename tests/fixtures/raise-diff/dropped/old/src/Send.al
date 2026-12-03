// ENG-253 raise view, cases 1, 9 and 10 (old side). `Send` raises
// `OnBeforeSend` and `OnLegacySend` through `RD Helper`; the page action
// `SendDoc` calls `Send`; `Print` raises `OnAfterPrint` and writes `RD Log`
// on both sides (the write must not count as an unchanged event).
codeunit 50200 "RD Events"
{
    [IntegrationEvent(false, false)]
    procedure OnBeforeSend()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnLegacySend()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnAfterPrint()
    begin
    end;
}

codeunit 50201 "RD Helper"
{
    procedure Raise()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnBeforeSend();
    end;

    procedure RaiseLegacy()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnLegacySend();
    end;
}

codeunit 50202 "RD Send"
{
    procedure Send()
    var
        H: Codeunit "RD Helper";
    begin
        H.Raise();
        H.RaiseLegacy();
    end;

    procedure Print()
    var
        Ev: Codeunit "RD Events";
        Log: Record "RD Log";
    begin
        Ev.OnAfterPrint();
        Log.Insert();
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
            action(SendDoc)
            {
                trigger OnAction()
                var
                    S: Codeunit "RD Send";
                begin
                    S.Send();
                end;
            }
        }
    }
}
