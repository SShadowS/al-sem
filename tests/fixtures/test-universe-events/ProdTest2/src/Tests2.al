codeunit 53120 "TUE Tests 2"
{
    Subtype = Test;

    [Test]
    procedure RunsDynamic()
    var
        Id: Integer;
    begin
        Codeunit.Run(Id);
    end;

    [Test]
    procedure I3Both()
    var
        P: TestPage "TUE Rec3 Page";
        Id: Integer;
    begin
        P.OpenNew();
        Codeunit.Run(Id);
    end;
}

codeunit 53122 "TUE2 Hidden"
{
    // A subscriber no event edge reaches (a selection-relevant hidden channel) that reaches
    // `TUE QRunner`'s `OnRun` over a dynamic run (3 hops) before its local path (5 hops):
    // guard 13's first-reach shape.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"TUE Events", 'OnMissing', '', false, false)]
    local procedure Unbound()
    var
        Id: Integer;
        Post: Codeunit "TUE Post";
    begin
        Codeunit.Run(Id);
        Post.QL1();
    end;
}

codeunit 53121 "TUE2 RRunner"
{
    trigger OnRun()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnR();
    end;
}
