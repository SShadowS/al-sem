//! ENG-804: d10 knows the key a parameter, a global or the implicit `Rec` walks when the routine sets
//! it itself before the loop on every path (`Reset` or `SetCurrentKey`), with no call into AL code
//! after it; their direction only when the routine sets that too. The test asserts the exact set of
//! routines d10 fires on, and why.

use std::process::Command;

/// The default d10 id and the opt-in ones for an unknown key (ENG-833) or unknown fields (ENG-994).
const DETECTOR: &str = "d10-self-modifying-loop,d10-key-unknown,d10-writes-unknown";

const SOURCE: &str = r#"table 50870 "N Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
        field(3; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }

    var
        G: Record "N Row";

    // Quiet: the table's own global, reset before the loop, a field outside the order.
    procedure GlobalReset()
    begin
        G.Reset();
        if G.FindSet() then
            repeat
                G.Note := 'x';
                G.Modify();
            until G.Next() = 0;
    end;

    // Fires: `SetTable` is given the record, also as `this.G`.
    procedure GlobalSetTable(RR: RecordRef)
    begin
        G.Reset();
        if G.FindSet() then
            repeat
                RR.SetTable(this.G);
                G.Note := 'x';
                G.Modify();
            until G.Next() = 0;
    end;

    // Quiet: the implicit Rec, reset before the loop.
    procedure RecReset()
    begin
        Reset();
        if FindSet() then
            repeat
                Note := 'x';
                Modify();
            until Next() = 0;
    end;

    // Fires: the implicit Rec in the caller's order.
    procedure RecNoSet()
    begin
        if FindSet() then
            repeat
                Note := 'x';
                Modify();
            until Next() = 0;
    end;

    // Fires: a procedure of this table may re-key the global with no argument.
    procedure GlobalCallAfter()
    begin
        G.Reset();
        ReKey();
        if G.FindSet() then
            repeat
                G.Note := 'x';
                G.Modify();
            until G.Next() = 0;
    end;

    local procedure ReKey()
    begin
        G.SetCurrentKey(Note);
    end;
}
table 50871 "N Other"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
codeunit 50872 "N Loops"
{
    var
        CG: Record "N Row";

    // Quiet: the parameter is reset before the loop.
    procedure ParamReset(var R: Record "N Row")
    begin
        R.Reset();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Quiet: the parameter's key is set before the loop; Note is outside it.
    procedure ParamKeyOther(var R: Record "N Row")
    begin
        R.SetCurrentKey(Amount);
        R.SetRange(Amount, 0, 10);
        if R.FindSet() then
            repeat
                Message('%1', R.Note);
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires, the key known: the write moves the row in the order the routine set.
    procedure ParamKeyField(var R: Record "N Row")
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Amount += 1000;
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: the caller's order.
    procedure ParamNoSet(var R: Record "N Row")
    begin
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: the order is set on one path only.
    procedure ParamSetInBranch(var R: Record "N Row"; B: Boolean)
    begin
        if B then
            R.Reset();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Quiet (ENG-727 path, the key unknown): an order set only inside the loop is no order the walk
    // started on. Counted, it would make Note the walked key and fire.
    procedure ParamSetInLoop(var R: Record "N Row")
    var
        R2: Record "N Row";
    begin
        if R.FindSet() then
            repeat
                R.SetCurrentKey(Note);
                R2.Get(R."No.");
                R2.Note := 'zzz' + R2.Note;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Fires: a procedure called after the reset may re-key the record (the caller's global).
    procedure ParamCallAfter(var R: Record "N Row")
    begin
        R.Reset();
        Helper();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: a codeunit's global; a subscriber of this codeunit may re-key it while a write raises
    // its event.
    procedure CodeunitGlobal()
    begin
        CG.Reset();
        if CG.FindSet() then
            repeat
                CG.Note := 'x';
                CG.Modify();
            until CG.Next() = 0;
    end;

    // Fires, default id, though the walked key is not known: the routine itself writes the primary key,
    // which every key ends with.
    procedure GlobalNewKey()
    var
        I: Integer;
    begin
        if CG.FindSet() then
            repeat
                I += 1;
                CG."No." := Format(I);
                CG.Modify();
            until CG.Next() = 0;
    end;

    // Fires, default id: `Next` goes on from the key assigned after the Modify.
    procedure GlobalNewKeyAfter()
    var
        I: Integer;
    begin
        if CG.FindSet() then
            repeat
                CG.Modify();
                I += 1;
                CG."No." := Format(I);
            until CG.Next() = 0;
    end;

    // Fires, default id: the same for a record passed to a call.
    procedure LocalNewKeyTaken()
    var
        R: Record "N Row";
        W: Codeunit "N Worker";
    begin
        if R.FindSet() then
            repeat
                R."No." := 'A';
                W.Load(R);
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires (ENG-727 path): moving the row down is behind only for an ascending walk, and the caller
    // may have turned this one round.
    procedure ParamDriverDown(var R: Record "N Row")
    var
        R2: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Quiet (ENG-727 path): the routine sets the direction itself.
    procedure ParamDriverDownUp(var R: Record "N Row")
    var
        R2: Record "N Row";
    begin
        R.SetCurrentKey(Amount);
        R.Ascending(true);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Quiet (ENG-727 path): `Reset` restores ascending, the caller's direction and the routine's own
    // included, and `SetCurrentKey` keeps it.
    procedure ParamDriverDownReset(var R: Record "N Row")
    var
        R2: Record "N Row";
    begin
        R.Ascending(false);
        R.Reset();
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Fires (ENG-727 path): the `Reset` runs on one path only.
    procedure ParamDriverDownResetInBranch(var R: Record "N Row"; B: Boolean)
    var
        R2: Record "N Row";
    begin
        if B then
            R.Reset();
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Fires (ENG-727 path): the call may turn the record round after the routine set its direction;
    // the `SetCurrentKey` after it sets the key again, not the direction.
    procedure ParamDriverDownCall(var R: Record "N Row")
    var
        R2: Record "N Row";
        S: Codeunit "N Single";
    begin
        R.Ascending(true);
        S.Work();
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Fires (ENG-727 path): the same after a `Reset`.
    procedure ParamDriverDownResetCall(var R: Record "N Row")
    var
        R2: Record "N Row";
        S: Codeunit "N Single";
    begin
        R.Reset();
        S.Work();
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Fires: the outer loop runs the call after the inner loop, before the inner loop's next pass.
    procedure ParamCallAfterInnerLoop(var R: Record "N Row")
    var
        S: Codeunit "N Single";
        I: Integer;
    begin
        R.Reset();
        for I := 1 to 2 do begin
            if R.FindSet() then
                repeat
                    R.Note := 'x';
                    R.Modify();
                until R.Next() = 0;
            S.Work();
        end;
    end;

    // Quiet: the same, but each pass of the outer loop resets the record first.
    procedure ParamResetInOuterLoop(var R: Record "N Row")
    var
        S: Codeunit "N Single";
        I: Integer;
    begin
        for I := 1 to 2 do begin
            R.Reset();
            if R.FindSet() then
                repeat
                    R.Note := 'x';
                    R.Modify();
                until R.Next() = 0;
            S.Work();
        end;
    end;

    // Fires: the helper loads the loop's row itself and moves it in the walked key (ENG-808's shape,
    // probe G9); the record variable is out of its reach.
    procedure ParamHelperMovesRow(var R: Record "N Row")
    var
        M: Codeunit "N Mover";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
                M.MoveAhead(R."No.");
            until R.Next() = 0;
    end;

    // Fires: the loop's own write to another table runs a subscriber in a single-instance codeunit,
    // which may hold the global this parameter is (probe P6).
    procedure ParamOwnWriteRaises(var R: Record "N Row")
    var
        L: Record "N Logged";
    begin
        R.Reset();
        if R.FindSet() then
            repeat
                L."No." := R."No.";
                L.Insert();
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Quiet: a write to a table nothing subscribes to.
    procedure ParamOwnWriteElsewhere(var R: Record "N Row")
    var
        O: Record "N Other";
    begin
        R.Reset();
        if R.FindSet() then
            repeat
                O.Insert();
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Quiet: a call into another object, no single-instance codeunit, cannot reach this record.
    procedure ParamCallElsewhere(var R: Record "N Row")
    var
        W: Codeunit "N Worker";
    begin
        R.Reset();
        W.Work();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: a single-instance codeunit may hold the global this parameter is.
    procedure ParamCallSingle(var R: Record "N Row")
    var
        S: Codeunit "N Single";
    begin
        R.Reset();
        S.Work();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: a plain codeunit calls a single-instance one, which may hold the global this parameter
    // is: the call's whole cone counts, not its first callee.
    procedure ParamCallChain(var R: Record "N Row")
    var
        C: Codeunit "N Chain";
    begin
        R.Reset();
        C.Work();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: the called codeunit writes a record whose event a single-instance codeunit subscribes
    // to: an event raised in the cone counts.
    procedure ParamCallRaises(var R: Record "N Row")
    var
        W: Codeunit "N Writer";
    begin
        R.Reset();
        W.Work();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: the called code raises an event whose subscriber moves the row (review r1, Opus P1-1).
    procedure ParamCallEvent(var R: Record "N Row")
    var
        P: Codeunit "N Publisher";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
                P.Touch(R."No.");
            until R.Next() = 0;
    end;

    // Quiet: the event's only subscriber touches no such record.
    procedure ParamCallEventElsewhere(var R: Record "N Row")
    var
        P: Codeunit "N Publisher";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
                P.TouchElsewhere();
            until R.Next() = 0;
    end;

    // Fires: a codeunit that is no single instance re-keys its own global, which this parameter may be
    // (review r1, sol P1-4, Opus P2-2).
    procedure ParamCallHolder(var R: Record "N Row"; H: Codeunit "N Holder")
    begin
        R.Reset();
        H.ReKey();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Quiet: the called code orders a record of its own.
    procedure ParamCallOwnOrder(var R: Record "N Row"; H: Codeunit "N Holder")
    begin
        R.Reset();
        H.OrderOwn();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: the caller may give one record twice (review r1, sol P1-1).
    procedure ParamTwoNames(var R: Record "N Row"; var S: Record "N Row")
    begin
        R.Reset();
        S.SetCurrentKey(Note);
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Quiet: the other record is this routine's own.
    procedure ParamOtherOwn(var R: Record "N Row")
    var
        S: Record "N Row";
    begin
        R.Reset();
        S.SetCurrentKey(Note);
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: an order set in one arm of a ternary may not be set (review r1, sol P1-2).
    procedure ParamSetInTernary(var R: Record "N Row"; B: Boolean)
    var
        Ok: Boolean;
    begin
        Ok := B ? R.SetCurrentKey(Amount) : true;
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires, the direction unknown: the same for `Ascending`.
    procedure ParamDriverDownTernary(var R: Record "N Row"; B: Boolean)
    var
        R2: Record "N Row";
        Ok: Boolean;
    begin
        Ok := B ? R.Ascending(true) : true;
        R.SetCurrentKey(Amount);
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Amount -= 1000;
                R2.Modify();
            until R.Next() = 0;
    end;

    // Fires, the key known: `Ascending` before the judged loop, inside another (review r1, sol P1-3).
    procedure ParamAscendingInOuterLoop(var R: Record "N Row")
    var
        I: Integer;
    begin
        for I := 1 to 2 do begin
            R.Reset();
            R.SetCurrentKey(Amount);
            R.Ascending(true);
            if R.FindSet() then
                repeat
                    R.Amount += 1000;
                    R.Modify();
                until R.Next() = 0;
        end;
    end;

    // Fires, default id: the engine does not read that the row's own key goes back.
    procedure GlobalKeyPutBack(T: Record "N Row")
    var
        No: Code[20];
    begin
        if CG.FindSet() then
            repeat
                No := CG."No.";
                CG.TransferFields(T);
                CG."No." := No;
                CG.Modify();
            until CG.Next() = 0;
    end;

    // Fires, the key known: the same for a local.
    procedure LocalKeyPutBack()
    var
        R: Record "N Row";
        No: Code[20];
    begin
        if R.FindSet() then
            repeat
                No := R."No.";
                R."No." := 'A';
                R."No." := (No);
                R.Modify();
            until R.Next() = 0;
    end;

    // Both writes fire, default id: `Validate` changes the key as an assignment does.
    procedure GlobalNewKeyValidate()
    begin
        if CG.FindSet() then
            repeat
                CG.Validate("No.", 'A');
                CG.Modify();
            until CG.Next() = 0;
    end;

    // The `Validate` of another field fires under the opt-in id, the `Modify` under the default id.
    procedure GlobalNewKeyBesideValidate()
    begin
        if CG.FindSet() then
            repeat
                CG.Validate(Note, 'x');
                CG."No." := 'A';
                CG.Modify();
            until CG.Next() = 0;
    end;

    // Fires, opt-in id: the key is written before the loop only, and another record's inside it.
    procedure GlobalKeyWrittenElsewhere(O: Record "N Row")
    begin
        CG."No." := 'A';
        if CG.FindSet() then
            repeat
                O."No." := 'A';
                CG.Note := 'x';
                CG.Modify();
            until CG.Next() = 0;
    end;

    // Fires, opt-in id: a write of the whole record often puts the row's own copy back (ENG-925).
    procedure GlobalWholeAssigned(T: Record "N Row")
    begin
        if CG.FindSet() then
            repeat
                CG := T;
                CG.Modify();
            until CG.Next() = 0;
    end;

    // Fires, opt-in id: the same.
    procedure GlobalWholeTransferred(T: Record "N Row")
    begin
        if CG.FindSet() then
            repeat
                CG.TransferFields(T);
                CG.Modify();
            until CG.Next() = 0;
    end;

    // Fires, default id: a deleted record with a new key.
    procedure GlobalNewKeyDelete()
    begin
        if CG.FindSet() then
            repeat
                CG."No." := 'A';
                CG.Delete();
            until CG.Next() = 0;
    end;

    // Fires: the caller's record may be the called code's global, whose key it writes after the `Reset`.
    procedure ParamFieldByHolder(var R: Record "N Row"; H: Codeunit "N Holder")
    begin
        R.Reset();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                H.SetNo();
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires: the same through a second name of the record.
    procedure ParamFieldByTwoNames(var R: Record "N Row"; var S: Record "N Row")
    begin
        R.Reset();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                S."No." := 'B';
                R.Modify();
            until R.Next() = 0;
    end;

    // Fires, the direction unknown: a subscriber of the record's own `Validate` turns it round, so one
    // `Next(-1)` does not say which way the loop walks.
    procedure LocalTurnedByItsWrite()
    var
        R: Record "N Trig";
        R2: Record "N Trig";
    begin
        R.SetCurrentKey(Amount);
        R.Validate(Flag, true);
        if R.FindLast() then
            repeat
                R2.Get(R."No.");
                R2.Amount += 1000;
                R2.Modify();
            until R.Next(-1) = 0;
    end;

    // Fires: a second name of the record loads another row after the `Reset`.
    procedure ParamTwoNamesBySystemId(var R: Record "N Row"; var S: Record "N Row"; Id: Guid)
    begin
        R.Reset();
        if R.FindSet() then
            repeat
                S.GetBySystemId(Id);
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Quiet (ENG-727 path, the key unknown): an order set after the loop is no order it walks.
    // Counted, it would make Note the walked key and fire.
    procedure ParamSetAfterLoop(var R: Record "N Row")
    var
        R2: Record "N Row";
    begin
        if R.FindSet() then
            repeat
                R2.Get(R."No.");
                R2.Note := 'zzz' + R2.Note;
                R2.Modify();
            until R.Next() = 0;
        R.SetCurrentKey(Note);
    end;

    local procedure Helper()
    var
        O: Record "N Other";
    begin
        O.Init();
    end;
}
table 50886 "N Trig"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Flag; Boolean) { }
        field(3; Amount; Decimal) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
