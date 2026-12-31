// The loop stands in the table's procedure, and only the caller says whether its record is temporary.
table 53785 "Vat"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    internal procedure LoopPage()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Rec.Insert();
    end;

    internal procedure LoopEither()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Rec.Insert();
    end;

    internal procedure LoopTemp()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Rec.Insert();
    end;

    internal procedure LoopStored()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Rec.Insert();
    end;

    internal procedure Pour()
    begin
        Rec.Insert();
    end;
}
page 53786 "Vat Work"
{
    SourceTable = "Vat";
    SourceTableTemporary = true;

    trigger OnOpenPage()
    begin
        LoopPage();
    end;
}
report 53787 "Vat Print"
{
    dataset
    {
        // Temporary in one build only.
        dataitem(Either; "Vat")
        {
#if OLD
            UseTemporary = true;
#endif

            trigger OnAfterGetRecord()
            begin
                LoopEither();
            end;
        }
        dataitem(Temp; "Vat")
        {
            UseTemporary = true;

            trigger OnAfterGetRecord()
            var
                Turn: Integer;
            begin
                LoopTemp();
                for Turn := 1 to 10 do
                    Pour();
            end;
        }
        dataitem(Stored; "Vat")
        {
            trigger OnAfterGetRecord()
            begin
                LoopStored();
            end;
        }
    }
}
