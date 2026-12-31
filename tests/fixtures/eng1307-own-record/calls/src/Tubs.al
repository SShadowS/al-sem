table 53801 "Tub"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
    trigger OnInsert()
    var
        Log: Record "Mark Log";
    begin
        Log.Insert();
    end;
    procedure Fill()
    var
        Log: Record "Mark Log";
    begin
        Log.Insert();
    end;
    procedure TrigInTable()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Insert(true);
    end;
    procedure CallInTable()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Fill();
    end;
    procedure XTrigInTable()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Insert(true);
    end;
    procedure XCallInTable()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Fill();
    end;
    procedure TmpSubInTable()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XTmpSubInTable()
    var
#if OLD
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure RefOneInTable()
    var
#if OLD
        xRec: RecordRef;
#endif
        Turn: Integer;
    begin
        
#if OLD
        xRec.Open(Database::"Mug");
#endif
        xRec.Insert();
    end;
    procedure BothStoredInTable()
    var
#if OLD
        Rec: Record "Tub";
#else
        Rec: Record "Tub";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BothTempInTable()
    var
#if OLD
        Rec: Record "Tub" temporary;
#else
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XBothStoredInTable()
    var
#if OLD
        xRec: Record "Tub";
#else
        xRec: Record "Tub";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XBothTempInTable()
    var
#if OLD
        xRec: Record "Tub" temporary;
#else
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure UsedInTable()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        
#if OLD
        Rec.Insert();
