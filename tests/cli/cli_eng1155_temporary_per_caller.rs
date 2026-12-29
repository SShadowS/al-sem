//! ENG-1155 and ENG-1156: a subscriber that leaves first thing for a temporary record writes nothing for
//! the caller that hands over its own temporary record. That is judged per caller: not by the keyword
//! `temporary` on a parameter (a caller may hand it a stored record), and not per procedure. A second
//! condition in the guard still runs, so what it does counts for a temporary record too.

use std::path::Path;
use std::process::{Command, Output};

/// The subscribers of five tables' delete events. `Change` writes the log, commits and raises an error;
/// `Ready`, called in a guard, writes `TC Asked` and nothing else.
const TABLES: &str = r#"table 50100 "TC Log" { fields { field(1; K; Integer) { } field(2; V; Integer) { } } keys { key(PK; K) { } } }
table 50101 "TC Asked" { fields { field(1; K; Integer) { } field(2; V; Integer) { } } keys { key(PK; K) { } } }
table 50102 "TC Row" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50103 "TC Or" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50104 "TC Swap" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50105 "TC And" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50106 "TC Late" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50107 "TC Arm" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50112 "TC Arms" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50113 "TC With" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50114 "TC Value" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50115 "TC Second" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50116 "TC IfNot" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50117 "TC IfTail" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50118 "TC IfArm" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50119 "TC XRec" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50120 "TC Below" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50121 "TC Older" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50101 "TC Hears"
{
    [EventSubscriber(ObjectType::Table, Database::"TC Row", 'OnAfterDeleteEvent', '', false, false)]
    local procedure RowDeleted(var Rec: Record "TC Row") begin if Rec.IsTemporary() then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Or", 'OnAfterDeleteEvent', '', false, false)]
    local procedure OrDeleted(var Rec: Record "TC Or") begin if Rec.IsTemporary() or (not Ready()) then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Swap", 'OnAfterDeleteEvent', '', false, false)]
    local procedure SwapDeleted(var Rec: Record "TC Swap") begin if (not Ready()) or Rec.IsTemporary() then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC And", 'OnAfterDeleteEvent', '', false, false)]
    local procedure AndDeleted(var Rec: Record "TC And") begin if Rec.IsTemporary() and (not Ready()) then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Late", 'OnAfterDeleteEvent', '', false, false)]
    local procedure LateDeleted(var Rec: Record "TC Late") begin Change(); if Rec.IsTemporary() then exit; end;
    [EventSubscriber(ObjectType::Table, Database::"TC Arm", 'OnAfterDeleteEvent', '', false, false)]
    local procedure ArmDeleted(var Rec: Record "TC Arm")
    begin
#if GUARDED
        if Rec.IsTemporary() then
            exit;
#endif
        Change();
    end;
#if GUARDED
    [EventSubscriber(ObjectType::Table, Database::"TC Arms", 'OnAfterDeleteEvent', '', false, false)]
    local procedure ArmsDeleted(var Rec: Record "TC Arms") begin if Rec.IsTemporary() or (not Ready()) then exit; Change(); end;
#else
    [EventSubscriber(ObjectType::Table, Database::"TC Arms", 'OnAfterDeleteEvent', '', false, false)]
    local procedure ArmsDeleted(var Rec: Record "TC Arms") begin if Ready() then Change(); end;
#endif
    [EventSubscriber(ObjectType::Table, Database::"TC With", 'OnAfterDeleteEvent', '', false, false)]
    local procedure WithDeleted(var Rec: Record "TC With") var A: Record "TC Asked"; begin if Rec.IsTemporary() or (not Ready()) then exit; with A do Reset(); Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Value", 'OnAfterDeleteEvent', '', false, false)]
    local procedure ValueDeleted(Rec: Record "TC Value") begin if Rec.IsTemporary() or (not Ready()) then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Second", 'OnAfterDeleteEvent', '', false, false)]
    local procedure SecondDeleted(var Rec: Record "TC Second"; RunTrigger: Boolean) begin if not RunTrigger then exit; if Rec.IsTemporary() or (not Ready()) then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC IfNot", 'OnAfterDeleteEvent', '', false, false)]
    local procedure IfNotDeleted(var Rec: Record "TC IfNot")
    begin
        if
#if GUARDED
        not
#endif
        Rec.IsTemporary() or (not Ready()) then exit;
        Change();
    end;
    [EventSubscriber(ObjectType::Table, Database::"TC IfTail", 'OnAfterDeleteEvent', '', false, false)]
    local procedure IfTailDeleted(var Rec: Record "TC IfTail"; RunTrigger: Boolean)
    begin
        if (not Ready()) or (Rec.IsTemporary()
#if GUARDED
        and RunTrigger
#endif
        ) then exit;
        Change();
    end;
    [EventSubscriber(ObjectType::Table, Database::"TC IfArm", 'OnAfterDeleteEvent', '', false, false)]
    local procedure IfArmDeleted(var Rec: Record "TC IfArm"; RunTrigger: Boolean)
    begin
        if
#if GUARDED
        Rec.IsTemporary()
#else
        RunTrigger
#endif
        or (not Ready()) then exit;
        Change();
    end;
    [EventSubscriber(ObjectType::Table, Database::"TC XRec", 'OnAfterModifyEvent', '', false, false)]
    local procedure XRecModified(var Rec: Record "TC XRec"; var xRec: Record "TC XRec") begin if xRec.IsTemporary() or (not Ready()) then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Below", 'OnAfterDeleteEvent', '', false, false)]
    local procedure BelowDeleted(var Rec: Record "TC Below") begin Clean(Rec); end;
    local procedure Clean(var Line: Record "TC Below") begin if (not Ready()) or Line.IsTemporary() then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Older", 'OnAfterModifyEvent', '', false, false)]
    local procedure OlderModified(var Rec: Record "TC Older"; var xRec: Record "TC Older") begin Compare(xRec); end;
    local procedure Compare(var Was: Record "TC Older") begin if Was.IsTemporary() then exit; Change(); end;
    procedure Put() begin Change(); end;
    local procedure Ready(): Boolean var A: Record "TC Asked"; begin A.ModifyAll(V, 1); exit(true); end;
    local procedure Change() var L: Record "TC Log"; begin L.ModifyAll(V, 1); Commit(); Error('changed'); end;
}
interface "TC Face" { procedure Empty(var R: Record "TC Or"); }
codeunit 50113 "TC Impl" implements "TC Face" { procedure Empty(var R: Record "TC Or") begin R.Delete(); end; }
codeunit 50112 "TC Runner" { TableNo = "TC Row"; trigger OnRun() begin Rec.Delete(); end; }
"#;

