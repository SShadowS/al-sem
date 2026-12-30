// `Tub Extra` extends another page in each build, which marks its own procedures only. `Tub`'s keep their own mark.
table 53831 "Tub"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
    procedure One()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure Every()
    var
        Rec: Record "Tub" temporary;
    begin
        Rec.Insert();
    end;
}
page 53832 "Tub Card"
{
    SourceTable = "Tub";
}
page 53833 "Tub List"
{
    SourceTable = "Tub";
}
#if OLD
pageextension 53834 "Tub Extra" extends "Tub Card"
#else
pageextension 53834 "Tub Extra" extends "Tub List"
#endif
{
    procedure Extra()
    begin
    end;
}
