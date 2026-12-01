namespace Ns; // ENG-163 fixture: the pages, page extension and request pages (hand counts in
// DRTables.al). Every column line is unique, so a test finds it by its text.
page 50210 "DR Card"
{
    PageType = Card;
    SourceTable = "DR Item";
    layout
    {
        area(Content)
        {
            field(C1; Rec.Code) { }
            field(C2; Code) { }
            field(C3; DoIt) { }
            field(C4; V.Code) { }
            field(C5; Code + '') { }
            field(C6; Format(Rec.Code)) { }
            field(C7; Rec.Calc(Rec.Code)) { }
            field(C8; Format(Code)) { }
            field(C9; Rec."Ext Code") { }
            field(C10; Rec.Name) { TableRelation = "DR Item".Code; }
            part(Lines; "DR Lines") { SubPageLink = "Item Code" = field(Code), Code2 = field(filter(Code)), Code5 = const('A'); }
        }
    }
    actions
    {
        area(Processing)
        {
            action(A1) { RunObject = page "DR Lines"; RunPageLink = "Item Code" = field(Code); }
            action(A2) { RunObject = page "DR Missing"; RunPageLink = "Item Code" = field(Code); }
        }
    }
    var
        Code: Text[20];
        V: Record "DR Item";

    procedure DoIt(): Text
    begin
        exit('');
    end;
}

page 50211 "DR Plain"
{
    SourceTable = "DR Item";
    layout { area(Content) { field(P1; Code) { } } }
}

page 50212 "DR Lines"
{
    PageType = ListPart;
    SourceTable = "DR Entry";
    layout { area(Content) { field(L1; Rec."Item Code") { } } }
}

page 50213 "DR Arms"
{
#if X
    SourceTable = "DR Item";
#else
    SourceTable = "DR Entry";
#endif
    layout { area(Content) { field(ArmCol; Rec.Code) { } } }
}

page 50214 "DR Nowhere"
{
    SourceTable = "DR Absent";
    layout { area(Content) { field(N1; Rec.Code) { } } }
}

page 50215 "DR Cond"
{
    SourceTable = "DR Item";
    layout
    {
        area(Content)
        {
#if X
            field(K1; Rec.Code) { }
#endif
        }
    }
}

pageextension 50220 "DR Card Ext" extends "DR Card"
{
    layout
    {
        addlast(Content)
        {
            field(E1; Rec.Code) { }
            field(E2; Code) { }
        }
    }
    var
        Code: Codeunit "DR Util";
}

report 50230 "DR Report"
{
    ProcessingOnly = true;
    requestpage
    {
        layout { area(Content) { field(R1; Code) { } } }
    }
    var
        Code: Code[20];
}

report 50231 "DR Report2"
{
    ProcessingOnly = true;
    requestpage
    {
        SourceTable = "DR Item";
        layout { area(Content) { field(R2; Rec.Code) { } } }
    }
}

codeunit 50240 "DR Util"
{
}