/// `GUARD` is the one guard of the program; after it the subscriber writes, and raises an error itself.
const ONLY: &str = r#"table 50100 "TC Only" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50101 "TC Only Log" { fields { field(1; K; Integer) { } field(2; V; Integer) { } } keys { key(PK; K) { } } }
codeunit 50101 "TC Only Ask"
{
    procedure Temp() var T: Record "TC Only" temporary; begin Empty(T); end;
    procedure Stored() var S: Record "TC Only"; begin Empty(S); end;
    procedure Empty(var R: Record "TC Only") begin R.Delete(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Only", 'OnAfterDeleteEvent', '', false, false)]
    local procedure Deleted(var Rec: Record "TC Only") var L: Record "TC Only Log"; begin GUARD Change(); Error('stored'); end;
    local procedure Change() var L: Record "TC Only Log"; begin L.ModifyAll(V, 1); end;
    local procedure Ready(): Boolean begin exit(false); end;
}
"#;

/// A guard that has nothing to do with the rest. `prove` did not look at what a caller hands over in a
/// project without any guard of this kind.
const UNRELATED: &str = r#"codeunit 50110 "TC Unrelated"
{
    procedure Show(Flag: Boolean) begin if Flag then Message('x'); end;
}
"#;

/// Tables with their own `IsTemporary`: a guard that asks one proves nothing (ENG-1090), in either
/// direction (ENG-1227).
const OWN: &str = r#"table 50108 "TC Own"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    keys { key(PK; K) { } }
    procedure IsTemporary(): Boolean begin exit(false); end;
}
table 50109 "TC Own Log" { fields { field(1; K; Integer) { } field(2; V; Integer) { } } keys { key(PK; K) { } } }
table 50112 "TC Own Busy"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure IsTemporary(): Boolean var L: Record "TC Own Log"; begin L.ModifyAll(V, 1); exit(false); end;
}
codeunit 50111 "TC Own Ask"
{
    procedure BusyBeside() var S: Record "TC Own Busy"; begin S.Delete(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Own Busy", 'OnAfterDeleteEvent', '', false, false)]
    local procedure BusyDeleted(Rec: Record "TC Own Busy"; RunTrigger: Boolean) begin if Rec.IsTemporary() or not RunTrigger then exit; end;
    procedure Temp() var T: Record "TC Own" temporary; begin T.Delete(); end;
    procedure TempOr() var T: Record "TC Own" temporary; begin T.Modify(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Own", 'OnAfterDeleteEvent', '', false, false)]
    local procedure Deleted(var Rec: Record "TC Own") begin if Rec.IsTemporary() then exit; Change(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Own", 'OnAfterModifyEvent', '', false, false)]
    local procedure Modified(var Rec: Record "TC Own") begin if Rec.IsTemporary() or Ready() then exit; Change(); end;
    local procedure Ready(): Boolean begin exit(false); end;
    local procedure Change() var L: Record "TC Own Log"; begin L.ModifyAll(V, 1); end;
}
"#;

const ASK: &str = r#"codeunit 50102 "TC Ask"
{
    var OwnGlobal: Record "TC Row" temporary; Hears: Codeunit "TC Hears";

    procedure ToLocal() var T: Record "TC Row" temporary; begin EmptyLocal(T); end;
    procedure ToInternal() var T: Record "TC Row" temporary; begin EmptyInternal(T); end;
    procedure ToPublic() var T: Record "TC Row" temporary; begin EmptyPublic(T); end;
    procedure ToNoWord() var T: Record "TC Row" temporary; begin EmptyNoWord(T); end;
    procedure FromGlobal() begin EmptyPublic(OwnGlobal); end;
    procedure Twice() var T: Record "TC Row" temporary; begin Pass(T); end;
    procedure MixedTemp() var T: Record "TC Row" temporary; begin EmptyMixed(T); end;
    procedure FirstOfTwo() var T: Record "TC Row" temporary; S: Record "TC Row"; begin EmptyFirst(T, S); end;

    procedure StoredToPublic() var S: Record "TC Row"; begin EmptyPublic(S); end;
    procedure StoredToNoWord() var S: Record "TC Row"; begin EmptyNoWord(S); end;
    procedure StoredTwice() var S: Record "TC Row"; begin Pass(S); end;
    procedure MixedStored() var S: Record "TC Row"; begin EmptyMixed(S); end;
    procedure SecondOfTwo() var T: Record "TC Row" temporary; S: Record "TC Row"; begin EmptyFirst(S, T); end;
    procedure Both() var T: Record "TC Row" temporary; S: Record "TC Row"; begin EmptyPublic(T); EmptyPublic(S); end;
    procedure BothBelow() var T: Record "TC Row" temporary; begin PassBoth(T); end;

    procedure OrTemp() var T: Record "TC Or" temporary; begin T.Delete(); end;
    procedure OrPassed() var T: Record "TC Or" temporary; begin EmptyOr(T); end;
    procedure OrStored() var S: Record "TC Or"; begin S.Delete(); end;
    procedure SwapTemp() var T: Record "TC Swap" temporary; begin T.Delete(); end;
    procedure SwapStored() var S: Record "TC Swap"; begin S.Delete(); end;
    procedure AndTemp() var T: Record "TC And" temporary; begin T.Delete(); end;

    procedure LateTemp() var T: Record "TC Late" temporary; begin T.Delete(); end;
    procedure ArmTemp() var T: Record "TC Arm" temporary; begin T.Delete(); end;

    procedure ArmsTemp() var T: Record "TC Arms" temporary; begin T.Delete(); end;
    procedure WithTemp() var T: Record "TC With" temporary; begin T.Delete(); end;
    procedure ValueTemp() var T: Record "TC Value" temporary; begin T.Delete(); end;
    procedure SecondTemp() var T: Record "TC Second" temporary; begin T.Delete(true); end;
    procedure IfNotTemp() var T: Record "TC IfNot" temporary; begin T.Delete(); end;
    procedure IfTailTemp() var T: Record "TC IfTail" temporary; begin T.Delete(); end;
    procedure IfArmTemp() var T: Record "TC IfArm" temporary; begin T.Delete(); end;
    procedure XRecTemp() var T: Record "TC XRec" temporary; begin T.Modify(); end;
    procedure LoopTemp() var T: Record "TC Or" temporary; begin Loop(T, 3); end;
    procedure LoopStored() var S: Record "TC Or"; begin Loop(S, 3); end;
    procedure FiveTemp() var T: Record "TC Or" temporary; begin Five(T, true, true, true, true, true); end;
    procedure FiveStored() var S: Record "TC Or"; begin Five(S, true, true, true, true, true); end;
    procedure FaceTemp() var T: Record "TC Or" temporary; Face: Interface "TC Face"; Impl: Codeunit "TC Impl"; begin Face := Impl; Face.Empty(T); end;
    procedure FaceStored() var S: Record "TC Or"; Face: Interface "TC Face"; Impl: Codeunit "TC Impl"; begin Face := Impl; Face.Empty(S); end;
    procedure RunTemp() var T: Record "TC Row" temporary; begin Codeunit.Run(Codeunit::"TC Runner", T); end;

    procedure Loop(var T: Record "TC Or"; N: Integer) begin if N > 0 then Loop(T, N - 1); T.Delete(); end;
    procedure Five(var T: Record "TC Or"; A: Boolean; B: Boolean; C: Boolean; D: Boolean; E: Boolean)
    begin if A then if B then if C then if D then if E then T.Delete(); end;
    local procedure EmptyLocal(var T: Record "TC Row" temporary) begin T.Delete(); end;
    internal procedure EmptyInternal(var T: Record "TC Row" temporary) begin T.Delete(); end;
    procedure EmptyPublic(var T: Record "TC Row" temporary) begin T.Delete(); end;
    procedure EmptyNoWord(var T: Record "TC Row") begin T.Delete(); end;
    local procedure EmptyMixed(var T: Record "TC Row" temporary) begin T.Delete(); end;
    procedure EmptyFirst(var A: Record "TC Row"; var B: Record "TC Row") begin A.Delete(); end;
    procedure EmptyOr(var T: Record "TC Or") begin T.Delete(); end;
    procedure Pass(var T: Record "TC Row") begin EmptyNoWord(T); end;
    procedure PassBoth(var T: Record "TC Row") var S: Record "TC Row"; begin EmptyNoWord(T); EmptyNoWord(S); end;

    procedure BelowTemp() var T: Record "TC Below" temporary; begin T.Delete(); end;
    procedure BelowStored() var S: Record "TC Below"; begin S.Delete(); end;
    procedure GuardedTemp() var T: Record "TC Row" temporary; begin Guarded(T); end;
    procedure GuardedStored() var S: Record "TC Row"; begin Guarded(S); end;
    procedure GuardedEither(var T: Record "TC Row") begin Guarded(T); end;
    procedure Guarded(var T: Record "TC Row") begin if T.IsTemporary() then exit; Hears.Put(); end;
    procedure GuardedElement() var A: array[2] of Record "TC Row" temporary; begin Guarded(A[1]); end;
    procedure GuardedOneBuild()
    var
#if GUARDED
        T: Record "TC Row";
#else
        T: Record "TC Row" temporary;
#endif
    begin Guarded(T); end;
    procedure EventTemp() var T: Record "TC Row" temporary; begin OnHanded(T); end;
    [IntegrationEvent(false, false)]
    local procedure OnHanded(var R: Record "TC Row") begin end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"TC Ask", 'OnHanded', '', false, false)]
    local procedure HandedHears(var R: Record "TC Row") begin if R.IsTemporary() then exit; Hears.Put(); end;
    procedure OlderTemp() var T: Record "TC Older" temporary; begin T.Modify(); end;
    procedure CopiedOnTheWay() var T: Record "TC Row" temporary; begin OnTheWay(T); end;
    procedure CopiedForEvent() var T: Record "TC Row" temporary; begin ForEvent(T); end;
    procedure CopiedAtGuard() var T: Record "TC Row" temporary; begin AtGuard(T); end;
    procedure OnTheWay(
#if GUARDED
        var T: Record "TC Row"
#else
        T: Record "TC Row"
#endif
    ) begin Guarded(T); end;
    procedure ForEvent(
#if GUARDED
        var T: Record "TC Row"
#else
        T: Record "TC Row"
#endif
    ) begin T.Delete(); end;
    procedure AtGuard(
#if GUARDED
        var T: Record "TC Row"
#else
        T: Record "TC Row"
#endif
    ) begin if T.IsTemporary then exit; Hears.Put(); end;
    procedure ByValueTemp() var T: Record "TC Row" temporary; begin ByValue(T); end;
    procedure ByValue(T: Record "TC Row") begin if T.IsTemporary() then exit; Hears.Put(); end;
}
"#;

/// Each routine of `TC Ask`: whether `Change` runs, and whether `Ready` does.
const ROWS: [(&str, bool, bool); 57] = [
    // Its own temporary record, whoever may call the procedure and whatever its parameter says.
    ("ToLocal", false, false),
    ("ToInternal", false, false),
    ("ToPublic", false, false),
    ("ToNoWord", false, false),
    ("FromGlobal", false, false),
    ("Twice", false, false),
    ("MixedTemp", false, false),
    ("FirstOfTwo", false, false),
    // A stored record, also beside a temporary one.
    ("StoredToPublic", true, false),
    ("StoredToNoWord", true, false),
    ("StoredTwice", true, false),
    ("MixedStored", true, false),
    ("SecondOfTwo", true, false),
    ("Both", true, false),
    ("BothBelow", true, false),
    // Asked about itself (`OPEN`).
    ("EmptyInternal", true, false),
    ("EmptyPublic", true, false),
    ("EmptyNoWord", true, false),
    ("Pass", true, false),
    // The guard's second condition runs; what follows the guard does not.
    ("OrTemp", false, true),
    ("OrPassed", false, true),
    ("SwapTemp", false, true),
    ("OrStored", true, true),
    ("SwapStored", true, true),
    // With `and` the subscriber may go on.
    ("AndTemp", true, true),
    // No guard first thing, a guard in one `#if` arm only.
    ("LateTemp", true, false),
    ("ArmTemp", true, false),
    // The guard stands in one of two `#if` versions of the subscriber, beside a `with`, or asks a `Rec`
    // that is not `var`: it proves nothing.
    ("ArmsTemp", true, true),
    ("WithTemp", true, true),
    ("ValueTemp", true, true),
    // An `#if` inside the guard's condition, and a guard that asks `xRec`: neither proves anything.
    ("IfNotTemp", true, true),
    ("IfTailTemp", true, true),
    ("IfArmTemp", true, true),
    ("XRecTemp", true, true),
    // After another exit, through a recursive procedure, behind five conditions.
    ("SecondTemp", false, true),
    ("LoopTemp", false, true),
    ("LoopStored", true, true),
    ("FiveTemp", false, true),
    ("FiveStored", true, true),
    ("FaceTemp", false, true),
    ("FaceStored", true, true),
    // Asked about itself, with a second condition (`OPEN`).
    ("EmptyOr", true, true),
    // What a run hands to its codeunit is not followed (`OPEN`).
    ("RunTemp", true, false),
    // ENG-1227: the guard stands in a procedure that the subscriber calls, or that the routine does.
    ("BelowTemp", false, true),
    ("BelowStored", true, true),
    ("GuardedTemp", false, false),
    // The only raise of a local event hands over a temporary record: the subscriber's is known to be one.
    ("EventTemp", false, false),
    ("GuardedStored", true, false),
    ("GuardedEither", true, false),
    // An array's element, and a record that only one build declares `temporary` (`OPEN`).
    ("GuardedElement", true, false),
    ("GuardedOneBuild", true, false),
    // `xRec` given to a guarded procedure: it is as temporary as `Rec`, but al-sem doesn't use that yet (`OPEN`).
    ("OlderTemp", true, false),
    // One build takes the record by value, a stored copy: on the way, at the event, at the guard.
    ("CopiedOnTheWay", true, false),
    ("CopiedForEvent", true, false),
    ("CopiedAtGuard", true, false),
    // Asked about itself, its caller may hand it a stored record. One it gets by value may be a stored
    // copy.
    ("Guarded", true, false),
    ("ByValueTemp", true, false),
];

/// Nobody says whether the record is temporary: asked about themselves, their caller may hand over
/// either, whatever the keyword says. `prove` says `unknown` for `Change`, and the effect counts.
const OPEN: [&str; 10] = [
    "EmptyInternal",
    "EmptyPublic",
    "EmptyNoWord",
    "EmptyOr",
    "Pass",
    "RunTemp",
    "GuardedEither",
    "GuardedElement",
    "GuardedOneBuild",
    "OlderTemp",
];

/// The call that hands the record to a parameter that one build copies is not decided, so nothing behind it
/// is sure: `prove` says `unknown` for all of it.
const OPENED: [&str; 3] = ["CopiedOnTheWay", "CopiedForEvent", "CopiedAtGuard"];

fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let app = r#"{"id":"11550000-0000-4000-8000-000000000001","name":"TC","publisher":"probe","version":"1.0.0.0","runtime":"13.0"}"#;
    std::fs::write(t.path().join("app.json"), app).unwrap();
    for (name, text) in files {
        std::fs::write(t.path().join(name), text).unwrap();
    }
    t
}

