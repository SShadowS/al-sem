//! ENG-720 (CentralGauge Q-6): d10 fires only on a write that moves the record in its loop's
//! order, as measured on BC 28.4 Linux (/work/.al-sem/engine-notes/eng720/probe/RESULTS.md; to be
//! confirmed on a Windows Cronus). A field that only leaves the loop's filter is safe (S2, T2, S9);
//! a field of the key the loop walks skips rows (S3, T3: 999 of 1000; T11: the key's second
//! member). Whatever the engine cannot see keeps the old firing.
//!
//! One workspace; each routine of codeunit "K Loops" is one row. The test asserts the exact set of
//! routines d10 fires on (its finding text starts with the routine's name).

use std::collections::BTreeSet;
use std::process::Command;

const SOURCE: &str = r#"table 50800 "K Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Status; Option) { OptionMembers = Open,Closed; }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
        field(5; Amt; Integer) { }
        field(6; "Posting Date"; Date) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
        key(AmtStatus; Amt, Status) { }
        key(ByDate; "Posting Date") { }
    }

    procedure Touch()
    begin
    end;

    // The implicit `Rec`: the caller set its key (review r1, Opus P2-3).
    procedure LoopSelf()
    begin
        if FindSet(true) then
            repeat
                Note := 'x';
                Modify();
            until Next() = 0;
    end;
}
table 50801 "K Trig"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Status; Option)
        {
            OptionMembers = Open,Closed;
            trigger OnValidate()
            begin
                Amount := Amount + 1;
            end;
        }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
table 50802 "K Mod"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }

    trigger OnModify()
    begin
        Amount := Amount + 1;
    end;
}
table 50803 "K Sub"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
table 50805 "K Cond"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
#if FEATURE
        key(ByAmount; Amount, Note) { }
#endif
    }
}
table 50806 "K Chain"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Qty; Decimal)
        {
            trigger OnValidate()
            begin
                Validate(Amount, Qty * 2);
            end;
        }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
