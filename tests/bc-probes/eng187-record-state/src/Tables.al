// d11/d21 cluster step 0 (design 3.2): what each record operation leaves in a record variable, measured on BC.
// "P187 T" rows after Seed: K=1 V=10, K=2 V=20. "P187 B" row: K=1 V=100. "P187 L": K=1 amounts 1 and 2, K=2
// amount 4, so T's FlowField F is 3 for K=1 and 4 for K=2.
table 71730 "P187 T"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
        field(3; F; Decimal)
        {
            FieldClass = FlowField;
            CalcFormula = sum("P187 L".Amount where(K = field(K)));
        }
    }
    keys { key(PK; K) { } }
}

table 71731 "P187 B"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
    }
    keys { key(PK; K) { } }
}

table 71732 "P187 L"
{
    fields
    {
        field(1; EntryNo; Integer) { }
        field(2; K; Integer) { }
        field(3; Amount; Decimal) { }
    }
    keys { key(PK; EntryNo) { } }
}

codeunit 71741 "P187 Counter"
{
    SingleInstance = true;

    var
        N: Integer;
        Log: Text;
        Mode: Text;

    procedure Bump(What: Text)
    begin
        N += 1;
        Log += What + ';';
    end;

    procedure Reset()
    begin
        N := 0;
        Log := '';
        Mode := '';
    end;

    // Which probe the batch-2 page/report triggers act for; '' = only log.
    procedure SetMode(M: Text)
    begin
        Mode := M;
    end;

    procedure GetMode(): Text
    begin
        exit(Mode);
    end;

    procedure Count(): Integer
    begin
        exit(N);
    end;

    procedure GetLog(): Text
    begin
        exit(Log);
    end;
}

// P14: an instance seeded by a procedure, then run: does OnRun see the global as loaded?
codeunit 71742 "P187 Run CU"
{
    var
        G: Record "P187 T";

    trigger OnRun()
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump(StrSubstNo('OnRun K=%1 V=%2', G.K, G.V));
    end;

    procedure Seed()
    begin
        G.Get(1);
    end;
}