fn alsem(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem")
}

/// The answers to `asks`, each the arguments of one command, over one build.
fn batch(ws: &Path, asks: &[Vec<&str>]) -> Vec<String> {
    let jobs: Vec<_> = asks
        .iter()
        .map(|argv| serde_json::json!({ "argv": argv }))
        .collect();
    let manifest = ws.join("jobs.json");
    std::fs::write(&manifest, serde_json::json!({ "jobs": jobs }).to_string()).unwrap();
    let out_dir = tempfile::tempdir().unwrap();
    let dir = out_dir.path().to_str().unwrap();
    let run = alsem(&["batch", manifest.to_str().unwrap(), "--out-dir", dir]);
    let read = |i| std::fs::read_to_string(out_dir.path().join(format!("0.{i}.stdout")));
    (0..asks.len())
        .map(|i| read(i).unwrap_or_else(|e| panic!("{e}: {run:?}")))
        .collect()
}

/// The project of [`ROWS`], with `more`.
fn rows_project(more: &str) -> tempfile::TempDir {
    project(&[("Tables.al", TABLES), ("Ask.al", ASK), ("More.al", more)])
}

#[test]
fn prove_asks_what_this_caller_hands_over() {
    prove_rows("");
}

#[test]
fn prove_asks_what_this_caller_hands_over_beside_another_guard() {
    prove_rows(UNRELATED);
}

