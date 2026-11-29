// ENG-59 (L20): a checked Xmlport.Import / Export. Does a checked import refuse to start in a write transaction
// (as a checked Codeunit.Run does), commit on success, and return false when its own trigger errors? Does a checked
// export that fails return false, and one that succeeds commit the caller's write? What do currXMLport.Skip, Break
// and Quit do? The XMLport traces where it runs and fails or calls currXMLport when PP Trace's mode says so.
// Commits are read back after `asserterror` (it rolls back to the last commit; Eng61's Run13 is the control).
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

                trigger OnBeforeInsertRecord()
                var
                    T: Codeunit "PP Trace";
                begin
                    T.Add('before-insert:' + Format(Row.K));
                    // The first of a two-row import (600, 610, 620, 630; Eng59's ImportTwoRows).
                    if (Row.K < 600) or (Row.K mod 10 <> 0) then
                        exit;
                    case T.GetMode() of
                        'skip':
                            begin
                                currXMLport.Skip();
                                T.Add('after-skip');
                            end;
                        'break':
                            begin
                                currXMLport.Break();
                                T.Add('after-break');
                            end;
                        'quit':
                            begin
                                currXMLport.Quit();
                                T.Add('after-quit');
                            end;
                    end;
                end;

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

    trigger OnInitXmlPort()
    var
        T: Codeunit "PP Trace";
    begin
        T.Add('init');
    end;

    trigger OnPreXmlPort()
    var
        T: Codeunit "PP Trace";
    begin
        T.Add('pre');
    end;

    trigger OnPostXmlPort()
    var
        T: Codeunit "PP Trace";
    begin
        T.Add('post');
    end;
}

