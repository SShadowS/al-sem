tableextension 50344 "H Canoe Ext" extends "H Canoe"
{
    procedure PaintSelf()                    // validates the receiver
    begin
        Validate(Color, 'purple');
    end;

    procedure RereadSelf()                   // reloads the receiver
    begin
        if Get("No.") then;
    end;

    // The receiver and `Same` are one record when called as `Canoe.StoreAlias(Canoe, ..)`.
    procedure StoreAlias(var Same: Record "H Canoe"; Spare: Record "H Canoe")
    begin
        Same := Spare;
        Modify();
    end;

    trigger OnAfterInsert()                  // d39 (a bare call to a table procedure works on Rec)
    var
        Boathouse: Codeunit "H Boathouse";
    begin
        Boathouse.PaintRow(Rec);
        RereadSelf();
        Boathouse.StoreRow(Rec);
    end;
}
