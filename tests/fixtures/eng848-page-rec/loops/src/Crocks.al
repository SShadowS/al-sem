// One procedure of the table for each loop, so no two loops share a d1 finding, except in `FillBoth` and `FillHanded`.
table 53774 "Crock"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    procedure FillOnly()
    begin
        Rec.Insert();
    end;

    procedure FillBoth()
    begin
        Rec.Insert();
    end;

    procedure FillHanded()
    begin
        Rec.Insert();
    end;

    procedure FillGuarded()
    begin
        Rec.Insert();
    end;

    procedure FillStored()
    begin
        Rec.Insert();
    end;

    procedure FillWith()
    begin
        Rec.Insert();
    end;

    procedure FillBesideOwn()
    begin
        Rec.Insert();
    end;

    procedure FillOwn()
    begin
        Rec.Insert();
    end;

    // Leaves for a stored record.
    procedure Guarded()
    var
        Turn: Integer;
    begin
        if not Rec.IsTemporary() then
            exit;
        for Turn := 1 to 10 do
            FillGuarded();
    end;

    // Fills only a stored record.
    procedure StoredOnly()
    var
        Turn: Integer;
    begin
        if not Rec.IsTemporary() then
            for Turn := 1 to 10 do
                FillStored();
    end;
}
page 53775 "Crock Work"
{
    SourceTable = "Crock";
    SourceTableTemporary = true;

    procedure Only()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            FillOnly();
    end;

    procedure Both()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            FillBoth();
    end;

    procedure Handed()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            FillHanded();
    end;

    procedure UnderWith()
    var
        Other: Record "Crock";
        Turn: Integer;
    begin
        with Other do
            for Turn := 1 to 10 do
                FillWith();
    end;

    // The bare call runs on the page's record, not on this `Rec`.
    procedure BesideOwn()
    var
        Rec: Record "Crock";
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            FillBesideOwn();
    end;

    procedure OnOwn(var Rec: Record "Crock")
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Rec.FillOwn();
    end;
}
page 53776 "Crock List"
{
    SourceTable = "Crock";

    procedure BothStored()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            FillBoth();
    end;
}
codeunit 53777 "Crock Hand"
{
    // Whoever calls this may hand over a stored record.
    procedure HandedOver(var Crock: Record "Crock")
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Crock.FillHanded();
    end;
}
