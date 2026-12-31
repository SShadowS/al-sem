table 53811 "Tub"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
    procedure OneRecInTable()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Help.PutOneRecInTable(Rec);
    end;
    procedure OnexRecInTable()
    var
#if OLD
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Help.PutOnexRecInTable(xRec);
    end;
    procedure EveryRecInTable()
    var
#if OLD
        Rec: Record "Tub" temporary;
#else
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Help.PutEveryRecInTable(Rec);
    end;
    procedure EveryxRecInTable()
    var
#if OLD
        xRec: Record "Tub" temporary;
#else
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Help.PutEveryxRecInTable(xRec);
    end;
    procedure PlainRecInTable()
    var
        Turn: Integer;
    begin
        Help.PutPlainRecInTable(Rec);
    end;
    procedure PlainxRecInTable()
    var
        Turn: Integer;
    begin
        Help.PutPlainxRecInTable(xRec);
    end;
    var
        Help: Codeunit "Tub Help";
}
page 53812 "Tub Card"
{
    SourceTable = "Tub";
    procedure OneRecOnPage()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Help.PutOneRecOnPage(Rec);
    end;
    procedure OnexRecOnPage()
    var
#if OLD
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Help.PutOnexRecOnPage(xRec);
    end;
    procedure EveryRecOnPage()
    var
#if OLD
        Rec: Record "Tub" temporary;
#else
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Help.PutEveryRecOnPage(Rec);
    end;
    procedure EveryxRecOnPage()
    var
#if OLD
        xRec: Record "Tub" temporary;
#else
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Help.PutEveryxRecOnPage(xRec);
    end;
    procedure KeptRecOnPage()
    var
#if OLD
        Rec: Record "Tub";
#endif
        Turn: Integer;
    begin
        Help.PutKeptRecOnPage(Rec);
    end;
    procedure PlainRecOnPage()
    var
        Turn: Integer;
    begin
        Help.PutPlainRecOnPage(Rec);
    end;
    procedure PlainxRecOnPage()
    var
        Turn: Integer;
    begin
        Help.PutPlainxRecOnPage(xRec);
    end;
    var
        Help: Codeunit "Tub Help";
}
codeunit 53813 "Tub Help"
{
    internal procedure PutOneRecInTable(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellOneRecInTable();
    end;
    local procedure BellOneRecInTable()
    begin
    end;
    internal procedure PutOnexRecInTable(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellOnexRecInTable();
    end;
    local procedure BellOnexRecInTable()
    begin
    end;
    internal procedure PutEveryRecInTable(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellEveryRecInTable();
    end;
    local procedure BellEveryRecInTable()
    begin
    end;
    internal procedure PutEveryxRecInTable(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellEveryxRecInTable();
    end;
    local procedure BellEveryxRecInTable()
    begin
    end;
    internal procedure PutPlainRecInTable(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellPlainRecInTable();
    end;
    local procedure BellPlainRecInTable()
    begin
    end;
    internal procedure PutPlainxRecInTable(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellPlainxRecInTable();
    end;
    local procedure BellPlainxRecInTable()
    begin
    end;
    internal procedure PutOneRecOnPage(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellOneRecOnPage();
    end;
    local procedure BellOneRecOnPage()
    begin
    end;
    internal procedure PutOnexRecOnPage(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellOnexRecOnPage();
    end;
    local procedure BellOnexRecOnPage()
    begin
    end;
    internal procedure PutEveryRecOnPage(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellEveryRecOnPage();
    end;
    local procedure BellEveryRecOnPage()
    begin
    end;
    internal procedure PutEveryxRecOnPage(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellEveryxRecOnPage();
    end;
    local procedure BellEveryxRecOnPage()
    begin
    end;
    internal procedure PutKeptRecOnPage(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellKeptRecOnPage();
    end;
    local procedure BellKeptRecOnPage()
    begin
    end;
    internal procedure PutPlainRecOnPage(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellPlainRecOnPage();
    end;
    local procedure BellPlainRecOnPage()
    begin
    end;
    internal procedure PutPlainxRecOnPage(var Held: Record "Tub" temporary)
    begin
        Held.Insert();
        BellPlainxRecOnPage();
    end;
    local procedure BellPlainxRecOnPage()
    begin
    end;
}
