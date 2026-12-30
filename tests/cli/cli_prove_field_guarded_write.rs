//! G36: a RecordRef write behind `if not R.FieldExist(N) then exit;` writes
//! only a table that has field `N`.
//!
//! `R` is a parameter, so nothing in the routine names its table, and every
//! `writes-table` question got an `unknown-table-write`. But for a
//! table without the field the routine returns at the guard: only one that
//! has it, in its own declaration or from a tableextension, can be written.
//!
//! The fixture also has a real table sharing its number with the extension
//! (`FG Other` 50400 / `FG Doc Ext` 50400): the model's
//! extension-field merge looked the extension's stub up by that id and took
//! the table instead, so `FG Doc` never got field 50.

use std::process::Command;

/// The extension comes BEFORE the table sharing its number: the merge took
/// the last row of that id.
const SOURCE: &str = r#"tableextension 50400 "FG Doc Ext" extends "FG Doc"
{
    fields { field(50; "Oil Level"; Integer) { } }
}
table 50400 "FG Other"
{
    fields { field(1; K; Integer) { } field(2; N; Text[20]) { } }
    keys { key(PK; K) { } }
}
table 50401 "FG Doc"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    // Fable on ENG-159: a table's own procedures are user code; one may keep its argument.
    procedure Poke()
    var
        S: Codeunit "FG Store";
    begin
        S.Rebind();
    end;

    // sol and Fable on ENG-159: procedures named like record built-ins (alc warns AL0524 and
    // binds the call to them). One runs user code, one holds its argument.
    procedure SetRecFilter(Really: Boolean)
    var
        S: Codeunit "FG Store";
    begin
        S.Rebind();
    end;

    procedure CopyFilters(var R: RecordRef; Really: Boolean)
    begin
        H := R;
    end;

    // Named like a record operation (`Count`), which the IR lowers as one, not a call site.
    procedure Count(Really: Boolean)
    var
        S: Codeunit "FG Store";
    begin
        S.Rebind();
    end;

    // Holds a record in the table variable's own global, and hands its handle out.
    procedure Hold(var R: RecordRef)
    begin
        H := R;
    end;

    procedure Expose(var X: RecordRef)
    begin
        X := H;
    end;

    var
        H: RecordRef;
}
table 50402 "FG Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    var
        S: Codeunit "FG Store";
    begin
        S.Rebind();
    end;
}
codeunit 50404 "FG Store"
{
    SingleInstance = true;

    var
        H: RecordRef;

    procedure Save(var R: RecordRef)
    begin
        H := R;
    end;

    procedure Rebind()
    var
        L: Record "FG Log";
    begin
        H.GetTable(L);
    end;
}
// sol on ENG-159: a store that keeps a record and rebinds it only through a handle it hands out
// (`FG Store` rebinds its own global in place, so keeping a record there makes it anything at
// once, and could not tell when a later call rebinds it).
codeunit 50406 "FG Keeper"
{
    SingleInstance = true;

    var
        H: RecordRef;

    procedure Keep(var R: RecordRef): Integer
    begin
        H := R;
        exit(0);
    end;

    procedure Expose(var X: RecordRef)
    begin
        X := H;
    end;

    // A by-value RecordRef shares the caller's handle (BC 28.4, ENG-145's note).
    procedure KeepByVal(R: RecordRef)
    begin
        H := R;
    end;
}
codeunit 50407 "FG Mover"
{
    // Rebinds the kept record: `X := H` shares its handle.
    procedure Go(N: Integer)
    var
        K: Codeunit "FG Keeper";
        X: RecordRef;
        L: Record "FG Log";
    begin
        K.Expose(X);
        X.GetTable(L);
    end;
}
// sol on ENG-159: `this.G` is the global `G`.
codeunit 50405 "FG Box"
{
    var
        G: RecordRef;

    procedure SetDoc()
    var
        D: Record "FG Doc";
    begin
        G.GetTable(D);
    end;

    procedure SetLog()
    var
        L: Record "FG Log";
    begin
        this.G.GetTable(L);
    end;

    procedure Use()
    var
        O: Record "FG Other";
    begin
        if G.Number <> Database::"FG Log" then
            exit;
        O.Insert();
    end;
}
codeunit 50403 "FG Mgt"
{
    var
        G: RecordRef;

    procedure TopUpOil(var Machine: RecordRef)
    var
        OilLevel: FieldRef;
    begin
        // No service on Sundays: an exit before the guard leaves the guard as it is.
        if Date2DWY(Today(), 1) = 7 then
            exit;
        if not Machine.FieldExist(50) then
            exit;
        OilLevel := Machine.Field(50);
        OilLevel.Value := 5;
        Machine.Modify();
    end;

    // The caller's number picks the table: nothing here names it either.
    procedure ServiceFirstMachine(TableNo: Integer)
    var
        Machine: RecordRef;
    begin
        Machine.Open(TableNo);
        if Machine.FindFirst() then
            TopUpOil(Machine);
    end;

    // An exit on the RecordRef's own number stands before the field guard.
    procedure ScrapMachine(var Machine: RecordRef)
    begin
        if Machine.Number = 0 then
            exit;
        if not Machine.FieldExist(50) then
            exit;
        Machine.Delete();
    end;

    // The RecordRef gets its table from a Variant.
    procedure ScrapAnything(Scrap: Variant)
    var
        Machine: RecordRef;
    begin
        Machine.GetTable(Scrap);
        ScrapMachine(Machine);
    end;

    procedure Unguarded(var R: RecordRef)
    begin
        R.Modify();
    end;

    procedure Rebound(var R: RecordRef)
    var
        L: Record "FG Log";
    begin
        if not R.FieldExist(50) then
            exit;
        R.GetTable(L);
        R.Modify();
    end;

    // ENG-160: `R.Get(Id)` moves R to the RecordId's table (measured on BC 28.4); it is a
    // record operation, not a call site.
    procedure ReboundByGet(var R: RecordRef; Id: RecordId)
    begin
        if not R.FieldExist(50) then
            exit;
        R.Get(Id);
        R.Modify();
    end;

    // sol r6 on ENG-30: an alias of R rebound inside a `with`: the guard no longer holds.
    procedure AliasWith(var R: RecordRef)
    var
        A: RecordRef;
        W: Record "FG Doc";
        L: Record "FG Log";
    begin
        if not R.FieldExist(50) then
            exit;
        A := R;
        with W do
            A.GetTable(L);
        R.Modify();
    end;

    // ENG-145: `A := R` shares one record, and `A.GetTable(L)` rebinds R too (measured on
    // BC 28.4), with no `with` at all.
    procedure AliasPlain(var R: RecordRef)
    var
        A: RecordRef;
        L: Record "FG Log";
    begin
        if not R.FieldExist(50) then
            exit;
        A := R;
        A.GetTable(L);
        R.Modify();
    end;

    // The same through a quoted alias name.
    procedure AliasQuoted(var R: RecordRef)
    var
        "Alias Ref": RecordRef;
        L: Record "FG Log";
    begin
        if not R.FieldExist(50) then
            exit;
        "Alias Ref" := R;
        "Alias Ref".GetTable(L);
        R.Modify();
    end;

    // The same through a Variant holding the reference.
    procedure AliasVariant(var R: RecordRef)
    var
        V: Variant;
        A: RecordRef;
        L: Record "FG Log";
    begin
        if not R.FieldExist(50) then
            exit;
        V := R;
        A := V;
        A.GetTable(L);
        R.Modify();
    end;

    // sol on ENG-145: the global passed on as `this.G`.
    procedure ThisGlobal()
    begin
        if not G.FieldExist(50) then
            exit;
        RebindLog(this.G);
        G.Modify();
    end;

    // sol on ENG-145: two `var` parameters a caller may bind to one record (`Victim(R, R)`).
    procedure Victim(var A: RecordRef; var B: RecordRef)
    var
        L: Record "FG Log";
    begin
        if not A.FieldExist(50) then
            exit;
        B.GetTable(L);
        A.Modify();
    end;

    // sol on ENG-145: an array slot holding the alias.
    procedure ArraySlot(var R: RecordRef)
    var
        Slot: array[1] of RecordRef;
        L: Record "FG Log";
    begin
        if not R.FieldExist(50) then
            exit;
        Slot[1] := R;
        Slot[1].GetTable(L);
        R.Modify();
    end;

    // sol round 2: a variable literally named `"R[1]"` is one name, not an array element.
    procedure LiteralName()
    var
        "R[1]": RecordRef;
        D: Record "FG Doc";
        L: Record "FG Log";
    begin
        "R[1]".GetTable(D);
        if not "R[1]".FieldExist(50) then
            exit;
        "R[1]".GetTable(L);
        "R[1]".Modify();
    end;

    local procedure RebindLog(var R: RecordRef)
    var
        L: Record "FG Log";
    begin
        R.GetTable(L);
    end;

    // sol round 2 on ENG-145: a function's result hands back the global's record.
    procedure FunctionResult()
    var
        A: RecordRef;
        L: Record "FG Log";
    begin
        if not G.FieldExist(50) then
            exit;
        A := GetG();
        A.GetTable(L);
        G.Modify();
    end;

    local procedure GetG(): RecordRef
    begin
        exit(G);
    end;

    // sol round 2: a store elsewhere keeps the caller's record and rebinds it later.
    procedure Retained(var A: RecordRef)
    var
        Store: Codeunit "FG Store";
    begin
        if not A.FieldExist(50) then
            exit;
        Store.Rebind();
        A.Modify();
    end;

    // sol round 2, the RecordRef flow (G34): one record passed twice, rebound through one.
    procedure TwiceRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
    begin
        R.GetTable(D);
        Twice(R, R);
    end;

    // sol round 2, the RecordRef flow (G34): a store rebinds the record before the table guard.
    procedure RetainedNumberRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
    begin
        R.GetTable(D);
        RetainedNumber(R);
    end;

    local procedure RetainedNumber(var A: RecordRef)
    var
        Store: Codeunit "FG Store";
    begin
        Store.Rebind();
        if A.Number <> Database::"FG Log" then
            exit;
        A.Modify();
    end;

    // ENG-159 Part A: a copy reads what its source holds at the copy. After a call that may
    // rebind a record kept elsewhere, the Variant parameter may hold anything; before it, the
    // caller's Doc.
    procedure CopyAfterRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
    begin
        R.GetTable(D);
        CopyAfter(R);
    end;

    local procedure CopyAfter(V: Variant)
    var
        Store: Codeunit "FG Store";
        RR: RecordRef;
    begin
        Store.Rebind();
        RR.GetTable(V);
        OnlyLog(RR);
    end;

    procedure CopyBeforeRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
    begin
        R.GetTable(D);
        CopyBefore(R);
    end;

    local procedure CopyBefore(V: Variant)
    var
        Store: Codeunit "FG Store";
        RR: RecordRef;
    begin
        RR.GetTable(V);
        Store.Rebind();
        OnlyLog(RR);
    end;

    local procedure OnlyLog(var R: RecordRef)
    var
        O: Record "FG Other";
    begin
        if R.Number <> Database::"FG Log" then
            exit;
        O.Insert();
    end;

    // sol on ENG-159: `Keep` keeps R inside `Go`'s arguments, and `Go` runs after it, so its
    // user code may rebind R. The control keeps R with no user code after it.
    procedure NestedKeepRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
        K: Codeunit "FG Keeper";
        M: Codeunit "FG Mover";
    begin
        R.GetTable(D);
        M.Go(K.Keep(R));
        OnlyLog(R);
    end;

    // ENG-175 (sol): a ternary argument may be R (BC 28.4: the chosen branch's handle): rebound
    // past the guard by the callee, or kept by the store and rebound by a later call. R is a
    // local on an unknown table, kept by nothing else (a parameter's guard ends at any call). The
    // control's ternaries name only S and T.
    procedure TernaryControl(TableNo: Integer; B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        T: RecordRef;
        K: Codeunit "FG Keeper";
        M: Codeunit "FG Mover";
    begin
        R.Open(TableNo);
        if not R.FieldExist(50) then
            exit;
        RebindLogByVal(B ? S : T);
        K.KeepByVal(B ? S : T);
        M.Go(0);
        R.Modify();
    end;

    procedure TernaryRebound(TableNo: Integer; B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
    begin
        R.Open(TableNo);
        if not R.FieldExist(50) then
            exit;
        RebindLogByVal(B ? R : S);
        R.Modify();
    end;

    procedure TernaryRetained(TableNo: Integer; B: Boolean)
    var
        R: RecordRef;
        S: RecordRef;
        K: Codeunit "FG Keeper";
        M: Codeunit "FG Mover";
    begin
        R.Open(TableNo);
        if not R.FieldExist(50) then
            exit;
        K.KeepByVal(B ? R : S);
        M.Go(0);
        R.Modify();
    end;

    local procedure RebindLogByVal(X: RecordRef)
    var
        L: Record "FG Log";
    begin
        X.GetTable(L);
    end;

    procedure NestedKeepControl()
    var
        R: RecordRef;
        D: Record "FG Doc";
        K: Codeunit "FG Keeper";
        N: Integer;
    begin
        R.GetTable(D);
        N := K.Keep(R);
        OnlyLog(R);
    end;

    // sol on ENG-159: `Check` reads its arguments after `MoveToLog(R)` ran.
    procedure NestedArgRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
    begin
        R.GetTable(D);
        Check(R, MoveToLog(R));
    end;

    // ENG-159 (the flow keeps one "anything" fact per kept holder and conditions): a place that
    // may run user code nested in another call's arguments still reaches that call's argument
    // read. `A` is a parameter (kept from entry); `Zero()` runs before `Check` reads `A`.
    procedure NestedUserCodeRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
    begin
        R.GetTable(D);
        NestedUserCode(R);
    end;

    local procedure NestedUserCode(var A: RecordRef)
    begin
        Check(A, Zero());
    end;

    procedure NestedArgControl()
    var
        R: RecordRef;
        D: Record "FG Doc";
    begin
        R.GetTable(D);
        Check(R, Zero());
    end;

    local procedure MoveToLog(var R: RecordRef): Integer
    var
        L: Record "FG Log";
    begin
        R.GetTable(L);
        exit(0);
    end;

    local procedure Zero(): Integer
    begin
        exit(0);
    end;

    local procedure Check(X: RecordRef; Dummy: Integer)
    begin
        OnlyLog(X);
    end;

    // Fable on ENG-159: a callee's rebinding moves the handle an earlier copy shares.
    procedure CopyThenMoveRoot()
    var
        R: RecordRef;
        A: RecordRef;
        D: Record "FG Doc";
    begin
        R.GetTable(D);
        A := R;
        MoveToLog(R);
        OnlyLog(A);
    end;

    // Fable on ENG-159: a table's own procedure runs user code (the store's `Rebind`).
    procedure TableProcRetained(var A: RecordRef)
    var
        D: Record "FG Doc";
    begin
        if not A.FieldExist(50) then
            exit;
        D.Poke();
        A.Modify();
    end;

    // sol and Fable on ENG-159: `D.SetRecFilter(true)` is the table's procedure, user code.
    procedure ShadowRetained(var A: RecordRef)
    var
        D: Record "FG Doc";
    begin
        if not A.FieldExist(50) then
            exit;
        D.SetRecFilter(true);
        A.Modify();
    end;

    // sol on ENG-159: `D.Count(true)` is the table's procedure (a record operation in the IR).
    procedure ShadowOpRetained(var A: RecordRef)
    var
        D: Record "FG Doc";
    begin
        if not A.FieldExist(50) then
            exit;
        D.Count(true);
        A.Modify();
    end;

    // sol and Fable on ENG-159: `Holder.CopyFilters(R, true)` is the table's procedure, which
    // holds R.
    procedure ShadowKeepRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
        Holder: Record "FG Doc";
    begin
        R.GetTable(D);
        Holder.CopyFilters(R, true);
        MoveHeld(Holder);
        OnlyLog(R);
    end;

    // Fable on ENG-159: a table's own procedure may keep its argument.
    procedure TableProcKeepRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
        Holder: Record "FG Doc";
    begin
        R.GetTable(D);
        Holder.Hold(R);
        MoveHeld(Holder);
        OnlyLog(R);
    end;

    local procedure MoveHeld(var Holder: Record "FG Doc")
    var
        X: RecordRef;
        L: Record "FG Log";
    begin
        Holder.Expose(X);
        X.GetTable(L);
    end;

    // Fable on ENG-159: `L.Insert(true)` runs (and its `OnInsert` rebinds the store) before
    // the `Modify` it is an argument of.
    procedure NestedFiring(var A: RecordRef)
    var
        L: Record "FG Log";
    begin
        if not A.FieldExist(50) then
            exit;
        A.Modify(L.Insert(true));
    end;

    // Fable on ENG-159: in a test codeunit `HttpClient.Send` runs an `[HttpClientHandler]`
    // procedure, which is user code.
    procedure HttpRetained(var A: RecordRef)
    var
        Client: HttpClient;
        Request: HttpRequestMessage;
        Response: HttpResponseMessage;
    begin
        if not A.FieldExist(50) then
            exit;
        Client.Send(Request, Response);
        A.Modify();
    end;

    // ENG-159: a measured write's own trigger cannot move it (BC 28.4: `Delete` fails), so its
    // guard holds for it; `DeleteAll`'s was not measured, so its own user code ends the guard.
    procedure OwnDelete(var A: RecordRef)
    begin
        if not A.FieldExist(50) then
            exit;
        A.Delete(true);
    end;

    procedure OwnDeleteAll(var A: RecordRef)
    begin
        if not A.FieldExist(50) then
            exit;
        A.DeleteAll(true);
    end;

    // Fable on ENG-159: `(R)` passes R.
    procedure ParenKeepRoot()
    var
        R: RecordRef;
        D: Record "FG Doc";
        K: Codeunit "FG Keeper";
        M: Codeunit "FG Mover";
    begin
        R.GetTable(D);
        K.KeepByVal((R));
        M.Go(0);
        OnlyLog(R);
    end;

    // sol on ENG-159: `SetLog` rebinds `G` through `this.G`.
    procedure BoxRoot()
    var
        Box: Codeunit "FG Box";
    begin
        Box.SetDoc();
        Box.SetLog();
        Box.Use();
    end;

    local procedure Twice(var A: RecordRef; var B: RecordRef)
    var
        L: Record "FG Log";
    begin
        B.GetTable(L);
        if A.Number <> Database::"FG Log" then
            exit;
        A.Modify();
    end;

    // Control: a Duplicate() shares nothing, so the guard holds.
    procedure DuplicateControl(var R: RecordRef)
    var
        A: RecordRef;
        L: Record "FG Log";
    begin
        if not R.FieldExist(50) then
            exit;
        A := R.Duplicate();
        A.GetTable(L);
        R.Modify();
    end;
}
"#;

#[test]
fn a_field_guarded_recordref_write_writes_only_tables_with_the_field() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"34343434-0000-4000-8000-000000000034","name":"FG","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/Mgt.al"), SOURCE).unwrap();
    let answer = |routine: &str, table: &str| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("prove")
            .arg(&ws)
            .args([routine, &format!("writes-table:{table}"), "--deterministic"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        v["payload"]["result"]["answer"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    // The extension gives `FG Doc` field 50; nothing gives it `FG Log` or
    // `FG Other` (whose number the extension shares).
    assert_eq!(answer("TopUpOil", "FG Doc"), "yes");
    assert_eq!(answer("TopUpOil", "FG Log"), "no");
    assert_eq!(answer("TopUpOil", "FG Other"), "no");
    // Asked by number, the same answers (G40: by number the guard was not
    // read, and `FG Log` answered `unknown`).
    assert_eq!(answer("TopUpOil", "50401"), "yes");
    assert_eq!(answer("TopUpOil", "50402"), "no");
    // Through the caller that hands it the RecordRef.
    assert_eq!(answer("ServiceFirstMachine", "FG Log"), "no");
    // The same guard behind an exit on the RecordRef's number, and from a
    // caller whose RecordRef gets its table from a Variant.
    assert_eq!(answer("ScrapMachine", "FG Doc"), "yes");
    assert_eq!(answer("ScrapMachine", "FG Log"), "no");
    assert_eq!(answer("ScrapAnything", "FG Log"), "no");
    // Controls: no guard, or a guard the RecordRef is rebound past.
    assert_eq!(answer("Unguarded", "FG Log"), "unknown");
    assert_eq!(answer("Rebound", "FG Log"), "unknown");
    // ENG-160: `R.Get(Id)` past the guard rebinds R too.
    assert_eq!(answer("ReboundByGet", "FG Log"), "unknown");
    // ENG-175 (sol): a ternary argument may be R: rebound past the guard, or kept and rebound by
    // a later call. The control's ternary does not name R, so its guard holds.
    assert_eq!(answer("TernaryControl", "FG Log"), "no", "precondition");
    assert_eq!(answer("TernaryRebound", "FG Log"), "unknown");
    assert_eq!(answer("TernaryRetained", "FG Log"), "unknown");
    // sol r6 on ENG-30: a routine with a `with` takes no field guard.
    assert_eq!(answer("AliasWith", "FG Log"), "unknown");
    // ENG-145: a rebinding through an alias (plain, quoted, through a Variant) ends the guard;
    // a Duplicate() shares nothing, so its guard holds.
    for routine in [
        "AliasPlain",
        "AliasQuoted",
        "AliasVariant",
        // sol on ENG-145: `this.G` passed on, two parameters one caller may alias, an array slot.
        "ThisGlobal",
        "Victim",
        "ArraySlot",
        // sol round 2: a variable literally named `"R[1]"` (`recref_alias::name_key`).
        "LiteralName",
    ] {
        assert_eq!(answer(routine, "FG Log"), "unknown", "{routine}");
    }
    // sol round 2: a function's result, a record retained in a store and rebound by a call, and
    // one record passed twice under a G34 table guard.
    for routine in [
        "FunctionResult",
        "Retained",
        "TwiceRoot",
        "RetainedNumberRoot",
    ] {
        assert_eq!(answer(routine, "FG Log"), "unknown", "{routine}");
    }
    // ENG-159 Part A: a copy taken after a call that may rebind its kept source may hold
    // anything (the insert into "FG Other" is not ruled out); one taken before holds the
    // caller's Doc (`OnlyLog`'s guard rules the insert out). Nothing here keeps R in the store,
    // so BC does not write: a firm `yes` was wrong (ENG-1056).
    for (routine, want) in [("CopyAfterRoot", "unknown"), ("CopyBeforeRoot", "no")] {
        assert_eq!(answer(routine, "FG Other"), want, "{routine}");
    }
    // sol on ENG-159: things happen at a call's END, after its arguments ran: a store keeps an
    // argument then (`Go(Keep(R))`: `Go`'s user code runs after it), and an argument is read then
    // (`Check(R, MoveToLog(R))`). `this.G` is the global `G`. Each control keeps its `no`.
    let mut wrong: Vec<String> = Vec::new();
    for (routine, want) in [
        // BC writes in the four `…KeepRoot` rows: the called `Go`/`MoveHeld` moves the record that
        // a procedure kept. The engine takes that as possible, not as known (ENG-1056; ENG-1063).
        ("NestedKeepRoot", "unknown"),
        ("NestedKeepControl", "no"),
        ("NestedArgRoot", "yes"),
        ("NestedArgControl", "no"),
        // `Zero()` rebinds nothing, so BC does not write (read from the code, not run on BC): the
        // firm `yes` was wrong (ENG-1056).
        ("NestedUserCodeRoot", "unknown"),
        ("BoxRoot", "yes"),
        // Fable on ENG-159: a callee's rebinding reaches an earlier copy; a table procedure may
        // keep its argument; `(R)` is R.
        ("CopyThenMoveRoot", "yes"),
        ("TableProcKeepRoot", "unknown"),
        ("ParenKeepRoot", "unknown"),
        // sol and Fable on ENG-159: a table procedure named like a built-in may keep too.
        ("ShadowKeepRoot", "unknown"),
    ] {
        let got = answer(routine, "FG Other");
        if got != want {
            wrong.push(format!("{routine}: {got}, want {want}"));
        }
    }
    // Fable on ENG-159: a table procedure runs user code, and a firing operation nested in a
    // guarded write runs before it: each ends the field guard of a kept record (asked of
    // `FG Other`, which lacks the field: `NestedFiring` does write `FG Log`, by its `Insert`).
    for routine in [
        "TableProcRetained",
        "NestedFiring",
        "HttpRetained",
        "OwnDeleteAll",
        "ShadowRetained",
        "ShadowOpRetained",
    ] {
        assert_eq!(answer(routine, "FG Other"), "unknown", "{routine}");
    }
    // ENG-159: a measured write (here `Delete`) keeps its own guard.
    assert_eq!(answer("OwnDelete", "FG Other"), "no");
    assert_eq!(answer("DuplicateControl", "FG Log"), "no");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// sol r6 on ENG-30: under `with Phys do`, a bare table-method call runs on `Phys` (physical),
/// not on the page's temporary `Rec`; the temporary `Rec` must not suppress its write.
const WITH_TEMP: &str = r#"table 50410 "WT Buf"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure ClearBuffer()
    begin
        DeleteAll();
    end;

    procedure Outer()
    var
        Phys: Record "WT Buf";
    begin
        with Phys do
            ClearBuffer();
    end;
}
codeunit 50411 "WT Caller"
{
    var
        Buf: Record "WT Buf" temporary;

    procedure DoIt()
    var
        Tmp: Record "WT Buf" temporary;
    begin
        Tmp.Outer();
    end;

    // sol r7: the object-global backfill gave `Buf` its temporary state back inside the `with`.
    procedure DoGlobal()
    var
        Phys: Record "WT Buf";
    begin
        with Phys do
            Buf.ClearBuffer();
    end;

    // sol r8: the RecordRef temp derivation stamped `Ref.Modify()` temporary from
    // `Ref.GetTable(Tmp)`, though the alias `A` rebinds it to `Phys` inside the `with`.
    procedure RefWith()
    var
        Ref: RecordRef;
        A: RecordRef;
        Tmp: Record "WT Buf" temporary;
        Phys: Record "WT Buf";
        W: Record "WT Buf";
    begin
        Ref.GetTable(Tmp);
        A := Ref;
        with W do
            A.GetTable(Phys);
        Ref.Modify();
    end;

    // A bare table method on `Rec` of a temporary page source: the operation's own temp state.
    procedure BareWith()
    var
        Phys: Record "WT Buf";
    begin
        with Phys do
            DeleteAll();
    end;

    // sol r9: a table subscriber that exits on a temporary record lost its edge when an opaque
    // routine's op (or the resolver's by-name check) proved the record temporary.
    procedure TmpWith()
    var
        Tmp: Record "WT Buf" temporary;
        W: Record "WT Buf";
    begin
        with W do
            Tmp.Insert();
    end;
}
table 50412 "WT Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50413 "WT Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"WT Buf", 'OnBeforeInsertEvent', '', false, false)]
    local procedure OnBeforeInsert(var Rec: Record "WT Buf"; RunTrigger: Boolean)
    var
        L: Record "WT Log";
    begin
        if Rec.IsTemporary then
            exit;
        L.Insert();
    end;
}
"#;

