// Round-2 c06: which callers run a check before their call to AdmitSwimmer.
// The check sits two calls deep (WaterIsSafe -> RequireWaterTest). The app sits
// one folder down (App/) so the ids parent-baseline record, which covers every
// fixture with a root app.json, does not take it in.
table 50900 "CRP Pool"
{
    fields
    {
        field(1; Name; Text[50])
        {
        }
        field(2; "Water Tests Today"; Integer)
        {
        }
        field(3; "Chlorine Level"; Decimal)
        {
        }
        field(4; Heated; Boolean)
        {
        }
        field(5; "Swimmers Inside"; Integer)
        {
        }
    }
}

codeunit 50901 "CRP Lifeguard"
{
    procedure WaterIsSafe(Pool: Record "CRP Pool"): Boolean
    begin
        RequireWaterTest(Pool);
        exit(Pool."Chlorine Level" >= 0.5);
    end;

    local procedure RequireWaterTest(Pool: Record "CRP Pool")
    begin
        if Pool."Water Tests Today" < 1 then
            Error('The water was not tested today.');
    end;

    procedure AdmitSwimmer(var Pool: Record "CRP Pool")
    begin
        Pool."Swimmers Inside" += 1;
    end;
}

codeunit 50902 "CRP Callers"
{
    var
        Lifeguard: Codeunit "CRP Lifeguard";

    // Top-level, before the call: the check runs first.
    procedure TopLevel(Pool: Record "CRP Pool")
    var
        Safe: Boolean;
    begin
        Safe := Lifeguard.WaterIsSafe(Pool);
        Lifeguard.AdmitSwimmer(Pool);
    end;

    // In the call's own branch, before it: the check runs first on every
    // path to the call, though neither call is top-level.
    procedure SameBranch(Pool: Record "CRP Pool")
    begin
        if Pool.Heated then begin
            Lifeguard.WaterIsSafe(Pool);
            Lifeguard.AdmitSwimmer(Pool);
        end;
    end;

    // The same, with the check inside an assignment.
    procedure AssignedInBranch(Pool: Record "CRP Pool")
    var
        Safe: Boolean;
    begin
        if Pool.Heated then begin
            Safe := Lifeguard.WaterIsSafe(Pool);
            Lifeguard.AdmitSwimmer(Pool);
        end;
    end;

    // In the condition of the branch around the call: it runs first.
    procedure InCondition(Pool: Record "CRP Pool")
    begin
        if Lifeguard.WaterIsSafe(Pool) then
            Lifeguard.AdmitSwimmer(Pool);
    end;

    // In the condition of a nested branch around the call: it runs first,
    // though it is not top-level.
    procedure NestedCondition(Pool: Record "CRP Pool")
    begin
        if Pool.Heated then
            if Lifeguard.WaterIsSafe(Pool) then
                Lifeguard.AdmitSwimmer(Pool);
    end;

    // In the other branch: it stands above the call, but does not run before it.
    procedure OtherBranch(Pool: Record "CRP Pool")
    var
        Safe: Boolean;
    begin
        if Pool.Heated then
            Safe := Lifeguard.WaterIsSafe(Pool)
        else
            Lifeguard.AdmitSwimmer(Pool);
    end;

    // After the call: it does not run before it.
    procedure After(Pool: Record "CRP Pool")
    begin
        Lifeguard.AdmitSwimmer(Pool);
        Lifeguard.WaterIsSafe(Pool);
    end;
}
