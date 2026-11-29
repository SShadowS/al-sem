table 50100 "T Doc"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Name; Text[50])
        {
            trigger OnValidate()
            begin
            end;
        }
    }
    keys { key(PK; "No.") { } }

    trigger OnInsert()
    begin
        Name := 'x';
    end;
}

table 50101 "T Line"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys { key(PK; "No.") { } }
}

table 50102 "T Lone"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys { key(PK; "No.") { } }
}

tableextension 50110 "T Doc Ext" extends "T Doc"
{
    trigger OnAfterDelete()
    begin
        Rec.Name := 'deleted';
    end;
}

codeunit 50120 "T Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"T Doc", 'OnAfterInsertEvent', '', false, false)]
    local procedure DocAfterInsert(var Rec: Record "T Doc"; RunTrigger: Boolean)
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"T Doc", 'OnBeforeDeleteEvent', '', false, false)]
    local procedure DocBeforeDelete(var Rec: Record "T Doc"; RunTrigger: Boolean)
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"T Doc", 'OnAfterValidateEvent', 'Name', false, false)]
    local procedure DocNameAfterValidate(var Rec: Record "T Doc"; var xRec: Record "T Doc"; CurrFieldNo: Integer)
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"T Line", 'OnAfterModifyEvent', '', false, false)]
    local procedure LineAfterModify(var Rec: Record "T Line"; var xRec: Record "T Line"; RunTrigger: Boolean)
    begin
    end;

    // The table named by number.
    [EventSubscriber(ObjectType::Table, 50101, 'OnAfterDeleteEvent', '', false, false)]
    local procedure LineAfterDeleteByNumber(var Rec: Record "T Line"; RunTrigger: Boolean)
    begin
    end;

    // A validate subscriber of a field with no trigger: shown as written.
    [EventSubscriber(ObjectType::Table, Database::"T Line", 'OnAfterValidateEvent', 'No.', false, false)]
    local procedure LineNoAfterValidate(var Rec: Record "T Line"; var xRec: Record "T Line"; CurrFieldNo: Integer)
    begin
    end;

#if CLEAN99
    // Compiled only when CLEAN99 is defined: conditional, never plain runs.
    [EventSubscriber(ObjectType::Table, Database::"D Quiet", 'OnAfterDeleteEvent', '', false, false)]
    local procedure QuietAfterDelete(var Rec: Record "D Quiet"; RunTrigger: Boolean)
    begin
    end;
#endif

#if not CLEAN99
    // app.json defines no CLEAN99, so this arm is compiled: runs, labelled.
    [EventSubscriber(ObjectType::Table, Database::"D Quiet", 'OnAfterModifyEvent', '', false, false)]
    local procedure QuietAfterModify(var Rec: Record "D Quiet"; var xRec: Record "D Quiet"; RunTrigger: Boolean)
    begin
    end;
#endif
}

// A table extension of another app's table, with a field of its own.
tableextension 50111 "D Item Ext" extends "D Item"
{
    fields
    {
        field(50110; "Ext Note"; Text[20])
        {
            trigger OnValidate()
            begin
            end;
        }
    }

    trigger OnBeforeDelete()
    begin
    end;
}

codeunit 50121 "T Manual Subs"
{
    EventSubscriberInstance = Manual;

    [EventSubscriber(ObjectType::Table, Database::"T Line", 'OnBeforeInsertEvent', '', false, false)]
    local procedure LineBeforeInsert(var Rec: Record "T Line"; RunTrigger: Boolean)
    begin
    end;
}

table 50103 "T Setup"
{
    fields
    {
        field(1; "Code"; Code[10]) { }
        field(2; Track; Boolean) { }
    }
    keys { key(PK; "Code") { } }
}

codeunit 50122 "T Global"
{
    // Enables the insert trigger for one table, by a literal test.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure LiteralSetup(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    begin
        if TableId = Database::"T Lone" then
            OnDatabaseInsert := true;
    end;

    // Enables the modify trigger for every table, depending on run-time data.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure DataSetup(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    var
        S: Record "T Setup";
    begin
        if S.Get() then
            if S.Track then
                OnDatabaseModify := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseInsert', '', false, false)]
    local procedure DbInsert(RecRef: RecordRef)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseModify', '', false, false)]
    local procedure DbModify(RecRef: RecordRef)
    begin
    end;
}
