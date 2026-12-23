// ws-rollup-multi-detector — anti-degenerate fixture for the terminal-format rollup.
// D5 (set-based-opportunity) + D10 (self-modifying-loop) both fire on the single
// Customer.Modify() at the same (file, line, column, table): the loop walks the key
// whose field it changes. D1 (db-op-in-loop) stands at the loop (ENG-1024).

table 50500 "Rollup Customer"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Name; Text[100]) { }
        field(3; Status; Option) { OptionMembers = ,Active,Inactive; }
    }
    keys { key(PK; "No.") { } key(ByStatus; Status) { } }
}

codeunit 50500 "Rollup Demo"
{
    /// D5 + D10 fire on the Modify() call.
    /// D5 : exactly one Modify on the iterating record (Cust), no callSites in
    ///      the loop, all other in-loop ops are Next (ALLOWED) — qualifies for ModifyAll.
    /// D10: Modify changes Status, a field of the key that Next() walks.
    procedure BulkMarkActive()
    var
        Cust: Record "Rollup Customer";
    begin
        Cust.SetCurrentKey(Status);
        if Cust.FindSet() then
            repeat
                Cust.Status := 1;
                Cust.Modify();
            until Cust.Next() = 0;
    end;
}
