// ENG-253 raise view, case 3 (new side): each `SendX` loses the raising call
// and gets exactly one hole, so each reads `became-unknown`, never `dropped`:
//
// | routine | hole                                   | coverage reason          |
// |---------|----------------------------------------|--------------------------|
// | SendB   | `NoSuchProc();` beside a builtin call  | unresolved-call          |
// | SendF   | a method call on a `Variant`           | dynamic-dispatch         |
// | SendD   | `Codeunit.Run(Id)`                     | object-run-unresolved    |
// | SendE   | an interface call, no implementation   | interface-open-world     |
// | SendC   | a call into a codeunit not loaded      | external-target          |
// | SendG   | `R.Modify(true)` on a RecordRef        | record-table-unresolved  |
// | SendH   | `Deep()`, whose body has the hole      | rolled up by the cone    |
//
// SendB's `Message` is a builtin: its golden shows it is not named as a hole.
codeunit 50200 "RD Events"
{
    [IntegrationEvent(false, false)]
    procedure OnBeforeSend()
    begin
    end;
}

codeunit 50201 "RD Helper"
{
    procedure Raise()
    var
        Ev: Codeunit "RD Events";
    begin
        Ev.OnBeforeSend();
    end;
}

interface "RD IGo"
{
    procedure Go();
}

table 50210 "RD Log"
{
    fields
    {
        field(1; "Entry No."; Integer)
        {
        }
    }

    trigger OnModify()
    begin
    end;
}

codeunit 50202 "RD Send"
{
    procedure SendB()
    begin
        Message('sent');
        NoSuchProc();
    end;

    procedure SendF(V: Variant)
    begin
        V.Foo();
    end;

    procedure SendD(Id: Integer)
    begin
        Codeunit.Run(Id);
    end;

    procedure SendE(I: Interface "RD IGo")
    begin
        I.Go();
    end;

    procedure SendC()
    var
        Missing: Codeunit "RD Not Loaded";
    begin
        Missing.DoIt();
    end;

    procedure SendG(var R: RecordRef)
    begin
        // RunTrigger true: the OnModify trigger of whichever table it holds may
        // run (without it no trigger runs, and with no table-event subscriber
        // the write would be no hole).
        R.Modify(true);
    end;

    procedure SendH()
    begin
        Deep();
    end;

    local procedure Deep()
    begin
        NoSuchDeep();
    end;
}
