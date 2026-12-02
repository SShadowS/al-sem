codeunit 53100 "TUE Tests"
{
    Subtype = Test;

    var
        Post: Codeunit "TUE Post";
        Events: Codeunit "TUE Events";
        Helper: Codeunit "TUE Test Helper";

    [Test]
    procedure PostRaisesA()
    begin
        Post.Post();
    end;

    [Test]
    procedure CallsOnADirect()
    begin
        Events.OnA();
    end;

    [Test]
    procedure CallsOnBDirect()
    begin
        Events.OnB();
    end;

    [Test]
    procedure HelperRaisesB()
    begin
        Helper.RaiseB();
    end;

    [Test]
    procedure HelperDoesD()
    begin
        Helper.DoD();
    end;

    [Test]
    procedure RaisesE()
    begin
        Events.OnE();
    end;

    [Test]
    procedure PostsE()
    begin
        Post.PostE();
    end;

    [Test]
    procedure CallsLibrary()
    var
        L: Codeunit "TUE Library";
    begin
        L.RaiseH2();
    end;

    [Test]
    procedure CallsF()
    var
        Impl: Codeunit "TUE FImpl";
    begin
        Post.CallF(Impl);
    end;

    [Test]
    procedure TestCallsF()
    var
        I: Interface "TUE IF";
        Impl: Codeunit "TUE FImpl";
    begin
        I := Impl;
        I.OnF();
    end;

    [Test]
    procedure CallsF2()
    begin
        Post.CallF2();
    end;

    [Test]
    procedure RaisesC2()
    begin
        Events.OnC2();
    end;

    [Test]
    procedure CallsP2()
    begin
        Post.RaiseP2();
    end;

    [Test]
    procedure OpensNavPage()
    var
        P: TestPage "TUE Nav Page";
    begin
        P.OpenView();
    end;

    [Test]
    procedure NewOnRec2()
    var
        P: TestPage "TUE Rec2 Page";
    begin
        P.OpenNew();
    end;

    [Test]
    procedure DepRaisesM()
    var
        R: Codeunit "Dep Runner";
        Impl: Codeunit "TUE MImpl";
    begin
        R.RunM(Impl);
    end;

    [Test]
    procedure CallsOpenS()
    begin
        Post.CallsS();
    end;

    [Test]
    procedure SiblingCallsWsHelper()
    var
        W: Codeunit "TUE WS Tests";
    begin
        W.RaiseU();
    end;
}

codeunit 53101 "TUE Test Helper"
{
    procedure RaiseB()
    var
        Events: Codeunit "TUE Events";
    begin
        Events.OnB();
    end;

    procedure DoD()
    var
        Post: Codeunit "TUE Post";
    begin
        Post.RaiseD();
    end;
}
