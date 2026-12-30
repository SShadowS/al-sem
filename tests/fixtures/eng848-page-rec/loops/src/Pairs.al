// The same calls without and with `Rec.`: whatever is asked, both must get the same answer.
table 53778 "Tub"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }

    procedure Fill()
    begin
        Rec.Insert();
    end;

    internal procedure BareInside()
    var
        Look: Codeunit "Tub Look";
    begin
        Rec.Insert();
        Look.InsideBare();
    end;

    internal procedure DottedInside()
    var
        Look: Codeunit "Tub Look";
    begin
        Rec.Insert();
        Look.InsideDotted();
    end;

    internal procedure StoredInside()
    var
        Look: Codeunit "Tub Look";
    begin
        Rec.Insert();
        Look.InsideStored();
    end;
}
codeunit 53779 "Tub Look"
{
    procedure InsideStored()
    begin
    end;

    procedure AfterBare()
    begin
    end;

    procedure AfterDotted()
    begin
    end;

    procedure InsideBare()
    begin
    end;

    procedure InsideDotted()
    begin
    end;
}
page 53780 "Tub Bare"
{
    SourceTable = "Tub";
    SourceTableTemporary = true;

    trigger OnOpenPage()
    var
        Look: Codeunit "Tub Look";
    begin
        Fill();
        Look.AfterBare();
    end;
}
page 53781 "Tub Dotted"
{
    SourceTable = "Tub";
    SourceTableTemporary = true;

    trigger OnOpenPage()
    var
        Look: Codeunit "Tub Look";
    begin
        Rec.Fill();
        Look.AfterDotted();
    end;
}
page 53782 "Tub Bare In"
{
    SourceTable = "Tub";
    SourceTableTemporary = true;

    trigger OnOpenPage()
    begin
        BareInside();
    end;
}
page 53784 "Tub Stored In"
{
    SourceTable = "Tub";

    trigger OnOpenPage()
    begin
        StoredInside();
    end;
}
page 53783 "Tub Dotted In"
{
    SourceTable = "Tub";
    SourceTableTemporary = true;

    trigger OnOpenPage()
    begin
        Rec.DottedInside();
    end;
}
