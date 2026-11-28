// A custom codeunit 49 named GlobalTriggerManagement in an app that is NOT
// the Base Application, with an event of codeunit 49's re-published runner
// name, and a PUBLIC subscriber to it. The symbols record the publisher by
// number ("49"): only the publisher's resolved identity (this app's codeunit,
// not the Base Application's) says it is no global-trigger channel.
codeunit 49 GlobalTriggerManagement
{
    [IntegrationEvent(false, false)]
    procedure OnAfterOnDatabaseInsert(RecRef: RecordRef)
    begin
    end;
}

codeunit 50701 "L Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::GlobalTriggerManagement, 'OnAfterOnDatabaseInsert', '', false, false)]
    procedure Log(RecRef: RecordRef)
    begin
    end;
}
