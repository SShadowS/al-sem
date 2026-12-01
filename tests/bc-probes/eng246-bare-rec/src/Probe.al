// ENG-246: in a table procedure that declares a local named Rec (of another table), which record do a bare field
// (`V`), a bare record method (`TestField(V)`, `Modify()`) and `Rec.V` work on: the table's own record (the one the
// procedure is called on) or the local? Rows: own table "PB T" row 1 has V = 10; the other table "PB O" row 1 has
// V = 20; the local is loaded with that row. Each test reports through Error('MEASURED ...').
table 71720 "PB T"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
    }
    keys { key(PK; K) { } }

    procedure ReadBoth(): Text
    var
        Rec: Record "PB O";
    begin
        Rec.Get(1);
        exit(StrSubstNo('bare V=%1 Rec.V=%2', V, Rec.V));
    end;

    // Passes only on a record whose V is 20 (the local's row).
    procedure BareTestField20()
    var
        Rec: Record "PB O";
    begin
        Rec.Get(1);
        TestField(V, 20);
    end;

    // Bare V := 99 then a bare Modify(): which table's row changes?
    procedure BareWrite()
    var
        Rec: Record "PB O";
    begin
        Rec.Get(1);
        V := 99;
        Modify();
    end;
}

table 71721 "PB O"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
    }
    keys { key(PK; K) { } }
}

codeunit 71722 "PB Tests"
{
    Subtype = Test;

    local procedure Seed(var T: Record "PB T")
    var
        O: Record "PB O";
    begin
        T.K := 1;
        T.V := 10;
        T.Insert();
        O.K := 1;
        O.V := 20;
        O.Insert();
    end;

    [Test]
    procedure B01_ReadBoth()
    var
        T: Record "PB T";
    begin
        Seed(T);
        Error('MEASURED bare-rec read: %1', T.ReadBoth());
    end;

    [Test]
    procedure B02_BareTestField()
    var
        T: Record "PB T";
    begin
        Seed(T);
        ClearLastError();
        if TryTestField(T) then
            Error('MEASURED bare TestField(V, 20): passed (the local''s row)')
        else
            Error('MEASURED bare TestField(V, 20): failed (the own row): %1', GetLastErrorText());
    end;

    [TryFunction]
    local procedure TryTestField(var T: Record "PB T")
    begin
        T.BareTestField20();
    end;

    [Test]
    procedure B03_BareWrite()
    var
        T: Record "PB T";
        T2: Record "PB T";
        O: Record "PB O";
    begin
        Seed(T);
        T.BareWrite();
        T2.Get(1);
        O.Get(1);
        Error('MEASURED bare V := 99; Modify(): own row V=%1, other row V=%2, caller T.V=%3', T2.V, O.V, T.V);
    end;
}