#[test]
fn a_bare_table_method_under_with_runs_on_the_with_record() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"34343434-0000-4000-8000-000000000035","name":"WT","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/WT.al"), WITH_TEMP).unwrap();
    let answer_on = |routine: &str, table: &str| -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("prove")
            .arg(&ws)
            .args([routine, &format!("writes-table:{table}"), "--deterministic"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
    };
    let answer = |routine: &str| answer_on(routine, "WT Buf");
    // sol r9: `Tmp.Insert()` inside a `with` keeps its table subscriber's edge (it exits on a
    // temporary record, which an opaque routine cannot prove), so the subscriber's write of
    // `WT Log` stays reachable. Without the gate in `table_event_edges` the answer was `no`. Nor
    // is it a `yes` (ENG-1026): the record's state is not known there, and it is temporary.
    let v = answer_on("TmpWith", "WT Log");
    assert_eq!(
        v["payload"]["result"]["answer"].as_str(),
        Some("unknown"),
        "TmpWith: {v:#}"
    );
    // The receiver's temp state is unknown under `with`: the write is found, never the `no` a
    // temporary receiver gives, and is no `yes` (ENG-1026). DoIt's write runs on the physical
    // `Phys`; DoGlobal's on the temporary global `Buf` (resolving the `with` scope as alc does,
    // ENG-143, would make them `yes` and `no`). BareWith (sol r8): a record operation in an opaque
    // routine has an unknown temp state. RefWith (sol r8): the RecordRef temp derivation no
    // longer stamps `Ref.Modify()` temporary; the opaque routine's RecordRef table is unknown.
    let v = answer("RefWith");
    assert_eq!(
        v["payload"]["result"]["answer"].as_str(),
        Some("unknown"),
        "RefWith: {v:#}"
    );
    // ENG-639/ENG-627: `Outer`'s `ClearBuffer()` sits inside `with Phys do`; Phys's table
    // procedure takes the bare name before the object's own (alc 18.0.41 probes p2/p2b,
    // /work/.al-sem/engine-notes/eng639/alc-probe/), so it runs `DeleteAll` on `Phys`.
    for routine in ["DoIt", "DoGlobal", "BareWith"] {
        let v = answer(routine);
        let r = crate::cli_prove_unknown_record::answer_or_not_known(&v["payload"]["result"]);
        assert_eq!(r, "record-not-known", "{routine}: {v:#}");
    }
}

