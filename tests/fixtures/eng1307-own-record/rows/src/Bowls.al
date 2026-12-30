// A procedure's own `Rec` or `xRec` that stands in one build only (OLD). In the other build the name means the object's record.
table 53792 "Bowl"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
    procedure TmpInTable()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure OthInTable()
    var
#if OLD
        Rec: Record "Cup";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure LocInTable()
    var
#if OLD
        Rec: Record "Bowl";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BareInTable()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Insert();
    end;
    procedure XTmpInTable()
    var
#if OLD
        xRec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XOthInTable()
    var
#if OLD
        xRec: Record "Cup";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure AllTmpInTable()
    var
        Rec: Record "Bowl" temporary;
    begin
        Rec.Insert();
    end;
    procedure AllOthInTable()
    var
        Rec: Record "Cup";
    begin
        Rec.Insert();
    end;
    procedure ArmsInTable()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#else
        Rec: Record "Cup" temporary;
#endif
    begin
        Rec.Insert();
    end;
    procedure RefInTable()
    var
        xRec: RecordRef;
    begin
        xRec.Open(Database::"Cup");
        xRec.Insert();
    end;
}
table 53793 "Cup"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
page 53794 "Bowl Card"
{
    SourceTable = "Bowl";
    procedure TmpOnPage()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure OthOnPage()
    var
#if OLD
        Rec: Record "Cup";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure LocOnPage()
    var
#if OLD
        Rec: Record "Bowl";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BareOnPage()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Insert();
    end;
    procedure XTmpOnPage()
    var
#if OLD
        xRec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XOthOnPage()
    var
#if OLD
        xRec: Record "Cup";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure AllTmpOnPage()
    var
        Rec: Record "Bowl" temporary;
    begin
        Rec.Insert();
    end;
    procedure AllOthOnPage()
    var
        Rec: Record "Cup";
    begin
        Rec.Insert();
    end;
    procedure ArmsOnPage()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#else
        Rec: Record "Cup" temporary;
#endif
    begin
        Rec.Insert();
    end;
    procedure RefOnPage()
    var
        xRec: RecordRef;
    begin
        xRec.Open(Database::"Cup");
        xRec.Insert();
    end;
}
page 53795 "Bowl Work"
{
    SourceTable = "Bowl";
    SourceTableTemporary = true;
    procedure TmpOnWork()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure OthOnWork()
    var
#if OLD
        Rec: Record "Cup";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure LocOnWork()
    var
#if OLD
        Rec: Record "Bowl";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BareOnWork()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Insert();
    end;
    procedure XTmpOnWork()
    var
#if OLD
        xRec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XOthOnWork()
    var
#if OLD
        xRec: Record "Cup";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure AllTmpOnWork()
    var
        Rec: Record "Bowl" temporary;
    begin
        Rec.Insert();
    end;
    procedure AllOthOnWork()
    var
        Rec: Record "Cup";
    begin
        Rec.Insert();
    end;
    procedure ArmsOnWork()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#else
        Rec: Record "Cup" temporary;
#endif
    begin
        Rec.Insert();
    end;
    procedure RefOnWork()
    var
        xRec: RecordRef;
    begin
        xRec.Open(Database::"Cup");
        xRec.Insert();
    end;
}
pageextension 53796 "Bowl Card More" extends "Bowl Card"
{
    procedure TmpInMore()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure OthInMore()
    var
#if OLD
        Rec: Record "Cup";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure LocInMore()
    var
#if OLD
        Rec: Record "Bowl";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BareInMore()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Insert();
    end;
    procedure XTmpInMore()
    var
#if OLD
        xRec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XOthInMore()
    var
#if OLD
        xRec: Record "Cup";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure AllTmpInMore()
    var
        Rec: Record "Bowl" temporary;
    begin
        Rec.Insert();
    end;
    procedure AllOthInMore()
    var
        Rec: Record "Cup";
    begin
        Rec.Insert();
    end;
    procedure ArmsInMore()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#else
        Rec: Record "Cup" temporary;
#endif
    begin
        Rec.Insert();
    end;
    procedure RefInMore()
    var
        xRec: RecordRef;
    begin
        xRec.Open(Database::"Cup");
        xRec.Insert();
    end;
}
tableextension 53797 "Bowl More" extends "Bowl"
{
    procedure TmpInTableMore()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure OthInTableMore()
    var
#if OLD
        Rec: Record "Cup";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure LocInTableMore()
    var
#if OLD
        Rec: Record "Bowl";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BareInTableMore()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        Insert();
    end;
    procedure XTmpInTableMore()
    var
#if OLD
        xRec: Record "Bowl" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XOthInTableMore()
    var
#if OLD
        xRec: Record "Cup";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure AllTmpInTableMore()
    var
        Rec: Record "Bowl" temporary;
    begin
        Rec.Insert();
    end;
    procedure AllOthInTableMore()
    var
        Rec: Record "Cup";
    begin
        Rec.Insert();
    end;
    procedure ArmsInTableMore()
    var
#if OLD
        Rec: Record "Bowl" temporary;
#else
        Rec: Record "Cup" temporary;
#endif
    begin
        Rec.Insert();
    end;
    procedure RefInTableMore()
    var
        xRec: RecordRef;
    begin
        xRec.Open(Database::"Cup");
        xRec.Insert();
    end;
}