table 50807 "K Sub2"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
table 50808 "K Sys"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Status; Option) { OptionMembers = Open,Closed; }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByStatusModified; Status, SystemModifiedAt) { }
    }
}
table 50809 "K Mod2"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Status; Option) { OptionMembers = Open,Closed; }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }

    trigger OnModify()
    begin
        Status := Status::Closed;
    end;
}
codeunit 50805 "K Subscriber2"
{
    [EventSubscriber(ObjectType::Table, Database::"K Sub2", 'OnBeforeModifyEvent', '', false, false)]
    local procedure OnBeforeModifyKSub2(var Row: Record "K Sub2"; var OldRow: Record "K Sub2"; RunTrigger: Boolean)
    begin
        Row.Amount := Row.Amount + 1;
    end;
}
table 50811 "K Sub3"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
codeunit 50812 "K Subscriber3"
{
    // Writes only its xRec and a scratch record: the record being modified does not change.
    [EventSubscriber(ObjectType::Table, Database::"K Sub3", 'OnBeforeModifyEvent', '', false, false)]
    local procedure OnBeforeModifyKSub3(var Rec: Record "K Sub3"; var xRec: Record "K Sub3"; RunTrigger: Boolean)
    var
        Scratch: Record "K Sub3";
    begin
        Scratch.Amount := 1;
        xRec.Amount := 2;
    end;
}
codeunit 50804 "K Subscriber"
{
    [EventSubscriber(ObjectType::Table, Database::"K Sub", 'OnBeforeModifyEvent', '', false, false)]
    local procedure OnBeforeModifyKSub(var Rec: Record "K Sub"; var xRec: Record "K Sub"; RunTrigger: Boolean)
    begin
        Rec.Amount := Rec.Amount + 1;
    end;
}
codeunit 50810 "K Loops"
{
    var
        G: Record "K Row";

    // ---- must NOT fire ----

    // Review r1 (sol P2, Opus P3): a field read by a platform call, a by-value procedure, and a
    // read-only record method change nothing.
    procedure SafeReads()
    var
        R: Record "K Row";
    begin
        Inspect(R);
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                Message('%1 %2', R.Note, R.FieldCaption(Note));
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    local procedure Inspect(R: Record "K Row")
    begin
    end;

    // Review r2 (sol P2): a subscriber writing only xRec and a local changes nothing here.
    procedure SafeSubscriberScratch()
    var
        R: Record "K Sub3";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Triage (CDO): a `while` loop's own advance is its condition's Next; Delete is safe.
    procedure SafeWhileDelete()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            while R.Next() = 1 do
                R.Delete();
    end;

    // ENG-1078: the bound's FindSet runs once, before the loop: the body's Next is what moves it.
    procedure ForBoundFind()
    var
        R: Record "K Row";
        I: Integer;
    begin
        for I := 1 to Cap(R.FindSet(true)) do begin
            R.Note := 'x';
            R.Modify();
            R.Next();
        end;
    end;

    local procedure Cap(Found: Boolean): Integer
    begin
        if Found then
            exit(5);
    end;

    // The same loop with an extra Next in its body: rows are skipped.
    procedure WhileExtraNext()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            while R.Next() = 1 do begin
                R.Next();
                R.Delete();
            end;
    end;

    // ---- must fire: review r2 rows ----

    // A platform call that writes its argument (sol P1-1).
    procedure BuiltinVarOut()
    var
        R: Record "K Row";
        InS: InStream;
    begin
        R.SetCurrentKey(Note);
        if R.FindSet(true) then
            repeat
                UploadIntoStream('', '', '', R.Note, InS);
                R.Modify();
            until R.Next() = 0;
    end;

    // CalcSums replaces the field with its total (sol P1-3).
    procedure CalcSumsInLoop()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.CalcSums(Amount);
                R.Modify();
            until R.Next() = 0;
    end;

    // ---- must fire: review r1 rows ----

    // A global record: the key is set elsewhere (Opus P2-3).
    procedure GlobalRecord()
    begin
        if G.FindSet(true) then
            repeat
                G.Note := 'x';
                G.Modify();
            until G.Next() = 0;
    end;

    // An OnValidate that validates a key field (Opus P1-1).
    procedure ValidateChain()
    var
        R: Record "K Chain";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Validate(Qty, 1);
                R.Modify();
            until R.Next() = 0;
    end;

    // A subscriber whose record parameter is not named `Rec` (sol P1-2).
    procedure SubscriberRow()
    var
        R: Record "K Sub2";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // A key with SystemModifiedAt, which every Modify sets (sol P1-3).
    procedure SystemKey()
    var
        R: Record "K Sys";
    begin
        R.SetCurrentKey(Status);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // ModifyAll with triggers whose OnModify sets the filtered field (Opus P2-2).
    procedure ModifyAllTriggerFilter()
    var
        R: Record "K Mod2";
    begin
        R.SetRange(Status, R.Status::Open);
        if R.FindSet(true) then
            repeat
                R.ModifyAll(Note, 'y', true);
            until R.Next() = 0;
    end;

    // `R := Other` may carry filters: ModifyAll's filter fields are not known (sol P2-2).
    procedure AssignedFilters()
    var
        R: Record "K Row";
        Other: Record "K Row";
    begin
        Other.SetRange(Note, 'A');
        R := Other;
        if R.FindSet(true) then
            repeat
                R.ModifyAll(Note, 'B');
            until R.Next() = 0;
    end;

    // Init in the loop: any field may change.
    procedure InitInLoop()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R.Init();
                R.Modify();
            until R.Next() = 0;
    end;

    // The card's own example (RESULTS.md S2/S9): a field neither filtered nor in the key.
    procedure SafeCard()
    var
        R: Record "K Row";
    begin
        R.SetRange(Status, R.Status::Open);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify(true);
            until R.Next() = 0;
    end;

    // The card's "should fire" shape: the row only leaves the filter (S2, T2: safe).
    procedure SafeFiltered()
    var
        R: Record "K Row";
    begin
        R.SetRange(Status, R.Status::Open);
        if R.FindSet(true) then
            repeat
                R.Status := R.Status::Closed;
                R.Modify();
            until R.Next() = 0;
    end;

    // S9: Validate of the filtered field (no trigger code on it).
    procedure SafeValidate()
    var
        R: Record "K Row";
    begin
        R.SetRange(Status, R.Status::Open);
        if R.FindSet(true) then
            repeat
                R.Validate(Status, R.Status::Closed);
                R.Modify();
            until R.Next() = 0;
    end;

    // S4, T10: Delete of the current record.
    procedure SafeDelete()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Delete();
            until R.Next() = 0;
    end;

    // T8: ModifyAll of a plain field.
    procedure SafeModifyAllPlain()
    var
        R: Record "K Row";
    begin
        R.SetRange(Status, R.Status::Open);
        if R.FindSet(true) then
            repeat
                R.ModifyAll(Note, 'y');
            until R.Next() = 0;
    end;

    // Insert into the iterating table: d10 never fired on it, and ENG-720 keeps that (ENG-725).
    procedure SafeInsert()
    var
        R: Record "K Row";
        R2: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R2.Init();
                R2."No." := R."No." + 'X';
                R2.Insert();
            until R.Next() = 0;
    end;

    // K Mod's OnModify runs only with RunTrigger: a plain Modify() runs none of it.
    procedure SafeModNoTrigger()
    var
        R: Record "K Mod";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // ---- must fire: the watched set ----

    // CentralGauge condition 2: the filter field IS the current key (SetCurrentKey starts no key:
    // its argument is watched itself).
    procedure KeyFilterField()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey(Status);
        R.SetRange(Status, R.Status::Open);
        if R.FindSet(true) then
            repeat
                R.Status := R.Status::Closed;
                R.Modify();
            until R.Next() = 0;
    end;

    // S3/T3: a field of the current key.
    procedure KeyField()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Amount := R.Amount + 1000;
                R.Modify();
            until R.Next() = 0;
    end;

    // T11: the second member of the key SetCurrentKey(Amt) selects.
    procedure SecondMember()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey(Amt);
        if R.FindSet(true) then
            repeat
                R.Status := R.Status::Closed;
                R.Modify();
            until R.Next() = 0;
    end;

    // A quoted key field.
    procedure QuotedKeyField()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey("Posting Date");
        if R.FindSet(true) then
            repeat
                R."Posting Date" := Today();
                R.Modify();
            until R.Next() = 0;
    end;

    // S8: a primary key field, then Modify (a runtime error).
    procedure PkField()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R."No." := R."No." + 'X';
                R.Modify();
            until R.Next() = 0;
    end;

    // ---- must fire: the key is not known ----

    procedure ParamRecord(var R: Record "K Row")
    begin
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // T13: Copy carries the key.
    procedure CopyKey()
    var
        R: Record "K Row";
        Other: Record "K Row";
    begin
        Other.SetCurrentKey(Amount);
        R.Copy(Other);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // A setup call that takes the record by var.
    procedure PassedToSetup()
    var
        R: Record "K Row";
    begin
        Setup(R);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    local procedure Setup(var R: Record "K Row")
    begin
        R.SetCurrentKey(Amount);
    end;

    // The body re-reads its own record (not measured, ENG-726): keeps firing.
    procedure GetInLoop()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R.Get(R."No.");
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // A second advance in the body: keeps firing.
    procedure BodyNext()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R.Next();
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // Delete after moving the key in memory: Next() continues from the new position (S3).
    procedure DeleteAfterKeyChange()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Amount := R.Amount + 1000;
                R.Delete();
            until R.Next() = 0;
    end;

    // The whole record assigned in the loop: any field may change.
    procedure AssignWhole()
    var
        R: Record "K Row";
        Other: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R := Other;
                R.Modify();
            until R.Next() = 0;
    end;

    // A `with` routine: the engine cannot tell which record a bare field names.
    procedure WithRoutine()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                with R do
                    Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // A key some build declares otherwise (`#if`): the key the loop walks is not known.
    procedure CondKey()
    var
        R: Record "K Cond";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // ---- must fire: the changed fields are not all seen, or a trigger writes a key field ----

    // An OnValidate writing a key field by bare name (Opus r2 P2-3), the loop on a local.
    procedure ValidateTrigger()
    var
        R: Record "K Trig";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Validate(Status, R.Status::Closed);
                R.Modify();
            until R.Next() = 0;
    end;

    // OnModify writing a key field, run by Modify(true).
    procedure ModTrigger()
    var
        R: Record "K Mod";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify(true);
            until R.Next() = 0;
    end;

    // The same with a RunTrigger the engine cannot read.
    procedure ModTriggerVar(RunTriggers: Boolean)
    var
        R: Record "K Mod";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify(RunTriggers);
            until R.Next() = 0;
    end;

    // An OnBeforeModifyEvent subscriber writing a key field, under a plain Modify().
    procedure SubscriberWrites()
    var
        R: Record "K Sub";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;

    // A key field passed by var to a platform call.
    procedure EvaluateKey()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                Evaluate(R.Amount, '1');
                R.Modify();
            until R.Next() = 0;
    end;

    // A procedure of the record's table (it may change anything).
    procedure TableProcedure()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R.Touch();
                R.Modify();
            until R.Next() = 0;
    end;

    procedure ClearRec()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                Clear(R);
                R.Modify();
            until R.Next() = 0;
    end;

    // ---- must fire: the ops ----

    // S7: ModifyAll of the filtered field.
    procedure ModifyAllFiltered()
    var
        R: Record "K Row";
    begin
        R.SetRange(Status, R.Status::Open);
        if R.FindSet(true) then
            repeat
                R.ModifyAll(Status, R.Status::Closed);
            until R.Next() = 0;
    end;

    // ModifyAll of a field of the current key.
    procedure ModifyAllKey()
    var
        R: Record "K Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.ModifyAll(Amount, 0);
            until R.Next() = 0;
    end;

    // T9.
    procedure DeleteAllIn()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R.DeleteAll();
            until R.Next() = 0;
    end;

    // S6.
    procedure RenameIn()
    var
        R: Record "K Row";
    begin
        if R.FindSet(true) then
            repeat
                R.Rename(R."No." + 'X');
            until R.Next() = 0;
    end;
}
"#;

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7200720-0000-4000-8000-0000000000aa","name":"ENG720","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/k.al"), SOURCE).unwrap();
    t
}

