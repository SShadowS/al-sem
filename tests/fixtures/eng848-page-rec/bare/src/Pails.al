table 53760 "Pail"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    procedure Fill()
    begin
        Rec.Insert();
    end;

    procedure Filled(): Boolean
    begin
        exit(Rec.Insert());
    end;

    procedure FilledOther(): Boolean
    var
        Other: Record "Pail";
    begin
        exit(Other.Insert());
    end;

    procedure FillByCopy()
    begin
        PutCopy(Rec);
    end;

    procedure FillOther()
    var
        Other: Record "Pail";
    begin
        Other.Insert();
    end;

    local procedure PutCopy(Pail: Record "Pail")
    begin
        Pail.Insert();
    end;

#if OLD
    procedure Pour()
    begin
        Rec.Insert();
    end;
#endif

    local procedure Drain()
    begin
        Rec.Insert();
    end;
}
tableextension 53761 "Pail More" extends "Pail"
{
    procedure FillMore()
    begin
        Rec.Insert();
    end;
}
page 53762 "Pail Work"
{
    SourceTable = "Pail";
    SourceTableTemporary = true;

    procedure Bare()
    begin
        Fill();
    end;

    procedure NoParens()
    begin
        Fill;
    end;

    procedure InCondition()
    begin
        if Filled() then;
    end;

    procedure FromExtension()
    begin
        FillMore();
    end;

    procedure ByCopy()
    begin
        FillByCopy();
    end;

    procedure Other()
    begin
        FillOther();
    end;

    // The bare call runs on the page's record, not on this one.
    procedure OwnRec()
    var
        Rec: Record "Pail";
    begin
        Fill();
    end;

    procedure OwnBefore()
    var
        xRec: Record "Pail";
    begin
        Fill();
    end;

    procedure UnderWith()
    var
        Pail: Record "Pail";
    begin
        with Pail do
            Fill();
    end;

    procedure Many()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Fill();
    end;

    // The table's own in one build, this one in the other: it writes a stored record.
    procedure Pour()
    var
        Pail: Record "Pail";
    begin
        Pail.Insert();
    end;

    procedure ByBuild()
    begin
        Pour();
    end;

    procedure OneCallByBuild()
    begin
        if
#if OLD
            Filled()
#else
            FilledOther()
#endif
        then;
    end;

    // The table's `Drain` is `local`, so this one runs.
    procedure Drain()
    var
        Pail: Record "Pail";
    begin
        Pail.Insert();
    end;

    procedure PagesOwn()
    begin
        Drain();
    end;
}
pageextension 53763 "Pail Work More" extends "Pail Work"
{
    procedure BareToo()
    begin
        Fill();
    end;
}
page 53764 "Pail List"
{
    SourceTable = "Pail";

    procedure Bare()
    begin
        Fill();
    end;

    procedure ManyStored()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Fill();
    end;
}
page 53765 "Pail Either"
{
    SourceTable = "Pail";
#if OLD
    SourceTableTemporary = true;
#endif

    procedure Bare()
    begin
        Fill();
    end;
}
