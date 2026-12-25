page 53100 "Pe Order Card"
{
    PageType = Card;
    SourceTable = "Pe Order";

    layout
    {
        area(Content)
        {
            field(Amount; Rec.Amount)
            {
                trigger OnValidate()
                begin
                    Target.Check(Rec.Amount);
                end;
            }
        }
    }

    trigger OnOpenPage()
    begin
        Target.Check(Rec.Amount);
    end;

    trigger OnClosePage()
    begin
        Target.Check(Rec.Amount);
    end;

    var
        Target: Codeunit "Pe Target";
}