/// Why d10 fired, from its finding text: `key` (a field of the key the loop walks), `pk` (a
/// primary-key field before `Modify`), `key?` (the key not known), `writes?` (the changed fields not
/// known), `next` (the loop also runs `Next`), `repos` (or another operation that moves the
/// record), `rename`, `deleteall`, `modifyall-filter`.
fn kind(rc: &str) -> &'static str {
    if rc.contains("a primary key field") {
        "pk"
    } else if (rc.contains("a field of the key the loop walks")
        || rc.contains("a field of a key the loop may walk"))
        && rc.contains("after changing")
    {
        "key"
    } else if rc.contains("and the loop also runs Next") {
        "next"
    } else if rc.contains("and the loop also runs") {
        "repos"
    } else if rc.contains("cannot see which key") {
        "key?"
    } else if rc.contains("cannot see which fields change") || rc.contains("but other code may") {
        "writes?"
    } else if rc.contains(" renames ") {
        "rename"
    } else if rc.contains("runs DeleteAll") {
        "deleteall"
    } else if rc.contains("a field the loop over") {
        "modifyall-filter"
    } else {
        "other"
    }
}

/// The routines of "K Loops" d10 fires on.
fn firing(ws: &std::path::Path) -> BTreeSet<String> {
    firing_why(ws).into_iter().map(|(n, _)| n).collect()
}