/// Every row whose answer isn't the one in [`ROWS`], per question.
fn prove_rows(more: &str) {
    let t = rows_project(more);
    let ws = t.path().to_str().unwrap();
    let questions: [(&[&str], bool); 4] = [
        (&["writes-table:TC Log"], true),
        (&["may-commit"], true),
        (&["throws-error", "--op", "Error"], true),
        (&["writes-table:TC Asked"], false),
    ];
    let names = ROWS.map(|(r, ..)| format!("TC Ask.{r}"));
    let mut asks = Vec::new();
    let mut want = Vec::new();
    for (name, (row, change, ready)) in names.iter().zip(ROWS) {
        for (question, of_change) in questions {
            let mut argv = vec!["prove", ws, name];
            argv.extend(question);
            argv.extend(["--format", "json"]);
            asks.push(argv);
            let answer = match if of_change { change } else { ready } {
                _ if OPENED.contains(&row) => "unknown",
                // Another app may bring an implementation that does anything.
                false if of_change && row == "FaceTemp" => "unknown",
                false => "no",
                true if of_change && OPEN.contains(&row) => "unknown",
                true => "yes",
            };
            want.push((name, question, answer));
        }
    }
    let mut wrong = Vec::new();
    for ((name, question, want), out) in want.into_iter().zip(batch(t.path(), &asks)) {
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
        let got = v["payload"]["result"]["answer"].as_str();
        if got != Some(want) {
            wrong.push(format!("{name} {question:?}: {got:?}, not {want}"));
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// Measured on BC 28.4: only a `var` parameter of a table event's subscriber is the raising record. Without
/// `var` it is a copy that is NOT temporary, and what the subscriber writes with it goes to the database.
#[test]
fn a_subscriber_without_var_gets_a_stored_copy() {
    const HEARS: &str = r#"table 50130 "TC Copied" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50131 "TC Handed" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50132 "TC Copy Hears"
{
    [EventSubscriber(ObjectType::Table, Database::"TC Copied", 'OnAfterModifyEvent', '', false, false)]
    local procedure CopiedModified(Rec: Record "TC Copied") begin if Rec.IsTemporary() then exit; Rec.K := 7; Rec.Insert(); Commit(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Handed", 'OnAfterModifyEvent', '', false, false)]
    local procedure HandedModified(var Rec: Record "TC Handed") begin if Rec.IsTemporary() then exit; Rec.K := 7; Rec.Insert(); Commit(); end;
}
codeunit 50133 "TC Copy Ask"
{
    procedure Copied() var T: Record "TC Copied" temporary; begin T.Modify(); end;
    procedure CopiedBelow() var T: Record "TC Copied" temporary; begin ChangeCopied(T); end;
    procedure ChangeCopied(var R: Record "TC Copied") begin R.Modify(); end;
    procedure Handed() var T: Record "TC Handed" temporary; begin T.Modify(); end;
    procedure HandedBelow() var T: Record "TC Handed" temporary; begin ChangeHanded(T); end;
    procedure ChangeHanded(var R: Record "TC Handed") begin R.Modify(); end;
}
"#;
    let t = project(&[("Hears.al", HEARS)]);
    let ws = t.path().to_str().unwrap();
    let mut asks = Vec::new();
    let mut want = Vec::new();
    for (routine, table, answer) in [
        ("TC Copy Ask.Copied", "writes-table:TC Copied", "yes"),
        ("TC Copy Ask.CopiedBelow", "writes-table:TC Copied", "yes"),
        ("TC Copy Ask.Handed", "writes-table:TC Handed", "no"),
        ("TC Copy Ask.HandedBelow", "writes-table:TC Handed", "no"),
    ] {
        for question in [table, "may-commit"] {
            asks.push(vec!["prove", ws, routine, question, "--format", "json"]);
            want.push((routine, question, answer));
        }
    }
    let mut wrong = Vec::new();
    for ((routine, question, want), out) in want.into_iter().zip(batch(t.path(), &asks)) {
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
        let got = v["payload"]["result"]["answer"].as_str();
        if got != Some(want) {
            wrong.push(format!("{routine} {question}: {got:?}, not {want}"));
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn the_only_guard_of_a_program_is_read() {
    let guards = [
        "if Rec.IsTemporary() or Ready() then exit;",
        // The first guard's own rule reads this one, beside a `with` too; the other one's does not.
        "if Rec.IsTemporary() then exit; with L do Reset();",
    ];
    for guard in guards {
        let t = project(&[("Only.al", &ONLY.replace("GUARD", guard))]);
        let ws = t.path().to_str().unwrap();
        let questions = [
            &["writes-table:TC Only Log"][..],
            &["throws-error", "--op", "Error"],
        ];
        let mut asks = Vec::new();
        for question in questions {
            for routine in ["TC Only Ask.Temp", "TC Only Ask.Stored"] {
                let argv = [&["prove", ws, routine], question, &["--format", "json"]];
                asks.push(argv.concat());
            }
        }
        for (out, want) in batch(t.path(), &asks)
            .iter()
            .zip(["no", "yes", "no", "yes"])
        {
            let v: serde_json::Value = serde_json::from_str(out).unwrap_or_default();
            assert_eq!(v["payload"]["result"]["answer"], want, "{guard} {out}");
        }
    }
}

/// A program whose only guard stands in a plain procedure, with no event at all.
#[test]
fn the_guard_of_a_plain_procedure_is_read_and_named() {
    let source = r#"table 50100 "TC Plain" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50101 "TC Plain Ask"
{
    procedure Temp() var T: Record "TC Plain" temporary; begin Guarded(T); end;
    procedure Stored() var S: Record "TC Plain"; begin Guarded(S); end;
    procedure Either(var R: Record "TC Plain") begin Guarded(R); end;
    procedure Guarded(var R: Record "TC Plain") begin if R.IsTemporary() then exit; Commit(); end;
}
"#;
    let t = project(&[("Plain.al", source)]);
    let ws = t.path().to_str().unwrap();
    let names = ["Temp", "Stored", "Either"].map(|r| format!("TC Plain Ask.{r}"));
    let ask = |name| vec!["prove", ws, name, "may-commit", "--format", "json"];
    let asks: Vec<_> = names.iter().map(|n| ask(n.as_str())).collect();
    let results: Vec<serde_json::Value> = batch(t.path(), &asks)
        .iter()
        .map(|out| {
            serde_json::from_str::<serde_json::Value>(out).unwrap()["payload"]["result"].clone()
        })
        .collect();
    let answers: Vec<_> = results
        .iter()
        .map(|r| r["answer"].as_str().unwrap())
        .collect();
    assert_eq!(answers, ["no", "yes", "unknown"]);
    let reason = results[2]["blockedBy"].to_string();
    assert!(
        reason.contains("Guarded leaves first for a temporary record"),
        "{reason}"
    );
}

/// ENG-1247: the reason of an `unknown` is true of the code: who checks the record, and what is open.
#[test]
fn the_reason_names_the_check_that_is_there() {
    let source = r#"table 50100 "TC Sent" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50101 "TC Some" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50101 "TC Sends"
{
    procedure Asks(var R: Record "TC Sent") begin if R.IsTemporary() then exit; Guarded(R); end;
    procedure Raises(var R: Record "TC Sent") begin if R.IsTemporary() then exit; R.Delete(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Sent", 'OnAfterInsertEvent', '', false, false)]
    local procedure Inserted(var Rec: Record "TC Sent") begin if Rec.IsTemporary() then exit; Guarded(Rec); end;
    procedure Real() var S: Record "TC Sent"; begin Sent(S); end;
    local procedure Sent(var R: Record "TC Sent") begin if R.IsTemporary() then exit; Guarded(R); end;
    procedure InHelper(var R: Record "TC Sent") begin if not IsKept(R) then exit; Guarded(R); end;
    local procedure IsKept(var R: Record "TC Sent"): Boolean begin if R.IsTemporary() then exit(false); exit(true); end;
    procedure Passes(var R: Record "TC Sent") begin Guarded(R); end;
    procedure PassesOn(var R: Record "TC Sent") begin Asks(R); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Sent", 'OnAfterModifyEvent', '', false, false)]
    local procedure Modified(var Rec: Record "TC Sent") begin Guarded(Rec); end;
    procedure RaisesOnly(var R: Record "TC Sent") begin R.Delete(); end;
    procedure Twice(var R: Record "TC Sent") begin Guarded(R); if R.IsTemporary() then exit; Guarded(R); end;
    procedure InExit(var R: Record "TC Sent") begin if Stops(R) then exit; if R.IsTemporary() then exit; R.Next(); end;
    local procedure Stops(var R: Record "TC Sent"): Boolean begin if R.IsTemporary() then exit(false); Commit(); end;
    procedure Late(var R: Record "TC Sent") begin Guarded(R); if R.IsTemporary() then exit; end;
    procedure LateRaise(var R: Record "TC Sent") begin R.Delete(); if R.IsTemporary() then exit; end;
    procedure Another(var Q: Record "TC Sent"; var R: Record "TC Sent") begin if Q.IsTemporary() then exit; Guarded(R); end;
    procedure Some(var S: Record "TC Some") begin if S.IsTemporary() then exit; S.Delete(); end;
    procedure Temp() var T: Record "TC Sent" temporary; begin Asks(T); end;
    procedure Guarded(var R: Record "TC Sent") begin if R.IsTemporary() then exit; Commit(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Sent", 'OnAfterDeleteEvent', '', false, false)]
    local procedure Deleted(var Rec: Record "TC Sent") begin if Rec.IsTemporary() then exit; Commit(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Sent", 'OnAfterDeleteEvent', '', false, false)]
    local procedure SecondDeleted(var Rec: Record "TC Sent") begin if Rec.IsTemporary() then exit; Commit(); end;
    procedure Middle(var R: Record "TC Sent") begin if R.IsTemporary() then exit; Passes(R); end;
    procedure SomeTemp() var T: Record "TC Some" temporary; begin T.Delete(); end;
#if GUARDED
    [EventSubscriber(ObjectType::Table, Database::"TC Some", 'OnAfterDeleteEvent', '', false, false)]
    local procedure SomeDeleted(var Rec: Record "TC Some") begin if Rec.IsTemporary() then exit; Commit(); end;
#else
    [EventSubscriber(ObjectType::Table, Database::"TC Some", 'OnAfterDeleteEvent', '', false, false)]
    local procedure SomeDeleted(var Rec: Record "TC Some") begin Commit(); end;
#endif
    procedure Copied(var C: Record "TC Copied") begin if C.IsTemporary() then exit; C.Delete(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Copied", 'OnAfterDeleteEvent', '', false, false)]
    local procedure CopyDeleted(Rec: Record "TC Copied" temporary) begin if Rec.IsTemporary() then exit; Commit(); end;
    procedure Asked(var O: Record "TC Asked Own") begin O.Delete(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Asked Own", 'OnAfterDeleteEvent', '', false, false)]
    local procedure OwnDeleted(var Rec: Record "TC Asked Own") begin if Rec.IsTemporary() then exit; Commit(); end;
}
table 50103 "TC Copied" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50102 "TC Asked Own"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure IsTemporary(): Boolean begin exit(false); end;
}
"#;
    let t = project(&[("Sends.al", source)]);
    let ws = t.path().to_str().unwrap();
    let handed = |from: &str| {
        format!(
            "only if the record that {from} hands to Guarded is not temporary, and al-sem cannot tell"
        )
    };
    let own = |name: &str| {
        format!(
            "only if {name} is given a record that is not temporary, and al-sem does not work out"
        )
    };
    let raised = |r: &str| format!("only if R in {r} is not temporary, and al-sem cannot tell");
    let leaves = |s: &str| format!("only if {s} does not leave at once");
    let want = [
        // Its own check.
        ("Asks", "unknown", own("Asks")),
        // One reason per subscriber, so each names its own.
        (
            "Raises",
            "unknown",
            format!("through SecondDeleted {}", own("Raises")),
        ),
        ("Inserted", "unknown", own("Inserted")),
        // `Real` hands it a stored record, so the reason may not say that nobody does.
        ("Sent", "unknown", own("Sent")),
        // The check stands in a helper: it isn't the procedure's own.
        ("InHelper", "unknown", handed("InHelper")),
        // No check, or none of this record before the call.
        ("Passes", "unknown", handed("Passes")),
        (
            "PassesOn",
            "unknown",
            "only if the record that PassesOn hands to Asks is not".into(),
        ),
        ("Modified", "unknown", handed("Modified")),
        ("Middle", "unknown", handed("Passes")),
        ("RaisesOnly", "unknown", raised("RaisesOnly")),
        (
            "InExit",
            "unknown",
            "only if the record that InExit hands to Stops is not".into(),
        ),
        ("Late", "unknown", handed("Late")),
        // Of its two calls, the first one is named.
        ("Twice", "unknown", handed("Twice")),
        ("LateRaise", "unknown", raised("LateRaise")),
        ("Another", "unknown", handed("Another")),
        // Past its own check no build of `SomeDeleted` leaves.
        ("Some", "unknown", own("Some")),
        // What is open is which build this is, not the record.
        ("SomeTemp", "unknown", leaves("SomeDeleted")),
        // Whether a copy declared `temporary` is temporary was never measured, for a stored record either.
        ("Copied", "unknown", leaves("CopyDeleted")),
        // Or what the table's own `IsTemporary` answers.
        ("Asked", "unknown", leaves("OwnDeleted")),
        ("Real", "yes", String::new()),
        ("Temp", "no", String::new()),
    ];
    let names = want.each_ref().map(|(r, ..)| format!("TC Sends.{r}"));
    let ask = |name| vec!["prove", ws, name, "may-commit", "--format", "json"];
    let asks: Vec<_> = names.iter().map(|n| ask(n.as_str())).collect();
    let mut wrong = Vec::new();
    for ((routine, want, says), out) in want.iter().zip(batch(t.path(), &asks)) {
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
        let result = &v["payload"]["result"];
        let reason = result["blockedBy"].to_string();
        let names_own = reason.contains(&own(routine));
        if result["answer"] != *want
            || !reason.contains(says)
            || names_own != says.contains(&own(routine))
        {
            wrong.push(format!("{routine}: {}: {reason}", result["answer"]));
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_table_with_its_own_is_temporary_proves_nothing() {
    let t = project(&[("Own.al", OWN), ("More.al", UNRELATED)]);
    let ws = t.path().to_str().unwrap();
    let ask = |routine| {
        let question = "writes-table:TC Own Log";
        vec!["prove", ws, routine, question, "--format", "json"]
    };
    let asks = [
        ask("TC Own Ask.Temp"),
        ask("TC Own Ask.TempOr"),
        ask("TC Own Ask.BusyBeside"),
    ];
    let answers = batch(t.path(), &asks).into_iter().map(|out| {
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
        v["payload"]["result"]["answer"].to_string()
    });
    // `TempOr`: a condition like any other, so what is behind it can run. `BusyBeside`: the own procedure
    // itself writes before the subscriber leaves for `RunTrigger`, so a `no` would be wrong.
    let want = ["\"unknown\"", "\"yes\"", "\"unknown\""];
    assert_eq!(answers.collect::<Vec<_>>(), want);
}

#[test]
fn the_effect_lists_name_what_this_caller_can_write() {
    effect_rows("");
}

#[test]
fn the_effect_lists_name_what_this_caller_can_write_beside_another_guard() {
    effect_rows(UNRELATED);
}

/// A call that is not decided, as one build copies the record (ENG-1227), still counts where one that may
/// happen does: `policy check` doesn't pass, and `impact` and `tests` list who makes it.
#[test]
fn an_undecided_handover_is_not_passed_over() {
    let program = |record: &str| {
        format!(
            r#"table 50140 "TC Slip" {{ fields {{ field(1; K; Integer) {{ }} }} keys {{ key(PK; K) {{ }} }} }}
codeunit 50141 "TC Slips"
{{
    [IntegrationEvent(false, false)] procedure OnTold() begin end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"TC Slips", 'OnTold', '', false, false)]
    local procedure Told() begin HandsOver(); end;
    procedure HandsOver() var T: Record "TC Slip"{record}; begin Fill(T); end;
    procedure Fill(
#if not X
        var T: Record "TC Slip"
#else
        T: Record "TC Slip"
#endif
    ) var N: Record "TC Note"; begin T.Insert(); N.Insert(); Commit(); end;
}}
table 50143 "TC Note" {{ fields {{ field(1; K; Integer) {{ }} }} keys {{ key(PK; K) {{ }} }} }}
codeunit 50142 "TC Slip Tests" {{ Subtype = Test; [Test] procedure TellsOf() var C: Codeunit "TC Slips"; begin C.HandsOver(); end; }}
"#
        )
    };
    let list = "#if not X\n        var T: Record \"TC Slip\"\n#else\n        T: Record \"TC Slip\"\n#endif";
    // The third: only the `#if` makes the answers undecided.
    for (record, varies, kind) in [
        (" temporary", true, "/unknown/"),
        ("", true, "/match/"),
        (" temporary", false, "/match/"),
    ] {
        let mut code = program(record);
        assert_eq!(code.matches(list).count(), 1);
        if !varies {
            code = code.replace(list, "var T: Record \"TC Slip\"");
        }
        let t = project(&[("Slips.al", &code)]);
        let ws = t.path().to_str().unwrap();
        let out = alsem(&["policy", "check", ws, "--format", "json"]);
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let ids: Vec<_> = (v["findings"].as_array().unwrap().iter())
            .filter_map(|f| f["id"].as_str())
            .filter(|id| id.contains("no-commit-in-event-subscribers"))
            .collect();
        assert!(
            ids.len() == 1 && ids[0].contains(kind),
            "{record}: {ids:?}, not {kind}"
        );
        // d45 names what surely is written behind an event: nothing of an undecided call.
        let d45 = "d45-event-transitive-table-exposure";
        let out = alsem(&["analyze", ws, "--detector", d45, "--format", "json"]);
        let named = String::from_utf8_lossy(&out.stdout).contains("/table/50143");
        assert_eq!(named, kind == "/match/", "{record}, d45: {out:?}");
        let fill = "TC Slips.Fill";
        let impact = alsem(&["impact", "--routine", fill, "--format=json", "--", ws]);
        let tests = alsem(&["tests", ws, "--routine", fill, "--format", "json"]);
        for (what, out, name) in [("impact", impact, "HandsOver"), ("tests", tests, "TellsOf")] {
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.contains(name), "{record}, {what}: {out:?}");
        }
    }
}

/// The same for a table event (ENG-1227): its subscriber gets a copy of the record in one build. No
/// reader may take it for one that doesn't run. A stored record keeps every certain answer.
#[test]
fn an_undecided_table_event_is_not_passed_over() {
    let program = |record: &str, hears: &str, first: &str| {
        format!(
            r#"table 50140 "TC Slip" {{ fields {{ field(1; K; Integer) {{ }} }} keys {{ key(PK; K) {{ }} }} trigger OnDelete() var C: Codeunit "TC Slips"; begin C.Target(); end; }}
table 50143 "TC Note" {{ fields {{ field(1; K; Integer) {{ }} }} keys {{ key(PK; K) {{ }} }} }}
codeunit 50141 "TC Slips"
{{
    [IntegrationEvent(false, false)] procedure OnTold() begin end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"TC Slips", 'OnTold', '', false, false)]
    local procedure Told() begin HandsOver(); end;
    procedure HandsOver() var T: Record "TC Slip"{record}; N: Record "TC Note"; H: HttpClient; R: HttpResponseMessage; begin {first} T.Delete(true); H.Get('x', R); if Confirm('Go?') then; end;
    procedure Target() begin end;
    procedure Below() begin end;
    [EventSubscriber(ObjectType::Table, Database::"TC Slip", 'OnBeforeDeleteEvent', '', false, false)]
    local procedure Hears(
#if not X
        var Rec: Record "TC Slip"
#else
        Rec: Record "TC Slip"
#endif
    ) var N: Record "TC Note"; begin {hears} end;
}}
codeunit 50142 "TC Slip Tests" {{ Subtype = Test; [Test] procedure TellsOf() var C: Codeunit "TC Slips"; begin C.HandsOver(); end; }}
codeunit 50144 "TC Lets" {{ procedure Lets(var P: Record "TC Slip") begin P.Delete(true); end; }}
"#
        )
    };
    let json = |args: &[&str]| -> serde_json::Value {
        let out = alsem(args);
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{args:?}: {e}: {out:?}"))
    };
    let mut wrong = Vec::new();
    let mut check = |what: &str, got: String, want: &str| {
        if got != want {
            wrong.push(format!("{what}: {got}, not {want}"));
        }
    };
    // The third: only the `#if` makes the answers undecided. With `var` in every build they are firm.
    let list = "#if not X\n        var Rec: Record \"TC Slip\"\n#else\n        Rec: Record \"TC Slip\"\n#endif";
    for (record, varies, sure) in [
        (" temporary", true, false),
        ("", true, true),
        (" temporary", false, true),
    ] {
        let program = |hears: &str, first: &str| {
            let code = program(record, hears, first);
            assert_eq!(code.matches(list).count(), 1);
            if varies {
                return code;
            }
            code.replace(list, "var Rec: Record \"TC Slip\"")
        };
        let at = |what: &str| format!("{what}, record{record}, #if {varies}");
        // The subscriber runs before the trigger that calls `Target`, inside the stored record's own delete.
        // Without the event nobody raises and without `Lets`: each alone makes the answer `unknown`.
        for (what, hears, temporary) in [
            ("its own record", "Rec.Modify();", "\"unknown\""),
            ("another table", "N.Insert();", "\"unknown\""),
            ("nothing", "Below();", "\"no\""),
        ] {
            // Known to be wrong without `#if`: a subscriber's write of a temporary `Rec` counts as stored.
            if !varies && what == "its own record" {
                continue;
            }
            let code: String = (program(hears, "").lines())
                .filter(|l| {
                    ["OnTold", "procedure Told()", "TC Lets"]
                        .iter()
                        .all(|other| !l.contains(other))
                })
                .map(|l| format!("{l}\n"))
                .collect();
            let t = project(&[
                ("Slips.al", &code),
                ("roots.config.json", r#"{"version":1,"roots":[]}"#),
            ]);
            let ws = t.path().to_str().unwrap();
            let v = json(&[
                "prove",
                ws,
                "TC Slips.Target",
                "callers-have-pending-writes",
                "--no-dependents",
                "--format",
                "json",
            ]);
            // One that writes nothing leaves the temporary record's delete, which writes nothing either.
            let nothing = !record.is_empty() && what == "nothing";
            let want = if sure && !nothing {
                "\"yes\""
            } else {
                temporary
            };
            let got = v["payload"]["result"]["answer"].to_string();
            check(&at(&format!("prove, it writes {what}")), got, want);
        }

        let hears = "Rec.Modify(); Below(); Commit();";
        let t = project(&[("Slips.al", &program(hears, "N.Insert();"))]);
        let ws = t.path().to_str().unwrap();
        // `Hears` is a subscriber that commits for certain; `Told` gets there by the event only.
        let v = json(&["policy", "check", ws, "--format", "json"]);
        let mut kinds: Vec<&str> = (v["findings"].as_array().unwrap().iter())
            .filter_map(|f| f["id"].as_str())
            .filter(|id| id.contains("no-commit-in-event-subscribers"))
            .filter_map(|id| id.split('/').nth(1))
            .collect();
        kinds.sort_unstable();
        let want = if sure { "match match" } else { "match unknown" };
        check(&at("policy check"), kinds.join(" "), want);

        let hears = "TC Slips.Hears";
        let v = json(&["digest", ws, "--routine", hears, "--format", "json"]);
        let effects = v["payload"]["effects"].as_object().unwrap();
        let spans: Vec<&str> = (effects.values())
            .filter(|e| e["type"] == "COMMIT")
            .filter_map(|e| e["transactionContext"].as_str())
            .collect();
        let want = if sure {
            "span-has-known-writes"
        } else {
            "unknown"
        };
        check(&at("digest, the commit"), spans.join(" "), want);

        let slip = ["--table", "TC Slip", "--from", hears, "--direction", "up"];
        let all = ["--all", "--format", "json"];
        let up = json(&[&["query", "touches", ws][..], &slip, &all].concat());
        let shown = up.to_string().contains("HandsOver");
        check(&at("query touches, up"), shown.to_string(), "true");

        let below = ["--routine", "TC Slips.Below", "--tests"];
        let v = json(&[&["digest", ws][..], &below, &["--format", "json"]].concat());
        let block = v["payload"]["testCoverage"].to_string();
        let missed = block.contains("no-path");
        check(&at("digest --tests"), missed.to_string(), "false");

        // The call to the web and the box after the event: the subscriber's Commit may have ended what was
        // written. The delete of a stored record is a write after it. An undecided subscriber without a Commit
        // hides the finding too: one that is given up. What is written after the event stays open.
        let quiet = project(&[("Slips.al", &program("Below();", "N.Insert();"))]);
        let (before, after) = ("N.Insert(); T.Delete(true);", "T.Delete(true); N.Insert();");
        let code = program("Commit();", "N.Insert();");
        assert_eq!(code.matches(before).count(), 1);
        let later = project(&[("Slips.al", &code.replace(before, after))]);
        for (what, ws, sure) in [
            ("a commit", ws, sure),
            ("no commit", quiet.path().to_str().unwrap(), sure),
            ("written after it", later.path().to_str().unwrap(), true),
        ] {
            // Known to be wrong without `#if`: found although the subscriber surely commits.
            if !varies && what == "a commit" {
                continue;
            }
            for d in ["d47-io-unsafe-txn", "d49-uncommitted-write-before-ui"] {
                let v = json(&["analyze", ws, "--detector", d, "--format", "json"]);
                let found = !v["payload"]["findings"].as_array().unwrap().is_empty();
                check(
                    &at(&format!("{d}, {what}")),
                    found.to_string(),
                    &sure.to_string(),
                );
            }
        }
        let out = alsem(&[
            "digest",
            ws,
            "--routine",
            "TC Lets.Lets",
            "--detail",
            "--format",
            "human",
        ]);
        let text = String::from_utf8_lossy(&out.stdout);
        let told = text.contains("; table-event subscribers: 1 not followed");
        check(
            &at("digest, who runs"),
            told.to_string(),
            &varies.to_string(),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-1227: `Go` deletes a temporary record, and some build hands the subscriber a copy of it, so the event
/// is open. `policy check` still sees what the subscriber does, by the step that `Go` or its caller takes
/// (`capability.via`), and `alsem diff` doesn't call the right on "TC Seen" gone for certain. "Unknown" is the
/// price of an open event, not Business Central's answer: here every build runs the subscriber. The controls:
/// `var` in every build, and a subscriber that really no longer writes.
///
/// DISCRIMINATION: with "call" for an event's step, `event-own` and `event-below` pass and `call-own` has two
/// unknown; with the fact's own `via` instead of the step's, `event-below` passes. Without
/// `insert_events_by_build`, `Go` and `Outer` lose the right with no word on the coverage.
#[test]
fn an_undecided_table_event_is_read_by_policy_and_diff() {
    let varies =
        "\n#if not X\nvar Rec: Record \"TC Slip\"\n#else\nRec: Record \"TC Slip\"\n#endif\n";
    let every = "var Rec: Record \"TC Slip\"";
    let side = |list: &str, writes: &str| {
        let code = format!(
            r#"table 50140 "TC Slip" {{ fields {{ field(1; K; Integer) {{ }} }} keys {{ key(PK; K) {{ }} }} }}
table 50143 "TC Seen" {{ fields {{ field(1; K; Integer) {{ }} }} keys {{ key(PK; K) {{ }} }} }}
table 50144 "TC Deep" {{ fields {{ field(1; K; Integer) {{ }} }} keys {{ key(PK; K) {{ }} }} }}
codeunit 50141 "TC Slips"
{{
    procedure Outer() begin Go(); end;
    procedure Go() var T: Record "TC Slip" temporary; begin T.Delete(); end;
    [EventSubscriber(ObjectType::Table, Database::"TC Slip", 'OnBeforeDeleteEvent', '', false, false)]
    local procedure Hears({list}) var S: Record "TC Seen"; begin {writes} Below(); end;
    local procedure Below() var D: Record "TC Deep"; begin D.Insert(); end;
}}
"#
        );
        project(&[("Slips.al", &code)])
    };
    let rule = |id: &str, via: &str, table: &str| {
        format!(
            "  - {{ id: {id}, severity: high, facts: inherited, onUnknown: fail-open, when: {{ \
             capability.op: insert, capability.via: {via}, capability.resource.table.name: \"{table}\" }} }}\n"
        )
    };
    let policy = [
        "version: 1\nrules:\n".to_string(),
        rule("event-own", "event-dispatch", "TC Seen"),
        rule("event-below", "event-dispatch", "TC Deep"),
        rule("call-own", "call", "TC Seen"),
        rule("call-below", "call", "TC Deep"),
    ]
    .concat();
    for (list, right) in [
        // `Go` by the event; `Outer`, and for `Below` also `Hears`, by a call.
        (
            varies,
            [
                "call-below: 1 matched, 1 unknown",
                "call-own: 0 matched, 1 unknown",
                "event-below: 0 matched, 1 unknown",
                "event-own: 0 matched, 1 unknown",
            ],
        ),
        (
            every,
            [
                "call-below: 2 matched, 0 unknown",
                "call-own: 1 matched, 0 unknown",
                "event-below: 1 matched, 0 unknown",
                "event-own: 1 matched, 0 unknown",
            ],
        ),
    ] {
        let t = side(list, "S.Insert();");
        let rules = t.path().join("p.yaml");
        std::fs::write(&rules, &policy).unwrap();
        let (ws, rules) = (t.path().to_str().unwrap(), rules.to_str().unwrap());
        let out = alsem(&["policy", "check", ws, "--policy", rules, "--format", "json"]);
        let v: serde_json::Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
        let mut found: Vec<String> = (v["ruleSummaries"].as_array().unwrap().iter())
            .map(|s| {
                let (id, matched) = (s["ruleId"].as_str().unwrap(), &s["routinesMatched"]);
                let unknown = &s["routinesSkippedUnknown"];
                format!("{id}: {matched} matched, {unknown} unknown")
            })
            .collect();
        found.sort_unstable();
        assert_eq!(found, right, "{list}");
    }

    let compare = |old: &str, new: &str| {
        let args = [old, new, "--format", "json", "--coverage-policy", "loose"];
        let out = crate::cli_diff_strict::alsem_diff(&args);
        let v: serde_json::Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
        let mut rows: Vec<String> = (v["payload"]["findings"].as_array().unwrap().iter())
            .filter(|f| {
                f["kind"]
                    .as_str()
                    .unwrap()
                    .starts_with("permission-target-")
            })
            .filter(|f| f["subject"]["displayName"] != "Hears")
            .map(|f| {
                let (kind, on) = (&f["kind"], &f["subject"]["displayName"]);
                let state = &f["coverageState"];
                format!("{kind} {on} {} {}", state["old"], state["new"]).replace('"', "")
            })
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    };
    // The same from two folders, from two saved snapshots, and from an old snapshot and a folder. The one of
    // a side with `var` in every build has no list, as one that an older alsem saved has none.
    let rights = |old: &tempfile::TempDir, new: &tempfile::TempDir| {
        let sides = [old, new].map(|t| {
            let ws = t.path().to_str().unwrap().to_string();
            let file = format!("{ws}/saved.json");
            let out = alsem(&["fingerprint", &ws, "--format", "json", "--out", &file]);
            let saved = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{e}: {out:?}"));
            let code = std::fs::read_to_string(t.path().join("Slips.al")).unwrap();
            let listed = saved.contains("tableEventsByBuild");
            assert_eq!(listed, code.contains("#if"), "{saved}");
            (ws, file)
        });
        let [(old_ws, old_file), (new_ws, new_file)] = &sides;
        let rows = compare(old_ws, new_ws);
        assert_eq!(compare(old_file, new_file), rows, "saved");
        assert_eq!(compare(old_file, new_ws), rows, "the old side saved");
        rows
    };
    let (sure, open) = (side(every, "S.Insert();"), side(varies, "S.Insert();"));
    let removed = "permission-target-removed";
    assert_eq!(
        rights(&sure, &open),
        ["Go", "Outer"].map(|on| format!("{removed} {on} complete partial"))
    );
    assert_eq!(
        rights(&open, &sure),
        ["Go", "Outer"].map(|on| format!("permission-target-added {on} partial complete"))
    );
    assert_eq!(
        rights(&sure, &side(every, "")),
        ["Go", "Outer"].map(|on| format!("{removed} {on} null null"))
    );
}

/// Whether an answer of `query effects` or `digest` counts a write to `table`. Both list a write that no
/// route runs, and mark it.
fn counts(answer: &serde_json::Value, table: &str) -> bool {
    let payload = &answer["payload"];
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let in_query = list(&payload["summary"]["byTable"])
        .iter()
        .any(|t| t["table"] == table && t["first"]["literalRoute"]["status"] != "ruledOut");
    let in_digest = list(&payload["entries"])
        .iter()
        .flat_map(|e| list(&e["effects"]))
        .filter(|e| e["status"] != "literal-dead")
        .filter_map(|e| e["effect"].as_str().map(str::to_string))
        .any(|id| payload["effects"][id]["detail"]["resourceDisplay"] == table);
    in_query || in_digest
}

/// The lists of effects count `TC Log` and `TC Asked` for the same routines.
fn effect_rows(more: &str) {
    let t = rows_project(more);
    let ws = t.path().to_str().unwrap();
    let names = ROWS.map(|(r, ..)| format!("TC Ask.{r}"));
    let commands: [&[&str]; 2] = [&["query", "effects"], &["digest"]];
    let mut asks = Vec::new();
    let mut want = Vec::new();
    for (name, (_, change, ready)) in names.iter().zip(ROWS) {
        for command in commands {
            let mut argv = command.to_vec();
            argv.extend([ws, "--routine", name, "--format", "json"]);
            asks.push(argv);
            want.push((name, command, change, ready));
        }
    }
    let mut wrong = Vec::new();
    for ((name, command, change, ready), out) in want.into_iter().zip(batch(t.path(), &asks)) {
        assert!(out.contains("TC Ask"), "{name} {command:?}: {out}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
        let got = (counts(&v, "TC Log"), counts(&v, "TC Asked"));
        // Not listed, but the answer says that a call isn't followed.
        if OPENED.iter().any(|r| name.ends_with(&format!(".{r}"))) {
            let analysis = &v["payload"]["result"]["scope"]["analysis"];
            if got != (false, false) || analysis != "partial" {
                wrong.push(format!("{name} {command:?}: {got:?}, analysis {analysis}"));
            }
            continue;
        }
        if got != (change, ready) {
            let want = (change, ready);
            wrong.push(format!(
                "{name} {command:?}: (log, asked) {got:?}, not {want:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}
