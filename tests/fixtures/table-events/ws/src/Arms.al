// ENG-167 sol r1 item 1: one table extension id, its #if arms extending
// different tables (the program graph then keeps no target). A whole-object
// arm carries no build context in the IR, so the compiled arm is not known:
// OnAfterDelete may run on either table (unknown on both, never dropped).
table 50104 "T Arm A"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys { key(PK; "No.") { } }
}

table 50105 "T Arm B"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys { key(PK; "No.") { } }
}

#if CLEAN99
tableextension 50112 "Arm Ext" extends "T Arm A"
{
    trigger OnAfterDelete()
    begin
    end;
}
#else
tableextension 50112 "Arm Ext" extends "T Arm B"
{
    trigger OnAfterDelete()
    begin
    end;
}
#endif