/// Each routine d10 fires on, with why ([`kind`]).
fn firing_why(ws: &std::path::Path) -> BTreeSet<(String, &'static str)> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(ws)
        .args([
            "--detector",
            "d10-self-modifying-loop,d10-key-unknown,d10-writes-unseen,d10-writes-unknown",
            "--format",
            "json",
            "--scope",
            "all",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let mut names = BTreeSet::new();
    let mut stack = vec![&v];
    while let Some(x) = stack.pop() {
        match x {
            serde_json::Value::Object(m) => {
                if m.get("detector")
                    .and_then(|d| d.as_str())
                    .is_some_and(|d| d.starts_with("d10-"))
                    && let Some(rc) = m.get("rootCause").and_then(|r| r.as_str())
                {
                    // ENG-871: exactly the writes whose only reason is code that is not seen.
                    let unseen = [
                        "belongs to another app)",
                        "cannot read its subscribers)",
                        "did not parse, and may run here)",
                    ];
                    assert_eq!(
                        m["detector"] == "d10-writes-unseen",
                        unseen.iter().any(|u| rc.contains(u)),
                        "{rc}"
                    );
                    // ENG-994: exactly the writes whose fields the engine cannot see.
                    assert_eq!(
                        m["detector"] == "d10-writes-unknown",
                        rc.contains("cannot see which fields change"),
                        "{rc}"
                    );
                    names.insert((
                        rc.split_whitespace().next().unwrap_or_default().to_string(),
                        kind(rc),
                    ));
                }
                stack.extend(m.values());
            }
            serde_json::Value::Array(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    names
}

/// ENG-720: the exact set of rows d10 fires on, each with why (its finding text), so a guard
/// broken into another reason fails too (a quoted field matched by text reads `key?`, not `key`).
///
/// Discrimination (2026-12-19), each break alone, each restored and passing again:
/// - only the `SetCurrentKey` arguments, not the whole selected key: fails `SecondMember`;
/// - a parameter's key read as the primary key: fails `ParamRecord`;
/// - `Copy` not ruled out: fails `CopyKey`;
/// - a call taking the record not ruled out: fails `PassedToSetup`, `EvaluateKey`,
///   `TableProcedure`, `ClearRec`;
/// - a conditional key read as known: fails `CondKey` (`key` for `key?`);
/// - the trigger and subscriber edges not read: fails `ValidateTrigger`, `ModTrigger`,
///   `ModTriggerVar`, `SubscriberWrites`;
/// - a trigger's writes read without the implicit-record ones: fails `ValidateTrigger`,
///   `ModTrigger`, `ModTriggerVar` (`SubscriberWrites` writes `Rec.Amount` explicitly);
/// - the `SetCurrentKey` arguments not watched themselves: fails `KeyFilterField`;
/// - fields matched by folded text, not the AL field key: fails `QuotedKeyField` (`key?`);
/// - `ModifyAll`'s filter test off: fails `ModifyAllFiltered`;
/// - the primary-key arm off: fails `PkField` (`key` for `pk`);
/// - a whole-record assignment not read: fails `AssignWhole`;
/// - `with` (`names_opaque`) not read: fails `WithRoutine`;
/// - the loop body's own re-read / extra advance not read: fails `GetInLoop`, `BodyNext`.
///
/// Review r1 guards (2026-12-19; two batches whose rows are disjoint, then one alone; each failed
/// exactly its rows, each restored and passing): batch A: `Modify` not adding the system fields
/// fails `SystemKey`; `R := Other` not read fails `AssignedFilters`; `Init` not read fails
/// `InitInLoop`; the other-app test off fails the dependency test's `DepPlainField`. Batch B:
/// trigger writes counted only on a record of the table's own variables fails `SubscriberRow`
/// and `SubscriberWrites`; a trigger's record operations not read fails `ValidateChain`;
/// `ModifyAll`'s trigger writes not checked against the filters fails `ModifyAllTriggerFilter`;
/// every argument read as by-`var` fails `SafeReads` (it fires). Alone: read-only record methods
/// read as changing the record fails `SafeReads`.
///
/// Review r2 guards (2026-12-19, each alone, each failing exactly its row, each restored and
/// passing): platform field arguments judged by the old `Evaluate`/`Clear` rule, not the compiler's
/// table, fails `BuiltinVarOut`; the `CalcSums` arm off fails `CalcSumsInLoop`; a subscriber's
/// writes counted on every record of the table (its `xRec`, a local) fails
/// `SafeSubscriberScratch` (it fires). The lost-code and app-above guards: the test after the
/// dependency test.
///
/// Triage fix (2026-12-19, a `while` loop's own advance; each alone, failing exactly its row,
/// restored and passing): the loop's own `while`-condition `Next` read as an extra advance fails
/// `SafeWhileDelete` (it fires); every `Next` ignored once the loop has a `while` advance fails
/// `WhileExtraNext`.
///
/// The dependency-table blind spot has its own test (below).
#[test]
fn d10_fires_only_where_the_record_moves_in_its_loop_order() {
    let t = workspace();
    let got = firing_why(t.path());
    let want: BTreeSet<(String, &str)> = [
        ("KeyFilterField", "key"),
        ("KeyField", "key"),
        ("SecondMember", "key"),
        ("QuotedKeyField", "key"),
        ("PkField", "pk"),
        ("ParamRecord", "key?"),
        ("CopyKey", "key?"),
        ("PassedToSetup", "key?"),
        ("CondKey", "key?"),
        ("DeleteAfterKeyChange", "key"),
        ("GetInLoop", "repos"),
        ("BodyNext", "next"),
        ("ForBoundFind", "next"),
        ("GlobalRecord", "key?"),
        ("LoopSelf", "key?"),
        ("ValidateChain", "writes?"),
        ("SubscriberRow", "key"),
        ("SystemKey", "key"),
        ("ModifyAllTriggerFilter", "modifyall-filter"),
        ("AssignedFilters", "key?"),
        ("InitInLoop", "writes?"),
        ("BuiltinVarOut", "key?"),
        ("CalcSumsInLoop", "key"),
        ("WhileExtraNext", "next"),
        ("AssignWhole", "writes?"),
        ("WithRoutine", "writes?"),
        ("ValidateTrigger", "key"),
        ("ModTrigger", "key"),
        ("ModTriggerVar", "key"),
        ("SubscriberWrites", "key"),
        ("EvaluateKey", "key?"),
        ("TableProcedure", "key?"),
        ("ClearRec", "key?"),
        ("ModifyAllFiltered", "modifyall-filter"),
        ("ModifyAllKey", "key"),
        ("DeleteAllIn", "deleteall"),
        ("RenameIn", "rename"),
    ]
    .into_iter()
    .map(|(n, k)| (n.to_string(), k))
    .collect();
    assert_eq!(got, want);
}

const DEP_A: &str = "e7200720-0000-4000-8000-00000000000a";
const DEP_B: &str = "e7200720-0000-4000-8000-00000000000b";

/// ENG-720 (orchestrator; review r1 sol P1-1): a blind spot fires. Source dependency A declares
/// `D Row` (keys known). A dependency table's triggers and subscribers are no edge of the model
/// (a dependency's routes are external targets; an app loaded from symbols only, such as B, which
/// depends on A and declares a codeunit, carries none), so an `OnBeforeModifyEvent` subscriber
/// that changes a key field even under a plain `Modify()` cannot be ruled out: the loop that
/// changes only a plain field of `D Row` fires, with B and without it. The same loop over a
/// workspace table does not (`SafeCard`, the main test).
///
/// Discrimination (2026-12-19, review r1): `effects_unseen`'s other-app test off fails this
/// (`DepPlainField` no longer fires); restored, passes.
#[test]
fn a_subscriber_the_engine_cannot_read_keeps_d10_firing() {
    let run = |with_b: bool| -> BTreeSet<String> {
        let t = tempfile::tempdir().unwrap();
        let ws = t.path();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let mut deps = format!(
            r#"{{"id":"{DEP_A}","name":"DepA720","publisher":"probe","version":"1.0.0.0"}}"#
        );
        if with_b {
            deps.push_str(&format!(
                r#",{{"id":"{DEP_B}","name":"DepB720","publisher":"probe","version":"1.0.0.0"}}"#
            ));
        }
        std::fs::write(
            ws.join("app.json"),
            format!(
                r#"{{"id":"e7200720-0000-4000-8000-0000000000bb","name":"ENG720b","publisher":"t","version":"1.0.0.0","dependencies":[{deps}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            ws.join("src/l.al"),
            r#"codeunit 50820 "K Dep Loops"
{
    procedure DepPlainField()
    var
        R: Record "D Row";
    begin
        R.SetCurrentKey(Amount);
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;
}
"#,
        )
        .unwrap();
        let a_symbols = format!(
            r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70720,"Name":"D Row","Fields":[{{"Id":1,"Name":"No.","TypeDefinition":{{"Name":"Code"}}}},{{"Id":3,"Name":"Amount","TypeDefinition":{{"Name":"Decimal"}}}},{{"Id":4,"Name":"Note","TypeDefinition":{{"Name":"Text"}}}}]}}],"AppId":"{DEP_A}","Name":"DepA720","Publisher":"probe","Version":"1.0.0.0"}}"#
        );
        crate::symbol_app::write_source_app(
            &ws.join(".alpackages/probe_DepA720_1.0.0.0.app"),
            DEP_A,
            "DepA720",
            "1.0.0.0",
            &a_symbols,
            &[(
                "src/DRow.Table.al",
                r#"table 70720 "D Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(3; Amount; Decimal) { }
        field(4; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
        key(ByAmount; Amount) { }
    }
}
"#,
            )],
            "",
        );
        if with_b {
            let b_symbols = format!(
                r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":70721,"Name":"B Subscriber","Methods":[]}}],"AppId":"{DEP_B}","Name":"DepB720","Publisher":"probe","Version":"1.0.0.0"}}"#
            );
            crate::symbol_app::write_source_app(
                &ws.join(".alpackages/probe_DepB720_1.0.0.0.app"),
                DEP_B,
                "DepB720",
                "1.0.0.0",
                &b_symbols,
                &[],
                &format!(
                    r#"<Dependencies><Dependency Id="{DEP_A}" Name="DepA720" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
                ),
            );
        }
        firing(ws)
    };
    let one = |s: &str| BTreeSet::from([s.to_string()]);
    assert_eq!(
        (run(false), run(true)),
        (one("DepPlainField"), one("DepPlainField")),
        "(without B, with B)"
    );
}

