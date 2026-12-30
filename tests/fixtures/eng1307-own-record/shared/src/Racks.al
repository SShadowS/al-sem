namespace Main;
using Two;
// Which `Tray Card` this extends al-sem doesn't decide: two apps have one.
pageextension 53893 "Tray Extra" extends "Tray Card"
{
    procedure One()
    var
        Rack: Codeunit "Tray Rack";
#if OLD
        Rec: Record "Tray" temporary;
#endif
    begin
        Rack.LoopOne(Rec);
    end;
    procedure Every()
    var
        Rack: Codeunit "Tray Rack";
        Rec: Record "Tray" temporary;
    begin
        Rack.LoopEvery(Rec);
    end;
    procedure Keep()
    var
        Rack: Codeunit "Tray Rack";
        Kept: Record "Tray" temporary;
    begin
        Rack.LoopKeep(Kept);
    end;
}
codeunit 53894 "Tray Rack"
{
    internal procedure LoopOne(var Held: Record "Tray")
    var
        i: Integer;
    begin
        for i := 1 to 9 do
            Held.Insert();
    end;
    internal procedure LoopEvery(var Held: Record "Tray")
    var
        i: Integer;
    begin
        for i := 1 to 9 do
            Held.Insert();
    end;
    internal procedure LoopKeep(var Held: Record "Tray")
    var
        i: Integer;
    begin
        for i := 1 to 9 do
            Held.Insert();
    end;
}
