// Dataitem-receivers plan, Task 1 — the table backing the DOT-BEARING
// dataitem name fixture. A real report has a dataitem with a period in
// its name, and
// calls a function on it by its bare name.
table 51711 "RD Sales Header"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }

    procedure GetFilters(): Text
    begin
        exit("No.");
    end;
}
