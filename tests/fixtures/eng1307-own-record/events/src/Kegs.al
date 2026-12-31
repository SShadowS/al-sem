// `One…`: `Rec` is temporary in one build and the object's stored record in the other. `Every…`: temporary in each.
// `Kept…`: a stored one in one build. The record goes to a `local` event, or to a procedure that writes it in a loop.
table 53851 "Keg"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
    procedure OneInTable()
    var
#if OLD
        Rec: Record "Keg" temporary;
#endif
        Turn: Integer;
    begin
        OnOneInTable(Rec);
    end;
    procedure EveryInTable()
    var
        Rec: Record "Keg" temporary;
    begin
        OnEveryInTable(Rec);
    end;
    procedure Given()
#if OLD
        Rec: Record "Keg Log"
#endif
    begin
        Rec.Insert();
    end;
    procedure Lent(xRec: RecordRef)
    begin
        xRec.Insert();
    end;
    procedure Back() xRec: RecordRef
    begin
        xRec.Open(Database::"Keg Log");
        xRec.Insert();
    end;
    procedure Wide(Rec: Record "Keg Log"
#if OLD
        ; Turn: Integer
#endif
    )
    begin
        Rec.Insert();
    end;
    [IntegrationEvent(false, false)]
    local procedure OnOneInTable(var Held: Record "Keg")
    begin
    end;
    [IntegrationEvent(false, false)]
    local procedure OnEveryInTable(var Held: Record "Keg")
    begin
    end;
}
page 53852 "Keg Card"
{
    SourceTable = "Keg";
    procedure OneOnPage()
    var
#if OLD
        Rec: Record "Keg" temporary;
#endif
        Turn: Integer;
    begin
        OnOneOnPage(Rec);
        LoopOne(Rec);
    end;
    procedure EveryOnPage()
    var
        Rec: Record "Keg" temporary;
    begin
        OnEveryOnPage(Rec);
        LoopEvery(Rec);
    end;
    procedure KeptOnPage()
    var
#if OLD
        Rec: Record "Keg";
#endif
        Turn: Integer;
    begin
        LoopKept(Rec);
    end;
    local procedure LoopOne(var Held: Record "Keg")
    var
        i: Integer;
    begin
        for i := 1 to 9 do
            Held.Insert();
    end;
    local procedure LoopEvery(var Held: Record "Keg")
    var
        i: Integer;
    begin
        for i := 1 to 9 do
            Held.Insert();
    end;
    local procedure LoopKept(var Held: Record "Keg")
    var
        i: Integer;
    begin
        for i := 1 to 9 do
            Held.Insert();
    end;
    [IntegrationEvent(false, false)]
    local procedure OnOneOnPage(var Held: Record "Keg")
    begin
    end;
    [IntegrationEvent(false, false)]
    local procedure OnEveryOnPage(var Held: Record "Keg")
    begin
    end;
}
page 53853 "Keg List"
{
    SourceTable = "Keg";
}
// Its base varies too, so the routine carries the base's reason and not its own record's.
#if OLD
pageextension 53854 "Keg Extra" extends "Keg Card"
#else
pageextension 53854 "Keg Extra" extends "Keg List"
#endif
{
    procedure OneInExtra()
    var
#if OLD
        Rec: Record "Keg" temporary;
#endif
        Turn: Integer;
    begin
        LoopExtra(Rec);
    end;
    local procedure LoopExtra(var Held: Record "Keg")
    var
        i: Integer;
    begin
        for i := 1 to 9 do
            Held.Insert();
    end;
}
codeunit 53855 "Keg Ear"
{
    [EventSubscriber(ObjectType::Table, Database::"Keg", 'OnOneInTable', '', false, false)]
    local procedure HearOneInTable(var Held: Record "Keg")
    begin
        Held.Insert();
    end;
    [EventSubscriber(ObjectType::Table, Database::"Keg", 'OnEveryInTable', '', false, false)]
    local procedure HearEveryInTable(var Held: Record "Keg")
    begin
        Held.Insert();
    end;
    [EventSubscriber(ObjectType::Page, Page::"Keg Card", 'OnOneOnPage', '', false, false)]
    local procedure HearOneOnPage(var Held: Record "Keg")
    begin
        Held.Insert();
    end;
    [EventSubscriber(ObjectType::Page, Page::"Keg Card", 'OnEveryOnPage', '', false, false)]
    local procedure HearEveryOnPage(var Held: Record "Keg")
    begin
        Held.Insert();
    end;
}
// Its `Rec` is a global of its own, in every build, and no object's record.
codeunit 53856 "Keg Pool"
{
    var
        Rec: Record "Keg" temporary;
    procedure Own()
    var
#if OLD
        Rec: Record "Keg" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
}
table 53857 "Keg Log"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
