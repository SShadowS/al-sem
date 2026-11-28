table 50200 "D Item"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys { key(PK; "No.") { } }
}

table 50201 "D Quiet"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys { key(PK; "No.") { } }
}

codeunit 50201 "D Subs"
{
    // A dependency subscriber to a table the workspace never writes.
    [EventSubscriber(ObjectType::Table, Database::"D Item", 'OnAfterDeleteEvent', '', false, false)]
    local procedure ItemAfterDelete(var Rec: Record "D Item"; RunTrigger: Boolean)
    begin
    end;
}
