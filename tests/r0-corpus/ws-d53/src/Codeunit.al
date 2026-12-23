codeunit 50921 "D53 Demo"
{
    [TryFunction]
    procedure TryStep()
    begin
        Error('boom');
    end;

    // A try method called as a statement: an ordinary call, its error is raised.
    procedure IgnoresResult()
    begin
        TryStep();
    end;

    // The result is read by the if: a real try call.
    procedure ChecksResult()
    begin
        if not TryStep() then
            Error('step failed');
    end;

    // Under asserterror (deliberate negative-path assertion).
    procedure UnderAssert()
    begin
        asserterror TryStep();
    end;

    // A second attempt: the first call is a try call (its result is read), the
    // retry is a call statement, so the retry's error is raised as by any
    // ordinary call.
    procedure FallbackRetry()
    begin
        if not TryStep() then
            TryStep();
    end;

    // A plain (non-try) procedure called as a statement.
    procedure PlainStep()
    begin
    end;

    procedure CallsPlain()
    begin
        PlainStep();
    end;
}
