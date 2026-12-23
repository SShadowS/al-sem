// ENG-762: the dispatcher in the workspace. Work (a table write), CommitIt, Send (an HTTP call)
// and Look (a table read) run only through its PostCode() arm, except where a root calls them.
table 52902 "Workflow Step Instance"
{
    fields
    {
        field(1; ID; Guid) { }
        field(2; "Function Name"; Code[128]) { }
    }
}

table 52903 "Workflow Response"
{
    fields
    {
        field(1; "Function Name"; Code[128]) { }
    }
}

table 52908 "WF Deep Log"
{
    fields
    {
        field(1; "No."; Integer) { }
    }
}

table 52907 "WF Side Log"
{
    fields
    {
        field(1; "No."; Integer) { }
    }
}

codeunit 52909 "WF Deep"
{
    procedure Work()
    var
        DeepLog: Record "WF Deep Log";
    begin
        DeepLog.Insert();
    end;

    procedure CommitIt()
    begin
        Commit();
    end;

    procedure Send()
    var
        Client: HttpClient;
        Response: HttpResponseMessage;
    begin
        Client.Get('https://example.com', Response);
    end;

    procedure Look()
    var
        SideLog: Record "WF Side Log";
    begin
        if SideLog.FindFirst() then;
    end;
}

codeunit 52904 "Workflow Response Handling"
{
    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
    begin
        if not WorkflowResponse.Get(ResponseWorkflowStepInstance."Function Name") then
            exit;
        case WorkflowResponse."Function Name" of
            PostCode():
                PostIt(Variant);
        end;
    end;

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;

    local procedure PostIt(var Variant: Variant)
    var
        Deep: Codeunit "WF Deep";
    begin
        Deep.Work();
        Deep.CommitIt();
        Deep.Send();
        Deep.Look();
    end;
}

codeunit 52910 "WF Roots"
{
    procedure ArmRoot()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    procedure BothRoot()
    var
        Deep: Codeunit "WF Deep";
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
        Deep.Work();
    end;

    procedure LoopArm()
    var
        I: Integer;
    begin
        for I := 1 to 10 do
            ArmRoot();
    end;

    procedure LoopBoth()
    var
        I: Integer;
    begin
        for I := 1 to 10 do
            BothRoot();
    end;

    // The callee raises an event: d34 reads the cone, which follows the subscriber; the walks
    // of d1 and d48 do not.
    procedure LoopEvent()
    var
        I: Integer;
    begin
        for I := 1 to 10 do
            OnStep();
    end;

    [IntegrationEvent(false, false)]
    procedure OnStep()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"WF Roots", 'OnStep', '', false, false)]
    local procedure HandleStep()
    begin
        ArmRoot();
    end;
}
