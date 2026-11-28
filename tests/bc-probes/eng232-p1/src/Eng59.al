// ENG-59 (L20): a checked Xmlport.Import / Export. Does a checked import refuse to start in a write transaction
// (as a checked Codeunit.Run does), commit on success, and return false when its own trigger errors? Does a checked
// export that fails return false? The XMLport's triggers fail when PP Trace's mode says so.
xmlport 71676 "PP Rows"
{
    Direction = Both;
    Format = Xml;
    UseRequestPage = false;

    schema
    {
        textelement(Root)
        {
            tableelement(Row; "PP Row")
            {
                fieldelement(K; Row.K) { }
                fieldelement(Name; Row.Name) { }

                trigger OnAfterInsertRecord()
                var
                    T: Codeunit "PP Trace";
                begin
                    T.Add('inserted:' + Format(Row.K));
                    if T.GetMode() = 'fail-import' then
                        Error('PP import trigger failed');
                end;

                trigger OnAfterGetRecord()
                var
                    T: Codeunit "PP Trace";
                begin
                    if T.GetMode() = 'fail-export' then
                        Error('PP export trigger failed');
                end;
            }
        }
    }
}

codeunit 71677 "PP Eng59"
{
    Subtype = Test;

    local procedure Source(K: Integer; var Holder: Record "PP Row"; var IS: InStream)
    var
        OS: OutStream;
    begin
        Holder.Data.CreateOutStream(OS);
        OS.WriteText('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>' + Format(K) + '</K><Name>imp</Name></Row></Root>');
        Holder.Data.CreateInStream(IS);
    end;

    [Test]
    procedure Imp01_CheckedNothingBefore()
    var
        Holder: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('ok');
        Source(500, Holder, IS);
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        Error('MEASURED import checked, nothing before: ok=%1 trace=%2 wtx-after=%3', Ok, T.Get(), Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Imp02_CheckedAfterInsert()
    var
        R: Record "PP Row";
        Holder: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('ok');
        R.K := 20;
        R.Insert();
        Source(501, Holder, IS);
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        Error('MEASURED import checked after insert: ok=%1 trace=%2', Ok, T.Get());
    end;

    [Test]
    procedure Imp03_CheckedTriggerFails()
    var
        Holder: Record "PP Row";
        Check: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('fail-import');
        Source(502, Holder, IS);
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        Error('MEASURED import checked, trigger fails: ok=%1 trace=%2 row-kept=%3 last error=%4',
            Ok, T.Get(), Check.Get(502), GetLastErrorText());
    end;

    [Test]
    procedure Imp04_UncheckedTriggerFails()
    var
        Holder: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
    begin
        T.Reset('fail-import');
        Source(503, Holder, IS);
        Xmlport.Import(Xmlport::"PP Rows", IS);
        Error('MEASURED import unchecked, trigger fails: returned (no error), trace=%1', T.Get());
    end;

    [Test]
    procedure Exp01_CheckedTriggerFails()
    var
        R: Record "PP Row";
        Holder: Record "PP Row";
        T: Codeunit "PP Trace";
        OS: OutStream;
        Ok: Boolean;
    begin
        R.K := 30;
        R.Insert();
        T.Reset('fail-export');
        Holder.Data.CreateOutStream(OS);
        Ok := Xmlport.Export(Xmlport::"PP Rows", OS);
        Error('MEASURED export checked, trigger fails: ok=%1 last error=%2', Ok, GetLastErrorText());
    end;

    [Test]
    procedure Exp02_CheckedNoWrite()
    var
        Holder: Record "PP Row";
        T: Codeunit "PP Trace";
        OS: OutStream;
        Ok: Boolean;
    begin
        T.Reset('ok');
        Holder.Data.CreateOutStream(OS);
        Ok := Xmlport.Export(Xmlport::"PP Rows", OS);
        Error('MEASURED export checked, nothing before: ok=%1 wtx-after=%2', Ok, Database.IsInWriteTransaction());
    end;
}
