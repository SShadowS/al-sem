table 52800 "CF Log"
{
    fields
    {
        field(1; "Entry No."; Integer)
        {
        }
    }
}

codeunit 52801 "CF Target"
{
    procedure Target()
    var
        Log: Record "CF Log";
    begin
        Log.Insert();
    end;
}

codeunit 52802 "CF Mid"
{
    procedure Step()
    var
        T: Codeunit "CF Target";
    begin
        T.Target();
    end;
}

codeunit 52803 "CF Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"CF Engine", 'OnAfterRun', '', false, false)]
    local procedure HandleAfterRun()
    var
        M: Codeunit "CF Mid";
    begin
        M.Step();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Workflow Response Handling", 'OnAfterPostIt', '', false, false)]
    local procedure HandleAfterPostIt()
    var
        T: Codeunit "CF Target";
    begin
        T.Target();
    end;
}

codeunit 52804 "CF Caller"
{
    procedure Start()
    var
        Engine: Codeunit "CF Engine";
    begin
        Engine.Process();
    end;
}

codeunit 52805 "CF Direct"
{
    procedure CallTarget()
    var
        T: Codeunit "CF Target";
    begin
        T.Target();
    end;
}

codeunit 52806 "CF Toucher"
{
    procedure Touch()
    var
        E: Record "CF Dep Entry";
    begin
        E.Insert(true);
    end;
}

codeunit 52807 "CF Approver"
{
    procedure Approve()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
    end;
}

codeunit 52809 "CF Both"
{
    procedure Direct()
    var
        T: Codeunit "CF Target";
        Engine: Codeunit "CF Engine";
    begin
        T.Target();
        Engine.Process();
    end;

    procedure Mixed()
    var
        Engine: Codeunit "CF Engine";
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
        Engine.Process();
    end;
}

codeunit 52808 "CF Outer"
{
    procedure Outer()
    var
        C: Codeunit "CF Caller";
    begin
        C.Start();
    end;
}
