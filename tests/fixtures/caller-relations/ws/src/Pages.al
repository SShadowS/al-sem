page 51000 "CR Lifecycle Page"
{
    PageType = Card;
    SourceTable = "CR Entry";

    trigger OnOpenPage()
    var
        T: Codeunit "CR Target";
    begin
        T.Target();
    end;
}

page 51001 "CR Extended Page"
{
    PageType = Card;
    SourceTable = "CR Entry";
}

pageextension 51002 "CR Extension" extends "CR Extended Page"
{
    actions
    {
        addlast(Processing)
        {
            action(ExtGo)
            {
                trigger OnAction()
                var
                    T: Codeunit "CR Target";
                begin
                    T.Target();
                end;
            }
        }
    }

    trigger OnOpenPage()
    var
        T: Codeunit "CR Target";
    begin
        T.Target();
    end;
}

page 51003 "CR Action Page"
{
    PageType = Card;
    SourceTable = "CR Entry";

    actions
    {
        area(Processing)
        {
            action(Go)
            {
                trigger OnAction()
                var
                    T: Codeunit "CR Target";
                begin
                    T.Target();
                end;
            }
        }
    }
}

page 51004 "CR Part Page"
{
    PageType = CardPart;
    SourceTable = "CR Entry";

    trigger OnOpenPage()
    var
        T: Codeunit "CR Target";
    begin
        T.Target();
    end;
}

page 51005 "CR Host Page"
{
    PageType = Card;
    SourceTable = "CR Entry";

    layout
    {
        area(FactBoxes)
        {
            part(Info; "CR Part Page") { }
        }
    }
}

codeunit 51010 "CR Openers"
{
    procedure OpenLifecycle()
    begin
        Page.Run(Page::"CR Lifecycle Page");
    end;

    procedure OpenExtended()
    begin
        Page.Run(Page::"CR Extended Page");
    end;

    procedure OpenAction()
    begin
        Page.Run(Page::"CR Action Page");
    end;

    procedure OpenWithPart()
    begin
        Page.Run(Page::"CR Host Page");
    end;

    procedure OpenLookup()
    var
        L: Record "CR Lookup Entry";
    begin
        Page.Run(0, L);
    end;
}

table 51001 "CR Lookup Entry"
{
    LookupPageId = "CR Host Page";

    fields
    {
        field(1; "No."; Code[20]) { }
    }
}

page 51006 "CR Event Page"
{
    SourceTable = "CR Entry";
}

page 51007 "CR Event Host"
{
    layout
    {
        area(FactBoxes)
        {
            part(Info; "CR Event Page") { }
        }
    }
}

table 51002 "CR Event Lookup"
{
    LookupPageId = "CR Event Page";

    fields
    {
        field(1; "No."; Code[20]) { }
    }
}

codeunit 51011 "CR Event Openers"
{
    procedure OpenStatic()
    begin
        Page.Run(Page::"CR Event Page");
    end;

    procedure OpenTyped()
    var
        P: Page "CR Event Page";
    begin
        P.RunModal();
    end;

    procedure OpenEventLookup()
    var
        L: Record "CR Event Lookup";
    begin
        Page.Run(0, L);
    end;

    procedure OpenEventPart()
    begin
        Page.Run(Page::"CR Event Host");
    end;
}

codeunit 51012 "CR Event Subs"
{
    [EventSubscriber(ObjectType::Page, Page::"CR Event Page", 'OnOpenPageEvent', '', false, false)]
    local procedure HandleOpen(var Rec: Record "CR Entry")
    var
        T: Codeunit "CR Target";
    begin
        T.Target();
    end;
}
