// The table's procedure hands its record on to a parameter declared `temporary`; only the callers tell which one it is.
table 53788 "Jug"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    internal procedure ChainBare()
    begin
        PutBare(Rec);
    end;

    local procedure PutBare(var P: Record "Jug" temporary)
    var
        Look: Codeunit "Jug Look";
    begin
        P.Insert();
        Look.InBare();
    end;

    internal procedure ChainDotted()
    begin
        PutDotted(Rec);
    end;

    local procedure PutDotted(var P: Record "Jug" temporary)
    var
        Look: Codeunit "Jug Look";
    begin
        P.Insert();
        Look.InDotted();
    end;

    internal procedure ChainBoth()
    begin
        PutBoth(Rec);
    end;

    local procedure PutBoth(var P: Record "Jug" temporary)
    var
        Look: Codeunit "Jug Look";
    begin
        P.Insert();
        Look.InBoth();
    end;
}
codeunit 53789 "Jug Look"
{
    procedure InBare()
    begin
    end;

    procedure InDotted()
    begin
    end;

    procedure InBoth()
    begin
    end;
}
page 53790 "Jug Work"
{
    SourceTable = "Jug";
    SourceTableTemporary = true;

    procedure Bare()
    begin
        ChainBare();
    end;

    procedure Dotted()
    begin
        Rec.ChainDotted();
    end;

    procedure Both()
    begin
        ChainBoth();
    end;
}
page 53791 "Jug List"
{
    SourceTable = "Jug";

    procedure Stored()
    begin
        ChainBoth();
    end;
}