codeunit 50887 "N Turner"
{
    [EventSubscriber(ObjectType::Table, Database::"N Trig", 'OnAfterValidateEvent', 'Flag', false, false)]
    local procedure TurnOnFlag(var Rec: Record "N Trig"; var xRec: Record "N Trig"; CurrFieldNo: Integer)
    begin
        Rec.Ascending(false);
    end;
}
codeunit 50882 "N Publisher"
{
    procedure Touch(No: Code[20])
    begin
        OnTouched(No);
    end;

    procedure TouchElsewhere()
    begin
        OnTouchedElsewhere();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnTouched(No: Code[20])
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnTouchedElsewhere()
    begin
    end;
}
codeunit 50883 "N Subscriber"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"N Publisher", 'OnTouched', '', false, false)]
    local procedure MoveOnTouched(No: Code[20])
    var
        R2: Record "N Row";
    begin
        R2.Get(No);
        R2.Amount += 1000;
        R2.Modify();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"N Publisher", 'OnTouchedElsewhere', '', false, false)]
    local procedure NothingOnTouchedElsewhere()
    var
        O: Record "N Other";
    begin
        O.Init();
    end;
}
codeunit 50884 "N Holder"
{
    var
        G: Record "N Row";

    procedure ReKey()
    begin
        G.SetCurrentKey(Note);
    end;

    procedure SetNo()
    begin
        G."No." := 'B';
    end;

    procedure OrderOwn()
    var
        Own: Record "N Row";
    begin
        Own.SetCurrentKey(Note);
    end;
}
codeunit 50879 "N Mover"
{
    procedure MoveAhead(No: Code[20])
    var
        R2: Record "N Row";
    begin
        R2.Get(No);
        R2.Amount += 1000;
        R2.Modify();
    end;
}
codeunit 50873 "N Worker"
{
    procedure Work()
    var
        O: Record "N Other";
    begin
        O.Init();
    end;

    procedure Load(var R: Record "N Row")
    begin
        R.FindLast();
    end;

}
table 50877 "N Logged"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
codeunit 50876 "N Writer"
{
    procedure Work()
    var
        L: Record "N Logged";
    begin
        L.Init();
        L."No." := 'A';
        L.Insert();
    end;
}
codeunit 50878 "N Listener"
{
    SingleInstance = true;

    [EventSubscriber(ObjectType::Table, Database::"N Logged", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnLogged(var Rec: Record "N Logged")
    begin
    end;
}
codeunit 50875 "N Chain"
{
    procedure Work()
    var
        S: Codeunit "N Single";
    begin
        S.Work();
    end;
}
codeunit 50874 "N Single"
{
    SingleInstance = true;

    procedure Work()
    var
        O: Record "N Other";
    begin
        O.Init();
    end;
}
"#;

/// A dependency known from its symbols only: a codeunit with one method and no body.
const DEP_SYMBOLS: &str = r#"{"AppId":"e8040804-0000-4000-8000-0000000000bb","Name":"N Dep","Publisher":"t","Version":"1.0.0.0",
"Codeunits":[{"Id":70000,"Name":"N Dep Worker","Methods":[{"Id":1,"Name":"Work"}]}]}"#;

const DEP_CALLER: &str = r#"table 50880 "N Dep Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
codeunit 50881 "N Dep Loops"
{
    // Fires: a callee known from symbols only may be a single-instance codeunit (its property is not
    // in the symbols), and this parameter its global.
    procedure ParamCallBodiless(var R: Record "N Dep Row")
    var
        W: Codeunit "N Dep Worker";
    begin
        R.Reset();
        W.Work();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;
}
"#;

#[test]
fn d10_keeps_firing_after_a_call_into_symbols_only() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e8040804-0000-4000-8000-0000000000ac","name":"ENG804b","publisher":"t","version":"1.0.0.0",
            "dependencies":[{"id":"e8040804-0000-4000-8000-0000000000bb","name":"N Dep","publisher":"t","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/d.al"), DEP_CALLER).unwrap();
    crate::symbol_app::write_symbol_app(
        &t.path().join(".alpackages/t_N Dep_1.0.0.0.app"),
        "e8040804-0000-4000-8000-0000000000bb",
        "N Dep",
        "1.0.0.0",
        DEP_SYMBOLS,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args(["--detector", DETECTOR, "--format", "json", "--scope", "all"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let got: Vec<&str> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rootCause"].as_str().unwrap())
        .collect();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].starts_with("ParamCallBodiless ")
            && got[0].contains("(code the routine runs may set the key or move a row)"),
        "{got:?}"
    );
}

const DEP_SOURCE: &str = r#"codeunit 70001 "N Src Worker"
{
    procedure Rest(): Integer
    begin
        exit(1);
    end;

    [IntegrationEvent(false, false)]
    procedure OnWork()
    begin
    end;
}
"#;

const DEP_SOURCE_SYMBOLS: &str = r#"{"AppId":"e8040804-0000-4000-8000-0000000000bc","Name":"N Src","Publisher":"t","Version":"1.0.0.0",
"Codeunits":[{"Id":70001,"Name":"N Src Worker","Methods":[{"Id":1,"Name":"OnWork"},{"Id":2,"Name":"Rest","ReturnTypeDefinition":{"Name":"Integer"}}]}]}"#;

