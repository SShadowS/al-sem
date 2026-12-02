// ENG-283: two routines whose ONLY hole is one of the two kinds the coverage
// record missed before ENG-283 (an unresolved call; a dynamic call that is no
// object run). The all-fixture invariant
// `eng283_coverage_and_the_ledger_see_the_same_holes` needs them: every other
// fixture routine with such a hole also has an older hole kind, so it was
// `partial` already.
codeunit 50100 "CH Holes"
{
    procedure OnlyUnresolved()
    begin
        Message('x');
        NoSuchProc();
    end;

    procedure OnlyDynamic(V: Variant)
    begin
        V.Foo();
    end;

    procedure CallsOnlyUnresolved()
    begin
        OnlyUnresolved();
    end;
}
