// ENG-762: what a detector needs to happen is judged on code, what it needs NOT to happen on
// code plus arms (d43, d44). `Roots.ArmRoot()` writes "WF Deep Log" and reads "WF Side Log" only
// through the dispatcher's arm.
codeunit 52920 "WF Events"
{
    // The setter writes the guarded table through an arm: quiet (covered).
    procedure RunCover()
    var
        Deep: Codeunit "WF Deep";
        IsHandled: Boolean;
    begin
        OnBeforeCover(IsHandled);
        if IsHandled then
            exit;
        Deep.Work();
    end;

    // The guarded write itself runs only through an arm: dropped.
    procedure RunOnly()
    var
        Roots: Codeunit "WF Roots";
        IsHandled: Boolean;
    begin
        OnBeforeOnly(IsHandled);
        if IsHandled then
            exit;
        Roots.ArmRoot();
    end;

    // Another subscriber writes the guarded table through an arm: medium, not high.
    procedure RunOthers()
    var
        Deep: Codeunit "WF Deep";
        IsHandled: Boolean;
    begin
        OnBeforeOthers(IsHandled);
        if IsHandled then
            exit;
        Deep.Work();
    end;

    // Another subscriber writes a table the guard covers only through an arm: medium.
    procedure RunSmaller()
    var
        Roots: Codeunit "WF Roots";
        SideLog: Record "WF Side Log";
        IsHandled: Boolean;
    begin
        OnBeforeSmaller(IsHandled);
        if IsHandled then
            exit;
        SideLog.Insert();
        Roots.ArmRoot();
    end;

    // The control: nobody else writes it: high.
    procedure RunQuiet()
    var
        Deep: Codeunit "WF Deep";
        IsHandled: Boolean;
    begin
        OnBeforeQuiet(IsHandled);
        if IsHandled then
            exit;
        Deep.Work();
    end;

    procedure RunPairs()
    begin
        OnPair();
        OnReadBoth();
        OnLook();
        OnMedia();
    end;

    [IntegrationEvent(false, false)]
    procedure OnBeforeCover(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBeforeOnly(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBeforeOthers(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBeforeSmaller(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBeforeQuiet(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnPair()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnReadBoth()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnLook()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnMedia()
    begin
    end;
}

table 52921 "WF Picture"
{
    fields
    {
        field(1; "No."; Integer) { }
        field(2; Pic; Media) { }
    }
}

codeunit 52922 "WF Subscribers"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnBeforeCover', '', false, false)]
    local procedure SetCover(var IsHandled: Boolean)
    var
        Roots: Codeunit "WF Roots";
    begin
        IsHandled := true;
        Roots.ArmRoot();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnBeforeOnly', '', false, false)]
    local procedure SetOnly(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnBeforeOthers', '', false, false)]
    local procedure SetOthers(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnBeforeOthers', '', false, false)]
    local procedure WriteOthers(var IsHandled: Boolean)
    var
        Roots: Codeunit "WF Roots";
    begin
        Roots.ArmRoot();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnBeforeSmaller', '', false, false)]
    local procedure SetSmaller(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnBeforeSmaller', '', false, false)]
    local procedure WriteSmaller(var IsHandled: Boolean)
    var
        Deep: Codeunit "WF Deep";
    begin
        Deep.Work();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnBeforeQuiet', '', false, false)]
    local procedure SetQuiet(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    // Two writers of "WF Deep Log", one only through an arm.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnPair', '', false, false)]
    local procedure PairCode()
    var
        Deep: Codeunit "WF Deep";
    begin
        Deep.Work();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnPair', '', false, false)]
    local procedure PairArm()
    var
        Roots: Codeunit "WF Roots";
    begin
        Roots.ArmRoot();
    end;

    // A writer, and a reader that writes the table too, but only through an arm.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnReadBoth', '', false, false)]
    local procedure ReadBothWriter()
    var
        Deep: Codeunit "WF Deep";
    begin
        Deep.Work();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnReadBoth', '', false, false)]
    local procedure ReadBothReader()
    var
        Roots: Codeunit "WF Roots";
        DeepLog: Record "WF Deep Log";
    begin
        if DeepLog.FindFirst() then;
        Roots.ArmRoot();
    end;

    // A writer of "WF Side Log", and a reader of it only through an arm.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnLook', '', false, false)]
    local procedure LookWriter()
    var
        SideLog: Record "WF Side Log";
    begin
        SideLog.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnLook', '', false, false)]
    local procedure LookReader()
    var
        Roots: Codeunit "WF Roots";
    begin
        Roots.ArmRoot();
    end;

    // Two Media imports (each a fresh Tenant Media row). MediaTwo also calls the dispatcher.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnMedia', '', false, false)]
    local procedure MediaOne()
    var
        Picture: Record "WF Picture";
        Source: InStream;
    begin
        Picture.Pic.ImportStream(Source, 'x');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Events", 'OnMedia', '', false, false)]
    local procedure MediaTwo()
    var
        Picture: Record "WF Picture";
        Roots: Codeunit "WF Roots";
        Source: InStream;
    begin
        Picture.Pic.ImportStream(Source, 'x');
        Roots.ArmRoot();
    end;
}
