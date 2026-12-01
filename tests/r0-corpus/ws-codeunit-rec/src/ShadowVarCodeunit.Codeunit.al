// beyond-1B.3b Task 6 fixture (e): a LOCAL `var Rec: Record "Other Table"` in a
// `TableNo = Item` codeunit. `Rec.OtherProc()` must resolve against the DECLARED
// type "Other Table", never against Item.
// ENG-246: the local lives in a procedure, not in `OnRun`. alc 18.0.41 refuses a
// local `Rec` in a `TableNo` codeunit's `OnRun` (AL0121: `OnRun`'s `Rec` is the
// record handed to `Codeunit.Run`), and the codeunit's other routines have no
// implicit `Rec` at all (AL0118), so here the local is the only `Rec`.
codeunit 50976 "Shadow Var Codeunit"
{
    TableNo = Item;

    trigger OnRun()
    begin
        CallOther();
    end;

    local procedure CallOther()
    var
        Rec: Record "Other Table";
    begin
        Rec.OtherProc();
    end;
}
