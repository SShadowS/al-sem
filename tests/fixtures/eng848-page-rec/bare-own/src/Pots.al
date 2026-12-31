table 53770 "Pot"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    procedure Fill()
    begin
        Rec.Insert();
    end;
}
page 53771 "Pot Work"
{
    SourceTable = "Pot";
    SourceTableTemporary = true;

    // With `NoImplicitWith` a bare `Fill()` is this one, and it writes a stored record.
    procedure Fill()
    var
        Pot: Record "Pot";
    begin
        Pot.Insert();
    end;

    procedure Bare()
    begin
        Fill();
    end;

    procedure Dotted()
    begin
        Rec.Fill();
    end;
}
