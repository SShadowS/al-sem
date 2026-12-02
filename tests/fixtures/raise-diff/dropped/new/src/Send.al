// ENG-253 raise view, cases 1, 9 and 10 (new side). `RD Helper.Raise` no
// longer raises `OnBeforeSend` (dropped, publisher still declared); the
// publisher `OnLegacySend` is gone (dropped, publisher removed); `Send` gains a
// table write, which the view must not list (publish filter). No hole
// anywhere: every loss is `dropped`, never `became-unknown`.
codeunit 50200 "RD Events"
{
    [IntegrationEvent(false, false)]
    procedure OnBeforeSend()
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
    begin
    end;
}

codeunit 50202 "RD Send"
{
    procedure Send()
    var
        H: Codeunit "RD Helper";
        Log: Record "RD Log";
    begin
        H.Raise();
        Log.Insert();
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