const DEP_SOURCE_CALLER: &str = r#"table 50880 "N Dep Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
codeunit 50881 "N Dep Loops"
{
    // Fires: a dependency's event, raised from here so that the call's edge is kept (review r2): its
    // subscribers in other apps are not all seen.
    procedure ParamCallDepEvent(var R: Record "N Dep Row")
    var
        W: Codeunit "N Src Worker";
    begin
        R.Reset();
        W.OnWork();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Quiet: the dependency's code is seen and does nothing to the record.
    procedure ParamCallDepPlain(var R: Record "N Dep Row")
    var
        W: Codeunit "N Src Worker";
        I: Integer;
    begin
        R.Reset();
        I := W.Rest();
        if R.FindSet() then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;
}
"#;

#[test]
fn d10_keeps_firing_after_a_dependency_event_is_raised() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e8040804-0000-4000-8000-0000000000ad","name":"ENG804c","publisher":"t","version":"1.0.0.0",
            "dependencies":[{"id":"e8040804-0000-4000-8000-0000000000bc","name":"N Src","publisher":"t","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/d.al"), DEP_SOURCE_CALLER).unwrap();
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/t_N Src_1.0.0.0.app"),
        "e8040804-0000-4000-8000-0000000000bc",
        "N Src",
        "1.0.0.0",
        DEP_SOURCE_SYMBOLS,
        &[("src/Dep.al", DEP_SOURCE)],
        "",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args(["--detector", DETECTOR, "--format", "json", "--scope", "all"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let got: Vec<&str> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rootCause"].as_str().unwrap())
        .collect();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].starts_with("ParamCallDepEvent ")
            && got[0].contains("(code the routine runs may set the key or move a row)"),
        "{got:?}"
    );
}

