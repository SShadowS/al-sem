// Batch 2: which row the page, report and XMLport triggers see. Every trigger logs "<trigger> K=<Rec.K> V=<Rec.V>"
// to "P187 Counter"; the seeded rows (K=1 V=10, K=2 V=20) tell a loaded row from an empty record (K=0 V=0).
table 71733 "P187 X"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Data; Blob) { }
    }
    keys { key(PK; K) { } }
}

page 71745 "P187 Card"
{
    PageType = Card;
    SourceTable = "P187 T";
    ApplicationArea = All;

    layout
    {
        area(Content)
        {
            field(K; Rec.K) { ApplicationArea = All; }
            field(V; Rec.V) { ApplicationArea = All; }
        }
    }

    actions
    {
        area(Processing)
        {
            action(Act)
            {
                ApplicationArea = All;
                trigger OnAction()
                begin
                    L('OnAction');
                end;
            }
        }
    }

    trigger OnInit()
    begin
        L('OnInit');
    end;

    trigger OnOpenPage()
    begin
        L('OnOpenPage');
    end;

    trigger OnAfterGetRecord()
    begin
        L('OnAfterGetRecord');
    end;

    // P2: Modify in OnNewRecord (the boolean form, so the log survives).
    trigger OnNewRecord(BelowxRec: Boolean)
    var
        C: Codeunit "P187 Counter";
    begin
        L('OnNewRecord');
        if C.GetMode() = 'P2' then
            C.Bump(StrSubstNo('OnNewRecord Rec.Modify()=%1', Rec.Modify()));
    end;

    // P2b: Modify in OnInsertRecord.
    trigger OnInsertRecord(BelowxRec: Boolean): Boolean
    var
        C: Codeunit "P187 Counter";
    begin
        L('OnInsertRecord');
        if C.GetMode() = 'P2b' then
            C.Bump(StrSubstNo('OnInsertRecord Rec.Modify()=%1', Rec.Modify()));
        exit(true);
    end;

    local procedure L(T: Text)
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump(StrSubstNo('%1 K=%2 V=%3', T, Rec.K, Rec.V));
    end;

    // P12a: CurrPage.SetRecord inside a page procedure, then read Rec.
    procedure SetAndRead(E: Record "P187 T"): Text
    begin
        CurrPage.SetRecord(E);
        exit(StrSubstNo('K=%1 V=%2', Rec.K, Rec.V));
    end;

    // P12b: read Rec after the caller's Page.SetRecord.
    procedure ReadRec(): Text
    begin
        exit(StrSubstNo('K=%1 V=%2', Rec.K, Rec.V));
    end;
}

// P11: page-extension triggers on a field and an action.
pageextension 71747 "P187 Card Ext" extends "P187 Card"
{
    layout
    {
        modify(V)
        {
            trigger OnBeforeValidate()
            begin
                LX('ext OnBeforeValidate');
            end;

            trigger OnAfterValidate()
            begin
                LX('ext OnAfterValidate');
            end;
        }
    }

    actions
    {
        modify(Act)
        {
            trigger OnBeforeAction()
            begin
                LX('ext OnBeforeAction');
            end;

            trigger OnAfterAction()
            begin
                LX('ext OnAfterAction');
            end;
        }
    }

    local procedure LX(T: Text)
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump(StrSubstNo('%1 K=%2 V=%3', T, Rec.K, Rec.V));
    end;
}

// P24: the list triggers that run around finding, moving and closing.
page 71746 "P187 List"
{
    PageType = List;
    SourceTable = "P187 T";
    ApplicationArea = All;

    layout
    {
        area(Content)
        {
            repeater(Rows)
            {
                field(K; Rec.K) { ApplicationArea = All; }
                field(V; Rec.V) { ApplicationArea = All; }
            }
        }
    }

    trigger OnOpenPage()
    begin
        L('OnOpenPage');
    end;

    trigger OnFindRecord(Which: Text): Boolean
    begin
        L('OnFindRecord ' + Which);
        exit(Rec.Find(Which));
    end;

    trigger OnNextRecord(Steps: Integer): Integer
    begin
        L(StrSubstNo('OnNextRecord %1', Steps));
        exit(Rec.Next(Steps));
    end;

    trigger OnQueryClosePage(CloseAction: Action): Boolean
    begin
        L('OnQueryClosePage');
        exit(true);
    end;

    trigger OnClosePage()
    begin
        L('OnClosePage');
    end;

    local procedure L(T: Text)
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump(StrSubstNo('%1 K=%2 V=%3', T, Rec.K, Rec.V));
    end;
}

