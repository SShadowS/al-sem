table 50100 "HT"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    procedure Fill()
    begin
        Rec.Insert();
    end;
}
page 50101 "HP"
{
    SourceTable = HT;
    SourceTableTemporary = true;

    // Rec is the local, stored record in every build.
    procedure Loop()
#if OLD
    var
        Rec: Record HT;
        X: Integer;
        Y: Integer;
    begin
        Y := 1;
#else
    var
        Rec: Record HT;
        X: Integer;
    begin
#endif
        for X := 1 to 10 do
            Rec.Fill();
    end;
}
