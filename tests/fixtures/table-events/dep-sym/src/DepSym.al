codeunit 50300 "S Subs"
{
    // Public: in the app's symbols, so seen although its source is not shipped.
    [EventSubscriber(ObjectType::Table, Database::"D Item", 'OnAfterInsertEvent', '', false, false)]
    procedure ItemAfterInsert(var Rec: Record "D Item"; RunTrigger: Boolean)
    begin
    end;

    // A public global-table-trigger mask setup and an OnGlobalRename runner:
    // seen in the symbols, but the setup's body is not, so every table's
    // rename is unknown (the other operations have no OnGlobal runner).
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'GetGlobalTableTriggerMask', '', false, false)]
    procedure Mask(TableID: Integer; var TableTriggerMask: Integer)
    begin
        TableTriggerMask := 8;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnGlobalRename', '', false, false)]
    procedure GlobalRename(RecRef: RecordRef; xRecRef: RecordRef)
    begin
    end;

    // Local: not in the symbols at all, so not seen ("not searched").
    [EventSubscriber(ObjectType::Table, Database::"D Quiet", 'OnAfterInsertEvent', '', false, false)]
    local procedure QuietAfterInsert(var Rec: Record "D Quiet"; RunTrigger: Boolean)
    begin
    end;
}

codeunit 50301 "S Manual"
{
    // The symbols carry the codeunit's EventSubscriberInstance property.
    EventSubscriberInstance = Manual;

    [EventSubscriber(ObjectType::Table, Database::"D Item", 'OnAfterModifyEvent', '', false, false)]
    procedure ItemAfterModify(var Rec: Record "D Item"; var xRec: Record "D Item"; RunTrigger: Boolean)
    begin
    end;
}

// A table of a symbol-only app: its trigger is not in the symbols.
table 50302 "S Table"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys { key(PK; "No.") { } }

    trigger OnDelete()
    begin
    end;
}