/// ENG-145: record_types derives a RecordRef's temp state from its `GetTable`/`Open`. An alias
/// (`A := Ref`) shares the record, and `A.GetTable(Phys)` makes `Ref` physical (measured on
/// BC 28.4), so a RecordRef with an alias keeps no derived temp state. Each case has a control
/// with no alias, which stays temporary.
const TEMP_ALIAS: &str = r#"table 50420 "TA Buf"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50422 "TA Store"
{
    SingleInstance = true;

    var
        H: RecordRef;

    procedure Save(var R: RecordRef)
    begin
        H := R;
    end;

    procedure Rebind()
    var
        Phys: Record "TA Buf";
    begin
        H.GetTable(Phys);
    end;
}
// sol round 2: a global the routine never passes on, rebound through a store by a call.
codeunit 50423 "TA Glob"
{
    var
        TG2: RecordRef;

    procedure RetainedGlobalTemp()
    var
        Tmp: Record "TA Buf" temporary;
        Store: Codeunit "TA Store";
    begin
        TG2.GetTable(Tmp);
        Store.Rebind();
        TG2.Modify();
    end;
}
codeunit 50421 "TA Mgt"
{
    var
        TG: RecordRef;

    // No branching: the first derivation pass.
    procedure AliasGetTable()
    var
        Ref: RecordRef;
        A: RecordRef;
        Tmp: Record "TA Buf" temporary;
        Phys: Record "TA Buf";
    begin
        Ref.GetTable(Tmp);
        A := Ref;
        A.GetTable(Phys);
        Ref.Modify();
    end;

    procedure NoAliasGetTable()
    var
        Ref: RecordRef;
        Tmp: Record "TA Buf" temporary;
    begin
        Ref.GetTable(Tmp);
        Ref.Modify();
    end;

    // With branching: the "only ever opened temporary" pass.
    procedure AliasOpenTemp(B: Boolean)
    var
        RR: RecordRef;
        A: RecordRef;
        Phys: Record "TA Buf";
    begin
        if B then
            exit;
        RR.Open(Database::"TA Buf", true);
        A := RR;
        A.GetTable(Phys);
        RR.Insert();
    end;

    procedure NoAliasOpenTemp(B: Boolean)
    var
        RR: RecordRef;
    begin
        if B then
            exit;
        RR.Open(Database::"TA Buf", true);
        RR.Insert();
    end;

    // The same pass, the RecordRef passed on by a quoted name.
    procedure QuotedPassOpenTemp(B: Boolean)
    var
        "My RR": RecordRef;
    begin
        if B then
            exit;
        "My RR".Open(Database::"TA Buf", true);
        Rebind("My RR");
        "My RR".Insert();
    end;

    local procedure Rebind(var R: RecordRef)
    var
        Phys: Record "TA Buf";
    begin
        R.GetTable(Phys);
    end;

    // No branching, the RecordRef passed to a call that rebinds it (the orchestrator's shape).
    procedure HelperOpenTemp()
    var
        RR: RecordRef;
    begin
        RR.Open(Database::"TA Buf", true);
        Rebind(RR);
        RR.Modify();
    end;

    procedure HelperGetTable()
    var
        Ref: RecordRef;
        Tmp: Record "TA Buf" temporary;
    begin
        Ref.GetTable(Tmp);
        Rebind(Ref);
        Ref.Modify();
    end;

    // No branching, the RecordRef assigned a new one (no alias: the value is a call).
    procedure AssignedFromCall()
    var
        Ref: RecordRef;
        Tmp: Record "TA Buf" temporary;
    begin
        Ref.GetTable(Tmp);
        Ref := PhysRef();
        Ref.Modify();
    end;

    // sol on ENG-145, the temp derivation: `this.TG` passed on, two parameters a caller may
    // alias, an array slot.
    procedure ThisGlobalTemp()
    var
        Tmp: Record "TA Buf" temporary;
    begin
        TG.GetTable(Tmp);
        Rebind(this.TG);
        TG.Modify();
    end;

    procedure VictimTemp(var A: RecordRef; var B: RecordRef)
    var
        Tmp: Record "TA Buf" temporary;
        Phys: Record "TA Buf";
    begin
        A.GetTable(Tmp);
        B.GetTable(Phys);
        A.Modify();
    end;

    // sol round 2: a store elsewhere keeps the caller's record and rebinds it later.
    procedure RetainedTemp(var A: RecordRef)
    var
        Store: Codeunit "TA Store";
        Tmp: Record "TA Buf" temporary;
    begin
        A.GetTable(Tmp);
        Store.Rebind();
        A.Modify();
    end;

    procedure ArraySlotTemp()
    var
        Ref: RecordRef;
        Slot: array[1] of RecordRef;
        Tmp: Record "TA Buf" temporary;
        Phys: Record "TA Buf";
    begin
        Ref.GetTable(Tmp);
        Slot[1] := Ref;
        Slot[1].GetTable(Phys);
        Ref.Modify();
    end;

    local procedure PhysRef(): RecordRef
    var
        R: RecordRef;
        Phys: Record "TA Buf";
    begin
        R.GetTable(Phys);
        exit(R);
    end;
}
"#;

