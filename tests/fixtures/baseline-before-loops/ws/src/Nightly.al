table 51030 "Nightly Entry"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

table 51031 "Nightly Log"
{
    fields { field(1; "Entry No."; Integer) { } }
    keys { key(PK; "Entry No.") { } }
}

codeunit 51030 "Nightly Job"
{
    procedure Fill()
    var
        Entry: Record "Nightly Entry";
        NightlyLog: Record "Nightly Log";
        i: Integer;
    begin
        for i := 1 to 10 do begin
            if Entry.FindFirst() then;
            NightlyLog.Insert();
        end;
    end;

    procedure Save()
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            Commit();
    end;
}