// P22: a parent dataitem's row inside the child's trigger; the dataitem's own record in its pre and post
// triggers. P17: the dataitem records in the request page's triggers.
report 71748 "P187 Rep"
{
    ProcessingOnly = true;

    dataset
    {
        dataitem(Parent; "P187 T")
        {
            dataitem(Child; "P187 L")
            {
                DataItemLink = K = field(K);

                trigger OnPreDataItem()
                begin
                    L(StrSubstNo('Child OnPreDataItem Parent K=%1 Child E=%2', Parent.K, Child.EntryNo));
                end;

                trigger OnAfterGetRecord()
                begin
                    L(StrSubstNo('Child OnAfterGetRecord Parent K=%1 V=%2 Child E=%3', Parent.K, Parent.V, Child.EntryNo));
                end;
            }

            trigger OnPreDataItem()
            begin
                L(StrSubstNo('Parent OnPreDataItem Parent K=%1 V=%2', Parent.K, Parent.V));
            end;

            trigger OnAfterGetRecord()
            begin
                L(StrSubstNo('Parent OnAfterGetRecord Parent K=%1 V=%2', Parent.K, Parent.V));
            end;

            trigger OnPostDataItem()
            begin
                L(StrSubstNo('Parent OnPostDataItem Parent K=%1 V=%2', Parent.K, Parent.V));
            end;
        }
    }

    requestpage
    {
        layout
        {
            area(Content)
            {
                field(Dummy; Dummy) { ApplicationArea = All; }
            }
        }

        trigger OnOpenPage()
        begin
            L(StrSubstNo('RequestPage OnOpenPage Parent K=%1 V=%2 Child E=%3', Parent.K, Parent.V, Child.EntryNo));
        end;

        trigger OnQueryClosePage(CloseAction: Action): Boolean
        begin
            L(StrSubstNo('RequestPage OnQueryClosePage Parent K=%1 V=%2', Parent.K, Parent.V));
            exit(true);
        end;
    }

    var
        Dummy: Integer;

    trigger OnPreReport()
    begin
        L(StrSubstNo('OnPreReport Parent K=%1 V=%2', Parent.K, Parent.V));
    end;

    local procedure L(T: Text)
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump(T);
    end;
}

// P17c-e: which part of "P187 Rep" makes Report.Run(Id, true) fail before the request page opens (P17, P17b).
// c: a request page with one field and no triggers; d: the same plus an OnOpenPage that touches no dataitem;
// e: no request page at all.
report 71751 "P187 Rep C"
{
    ProcessingOnly = true;

    dataset
    {
        dataitem(Parent; "P187 T") { }
    }

    requestpage
    {
        layout
        {
            area(Content)
            {
                field(Dummy; Dummy) { ApplicationArea = All; }
            }
        }
    }

    var
        Dummy: Integer;

    trigger OnPreReport()
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump('C OnPreReport');
    end;
}

report 71752 "P187 Rep D"
{
    ProcessingOnly = true;

    dataset
    {
        dataitem(Parent; "P187 T") { }
    }

    requestpage
    {
        layout
        {
            area(Content)
            {
                field(Dummy; Dummy) { ApplicationArea = All; }
            }
        }

        trigger OnOpenPage()
        var
            C: Codeunit "P187 Counter";
        begin
            C.Bump('D RequestPage OnOpenPage');
        end;
    }

    var
        Dummy: Integer;

    trigger OnPreReport()
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump('D OnPreReport');
    end;
}

report 71753 "P187 Rep E"
{
    ProcessingOnly = true;

    dataset
    {
        dataitem(Parent; "P187 T") { }
    }

    trigger OnPreReport()
    var
        C: Codeunit "P187 Counter";
    begin
        C.Bump('E OnPreReport');
    end;
}

// P23: the table element's record in OnBeforeInsertRecord on import (built from the file, not yet inserted).
xmlport 71749 "P187 Xml"
{
    Direction = Import;
    Format = Xml;

    schema
    {
        textelement(Root)
        {
            tableelement(T; "P187 T")
            {
                fieldelement(K; T.K) { }
                fieldelement(V; T.V) { }

                trigger OnBeforeInsertRecord()
                var
                    S: Record "P187 T";
                    C: Codeunit "P187 Counter";
                begin
                    C.Bump(StrSubstNo('OnBeforeInsertRecord T K=%1 V=%2 stored row exists=%3', T.K, T.V, S.Get(T.K)));
                end;

                trigger OnAfterInsertRecord()
                var
                    C: Codeunit "P187 Counter";
                begin
                    C.Bump(StrSubstNo('OnAfterInsertRecord T K=%1 V=%2', T.K, T.V));
                end;
            }
        }
    }
}