codeunit 71677 "PP Eng59"
{
    Subtype = Test;

    local procedure SourceText(Xml: Text; var Holder: Record "PP Row"; var IS: InStream)
    var
        OS: OutStream;
    begin
        Holder.Data.CreateOutStream(OS);
        OS.WriteText(Xml);
        Holder.Data.CreateInStream(IS);
    end;

    local procedure Source(K: Integer; var Holder: Record "PP Row"; var IS: InStream)
    begin
        SourceText('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>' + Format(K) + '</K><Name>imp</Name></Row></Root>', Holder, IS);
    end;

    // Rows First and First + 1, for currXMLport.Skip / Break / Quit on the first. Each test has its own keys: a
    // checked import that succeeds commits, and the test runner rolls back per codeunit, not per test.
    local procedure TwoRows(First: Integer; var Holder: Record "PP Row"; var IS: InStream)
    begin
        SourceText('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>' + Format(First) + '</K><Name>a</Name></Row><Row><K>' +
            Format(First + 1) + '</K><Name>b</Name></Row></Root>', Holder, IS);
    end;

    [Test]
    procedure Imp01_CheckedNothingBefore()
    var
        Holder: Record "PP Row";
        Check: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
        WtxAfter: Boolean;
    begin
        T.Reset('ok');
        Source(500, Holder, IS);
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        WtxAfter := Database.IsInWriteTransaction();
        asserterror Error('PP rollback');
        Error('MEASURED import checked, nothing before: ok=%1 trace=%2 wtx-after=%3 row-500-after-a-rollback=%4',
            Ok, T.Get(), WtxAfter, Check.Get(500));
    end;

    [Test]
    procedure Imp02_CheckedAfterInsert()
    var
        R: Record "PP Row";
        Holder: Record "PP Row";
        Check: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
        Result: Text;
    begin
        T.Reset('ok');
        R.K := 20;
        R.Insert();
        Source(501, Holder, IS);
        ClearLastError();
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        Result := StrSubstNo('ok=%1 trace=[%2] last error=[%3] caller-row-20-kept=%4 row-501=%5 wtx-after=%6',
            Ok, T.Get(), GetLastErrorText(), Check.Get(20), Check.Get(501), Database.IsInWriteTransaction());
        // Can the caller still commit its own pending write after the refused import?
        Commit();
        asserterror Error('PP rollback');
        Error('MEASURED import checked after insert: %1 caller-commit-then-row-20-after-a-rollback=%2', Result, Check.Get(20));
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
    procedure Imp05_CheckedBadValue()
    var
        Holder: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('ok');
        SourceText('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>abc</K><Name>bad</Name></Row></Root>', Holder, IS);
        ClearLastError();
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        Error('MEASURED import checked, a value that does not convert: ok=%1 trace=[%2] last error=[%3]', Ok, T.Get(), GetLastErrorText());
    end;

    [Test]
    procedure Imp06_CheckedMalformedXml()
    var
        Holder: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('ok');
        SourceText('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>504</K>', Holder, IS);
        ClearLastError();
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        Error('MEASURED import checked, malformed xml: ok=%1 trace=[%2] last error=[%3]', Ok, T.Get(), GetLastErrorText());
    end;

    [Test]
    procedure Imp07_InstanceCheckedAfterInsert()
    var
        R: Record "PP Row";
        Holder: Record "PP Row";
        Check: Record "PP Row";
        X: XmlPort "PP Rows";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('ok');
        R.K := 21;
        R.Insert();
        Source(505, Holder, IS);
        X.SetSource(IS);
        ClearLastError();
        Ok := X.Import();
        Error('MEASURED instance import checked after insert: ok=%1 trace=[%2] last error=[%3] row-505=%4',
            Ok, T.Get(), GetLastErrorText(), Check.Get(505));
    end;

    [Test]
    procedure Imp12_InstanceCheckedNothingBefore()
    var
        Holder: Record "PP Row";
        Check: Record "PP Row";
        X: XmlPort "PP Rows";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
        WtxAfter: Boolean;
    begin
        T.Reset('ok');
        Source(506, Holder, IS);
        X.SetSource(IS);
        Ok := X.Import();
        WtxAfter := Database.IsInWriteTransaction();
        asserterror Error('PP rollback');
        Error('MEASURED instance import checked, nothing before: ok=%1 trace=[%2] wtx-after=%3 row-506-after-a-rollback=%4',
            Ok, T.Get(), WtxAfter, Check.Get(506));
    end;

    [Test]
    procedure Imp13_InstanceCheckedTriggerFails()
    var
        Holder: Record "PP Row";
        Check: Record "PP Row";
        X: XmlPort "PP Rows";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('fail-import');
        Source(507, Holder, IS);
        X.SetSource(IS);
        ClearLastError();
        Ok := X.Import();
        Error('MEASURED instance import checked, trigger fails: ok=%1 trace=[%2] row-507-kept=%3 last error=[%4]',
            Ok, T.Get(), Check.Get(507), GetLastErrorText());
    end;

    [Test]
    procedure Imp14_CheckedDuplicateKey()
    var
        Holder: Record "PP Row";
        Check: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('ok');
        SourceText('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>508</K><Name>a</Name></Row><Row><K>508</K><Name>b</Name></Row></Root>', Holder, IS);
        ClearLastError();
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        Error('MEASURED import checked, the same key twice: ok=%1 trace=[%2] row-508-kept=%3 last error=[%4]',
            Ok, T.Get(), Check.Get(508), GetLastErrorText());
    end;

    // The instance form `X.Import()` with the static form's other error kinds (Imp05, Imp06, Imp14).
    local procedure InstanceImport(Xml: Text): Text
    var
        Holder: Record "PP Row";
        X: XmlPort "PP Rows";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
    begin
        T.Reset('ok');
        SourceText(Xml, Holder, IS);
        X.SetSource(IS);
        ClearLastError();
        Ok := X.Import();
        exit(StrSubstNo('ok=%1 trace=[%2] last error=[%3]', Ok, T.Get(), GetLastErrorText()));
    end;

    [Test]
    procedure Imp15_InstanceBadValue()
    begin
        Error('MEASURED instance import checked, a value that does not convert: %1',
            InstanceImport('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>abc</K><Name>bad</Name></Row></Root>'));
    end;

    [Test]
    procedure Imp16_InstanceMalformedXml()
    begin
        Error('MEASURED instance import checked, malformed xml: %1',
            InstanceImport('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>509</K>'));
    end;

    [Test]
    procedure Imp17_InstanceDuplicateKey()
    var
        Check: Record "PP Row";
        Result: Text;
    begin
        Result := InstanceImport('<?xml version="1.0" encoding="UTF-8"?><Root><Row><K>510</K><Name>a</Name></Row><Row><K>510</K><Name>b</Name></Row></Root>');
        Error('MEASURED instance import checked, the same key twice: %1 row-510-kept=%2', Result, Check.Get(510));
    end;

    local procedure ImportTwoRows(Mode: Text; First: Integer): Text
    var
        Holder: Record "PP Row";
        Check: Record "PP Row";
        T: Codeunit "PP Trace";
        IS: InStream;
        Ok: Boolean;
        Before: Text;
    begin
        // The keys must be free before the import, or a result would read rows another test committed.
        Before := StrSubstNo('free-before=%1', not (Check.Get(First) or Check.Get(First + 1)));
        T.Reset(Mode);
        TwoRows(First, Holder, IS);
        ClearLastError();
        Ok := Xmlport.Import(Xmlport::"PP Rows", IS);
        exit(StrSubstNo('%1 ok=%2 trace=[%3] first-row=%4 second-row=%5 last error=[%6]', Before, Ok, T.Get(),
            Check.Get(First), Check.Get(First + 1), GetLastErrorText()));
    end;

    [Test]
    procedure Imp08_CurrXmlportNone()
    begin
        Error('MEASURED currxmlport none (rows 600, 601): %1', ImportTwoRows('ok', 600));
    end;

    [Test]
    procedure Imp09_CurrXmlportSkip()
    begin
        Error('MEASURED currxmlport.skip in OnBeforeInsertRecord of the first row (610, 611): %1', ImportTwoRows('skip', 610));
    end;

    [Test]
    procedure Imp10_CurrXmlportBreak()
    begin
        Error('MEASURED currxmlport.break in OnBeforeInsertRecord of the first row (620, 621): %1', ImportTwoRows('break', 620));
    end;

    [Test]
    procedure Imp11_CurrXmlportQuit()
    begin
        Error('MEASURED currxmlport.quit in OnBeforeInsertRecord of the first row (630, 631): %1', ImportTwoRows('quit', 630));
    end;

    [Test]
    procedure Exp01_CheckedAfterInsertTriggerFails()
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
        Error('MEASURED export checked after insert, trigger fails: ok=%1 trace=[%2] caller-row-30-kept=%3 wtx-after=%4 last error=%5',
            Ok, T.Get(), R.Get(30), Database.IsInWriteTransaction(), GetLastErrorText());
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
        Error('MEASURED export checked, nothing before: ok=%1 trace=[%2] wtx-after=%3', Ok, T.Get(), Database.IsInWriteTransaction());
    end;

    [Test]
    procedure Exp03_CheckedAfterInsertSucceeds()
    var
        R: Record "PP Row";
        Holder: Record "PP Row";
        Check: Record "PP Row";
        T: Codeunit "PP Trace";
        OS: OutStream;
        Ok: Boolean;
        WtxAfter: Boolean;
    begin
        R.K := 31;
        R.Insert();
        T.Reset('ok');
        Holder.Data.CreateOutStream(OS);
        Ok := Xmlport.Export(Xmlport::"PP Rows", OS);
        WtxAfter := Database.IsInWriteTransaction();
        asserterror Error('PP rollback');
        Error('MEASURED export checked after insert, succeeds: ok=%1 trace=[%2] wtx-after=%3 caller-row-31-after-a-rollback=%4',
            Ok, T.Get(), WtxAfter, Check.Get(31));
    end;
}
