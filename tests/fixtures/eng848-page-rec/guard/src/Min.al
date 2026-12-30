table 50180 "Buf"
{
    fields { field(1; Code; Code[20]) { } field(2; Amt; Integer) { } }
    keys { key(PK; Code) { } }

    procedure Fill()
    begin
        Rec.Insert();
    end;
}
table 50181 "Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
codeunit 50182 "Subs"
{
    [EventSubscriber(ObjectType::Table, Database::Buf, OnAfterInsertEvent, '', false, false)]
    local procedure OnAfterInsertBuf(var Rec: Record Buf; RunTrigger: Boolean)
    var
        L: Record Log;
    begin
        if Rec.IsTemporary()
#if OLD
            and (Rec.Amt = 7)
#endif
        then
            exit;
        L.Insert();
    end;
}
page 50183 "Temp Page"
{
    SourceTable = Buf;
    SourceTableTemporary = true;

    procedure Calls()
    begin
        Rec.Fill();
    end;

    procedure CallsBare()
    begin
        Fill();
    end;

    procedure Direct()
    begin
        Rec.Insert();
    end;
}
page 50184 "Stored Page"
{
    SourceTable = Buf;

    procedure Calls()
    begin
        Rec.Fill();
    end;
}
codeunit 50185 "Temp Var"
{
    procedure Calls()
    var
        B: Record Buf temporary;
    begin
        B.Fill();
    end;
}
