// ENG-167 sol r1 item 1: one table extension id, its #if arms extending
// different tables (the graph keeps no target). CLEAN99 is undefined, so the
// #else arm compiles (ENG-652): OnAfterDelete runs on T Arm B only; where no
// build decides the arms it may run on either (unknown on both, never dropped).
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
