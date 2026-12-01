// ENG-163 fixture: an app declaring NoImplicitWith (probe P1e). A bare column
// name never binds to Rec there: N1 names the page global, not the field.
// Hand count for "NW Item".Code: 1 reference (N2), no candidate.
table 50250 "NW Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
}

page 50251 "NW Card"
{
    SourceTable = "NW Item";
    layout
    {
        area(Content)
        {
            field(N1; Code) { }
            field(N2; Rec.Code) { }
        }
    }
    var
        Code: Text[20];
}
