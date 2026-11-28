// ENG-139 (BC probe pack, ENG-232): alc 18.0.41's symbol for RecordRef.SetTable has no `var` on
// its parameter. Does BC still write the argument, and in which shapes? And does
// RecordRef.GetTable write ITS argument (it reads it)? Each test has its own variables; the
// numbers (or BC's own error) travel in the failure message: a red test is expected.
table 71660 "PS A"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Name; Text[30]) { }
    }
    keys { key(PK; K) { } }
}

table 71662 "PS B"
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

    local procedure Seed()
    var
        A: Record "PS A";
        B: Record "PS B";
    begin
        A.K := 7;
        A.Name := 'seeded';
        A.Insert();
        B.K := 9;
        B.Name := 'other';
        B.Insert();
    end;

    [Test]
    procedure SetTableWritesItsArgument()
    var
        Control: Record "PS A";
        Rec1: Record "PS A";
        RecRef1: RecordRef;
        Rec2: Record "PS A";
        Back2: Record "PS A";
        RecRef2: RecordRef;
        V: Variant;
    begin
        Seed();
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

    [Test]
    procedure SetTableOnAVariantHoldingAnInteger()
    var
        RecRef: RecordRef;
        V: Variant;
    begin
        Seed();
        V := 5;
        RecRef.Open(Database::"PS A");
        RecRef.FindFirst();
        RecRef.SetTable(V);
        Error('MEASURED int-variant: IsRecord=%1 IsInteger=%2', V.IsRecord, V.IsInteger);
    end;

    [Test]
    procedure SetTableOnAnEmptyVariant()
    var
        RecRef: RecordRef;
        V: Variant;
    begin
        Seed();
        RecRef.Open(Database::"PS A");
        RecRef.FindFirst();
        RecRef.SetTable(V);
        Error('MEASURED empty-variant: IsRecord=%1', V.IsRecord);
    end;

    [Test]
    procedure SetTableOnAVariantOfAnotherTable()
    var
        RecRef: RecordRef;
        B: Record "PS B";
        Back: RecordRef;
        V: Variant;
    begin
        Seed();
        V := B;
        RecRef.Open(Database::"PS A");
        RecRef.FindFirst();
        RecRef.SetTable(V);
        Back.GetTable(V);
        Error('MEASURED other-table-variant: table=%1', Back.Number);
    end;

    [Test]
    procedure SetTableWithNoRow()
    var
        RecRef: RecordRef;
        R: Record "PS A";
    begin
        Seed();
        R.K := 3;
        R.Name := 'before';
        RecRef.Open(Database::"PS A");
        RecRef.SetTable(R);
        Error('MEASURED no-row: %1/%2', R.K, R.Name);
    end;

    [Test]
    procedure SetTableShareTable()
    var
        RecRef: RecordRef;
        R: Record "PS A";
    begin
        Seed();
        RecRef.Open(Database::"PS A");
        RecRef.FindFirst();
        RecRef.SetTable(R, true);
        Error('MEASURED share-table: %1/%2', R.K, R.Name);
    end;

    // sol r2: a SetTable that fails inside a TryFunction: is the Variant changed before the error?
    [TryFunction]
    local procedure TrySetTable(var RecRef: RecordRef; var V: Variant)
    begin
        RecRef.SetTable(V);
    end;

    [Test]
    procedure CaughtSetTableOnAVariantOfAnotherTable()
    var
        RecRef: RecordRef;
        B: Record "PS B";
        Back: RecordRef;
        Back2: Record "PS B";
        V: Variant;
        Ok: Boolean;
    begin
        Seed();
        B.Get(9);
        V := B;
        RecRef.Open(Database::"PS A");
        RecRef.FindFirst();
        Ok := TrySetTable(RecRef, V);
        Back.GetTable(V);
        Back2 := V;
        Error('MEASURED caught-other-table: ok=%1 table=%2 row=%3/%4', Ok, Back.Number, Back2.K, Back2.Name);
    end;

    [Test]
    procedure CaughtSetTableOnAVariantHoldingAnInteger()
    var
        RecRef: RecordRef;
        V: Variant;
        Ok: Boolean;
    begin
        Seed();
        V := 5;
        RecRef.Open(Database::"PS A");
        RecRef.FindFirst();
        Ok := TrySetTable(RecRef, V);
        Error('MEASURED caught-int: ok=%1 IsInteger=%2 IsRecord=%3', Ok, V.IsInteger, V.IsRecord);
    end;

    [Test]
    procedure GetTableLeavesItsArgument()
    var
        RecRef: RecordRef;
        R: Record "PS A";
        V: Variant;
        Back: Record "PS A";
    begin
        Seed();
        R.K := 3;
        R.Name := 'mine';
        RecRef.GetTable(R);
        RecRef.FindFirst();
        V := R;
        RecRef.GetTable(V);
        Back := V;
        Error('MEASURED gettable: record=%1/%2 variant=%3/%4', R.K, R.Name, Back.K, Back.Name);
    end;
}
