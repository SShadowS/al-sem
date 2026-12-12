// ENG-559: which codeunits can `Codeunit.Run(<id variable>, Rec)` start? Each run codeunit logs what it saw into
// "P559 Log"; each test reports through Error('MEASURED ...') (red by design), or fails with BC's own error when the
// run is refused (that error is the answer).
table 71770 "P559 T"
{
    fields
    {
        field(1; K; Integer) { }
    }
    keys { key(PK; K) { } }
}

table 71771 "P559 U"
{
    fields
    {
        field(1; K; Integer) { }
    }
    keys { key(PK; K) { } }
}

table 71772 "P559 Log"
{
    fields
    {
        field(1; N; Integer) { AutoIncrement = true; }
        field(2; Msg; Text[100]) { }
    }
    keys { key(PK; N) { } }
}

// (a) TableNo is the argument's table.
codeunit 71773 "P559 Same"
{
    TableNo = "P559 T";

    trigger OnRun()
    var
        Logger: Codeunit "P559 Logger";
    begin
        Logger.Write(StrSubstNo('same ran Rec.K=%1', Rec.K));
    end;
}

// (b) No TableNo.
codeunit 71774 "P559 None"
{
    trigger OnRun()
    var
        Logger: Codeunit "P559 Logger";
    begin
        Logger.Write('none ran');
    end;
}

// (c) TableNo is another table.
codeunit 71775 "P559 Other"
{
    TableNo = "P559 U";

    trigger OnRun()
    var
        Logger: Codeunit "P559 Logger";
    begin
        Logger.Write(StrSubstNo('other ran Rec.K=%1', Rec.K));
    end;
}

codeunit 71776 "P559 Tests"
{
    Subtype = Test;
    TestPermissions = Disabled;

    local procedure Seeded(var T: Record "P559 T")
    var
        L: Record "P559 Log";
    begin
        L.DeleteAll();
        T.DeleteAll();
        T.K := 7;
        T.Insert();
    end;

    local procedure Logged(): Text
    var
        L: Record "P559 Log";
        S: Text;
    begin
        if L.FindSet() then
            repeat
                S += L.Msg + ';';
            until L.Next() = 0;
        exit(S);
    end;

    [Test]
    procedure A_SameTableNo()
    var
        T: Record "P559 T";
        Id: Integer;
    begin
        Seeded(T);
        Id := Codeunit::"P559 Same";
        Codeunit.Run(Id, T);
        Error('MEASURED a log=%1', Logged());
    end;

    [Test]
    procedure B_NoTableNo()
    var
        T: Record "P559 T";
        Id: Integer;
    begin
        Seeded(T);
        Id := Codeunit::"P559 None";
        Codeunit.Run(Id, T);
        Error('MEASURED b log=%1', Logged());
    end;

    [Test]
    procedure C_OtherTableNo()
    var
        T: Record "P559 T";
        Id: Integer;
    begin
        Seeded(T);
        Id := Codeunit::"P559 Other";
        Codeunit.Run(Id, T);
        Error('MEASURED c log=%1', Logged());
    end;

    [Test]
    procedure D_NoRecordArgOnTableNo()
    var
        L: Record "P559 Log";
        Id: Integer;
    begin
        L.DeleteAll();
        Id := Codeunit::"P559 Same";
        Codeunit.Run(Id);
        Error('MEASURED d log=%1', Logged());
    end;
}

codeunit 71777 "P559 Logger"
{
    procedure Write(M: Text)
    var
        L: Record "P559 Log";
    begin
        L.Init();
        L.Msg := CopyStr(M, 1, MaxStrLen(L.Msg));
        L.Insert();
    end;
}
