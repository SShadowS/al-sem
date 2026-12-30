//! ENG-160: `RecordRef.Get(RecordId)` moves the RecordRef to the RecordId's table (measured on
//! BC 28.4: `docs/superpowers/notes/2026-11-20-eng160-recordref-table-moves.md`). In the IR it is a
//! record operation, never a call site, so every reader that looked for a RecordRef's binds among
//! the call sites alone missed it: a guard read the table the RecordRef held before (a false
//! `no`). `recref_alias::RecRefBind` is now the one list, and `recref_alias::bind_sites` hands
//! every reader the call sites and the record operations alike. One shape per reader, each with
//! a control that holds without the `Get`.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50430 "GE Doc"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50431 "GE Entry"
{
    fields { field(1; K; Integer) { } field(2; Name; Text[20]) { } }
    keys { key(PK; K) { } }
}
table 50432 "GE Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50433 "GE Other"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50436 "GE Link"
{
    fields { field(1; K; Integer) { } field(3; RecordId; RecordId) { } }
    keys { key(PK; K) { } }
}
table 50437 "GE Proc"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure RecordId(): RecordId
    var
        D: Record "GE Doc";
    begin
        D.FindFirst();
        exit(D.RecordId);
    end;
}
table 50438 "GE Proc2"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
tableextension 50439 "GE Proc2 Ext" extends "GE Proc2"
{
    procedure RecordId(): RecordId
    var
        D: Record "GE Doc";
    begin
        D.FindFirst();
        exit(D.RecordId);
    end;
}
codeunit 50434 "GE Mgt"
{
    var
        G: RecordRef;
        GId: RecordId;

    // G34/G35 (recref_flow): the guard in Guarded reads what R holds.
    procedure GetMoves()
    var
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        D.FindFirst();
        R.Get(D.RecordId);
        Guarded(R);
    end;

    procedure GetControl()
    var
        R: RecordRef;
        E: Record "GE Entry";
    begin
        R.GetTable(E);
        Guarded(R);
    end;

    // sol on ENG-160: a Get through an alias (one handle) moves R too.
    procedure AliasGetRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
    begin
        R.GetTable(E);
        AliasGet(R);
    end;

    local procedure AliasGet(var R: RecordRef)
    var
        A: RecordRef;
        D: Record "GE Doc";
    begin
        A := R;
        D.FindFirst();
        A.Get(D.RecordId);
        Guarded(R);
    end;

    // sol on ENG-160: a bind through an array slot R was put in moves R (GetTable as well:
    // the IR keeps no right side for an indexed target).
    procedure SlotGetRoot()
    var
        R: RecordRef;
        Slot: array[2] of RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        Slot[1] := R;
        D.FindFirst();
        Slot[1].Get(D.RecordId);
        Guarded(R);
    end;

    procedure SlotGetTableRoot()
    var
        R: RecordRef;
        Slot: array[2] of RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        Slot[1] := R;
        Slot[1].GetTable(D);
        Guarded(R);
    end;

    local procedure Guarded(var R: RecordRef)
    var
        Log: Record "GE Log";
    begin
        if R.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;

    // G34 (exit_guards): a Get before the guard; the guard reads no entry value.
    procedure GetBeforeGuardRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
    begin
        R.GetTable(E);
        GetBeforeGuard(R);
    end;

    procedure GuardOnlyRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
    begin
        R.GetTable(E);
        GuardOnly(R);
    end;

    local procedure GetBeforeGuard(var R: RecordRef)
    var
        Log: Record "GE Log";
        D: Record "GE Doc";
    begin
        D.FindFirst();
        R.Get(D.RecordId);
        if R.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;

    local procedure GuardOnly(var R: RecordRef)
    var
        Log: Record "GE Log";
    begin
        if R.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;

    // G34 (exit_guards): a local's guard reads its `Unset` entry unless something binds it
    // first: a Get on it (sol on ENG-160), through an alias of it, or through an array slot.
    procedure LocalGet()
    var
        R: RecordRef;
        D: Record "GE Doc";
        L: Record "GE Log";
    begin
        D.FindFirst();
        R.Get(D.RecordId);
        if R.Number <> Database::"GE Doc" then
            exit;
        L.Insert();
    end;

    procedure LocalAliasGet()
    var
        R: RecordRef;
        A: RecordRef;
        D: Record "GE Doc";
        L: Record "GE Log";
    begin
        A := R;
        D.FindFirst();
        A.Get(D.RecordId);
        if R.Number <> Database::"GE Doc" then
            exit;
        L.Insert();
    end;

    procedure LocalSlotGet()
    var
        R: RecordRef;
        Slot: array[2] of RecordRef;
        D: Record "GE Doc";
        L: Record "GE Log";
    begin
        Slot[1] := R;
        D.FindFirst();
        Slot[1].Get(D.RecordId);
        if R.Number <> Database::"GE Doc" then
            exit;
        L.Insert();
    end;

    procedure LocalUnbound()
    var
        R: RecordRef;
        L: Record "GE Log";
    begin
        if R.Number <> Database::"GE Doc" then
            exit;
        L.Insert();
    end;

    // ENG-160: `Id := R.RecordId; …; R.Get(Id)` moves R back to the table the ID was taken from:
    // here from a detour over GE Other to an Entry, never to a Doc, so the guard holds.
    procedure OwnIdRoot()
    var
        Start: Record "GE Entry";
        Detour: Record "GE Other";
        WayBack: RecordId;
        R: RecordRef;
    begin
        R.GetTable(Start);
        WayBack := R.RecordId;
        R.GetTable(Detour);
        R.Get(WayBack);
        Guarded(R);
    end;

    // The same with a Variant that holds R (one handle, so one alias class): the class takes the
    // ID's sources too.
    procedure OwnIdAliasedRoot()
    var
        Start: Record "GE Entry";
        Detour: Record "GE Other";
        WayBack: RecordId;
        Holder: Variant;
        R: RecordRef;
    begin
        R.GetTable(Start);
        WayBack := R.RecordId;
        Holder := R;
        R.GetTable(Detour);
        R.Get(WayBack);
        Guarded(R);
    end;

    // Between taking the ID and the Get the whole RecordRef is assigned, from another one on
    // GE Other.
    procedure OwnIdAssignedRoot()
    var
        Start: Record "GE Entry";
        Another: Record "GE Other";
        Elsewhere: RecordRef;
        WayBack: RecordId;
        R: RecordRef;
    begin
        Elsewhere.GetTable(Another);
        R.GetTable(Start);
        WayBack := R.RecordId;
        R := Elsewhere;
        R.Get(WayBack);
        Guarded(R);
    end;

    // The same assignment with a Variant that holds R.
    procedure OwnIdAssignedAliasRoot()
    var
        Start: Record "GE Entry";
        Another: Record "GE Other";
        Elsewhere: RecordRef;
        WayBack: RecordId;
        Holder: Variant;
        R: RecordRef;
    begin
        Elsewhere.GetTable(Another);
        R.GetTable(Start);
        WayBack := R.RecordId;
        Holder := R;
        R := Elsewhere;
        R.Get(WayBack);
        Guarded(R);
    end;

    // What is assigned is a `Duplicate()` of the other RecordRef.
    procedure OwnIdDuplicateRoot()
    var
        Start: Record "GE Entry";
        Another: Record "GE Other";
        Elsewhere: RecordRef;
        WayBack: RecordId;
        R: RecordRef;
    begin
        Elsewhere.GetTable(Another);
        R.GetTable(Start);
        WayBack := R.RecordId;
        R := Elsewhere.Duplicate();
        R.Get(WayBack);
        Guarded(R);
    end;

    // The same `Duplicate()` with a Variant that holds R.
    procedure OwnIdDuplicateAliasRoot()
    var
        Start: Record "GE Entry";
        Another: Record "GE Other";
        Elsewhere: RecordRef;
        WayBack: RecordId;
        Holder: Variant;
        R: RecordRef;
    begin
        Elsewhere.GetTable(Another);
        R.GetTable(Start);
        WayBack := R.RecordId;
        Holder := R;
        R := Elsewhere.Duplicate();
        R.Get(WayBack);
        Guarded(R);
    end;

    // A record's own ID: its table (GE Entry) has no field named RecordId.
    procedure OwnIdRecordRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
        E2: Record "GE Entry";
        Id: RecordId;
    begin
        R.GetTable(E);
        E2.FindFirst();
        Id := E2.RecordId;
        R.Get(Id);
        Guarded(R);
    end;

    // Fable on ENG-160: on a record whose table has a FIELD named RecordId, `Link.RecordId` is
    // that field, which may hold a Doc's ID.
    procedure OwnIdFieldRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
        Link: Record "GE Link";
        Id: RecordId;
    begin
        R.GetTable(E);
        Link.FindFirst();
        Id := Link.RecordId;
        R.Get(Id);
        Guarded(R);
    end;

    // Fable on ENG-160 (round 4): a table procedure named RecordId wins over the built-in (alc
    // warns AL0524), in the table or a table extension; it may return a Doc's ID.
    procedure OwnIdProcRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
        P: Record "GE Proc";
        Id: RecordId;
    begin
        R.GetTable(E);
        P.FindFirst();
        Id := P.RecordId();
        R.Get(Id);
        Guarded(R);
    end;

    procedure OwnIdExtProcRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
        P: Record "GE Proc2";
        Id: RecordId;
    begin
        R.GetTable(E);
        P.FindFirst();
        Id := P.RecordId();
        R.Get(Id);
        Guarded(R);
    end;

    // The ID written by a `foreach`: it may be any record's.
    procedure OwnIdForeachRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
        Id: RecordId;
        Ids: List of [RecordId];
    begin
        R.GetTable(E);
        D.FindFirst();
        Ids.Add(D.RecordId);
        Id := R.RecordId;
        foreach Id in Ids do begin
            R.Get(Id);
            Guarded(R);
        end;
    end;

    // The ID passed to a call that may write it.
    procedure OwnIdPassedRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
        Id: RecordId;
    begin
        R.GetTable(E);
        Id := R.RecordId;
        FillDocId(Id);
        R.Get(Id);
        Guarded(R);
    end;

    local procedure FillDocId(var Id: RecordId)
    var
        D: Record "GE Doc";
    begin
        D.FindFirst();
        Id := D.RecordId;
    end;

    // The ID taken from R, then computed by a function.
    procedure OwnIdComputedRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
        Id: RecordId;
    begin
        R.GetTable(E);
        Id := R.RecordId;
        Id := DocId();
        R.Get(Id);
        Guarded(R);
    end;

    local procedure DocId(): RecordId
    var
        D: Record "GE Doc";
    begin
        D.FindFirst();
        exit(D.RecordId);
    end;

    // A global ID that a called routine rewrites (it is not passed as an argument).
    procedure OwnIdGlobalRoot()
    var
        R: RecordRef;
        E: Record "GE Entry";
    begin
        R.GetTable(E);
        GId := R.RecordId;
        SetGIdDoc();
        R.Get(GId);
        Guarded(R);
    end;

    local procedure SetGIdDoc()
    var
        D: Record "GE Doc";
    begin
        D.FindFirst();
        GId := D.RecordId;
    end;

    // Fable on ENG-160: `R := O` between taking the ID and the Get moves O (one handle) to the
    // caller's Doc.
    procedure OwnIdAliasRoot()
    var
        R: RecordRef;
        D: Record "GE Doc";
    begin
        R.GetTable(D);
        OwnIdAlias(R);
    end;

    local procedure OwnIdAlias(var R: RecordRef)
    var
        O: RecordRef;
        E: Record "GE Entry";
        Id: RecordId;
    begin
        O.GetTable(E);
        Id := R.RecordId;
        R := O;
        R.Get(Id);
        Guarded(O);
    end;

    // G33 (literal_reach's table frame): R takes the Variant's table, unless a Get moves it.
    procedure FrameRoot()
    var
        E: Record "GE Entry";
    begin
        Frame(E);
    end;

    procedure FrameControlRoot()
    var
        E: Record "GE Entry";
    begin
        FrameControl(E);
    end;

    local procedure Frame(V: Variant)
    var
        R: RecordRef;
        Log: Record "GE Log";
        D: Record "GE Doc";
    begin
        R.GetTable(V);
        D.FindFirst();
        R.Get(D.RecordId);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    local procedure FrameControl(V: Variant)
    var
        R: RecordRef;
        Log: Record "GE Log";
    begin
        R.GetTable(V);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    // Fable on ENG-160: the frame's R aliased (`A := R`), then moved through the alias.
    procedure FrameAliasRoot()
    var
        E: Record "GE Entry";
    begin
        FrameAlias(E);
    end;

    local procedure FrameAlias(V: Variant)
    var
        R: RecordRef;
        A: RecordRef;
        Log: Record "GE Log";
        D: Record "GE Doc";
    begin
        R.GetTable(V);
        A := R;
        D.FindFirst();
        A.Get(D.RecordId);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    // The frame's R put in an array slot, then moved through the slot.
    procedure FrameSlotRoot()
    var
        E: Record "GE Entry";
    begin
        FrameSlot(E);
    end;

    local procedure FrameSlot(V: Variant)
    var
        R: RecordRef;
        Slot: array[2] of RecordRef;
        Log: Record "GE Log";
        D: Record "GE Doc";
    begin
        R.GetTable(V);
        Slot[1] := R;
        Slot[1].GetTable(D);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    // record_types: a local RecordRef only ever opened temporary holds a temporary table,
    // unless a Get moves it to a physical one.
    procedure TempGet(TableNo: Integer; Flag: Boolean)
    var
        R: RecordRef;
        D: Record "GE Doc";
    begin
        if Flag then
            R.Open(TableNo, true)
        else
            R.Open(TableNo, true);
        D.FindFirst();
        R.Get(D.RecordId);
        R.Delete();
    end;

    procedure TempControl(TableNo: Integer; Flag: Boolean)
    var
        R: RecordRef;
    begin
        if Flag then
            R.Open(TableNo, true)
        else
            R.Open(TableNo, true);
        R.Delete();
    end;

    // record_types' first pass (no branching): Open(…, true) derives a temporary table for every
    // operation, unless a Get moves it.
    procedure TempGetStraight()
    var
        R: RecordRef;
        D: Record "GE Doc";
    begin
        R.Open(Database::"GE Other", true);
        D.FindFirst();
        R.Get(D.RecordId);
        R.Delete();
    end;

    // Fable on ENG-160: the Get names the RecordRef quoted.
    procedure TempGetQuoted(TableNo: Integer; Flag: Boolean)
    var
        MyR: RecordRef;
        D: Record "GE Doc";
    begin
        if Flag then
            MyR.Open(TableNo, true)
        else
            MyR.Open(TableNo, true);
        D.FindFirst();
        "MyR".Get(D.RecordId);
        MyR.Delete();
    end;

    // Fable on ENG-160: a global opened temporary here, moved by a routine the call reaches.
    procedure TempGlobal()
    begin
        G.Open(Database::"GE Other", true);
        MoveG();
        G.Delete();
    end;

    local procedure MoveG()
    var
        D: Record "GE Doc";
    begin
        D.FindFirst();
        G.Get(D.RecordId);
    end;

    // The resolver's RecordRef table (`program::recordref_table`): opened on Doc, then moved.
    procedure OpenThenGet()
    var
        R: RecordRef;
        E: Record "GE Entry";
    begin
        R.Open(Database::"GE Doc");
        E.FindFirst();
        R.Get(E.RecordId);
        R.Delete();
    end;

    procedure OpenControl()
    var
        R: RecordRef;
    begin
        R.Open(Database::"GE Doc");
        R.Delete();
    end;

    // `field_touches`: the table a local RecordRef's `Field(n)` reads.
    procedure TouchAfterGet()
    var
        R: RecordRef;
        E: Record "GE Entry";
        F: FieldRef;
    begin
        R.Open(Database::"GE Doc");
        E.FindFirst();
        R.Get(E.RecordId);
        F := R.Field(2);
        F.Value := 'x';
    end;

    procedure TouchControl()
    var
        R: RecordRef;
        F: FieldRef;
    begin
        R.Open(Database::"GE Doc");
        F := R.Field(2);
        F.Value := 'x';
    end;

    // Fable on ENG-160: moved through an alias (`A := R`).
    procedure TouchAlias()
    var
        R: RecordRef;
        A: RecordRef;
        E: Record "GE Entry";
        F: FieldRef;
    begin
        R.Open(Database::"GE Doc");
        A := R;
        E.FindFirst();
        A.Get(E.RecordId);
        F := R.Field(2);
        F.Value := 'x';
    end;

    // Moved through an array slot.
    procedure TouchSlot()
    var
        R: RecordRef;
        Slot: array[2] of RecordRef;
        E: Record "GE Entry";
        F: FieldRef;
    begin
        R.Open(Database::"GE Doc");
        Slot[1] := R;
        Slot[1].GetTable(E);
        F := R.Field(2);
        F.Value := 'x';
    end;

    // ENG-162 (Fable r2 on ENG-160): alias spellings. `this.G := R` and `A := (R)` make an
    // alias as `G := R` does, for the flow, the table frame and the first temp pass.
    procedure ThisAliasFlow()
    var
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        this.G := R;
        D.FindFirst();
        G.Get(D.RecordId);
        Guarded(R);
    end;

    procedure ParenAliasFlow()
    var
        R: RecordRef;
        A: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        A := (R);
        D.FindFirst();
        A.Get(D.RecordId);
        Guarded(R);
    end;

    procedure ThisAliasFrameRoot()
    var
        E: Record "GE Entry";
    begin
        ThisAliasFrame(E);
    end;

    local procedure ThisAliasFrame(V: Variant)
    var
        R: RecordRef;
        Log: Record "GE Log";
        D: Record "GE Doc";
    begin
        R.GetTable(V);
        this.G := R;
        D.FindFirst();
        G.Get(D.RecordId);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    procedure ParenAliasFrameRoot()
    var
        E: Record "GE Entry";
    begin
        ParenAliasFrame(E);
    end;

    local procedure ParenAliasFrame(V: Variant)
    var
        R: RecordRef;
        A: RecordRef;
        Log: Record "GE Log";
        D: Record "GE Doc";
    begin
        R.GetTable(V);
        A := (R);
        D.FindFirst();
        A.Get(D.RecordId);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    procedure ThisAliasTemp()
    var
        R: RecordRef;
        D: Record "GE Doc";
    begin
        R.Open(Database::"GE Other", true);
        this.G := R;
        D.FindFirst();
        G.Get(D.RecordId);
        R.Delete();
    end;

    procedure ParenAliasTemp()
    var
        R: RecordRef;
        A: RecordRef;
        D: Record "GE Doc";
    begin
        R.Open(Database::"GE Other", true);
        A := (R);
        D.FindFirst();
        A.Get(D.RecordId);
        R.Delete();
    end;
}
// Fable on ENG-162: an element of `this.GSlot` shares R's record as `GSlot[1] := R` does. Its own
// codeunit: a global array of RecordRefs joins every holder of its object's routines.
codeunit 50441 "GE Slots"
{
    var
        GSlot: array[2] of RecordRef;

    procedure ThisSlotFlow()
    var
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        this.GSlot[1] := R;
        D.FindFirst();
        GSlot[1].Get(D.RecordId);
        Guarded(R);
    end;

    local procedure Guarded(var R: RecordRef)
    var
        Log: Record "GE Log";
    begin
        if R.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;
}
// sol on ENG-162: a local `G` hides the global `G`; `this.G` is the global.
codeunit 50442 "GE Shadow"
{
    var
        G: RecordRef;

    // The local G moves, not R: `this.G := R` shares R with the global only.
    procedure ShadowAliasFlow()
    var
        G: RecordRef;
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        G.Open(Database::"GE Entry");
        this.G := R;
        D.FindFirst();
        G.Get(D.RecordId);
        Guarded(R);
    end;

    // R is kept in the global, which a later call rebinds.
    procedure ShadowKeepRoot()
    var
        G: RecordRef;
        R: RecordRef;
        E: Record "GE Entry";
    begin
        R.GetTable(E);
        G.Open(Database::"GE Entry");
        this.G := R;
        MoveGlobal();
        Guarded(R);
    end;

    // A copy of the hidden global may hold anything.
    procedure ShadowFromRoot()
    var
        G: RecordRef;
        A: RecordRef;
        E: Record "GE Entry";
    begin
        G.GetTable(E);
        A := this.G;
        Guarded(A);
    end;

    // ENG-176 (sol r3 on ENG-162): a local literally named "this.G" is an ordinary alias: a Get
    // through it moves R (a false `no` on master since ENG-159: the declaration keyed `g`, its
    // receiver text `this.g`).
    procedure QuotedAlias()
    var
        "this.G": RecordRef;
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        "this.G" := R;
        D.FindFirst();
        "this.G".Get(D.RecordId);
        Guarded(R);
    end;

    // sol, round 2: a local literally named "this.G" is an ordinary alias, not the hidden global.
    procedure QuotedThisName()
    var
        "this.G": RecordRef;
        R: RecordRef;
        E: Record "GE Entry";
    begin
        R.GetTable(E);
        "this.G" := R;
        Noop();
        Guarded(R);
    end;

    // sol, round 2: `this.G := …` assigns the hidden global, not the parameter G, so it does not
    // end the guard on G. (A `Duplicate` shares no record, so nothing becomes kept: with a plain
    // `R`, R would be kept and ENG-159's classes join every kept holder with the parameters.)
    procedure ParamShadowRoot()
    var
        X: RecordRef;
        E: Record "GE Entry";
    begin
        X.GetTable(E);
        ParamShadow(X);
    end;

    local procedure ParamShadow(G: RecordRef)
    var
        R: RecordRef;
        D: Record "GE Doc";
        Log: Record "GE Log";
    begin
        R.GetTable(D);
        this.G := R.Duplicate();
        if G.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;

    // ENG-176 (Fable): `this.G.GetTable(…)` and `MutG(this.G)` move the global, not the local G
    // that hides it, so the local stays on GE Entry.
    procedure ThisGetShadow()
    var
        G: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        G.GetTable(E);
        this.G.GetTable(D);
        Guarded(G);
    end;

    procedure ThisArgShadow()
    var
        G: RecordRef;
        E: Record "GE Entry";
    begin
        G.GetTable(E);
        MutG(this.G);
        Guarded(G);
    end;

    local procedure MutG(var X: RecordRef)
    var
        D: Record "GE Doc";
    begin
        X.GetTable(D);
    end;

    local procedure Noop()
    begin
    end;

    local procedure MoveGlobal()
    var
        D: Record "GE Doc";
    begin
        D.FindFirst();
        G.Get(D.RecordId);
    end;

    local procedure Guarded(var R: RecordRef)
    var
        Log: Record "GE Log";
    begin
        if R.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;

    // Fable on ENG-176: spacing and a comment AL allows inside a variable's text keep it the
    // variable (an alias of R, then moved).
    procedure SpacedThisAlias()
    var
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        this. G := R;
        this. G.GetTable(D);
        Guarded(R);
    end;

    procedure CommentThisAlias()
    var
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        this./*c*/G := R;
        this./*c*/G.GetTable(D);
        Guarded(R);
    end;

    procedure SpacedSlotAlias()
    var
        Slot: array[2] of RecordRef;
        R: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        Slot [1] := R;
        D.FindFirst();
        Slot [1].Get(D.RecordId);
        Guarded(R);
    end;
}
// ENG-175 (Fable F2 on ENG-162): a conditional expression is the chosen branch's handle (BC 28.4:
// `A := B ? R : S; A.GetTable(V)` moves R when B, S otherwise), as an assignment's value, an
// argument or a receiver, nested or not. Each was a wrong `no`.
codeunit 50443 "GE Ternary"
{
    procedure TernaryControl(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        T: RecordRef;
        A: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        S.GetTable(E);
        A := B ? S : T;
        D.FindFirst();
        A.Get(D.RecordId);
        MutByValue(B ? S : T);
        Guarded(R);
    end;

    procedure TernaryAlias(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        A: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        S.GetTable(E);
        A := B ? R : S;
        D.FindFirst();
        A.Get(D.RecordId);
        Guarded(R);
    end;

    procedure NestedTernaryAlias(B: Boolean; C: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        T: RecordRef;
        A: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        A := B ? S : (C ? T : R);
        D.FindFirst();
        A.Get(D.RecordId);
        Guarded(R);
    end;

    procedure TernaryTemp(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        A: RecordRef;
        D: Record "GE Doc";
    begin
        R.Open(Database::"GE Other", true);
        S.Open(Database::"GE Other", true);
        A := B ? R : S;
        D.FindFirst();
        A.Get(D.RecordId);
        R.Delete();
    end;

    procedure TernaryFrameRoot()
    var
        E: Record "GE Entry";
    begin
        TernaryFrame(E, true);
    end;

    local procedure TernaryFrame(V: Variant; B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        A: RecordRef;
        Log: Record "GE Log";
        D: Record "GE Doc";
    begin
        R.GetTable(V);
        S.GetTable(V);
        A := B ? R : S;
        D.FindFirst();
        A.Get(D.RecordId);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    procedure TernaryArg(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        E: Record "GE Entry";
    begin
        R.GetTable(E);
        S.GetTable(E);
        MutByValue(B ? R : S);
        Guarded(R);
    end;

    procedure TernaryReceiver(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        E: Record "GE Entry";
        D: Record "GE Doc";
    begin
        R.GetTable(E);
        S.GetTable(E);
        (B ? S : R).GetTable(D);
        Guarded(R);
    end;

    procedure TernaryArgFrameRoot()
    var
        E: Record "GE Entry";
    begin
        TernaryArgFrame(E, true);
    end;

    local procedure TernaryArgFrame(V: Variant; B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        Log: Record "GE Log";
    begin
        R.GetTable(V);
        S.GetTable(V);
        MutByValue(B ? R : S);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    // A ternary receiver of a method that binds nothing moves nothing (Fable: precision).
    procedure TernaryReadReceiver(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        E: Record "GE Entry";
        N: Integer;
    begin
        R.GetTable(E);
        S.GetTable(E);
        N := (B ? R : S).Count();
        Guarded(R);
    end;

    // The table frame drops its rule when the source Variant is passed on outside the `case`
    // (as `PassOn(V)` does): through a ternary too (sol). The control passes nothing.
    procedure VariantFrameControlRoot()
    var
        E: Record "GE Entry";
    begin
        VariantFrameControl(E, E, true);
    end;

    local procedure VariantFrameControl(V: Variant; W: Variant; B: Boolean)
    var
        R: RecordRef;
        Log: Record "GE Log";
    begin
        R.GetTable(V);
        PassOn(B ? W : W);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    procedure VariantFrameRoot()
    var
        E: Record "GE Entry";
    begin
        VariantFrame(E, E, true);
    end;

    local procedure VariantFrame(V: Variant; W: Variant; B: Boolean)
    var
        R: RecordRef;
        Log: Record "GE Log";
    begin
        R.GetTable(V);
        PassOn(B ? V : W);
        case R.Number of
            Database::"GE Doc":
                Log.Insert();
        end;
    end;

    local procedure PassOn(X: Variant)
    begin
    end;

    // The temp pass: a ternary argument may hand R to a callee that moves it to a physical Doc.
    // (A ternary RECEIVER of `Get` already leaves the answer unknown, R named or not.)
    procedure TernaryArgTempControl(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        T: RecordRef;
    begin
        R.Open(Database::"GE Other", true);
        GetDoc(B ? S : T);
        R.Delete();
    end;

    procedure TernaryArgTemp(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
    begin
        R.Open(Database::"GE Other", true);
        GetDoc(B ? R : S);
        R.Delete();
    end;

    local procedure GetDoc(X: RecordRef)
    var
        D: Record "GE Doc";
    begin
        D.FindFirst();
        X.Get(D.RecordId);
    end;

    procedure TernaryArgOwnGuard(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        E: Record "GE Entry";
        Log: Record "GE Log";
    begin
        R.GetTable(E);
        S.GetTable(E);
        MutByValue(B ? R : S);
        if R.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;

    // The exit guard on a local only the ternary argument binds (else it reads its `Unset` entry).
    procedure TernaryLocalGuard(B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        Log: Record "GE Log";
    begin
        MutByValue(B ? R : S);
        if R.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;

    local procedure MutByValue(X: RecordRef)
    var
        D: Record "GE Doc";
    begin
        X.GetTable(D);
    end;

    local procedure Guarded(var R: RecordRef)
    var
        Log: Record "GE Log";
    begin
        if R.Number <> Database::"GE Doc" then
            exit;
        Log.Insert();
    end;
}
"#;

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"36363636-0000-4000-8000-000000000036","name":"GE","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    t
}

#[test]
fn a_recordref_get_moves_the_table_for_every_reader() {
    let t = workspace();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let answer = |name: &str, table: &str| -> String {
        let id = inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string();
        let q = format!("writes-table:{table}");
        alsem(t.path(), &["prove", "ws", &id, &q, "--deterministic"])["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // recref_flow: the Get may move R to a Doc, directly, through an alias or an array slot
    // (GetTable through a slot too).
    assert_eq!(answer("GetControl", "GE Log"), "no", "precondition");
    assert_eq!(answer("GetMoves", "GE Log"), "yes");
    // A Get with its own record ID keeps the table the ID was taken from; an ID a `foreach`, a
    // call or a function writes, or an alias in between, may move it anywhere.
    assert_eq!(answer("OwnIdRoot", "GE Log"), "no");
    assert_eq!(answer("OwnIdAliasedRoot", "GE Log"), "no");
    assert_eq!(answer("OwnIdAssignedRoot", "GE Log"), "no");
    assert_eq!(answer("OwnIdAssignedAliasRoot", "GE Log"), "no");
    assert_eq!(answer("OwnIdDuplicateRoot", "GE Log"), "no");
    assert_eq!(answer("OwnIdDuplicateAliasRoot", "GE Log"), "no");
    assert_eq!(answer("OwnIdRecordRoot", "GE Log"), "no");
    // ENG-1056: the ID is an ordinary field's content: nothing names a Doc, so no firm `yes`.
    assert_eq!(answer("OwnIdFieldRoot", "GE Log"), "unknown");
    // BC writes in these, but the Doc's ID goes through a procedure, a list, a parameter or a
    // global, which the engine does not follow: ENG-1064.
    for routine in [
        "OwnIdProcRoot",
        "OwnIdExtProcRoot",
        "OwnIdForeachRoot",
        "OwnIdPassedRoot",
        "OwnIdComputedRoot",
        "OwnIdGlobalRoot",
    ] {
        assert_eq!(answer(routine, "GE Log"), "unknown", "{routine}");
    }
    assert_eq!(answer("OwnIdAliasRoot", "GE Log"), "yes");
    assert_eq!(answer("AliasGetRoot", "GE Log"), "yes");
    // BC writes in these too: the bind goes through an array element or a ternary receiver or
    // argument, which the engine takes as possible, not as known: ENG-1065.
    for routine in [
        "SlotGetRoot",
        "SlotGetTableRoot",
        "ThisSlotFlow",
        "SpacedSlotAlias",
        "TernaryReceiver",
        "TernaryArg",
    ] {
        assert_eq!(answer(routine, "GE Log"), "unknown", "{routine}");
    }
    // A Get before the guard: in a callee (the write-back reaches the caller's argument), and on a
    // local, directly, through an alias or through an array slot (exit_guards).
    assert_eq!(answer("GuardOnlyRoot", "GE Log"), "no", "precondition");
    assert_eq!(answer("GetBeforeGuardRoot", "GE Log"), "yes");
    assert_eq!(answer("LocalUnbound", "GE Log"), "no", "precondition");
    assert_eq!(answer("LocalGet", "GE Log"), "yes");
    assert_eq!(answer("LocalAliasGet", "GE Log"), "yes");
    assert_eq!(answer("LocalSlotGet", "GE Log"), "yes");
    // literal_reach's table frame, directly and through an alias.
    assert_eq!(answer("FrameControlRoot", "GE Log"), "no", "precondition");
    assert_eq!(answer("FrameRoot", "GE Log"), "yes");
    assert_eq!(answer("FrameAliasRoot", "GE Log"), "yes");
    assert_eq!(answer("FrameSlotRoot", "GE Log"), "yes");
    // record_types: after the Get the delete may hit a physical Doc (a quoted receiver alike; a
    // global a called routine moves).
    assert_eq!(answer("TempControl", "GE Doc"), "no", "precondition");
    assert_ne!(answer("TempGet", "GE Doc"), "no");
    assert_ne!(answer("TempGetQuoted", "GE Doc"), "no");
    assert_ne!(answer("TempGetStraight", "GE Doc"), "no");
    assert_ne!(answer("TempGlobal", "GE Doc"), "no");
    // The resolver's RecordRef table: opened on Doc, moved to an Entry.
    assert_eq!(answer("OpenControl", "GE Entry"), "no", "precondition");
    assert_ne!(answer("OpenThenGet", "GE Entry"), "no");
    // ENG-162: `this.G := R` and `A := (R)` are aliases for the flow, the table frame and the
    // first temp pass (each was a wrong `no`).
    for routine in [
        "ThisAliasFlow",
        "ParenAliasFlow",
        "ThisAliasFrameRoot",
        "ParenAliasFrameRoot",
    ] {
        assert_eq!(answer(routine, "GE Log"), "yes", "{routine}");
    }
    for routine in ["ThisAliasTemp", "ParenAliasTemp"] {
        assert_ne!(answer(routine, "GE Doc"), "no", "{routine}");
    }
    // sol on ENG-162: with a local `G` hiding the global, `this.G` is the global only: the
    // local's move leaves R alone (`no`), R kept in the global may be moved by a later call, and
    // a copy of the hidden global may hold anything (nothing fills it: `unknown`, ENG-1056).
    assert_eq!(answer("ShadowAliasFlow", "GE Log"), "no");
    // BC writes in ShadowKeepRoot: the called `MoveGlobal` moves the record R shares with the
    // global. The engine takes that as possible, not as known (ENG-1056; ENG-1063).
    assert_eq!(answer("ShadowKeepRoot", "GE Log"), "unknown");
    assert_eq!(answer("ShadowFromRoot", "GE Log"), "unknown");
    // sol, round 2: a local named "this.G" is no hidden global, and `this.G := R` does not end a
    // guard on the parameter G.
    assert_eq!(answer("ParamShadowRoot", "GE Log"), "no");
    assert_eq!(answer("QuotedThisName", "GE Log"), "no");
    // ENG-176: a Get through a local named "this.G" moves R (its alias).
    assert_eq!(answer("QuotedAlias", "GE Log"), "yes");
    // ENG-176 (Fable): `this.G` as a receiver or an argument is the global, not the local G that
    // hides it.
    assert_eq!(answer("ThisGetShadow", "GE Log"), "no");
    assert_eq!(answer("ThisArgShadow", "GE Log"), "no");
    // Fable on ENG-176: `this. G`, `this./*c*/G` and `Slot [1]` are the variable (each was a
    // wrong `no` at the first ENG-176 head; master answered yes). `SpacedSlotAlias` is above.
    for routine in ["SpacedThisAlias", "CommentThisAlias"] {
        assert_eq!(answer(routine, "GE Log"), "yes", "{routine}");
    }
    // ENG-175: a ternary is the chosen branch's handle, as an assignment's value (the flow, the
    // table frame, nested), an argument or a receiver; the temp pass may not keep R temporary.
    // The control's ternaries name only S and T, so R stays an Entry.
    assert_eq!(answer("TernaryControl", "GE Log"), "no", "precondition");
    // Not `yes`: the ternary binds nothing. (Base answers `unknown` too: an operation on a
    // receiver the model cannot name leaves it open, an older matter than this rule.)
    assert_ne!(answer("TernaryReadReceiver", "GE Log"), "yes");
    for routine in [
        "TernaryAlias",
        "NestedTernaryAlias",
        "TernaryFrameRoot",
        "TernaryArgFrameRoot",
        "TernaryArgOwnGuard",
        "TernaryLocalGuard",
    ] {
        assert_eq!(answer(routine, "GE Log"), "yes", "{routine}");
    }
    assert_ne!(answer("TernaryTemp", "GE Doc"), "no");
    assert_eq!(
        answer("TernaryArgTempControl", "GE Doc"),
        "no",
        "precondition"
    );
    assert_ne!(answer("TernaryArgTemp", "GE Doc"), "no");
    // The table frame: the source Variant passed on through a ternary drops the frame's rule.
    assert_eq!(
        answer("VariantFrameControlRoot", "GE Log"),
        "no",
        "precondition"
    );
    assert_eq!(answer("VariantFrameRoot", "GE Log"), "yes");
}

#[test]
fn a_field_of_a_recordref_moved_by_get_may_be_any_tables() {
    let t = workspace();
    let v = alsem(
        t.path(),
        &[
            "query",
            "touches",
            "ws",
            "--table",
            "GE Entry",
            "--field",
            "Name",
            "--format",
            "json",
            "--deterministic",
        ],
    );
    let lines: BTreeSet<u64> = v["payload"]["fieldTouches"]
        .as_array()
        .unwrap_or_else(|| panic!("fieldTouches: {v}"))
        .iter()
        .map(|s| s["site"]["line"].as_u64().unwrap())
        .collect();
    assert!(
        lines.contains(&field_line("TouchAfterGet")),
        "{lines:?}: {v}"
    );
    assert!(lines.contains(&field_line("TouchAlias")), "{lines:?}: {v}");
    assert!(lines.contains(&field_line("TouchSlot")), "{lines:?}: {v}");
    assert!(
        !lines.contains(&field_line("TouchControl")),
        "precondition: a RecordRef opened on Doc touches no Entry field: {lines:?}"
    );
}

/// The 1-based line of `F := R.Field(2);` in procedure `name` of [`SOURCE`].
fn field_line(name: &str) -> u64 {
    let head = format!("procedure {name}()");
    let start = SOURCE
        .lines()
        .position(|l| l.trim() == head)
        .unwrap_or_else(|| panic!("precondition: {name} is in the fixture"));
    let at = SOURCE
        .lines()
        .skip(start)
        .position(|l| l.trim() == "F := R.Field(2);")
        .expect("precondition: the procedure reads Field(2)");
    (start + at + 1) as u64
}
