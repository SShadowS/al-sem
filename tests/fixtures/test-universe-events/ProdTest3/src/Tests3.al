codeunit 53140 "TUE Tests 3"
{
    Subtype = Test;

    [Test]
    procedure PostsInThree()
    var
        Post: Codeunit "TUE Post";
    begin
        Post.Post();
    end;
}
