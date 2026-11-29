// ENG-167 sol r2 item 1: the same table extension id and trigger in two
// files under complementary guards (this file, and ArmsTwoB.al): every
// file's arm is a candidate.
#if CLEAN99
tableextension 50114 "Arm Ext Two" extends "T Arm A"
{
    trigger OnAfterInsert()
    begin
    end;
}
#endif
