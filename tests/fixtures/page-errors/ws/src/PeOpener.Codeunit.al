codeunit 53101 "Pe Opener"
{
    Access = Internal;

    procedure OpenIt()
    var
        OrderCard: Page "Pe Order Card";
    begin
        OrderCard.RunModal();
    end;
}
