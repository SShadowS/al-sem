// A request page with a source table: its own triggers, a field's and an action's, and the report's code beside it.
table 53841 "Pan"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
report 53842 "Pan List"
{
    ProcessingOnly = true;
    UseRequestPage = true;
    dataset { dataitem(Pot; "Pan") { } }
    requestpage
    {
        SourceTable = "Pan";
        layout
        {
            area(Content)
            {
                field(Mark; Rec.Mark)
                {
                    ApplicationArea = All;
                    trigger OnValidate()
                    var
#if OLD
                        Rec: Record "Pan" temporary;
#endif
                        Turn: Integer;
                    begin
                        Rec.Insert();
                    end;
                }
            }
        }
        actions
        {
            area(Processing)
            {
                action(Go)
                {
                    ApplicationArea = All;
                    trigger OnAction()
                    var
#if OLD
                        Rec: Record "Pan" temporary;
#endif
                        Turn: Integer;
                    begin
                        Rec.Insert();
                    end;
                }
            }
        }
        trigger OnOpenPage()
        var
#if OLD
            Rec: Record "Pan" temporary;
#endif
            Turn: Integer;
        begin
            Rec.Insert();
        end;
        trigger OnClosePage()
        var
            Rec: Record "Pan" temporary;
        begin
            Rec.Insert();
        end;
    }
    procedure Every()
    var
        Rec: Record "Pan" temporary;
    begin
        Rec.Insert();
    end;
}
xmlport 53843 "Pan Port"
{
    schema { textelement(Root) { } }
    requestpage
    {
        SourceTable = "Pan";
        trigger OnOpenPage()
        var
#if OLD
            Rec: Record "Pan" temporary;
#endif
            Turn: Integer;
        begin
            Rec.Insert();
        end;
    }
}
