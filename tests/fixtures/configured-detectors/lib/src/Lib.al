table 52700 "WF Lib Log"
{
    fields
    {
        field(1; "No."; Integer) { }
    }
}

codeunit 52701 "WF Lib"
{
    procedure Store()
    var
        LibLog: Record "WF Lib Log";
    begin
        LibLog.Insert();
    end;

    procedure Fetch()
    var
        Client: HttpClient;
        Response: HttpResponseMessage;
    begin
        Client.Get('https://example.com', Response);
    end;
}