/// ENG-720 review r2: a workspace table's subscribers are not all seen when (a) code was lost to a
/// parse error anywhere (it may be a subscriber: sol P1-2), or (b) an app that depends on the
/// workspace is loaded from the package folder (it may subscribe: Opus P2-1). The card's safe loop
/// then fires; the control (neither) does not.
///
/// Discrimination (2026-12-19): `lost.anywhere()` off fails (a); the apps-above test off fails
/// (b); each restored, passes.
#[test]
fn a_subscriber_that_may_be_lost_or_above_keeps_d10_firing() {
    const WS_GUID: &str = "e7200720-0000-4000-8000-0000000000cc";
    const ABOVE: &str = "e7200720-0000-4000-8000-0000000000cd";
    let run = |broken: bool, above: bool| -> BTreeSet<String> {
        let t = tempfile::tempdir().unwrap();
        let ws = t.path();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            format!(
                r#"{{"id":"{WS_GUID}","name":"ENG720c","publisher":"t","version":"1.0.0.0","dependencies":[]}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            ws.join("src/l.al"),
            r#"table 50830 "C Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Note; Text[50]) { }
    }
    keys { key(PK; "No.") { Clustered = true; } }
}
codeunit 50831 "C Loops"
{
    procedure CardSafe()
    var
        R: Record "C Row";
    begin
        if R.FindSet(true) then
            repeat
                R.Note := 'x';
                R.Modify();
            until R.Next() = 0;
    end;
}
"#,
        )
        .unwrap();
        if broken {
            std::fs::write(
                ws.join("src/broken.al"),
                // A subscriber that does not parse: recovery may drop it whole, and it may run here.
                "codeunit 50832 \"C Broken\"\n{\n    [EventSubscriber(ObjectType::Table, Database::\"C Row\", 'OnBeforeModifyEvent', '', false, false)]\n    local procedure P(var Rec: Record \"C Row\")\n    begin\n        if then begin\n    end;\n}\n",
            )
            .unwrap();
        }
        if above {
            let symbols = format!(
                r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":70830,"Name":"Above Subscriber","Methods":[]}}],"AppId":"{ABOVE}","Name":"Above720","Publisher":"probe","Version":"1.0.0.0"}}"#
            );
            crate::symbol_app::write_source_app(
                &ws.join(".alpackages/probe_Above720_1.0.0.0.app"),
                ABOVE,
                "Above720",
                "1.0.0.0",
                &symbols,
                &[],
                &format!(
                    r#"<Dependencies><Dependency Id="{WS_GUID}" Name="ENG720c" Publisher="t" MinVersion="1.0.0.0" /></Dependencies>"#
                ),
            );
        }
        firing(ws)
    };
    let one = BTreeSet::from(["CardSafe".to_string()]);
    assert_eq!(
        (run(false, false), run(true, false), run(false, true)),
        (BTreeSet::new(), one.clone(), one),
        "(control, a lost parse, an app above the workspace)"
    );
}