#[test]
fn a_recordref_alias_keeps_no_derived_temp_state() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"34343434-0000-4000-8000-000000000036","name":"TA","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/TA.al"), TEMP_ALIAS).unwrap();
    let answer = |routine: &str| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("prove")
            .arg(&ws)
            .args([routine, "writes-table:TA Buf", "--deterministic"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        v["payload"]["result"]["answer"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    // An alias (or a quoted pass to a call that rebinds it) may make the record physical: the
    // write is not ruled out by a temporary state.
    for routine in ["AliasGetTable", "AliasOpenTemp", "QuotedPassOpenTemp"] {
        assert_eq!(answer(routine), "unknown", "{routine}");
    }
    // The no-branching pass, the RecordRef passed to a call or assigned: the same one rule.
    for routine in ["HelperOpenTemp", "HelperGetTable", "AssignedFromCall"] {
        assert_eq!(answer(routine), "unknown", "{routine}");
    }
    // sol on ENG-145: `this.TG`, two parameters a caller may alias, an array slot.
    for routine in [
        "ThisGlobalTemp",
        "VictimTemp",
        "ArraySlotTemp",
        "RetainedTemp",
        // A global never passed on: its temp state alone decided `no` (the user-code rule).
        "RetainedGlobalTemp",
    ] {
        assert_eq!(answer(routine), "unknown", "{routine}");
    }
    // Controls: no alias, the record stays temporary.
    for routine in ["NoAliasGetTable", "NoAliasOpenTemp"] {
        assert_eq!(answer(routine), "no", "{routine}");
    }
}
