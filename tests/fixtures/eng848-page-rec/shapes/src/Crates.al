table 53700 "Crate"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    procedure Fill()
    begin
        Rec.Insert();
    end;

    procedure FillByCopy()
    begin
        PutCopy(Rec);
    end;

    procedure FillByVar()
    begin
        PutVar(Rec);
    end;

    procedure FillOther()
    var
        Other: Record "Crate";
    begin
        Other.Insert();
    end;

    procedure FillInSteps()
    begin
        Step();
    end;

    local procedure Step()
    begin
        Insert();
    end;

    local procedure PutCopy(Crate: Record "Crate")
    begin
        Crate.Insert();
    end;

    local procedure PutVar(var Crate: Record "Crate")
    begin
        Crate.Insert();
    end;
}
table 53701 "Keg"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    trigger OnInsert()
    var
        Line: Record "Shelf Line";
    begin
        Line.Insert();
    end;

    procedure Fill()
    begin
        Rec.Insert(true);
    end;

    procedure FillQuietly()
    begin
        Rec.Insert(false);
    end;
}
table 53702 "Drum"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    procedure Fill()
    begin
        Rec.Insert();
    end;
}
table 53703 "Shelf Line"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
codeunit 53704 "Drum Watch"
{
    [EventSubscriber(ObjectType::Table, Database::"Drum", OnAfterInsertEvent, '', false, false)]
    local procedure AfterDrum(var Rec: Record "Drum")
    var
        Line: Record "Shelf Line";
    begin
        Line.Insert();
    end;
}
page 53705 "Crate Work"
{
    SourceTable = "Crate";
    SourceTableTemporary = true;

    procedure Plain()
    begin
        Rec.Fill();
    end;

    procedure ByCopy()
    begin
        Rec.FillByCopy();
    end;

    procedure ByVar()
    begin
        Rec.FillByVar();
    end;

    procedure Other()
    begin
        Rec.FillOther();
    end;

    procedure InSteps()
    begin
        Rec.FillInSteps();
    end;

    procedure Before()
    begin
        xRec.Fill();
    end;

    procedure OwnRec()
    var
        Rec: Record "Crate";
    begin
        Rec.Fill();
    end;

    procedure OwnBefore()
    var
        xRec: Record "Crate";
    begin
        xRec.Fill();
    end;

    procedure UnderWith()
    var
        Line: Record "Shelf Line";
    begin
        with Line do
            Rec.Fill();
    end;

    procedure Many()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Rec.Fill();
    end;
}
page 53706 "Crate List"
{
    SourceTable = "Crate";

    procedure Plain()
    begin
        Rec.Fill();
    end;

    procedure ManyStored()
    var
        Turn: Integer;
    begin
        for Turn := 1 to 10 do
            Rec.Fill();
    end;
}
page 53707 "Crate Either"
{
    SourceTable = "Crate";
#if OLD
    SourceTableTemporary = true;
#endif

    procedure Plain()
    begin
        Rec.Fill();
    end;
}
page 53708 "Keg Work"
{
    SourceTable = "Keg";
    SourceTableTemporary = true;

    procedure Plain()
    begin
        Rec.Fill();
    end;

    procedure Quietly()
    begin
        Rec.FillQuietly();
    end;
}
page 53709 "Drum Work"
{
    SourceTable = "Drum";
    SourceTableTemporary = true;

    procedure Plain()
    begin
        Rec.Fill();
    end;
}
pageextension 53710 "Crate Work More" extends "Crate Work"
{
    procedure PlainToo()
    begin
        Rec.Fill();
    end;

    procedure ByCopyToo()
    begin
        Rec.FillByCopy();
    end;
}
