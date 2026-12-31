// What a bare call that is no procedure of the table says on a temporary page, and where the page's record isn't known.
codeunit 53766 "Pail Look"
{
    procedure AfterWhole()
    begin
    end;

    procedure AfterSplit()
    begin
    end;
}
page 53767 "Pail Whole"
{
    SourceTable = "Pail";
    SourceTableTemporary = true;

    trigger OnOpenPage()
    var
        Look: Codeunit "Pail Look";
    begin
        Tell();
        Look.AfterWhole();
    end;

    local procedure Tell()
    begin
        Message('');
    end;
}
page 53768 "Pail Split"
{
    SourceTable = "Pail";
    SourceTableTemporary = true;

    trigger OnOpenPage()
    var
        Look: Codeunit "Pail Look";
    begin
        Tell(1);
        Look.AfterSplit();
    end;

    // The arms open the block in two ways, so al-sem has only the text of the body.
    local procedure Tell(Turn: Integer)
    begin
#if OLD
        if Turn = 0 then begin
#else
        if Turn = 1 then begin
#endif
            Message('');
        end;
    end;
}
page 53769 "Pail Direct"
{
    SourceTable = "Pail";
    SourceTableTemporary = true;

    procedure Straight()
    begin
        Insert();
    end;

    procedure Commits()
    begin
        Fill();
        Commit();
    end;

    // Both arms declare a stored `Rec` that al-sem doesn't list.
    procedure Hidden()
#if OLD
    var
        Rec: Record "Pail";
        X: Integer;
        Y: Integer;
    begin
        Y := 1;
#else
    var
        Rec: Record "Pail";
        X: Integer;
    begin
#endif
        Fill();
    end;
}
#if OLD
page 53772 "Pail Once"
#else
page 53772 "Pail Twice"
#endif
{
    SourceTable = "Pail";
    SourceTableTemporary = true;
}
#if OLD
pageextension 53773 "Pail Once More" extends "Pail Once"
#else
pageextension 53773 "Pail Once More" extends "Pail Twice"
#endif
{
    procedure BareToo()
    begin
        Fill();
    end;
}