#[test]
fn d10_knows_the_key_a_routine_sets_itself() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e8040804-0000-4000-8000-0000000000aa","name":"ENG804","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/n.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args(["--detector", DETECTOR, "--format", "json", "--scope", "all"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    // (routine, why): the reason in parentheses when the key is unknown, "direction" or "known". ENG-833:
    // what the engine cannot see of the order is the opt-in id's; any other id is spelled out.
    let mut got: Vec<(String, String)> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let rc = f["rootCause"].as_str().unwrap();
            let name = rc.split_whitespace().next().unwrap_or_default();
            let why = match rc.split("cannot see which key the loop walks (").nth(1) {
                Some(rest) => rest.split(')').next().unwrap().to_string(),
                None if rc.contains("cannot see the loop's direction") => "direction".to_string(),
                None => "known".to_string(),
            };
            let why = match (f["detector"] == "d10-key-unknown", why == "known") {
                (false, false) => format!("default: {why}"),
                (true, true) => format!("opt-in: {why}"),
                _ => why,
            };
            (name.to_string(), why)
        })
        .collect();
    got.sort();
    let mut want: Vec<(String, String)> = [
        ("RecNoSet", "the caller sets it"),
        (
            "GlobalCallAfter",
            "code the routine runs may set the key or move a row",
        ),
        ("ParamKeyField", "known"),
        ("ParamNoSet", "the caller sets it"),
        ("ParamSetInBranch", "the caller sets it"),
        (
            "ParamCallAfter",
            "code the routine runs may set the key or move a row",
        ),
        (
            "ParamCallSingle",
            "code the routine runs may set the key or move a row",
        ),
        (
            "ParamCallChain",
            "code the routine runs may set the key or move a row",
        ),
        (
            "ParamCallRaises",
            "code the routine runs may set the key or move a row",
        ),
        ("CodeunitGlobal", "the caller sets it"),
        ("GlobalNewKey", "default: the caller sets it"),
        ("GlobalNewKeyAfter", "default: the caller sets it"),
        (
            "LocalNewKeyTaken",
            "default: the record is passed to a call",
        ),
        ("ParamDriverDown", "direction"),
        ("ParamDriverDownResetInBranch", "direction"),
        ("ParamDriverDownCall", "direction"),
        ("ParamDriverDownResetCall", "direction"),
        ("ParamDriverDownTernary", "direction"),
        (
            "ParamCallEvent",
            "code the routine runs may set the key or move a row",
        ),
        (
            "ParamCallHolder",
            "code the routine runs may set the key or move a row",
        ),
        (
            "ParamTwoNames",
            "code the routine runs may set the key or move a row",
        ),
        ("ParamSetInTernary", "the caller sets it"),
        ("ParamAscendingInOuterLoop", "known"),
        ("GlobalKeyPutBack", "default: the caller sets it"),
        ("LocalKeyPutBack", "known"),
        ("GlobalNewKeyValidate", "default: the caller sets it"),
        ("GlobalNewKeyValidate", "default: the caller sets it"),
        ("GlobalNewKeyBesideValidate", "the caller sets it"),
        ("GlobalNewKeyBesideValidate", "default: the caller sets it"),
        ("GlobalKeyWrittenElsewhere", "the caller sets it"),
        ("GlobalNewKeyDelete", "default: the caller sets it"),
        ("GlobalWholeAssigned", "the caller sets it"),
        ("GlobalWholeTransferred", "the caller sets it"),
        (
            "ParamFieldByHolder",
            "code the routine runs may set the key or move a row",
        ),
        (
            "ParamFieldByTwoNames",
            "code the routine runs may set the key or move a row",
        ),
        ("LocalTurnedByItsWrite", "direction"),
        (
            "ParamTwoNamesBySystemId",
            "code the routine runs may set the key or move a row",
        ),
        ("GlobalSetTable", "the record is passed to a call"),
        (
            "ParamHelperMovesRow",
            "code the routine runs may set the key or move a row",
        ),
        (
            "ParamOwnWriteRaises",
            "code the routine runs may set the key or move a row",
        ),
        (
            "ParamCallAfterInnerLoop",
            "code the routine runs may set the key or move a row",
        ),
    ]
    .into_iter()
    .map(|(n, k)| (n.to_string(), k.to_string()))
    .collect();
    want.sort();
    assert_eq!(got, want);
}
