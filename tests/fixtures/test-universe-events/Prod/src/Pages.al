table 53010 "TUE Rec2"
{
    fields
    {
        field(1; Id; Integer)
        {
        }
    }

    trigger OnInsert()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnI2();
    end;
}

page 53011 "TUE Rec2 Page"
{
    SourceTable = "TUE Rec2";
    Editable = false;
}

codeunit 53012 "TUE Rec2 Setter"
{
    trigger OnRun()
    var
        P: Page "TUE Rec2 Page";
    begin
        P.Editable(true);
        P.Run();
    end;
}

table 53013 "TUE Rec3"
{
    fields
    {
        field(1; Id; Integer)
        {
        }
    }

    trigger OnInsert()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnI3();
    end;
}

page 53014 "TUE Rec3 Page"
{
    SourceTable = "TUE Rec3";
    Editable = false;
}

codeunit 53015 "TUE Rec3 Setter"
{
    trigger OnRun()
    var
        P: Page "TUE Rec3 Page";
    begin
        P.Editable(true);
        P.Run();
    end;
}

codeunit 53016 "TUE Rec3 Runner"
{
    trigger OnRun()
    var
        R: Record "TUE Rec3";
    begin
        R.Insert(true);
    end;
}

page 53017 "TUE Nav Page"
{
    trigger OnOpenPage()
    var
        Post: Codeunit "TUE Post";
    begin
        Post.RaiseI();
    end;
}