#endif
    end;
    procedure RetInTable() xRec: RecordRef
    begin
        xRec.Open(Database::"Mug");
        xRec.Insert();
    end;
    procedure ParInTable(
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer)
    begin
        Rec.Insert();
    end;
}
table 53802 "Mug"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
    procedure Fill()
    begin
    end;
}
table 53803 "Mark Log"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
table 53804 "Note Log"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
page 53805 "Tub Card"
{
    SourceTable = "Tub";
    procedure TrigOnPage()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Insert(true);
    end;
    procedure CallOnPage()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Fill();
    end;
    procedure XTrigOnPage()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Insert(true);
    end;
    procedure XCallOnPage()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Fill();
    end;
    procedure TmpSubOnPage()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XTmpSubOnPage()
    var
#if OLD
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure RefOneOnPage()
    var
#if OLD
        xRec: RecordRef;
#endif
        Turn: Integer;
    begin
        
#if OLD
        xRec.Open(Database::"Mug");
#endif
        xRec.Insert();
    end;
    procedure BothStoredOnPage()
    var
#if OLD
        Rec: Record "Tub";
#else
        Rec: Record "Tub";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BothTempOnPage()
    var
#if OLD
        Rec: Record "Tub" temporary;
#else
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XBothStoredOnPage()
    var
#if OLD
        xRec: Record "Tub";
#else
        xRec: Record "Tub";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XBothTempOnPage()
    var
#if OLD
        xRec: Record "Tub" temporary;
#else
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure UsedOnPage()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        
#if OLD
        Rec.Insert();
#endif
    end;
    procedure RetOnPage() xRec: RecordRef
    begin
        xRec.Open(Database::"Mug");
        xRec.Insert();
    end;
    procedure ParOnPage(
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer)
    begin
        Rec.Insert();
    end;
}
page 53806 "Tub Work"
{
    SourceTable = "Tub";
    SourceTableTemporary = true;
    procedure TrigOnWork()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Insert(true);
    end;
    procedure CallOnWork()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Fill();
    end;
    procedure XTrigOnWork()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Insert(true);
    end;
    procedure XCallOnWork()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Fill();
    end;
    procedure TmpSubOnWork()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XTmpSubOnWork()
    var
#if OLD
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure RefOneOnWork()
    var
#if OLD
        xRec: RecordRef;
#endif
        Turn: Integer;
    begin
        
#if OLD
        xRec.Open(Database::"Mug");
#endif
        xRec.Insert();
    end;
    procedure BothStoredOnWork()
    var
#if OLD
        Rec: Record "Tub";
#else
        Rec: Record "Tub";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BothTempOnWork()
    var
#if OLD
        Rec: Record "Tub" temporary;
#else
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XBothStoredOnWork()
    var
#if OLD
        xRec: Record "Tub";
#else
        xRec: Record "Tub";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XBothTempOnWork()
    var
#if OLD
        xRec: Record "Tub" temporary;
#else
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure UsedOnWork()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        
#if OLD
        Rec.Insert();
#endif
    end;
    procedure RetOnWork() xRec: RecordRef
    begin
        xRec.Open(Database::"Mug");
        xRec.Insert();
    end;
    procedure ParOnWork(
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer)
    begin
        Rec.Insert();
    end;
}
pageextension 53807 "Tub Card More" extends "Tub Card"
{
    procedure TrigInMore()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Insert(true);
    end;
    procedure CallInMore()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Fill();
    end;
    procedure XTrigInMore()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Insert(true);
    end;
    procedure XCallInMore()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Fill();
    end;
    procedure TmpSubInMore()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XTmpSubInMore()
    var
#if OLD
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure RefOneInMore()
    var
#if OLD
        xRec: RecordRef;
#endif
        Turn: Integer;
    begin
        
#if OLD
        xRec.Open(Database::"Mug");
#endif
        xRec.Insert();
    end;
    procedure BothStoredInMore()
    var
#if OLD
        Rec: Record "Tub";
#else
        Rec: Record "Tub";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BothTempInMore()
    var
#if OLD
        Rec: Record "Tub" temporary;
#else
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XBothStoredInMore()
    var
#if OLD
        xRec: Record "Tub";
#else
        xRec: Record "Tub";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XBothTempInMore()
    var
#if OLD
        xRec: Record "Tub" temporary;
#else
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure UsedInMore()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        
#if OLD
        Rec.Insert();
#endif
    end;
    procedure RetInMore() xRec: RecordRef
    begin
        xRec.Open(Database::"Mug");
        xRec.Insert();
    end;
    procedure ParInMore(
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer)
    begin
        Rec.Insert();
    end;
}
tableextension 53808 "Tub More" extends "Tub"
{
    procedure TrigInTableMore()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Insert(true);
    end;
    procedure CallInTableMore()
    var
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer;
    begin
        Rec.Fill();
    end;
    procedure XTrigInTableMore()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Insert(true);
    end;
    procedure XCallInTableMore()
    var
#if OLD
        xRec: Record "Mug";
#endif
        Turn: Integer;
    begin
        xRec.Fill();
    end;
    procedure TmpSubInTableMore()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XTmpSubInTableMore()
    var
#if OLD
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure RefOneInTableMore()
    var
#if OLD
        xRec: RecordRef;
#endif
        Turn: Integer;
    begin
        
#if OLD
        xRec.Open(Database::"Mug");
#endif
        xRec.Insert();
    end;
    procedure BothStoredInTableMore()
    var
#if OLD
        Rec: Record "Tub";
#else
        Rec: Record "Tub";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BothTempInTableMore()
    var
#if OLD
        Rec: Record "Tub" temporary;
#else
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure XBothStoredInTableMore()
    var
#if OLD
        xRec: Record "Tub";
#else
        xRec: Record "Tub";
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure XBothTempInTableMore()
    var
#if OLD
        xRec: Record "Tub" temporary;
#else
        xRec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        xRec.Insert();
    end;
    procedure UsedInTableMore()
    var
#if OLD
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        
#if OLD
        Rec.Insert();
#endif
    end;
    procedure RetInTableMore() xRec: RecordRef
    begin
        xRec.Open(Database::"Mug");
        xRec.Insert();
    end;
    procedure ParInTableMore(
#if OLD
        Rec: Record "Mug";
#endif
        Turn: Integer)
    begin
        Rec.Insert();
    end;
}
codeunit 53809 "Tub Run"
{
    TableNo = "Tub";
    trigger OnRun()
    begin
        Rec.Insert();
    end;
    procedure BothStoredInRun()
    var
#if OLD
        Rec: Record "Tub";
#else
        Rec: Record "Tub";
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
    procedure BothTempInRun()
    var
#if OLD
        Rec: Record "Tub" temporary;
#else
        Rec: Record "Tub" temporary;
#endif
        Turn: Integer;
    begin
        Rec.Insert();
    end;
}
codeunit 53810 "Tub Watch"
{
    [EventSubscriber(ObjectType::Table, Database::"Tub", 'OnAfterInsertEvent', '', false, false)]
    local procedure Seen(var Rec: Record "Tub"; RunTrigger: Boolean)
    var
        Note: Record "Note Log";
    begin
        if Rec.IsTemporary() then
            exit;
        Note.Insert();
    end;
}
