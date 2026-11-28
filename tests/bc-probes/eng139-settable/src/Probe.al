// ENG-139 (BC probe pack, ENG-232): alc 18.0.41's symbol for RecordRef.SetTable has no `var` on
// its parameter. Does BC still write the argument, filling it with the RecordRef's current row?
// Each scenario has its own variables. The numbers travel in Error(): a red test is expected.
table 71660 "PS A"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Name; Text[30]) { }
    }
    keys { key(PK; K) { } }
}

codeunit 71661 "PS Test"
{
    Subtype = Test;

    [Test]
    procedure SetTableWritesItsArgument()
    var
        Seed: Record "PS A";
        Control: Record "PS A";
        Rec1: Record "PS A";
        RecRef1: RecordRef;
        Rec2: Record "PS A";
        Back2: Record "PS A";
        RecRef2: RecordRef;
        V: Variant;
    begin
        Seed.K := 7;
        Seed.Name := 'seeded';
        Seed.Insert();

        // Record: a fresh local handed to SetTable after the RecordRef read the row.
        RecRef1.Open(Database::"PS A");
        RecRef1.FindFirst();
        RecRef1.SetTable(Rec1);

        // Variant: a Variant holding a fresh record, read back after SetTable.
        V := Rec2;
        RecRef2.Open(Database::"PS A");
        RecRef2.FindFirst();
        RecRef2.SetTable(V);
        Back2 := V;

        Error('MEASURED control=%1/%2 | record=%3/%4 | variant=%5/%6 | rec2-after=%7/%8',
            Control.K, Control.Name, Rec1.K, Rec1.Name, Back2.K, Back2.Name, Rec2.K, Rec2.Name);
    end;
}
