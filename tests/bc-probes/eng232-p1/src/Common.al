// ENG-232 P1 probe pack (BC 28.4 sidecar). Shared objects: a table, a trace store, helper codeunits.
table 71670 "PP Row"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Name; Text[50]) { }
        field(3; Data; Blob) { }
        field(4; Pic; Media) { }
    }
    keys { key(PK; K) { } }
}

codeunit 71671 "PP Trace"
{
    SingleInstance = true;
    var
        Trace: Text;
        Mode: Text;

    procedure Add(Step: Text)
    begin
        if Trace <> '' then
            Trace += ' ';
        Trace += Step;
    end;

    procedure Get(): Text
    begin
        exit(Trace);
    end;

    procedure Reset(NewMode: Text)
    begin
        Trace := '';
        Mode := NewMode;
    end;

    procedure GetMode(): Text
    begin
        exit(Mode);
    end;
}

// The checked run's target: it only traces that it ran.
codeunit 71672 "PP Noop"
{
    trigger OnRun()
    var
        T: Codeunit "PP Trace";
    begin
        T.Add('noop-ran');
    end;
}

// A codeunit that writes, then runs PP Noop CHECKED (inside its own write transaction).
codeunit 71673 "PP Inner Pending"
{
    trigger OnRun()
    var
        R: Record "PP Row";
        Ok: Boolean;
    begin
        R.K := 901;
        R.Insert();
        Ok := Codeunit.Run(Codeunit::"PP Noop");
    end;
}

// A codeunit that only inserts a row.
codeunit 71674 "PP Writer"
{
    trigger OnRun()
    var
        R: Record "PP Row";
    begin
        R.K := 902;
        R.Insert();
    end;
}
