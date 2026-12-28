//! Round-2 fact check of the 2026-11-06 output validation (calls c02, c12,
//! c20, n09, n10): table-event dispatch that cannot run in its raising
//! context, and a RecordRef opened on a literal table
//! (`program::table_event_guard`, `program::recordref_table`).
//!
//! - A subscriber whose first statement is `if Rec.IsTemporary() then exit;`
//!   runs nothing when the raising record is declared temporary; one whose
//!   first statement is `if not RunTrigger then exit;` runs nothing when the
//!   operation passes RunTrigger false (a literal, or left out). Neither the
//!   effects (the model's table-event edges, read by `prove`) nor the paths
//!   (the sited graph's reverse walk, read by `impact`) may use it there.
//! - Where the site does not decide (a record whose temp state the caller
//!   decides, a computed RunTrigger), the dispatch stays.
//! - A guard that still runs code (`if Rec.IsTemporary or Disabled() then
//!   exit;`: AL evaluates every operand) keeps its edge.
//! - A local RecordRef bound only by `Open(Database::"T")` is table T: its
//!   `Modify(true)` fires T's `OnModify`, its `Modify()` none, and both raise
//!   T's table events; before, the operation was the open record hub.

use std::process::Command;

const SOURCE: &str = r#"table 50700 "TG Rec"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
    trigger OnModify()
    var
        W: Record "TG W Trig";
    begin
        W.Insert();
    end;
}
table 50710 "TG W Temp" { fields { field(1; Id; Integer) { } } }
table 50711 "TG W RT" { fields { field(1; Id; Integer) { } } }
table 50712 "TG W Call" { fields { field(1; Id; Integer) { } } }
table 50713 "TG W Trig" { fields { field(1; Id; Integer) { } } }
table 50714 "TG W Ref" { fields { field(1; Id; Integer) { } } }
table 50715 "TG W Arm" { fields { field(1; Id; Integer) { } } }
table 50716 "TG W Arm2" { fields { field(1; Id; Integer) { } } }
codeunit 50720 "TG Subscribers"
{
    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsertTemp(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W Temp";
    begin
        if Rec.IsTemporary() then
            exit;
        W.Insert();
    end;

    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterDeleteEvent', '', false, false)]
    local procedure AfterDeleteRT(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W RT";
    begin
        if not RunTrigger then
            exit;
        W.Insert();
    end;

    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnBeforeInsertEvent', '', false, false)]
    local procedure BeforeInsertCall(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W Call";
    begin
        if Rec.IsTemporary or Disabled() then
            exit;
        W.Insert();
    end;

    local procedure Disabled(): Boolean
    begin
        exit(false);
    end;

#if CLEAN
    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsertArm(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W Arm";
    begin
        if Rec.IsTemporary() then
            exit;
        W.Insert();
    end;
#else
    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsertArm(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W Arm";
    begin
        W.Insert();
    end;
#endif

#if CLEAN
    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsertArmElse(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W Arm2";
    begin
        W.Insert();
    end;
#else
    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsertArmElse(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W Arm2";
    begin
        if Rec.IsTemporary() then
            exit;
        W.Insert();
    end;
#endif

    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterModifyEvent', '', false, false)]
    local procedure AfterModifyRef(var Rec: Record "TG Rec"; var xRec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W Ref";
    begin
        W.Insert();
    end;
}
codeunit 50730 "TG Callers"
{
    procedure InsertTemp()
    var
        R: Record "TG Rec" temporary;
    begin
        R.Insert();
    end;

    procedure InsertPersistent()
    var
        R: Record "TG Rec";
    begin
        R.Insert();
    end;

    procedure InsertTempParam(var R: Record "TG Rec" temporary)
    begin
        R.Insert();
    end;

    procedure InsertCallersRecord(var R: Record "TG Rec")
    begin
        R.Insert();
    end;

    procedure DeleteAllDefault()
    var
        R: Record "TG Rec";
    begin
        R.DeleteAll();
    end;

    procedure DeleteAllTrue()
    var
        R: Record "TG Rec";
    begin
        R.DeleteAll(true);
    end;

    procedure DeleteComputed(Run: Boolean)
    var
        R: Record "TG Rec";
    begin
        R.Delete(Run);
    end;

    procedure RefModifyTrue()
    var
        R: RecordRef;
    begin
        R.Open(Database::"TG Rec");
        R.Modify(true);
    end;

    procedure RefModifyDefault()
    var
        R: RecordRef;
    begin
        R.Open(Database::"TG Rec");
        R.Modify();
        R.Close();
    end;

    procedure RefTwoTables()
    var
        R: RecordRef;
    begin
        R.Open(Database::"TG Rec");
        R.Close();
        R.Open(Database::"TG W Ref");
        R.Modify(true);
    end;

    procedure RefComputed(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
        R.Modify(true);
    end;
}
page 50750 "TG Temp Page"
{
    SourceTable = "TG Rec";
    SourceTableTemporary = true;
    actions
    {
        area(Processing)
        {
            action(InsertIt)
            {
                trigger OnAction()
                begin
                    Rec.Insert();
                end;
            }
        }
    }
}
page 50751 "TG Page"
{
    SourceTable = "TG Rec";
    actions
    {
        area(Processing)
        {
            action(InsertIt)
            {
                trigger OnAction()
                begin
                    Rec.Insert();
                end;
            }
        }
    }
}
codeunit 50742 "TG Open Temp Page"
{
    trigger OnRun()
    begin
        Page.Run(Page::"TG Temp Page");
    end;
}
codeunit 50743 "TG Open Page"
{
    trigger OnRun()
    begin
        Page.Run(Page::"TG Page");
    end;
}
codeunit 50740 "TG Run Temp"
{
    trigger OnRun()
    var
        R: Record "TG Rec" temporary;
    begin
        R.Insert();
    end;
}
codeunit 50741 "TG Run Persistent"
{
    trigger OnRun()
    var
        R: Record "TG Rec";
    begin
        R.Insert();
    end;
}
table 50717 "TG W If" { fields { field(1; Id; Integer) { } } }
codeunit 50744 "TG If Guard"
{
    // ENG-1160: only a build with CLEAN exits on a temporary record.
    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsertIf(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    var
        W: Record "TG W If";
    begin
        if
#if CLEAN
            Rec.IsTemporary()
#else
            RunTrigger
#endif
        then
            exit;
        W.Insert();
    end;

    procedure HandsTemp()
    var
        R: Record "TG Rec" temporary;
        Callers: Codeunit "TG Callers";
    begin
        Callers.InsertCallersRecord(R);
    end;
}
"#;

fn workspace(root: &std::path::Path) -> std::path::PathBuf {
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"37373737-0000-4000-8000-000000000037","name":"TG","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    ws
}

fn alsem_json(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: not JSON ({e}): {stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn prove_answer(ws: &str, routine: &str, question: &str) -> String {
    let v = alsem_json(&["prove", ws, routine, question, "--format", "json"]);
    v["payload"]["result"]["answer"]
        .as_str()
        .unwrap_or_else(|| panic!("{routine} {question}: no answer: {v}"))
        .to_string()
}

/// Effects: what each caller may write through the subscribers.
///
/// DISCRIMINATION (2026-11-07, each break made with Edit, run, reverted, run
/// green): dropping the model's kill arm (`program_calls::table_events`)
/// fails temp-local, deleteall-default; reading the RunTrigger
/// site fact as never false fails deleteall-default; accepting a non-atom
/// operand in a guard condition failed or-call (since ENG-1156 it is the same either way, and
/// `cli_eng1155_temporary_per_caller`'s `OrTemp` holds that the call runs); the union instead of the
/// intersection over a node's `#if` rows fails if-arms and if-arms-else;
/// `recordref_constant_table` returning `None` fails ref-trigger, ref-event,
/// ref-default-event; letting two disagreeing bindings pass fails
/// ref-two-trigger (resolver) and ref-two-own (model `record_types`);
/// skipping the model's RecordRef pass fails ref-no-trigger and
/// ref-own-write.
#[test]
fn guarded_subscribers_do_not_run_where_the_site_proves_their_guard() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let w = ws.to_str().unwrap();
    // `want` "no" must be "no"; "not-no" accepts anything but "no" (a kept,
    // conditional dispatch, or a hub); "not-yes" anything but "yes".
    let cases: &[(&str, &str, &str, &str)] = &[
        // Not `no`: "TG If Guard" runs too, and its `#if` inside a statement may hide a call (ENG-78).
        (
            "temp-local",
            "TG Callers::InsertTemp",
            "TG W Temp",
            "unknown",
        ),
        (
            "persistent",
            "TG Callers::InsertPersistent",
            "TG W Temp",
            "yes",
        ),
        // The caller decides the temp state, with or without the keyword (ENG-1026, measured on BC).
        (
            "temp-param",
            "TG Callers::InsertTempParam",
            "TG W Temp",
            "unknown",
        ),
        (
            "callers-record",
            "TG Callers::InsertCallersRecord",
            "TG W Temp",
            "unknown",
        ),
        // A guard beside a call: the call still runs, but what follows the guard does not (ENG-1156).
        // `unknown` as in temp-local.
        ("or-call", "TG Callers::InsertTemp", "TG W Call", "unknown"),
        // RunTrigger left out (false): the `not RunTrigger` guard exits.
        (
            "deleteall-default",
            "TG Callers::DeleteAllDefault",
            "TG W RT",
            "no",
        ),
        (
            "deleteall-true",
            "TG Callers::DeleteAllTrue",
            "TG W RT",
            "yes",
        ),
        (
            "delete-computed",
            "TG Callers::DeleteComputed",
            "TG W RT",
            "not-no",
        ),
        // A RecordRef opened on a literal table is that table.
        (
            "ref-trigger",
            "TG Callers::RefModifyTrue",
            "TG W Trig",
            "yes",
        ),
        ("ref-event", "TG Callers::RefModifyTrue", "TG W Ref", "yes"),
        (
            "ref-no-trigger",
            "TG Callers::RefModifyDefault",
            "TG W Trig",
            "no",
        ),
        (
            "ref-default-event",
            "TG Callers::RefModifyDefault",
            "TG W Ref",
            "yes",
        ),
        // A computed table stays open.
        (
            "ref-computed",
            "TG Callers::RefComputed",
            "TG W Trig",
            "not-no",
        ),
        // The RecordRef's own write is to the table it was opened on.
        (
            "ref-own-write",
            "TG Callers::RefModifyDefault",
            "TG Rec",
            "yes",
        ),
        // Opened on two tables: neither is the operation's table.
        (
            "ref-two-own",
            "TG Callers::RefTwoTables",
            "TG Rec",
            "not-yes",
        ),
        (
            "ref-two-trigger",
            "TG Callers::RefTwoTables",
            "TG W Trig",
            "not-yes",
        ),
        // One `#if` arm exits on a temporary record, the other does not: the
        // dispatch stays.
        ("if-arms", "TG Callers::InsertTemp", "TG W Arm", "not-no"),
        (
            "if-arms-else",
            "TG Callers::InsertTemp",
            "TG W Arm2",
            "not-no",
        ),
        // ENG-1160: an `#if` inside the guard's condition, for the asked routine's own record and
        // one it hands over.
        ("if-cond", "TG Callers::InsertTemp", "TG W If", "not-no"),
        (
            "if-cond-handed",
            "TG If Guard::HandsTemp",
            "TG W If",
            "not-no",
        ),
        // The control: a guard without an `#if` holds for a handed-over record (`unknown` as in temp-local).
        ("handed", "TG If Guard::HandsTemp", "TG W Temp", "unknown"),
    ];
    let mut wrong = Vec::new();
    for (tag, routine, table, want) in cases {
        let got = prove_answer(w, routine, &format!("writes-table:{table}"));
        let ok = match *want {
            "not-no" => got != "no",
            "not-yes" => got != "yes",
            _ => got == *want,
        };
        if !ok {
            wrong.push(format!("{tag}: {got} (want {want})"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Paths: the reverse walk from the guarded subscriber reaches the codeunit
/// whose `OnRun` inserts a persistent record, never the one whose `OnRun`
/// inserts a temporary record (both raise the same publisher).
///
/// DISCRIMINATION (2026-11-07): the walk crossing a raising site whatever
/// its guard (`reverse::walk_multi`) fails at "TG Run Temp"; the site fact's
/// `record_temporary` read as false (`full.rs`) fails there too; the page's
/// `SourceTableTemporary` read as false at the site fails at "TG Temp Page";
/// the lifecycle site's guard bits left 0 (`project.rs`) fails at "TG Open
/// Temp Page"; the union over `#if` arms (`facts.rs`) fails at the arm loop.
#[test]
fn impact_entries_skip_a_raising_site_the_subscriber_cannot_run_from() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let w = ws.to_str().unwrap();
    let v = alsem_json(&[
        "impact",
        "--routine=TG Subscribers::AfterInsertTemp",
        "--no-tests",
        "--format=json",
        "--",
        w,
    ]);
    let text = v.to_string();
    assert!(
        text.contains("TG Run Persistent"),
        "the persistent raiser is an entry: {text}"
    );
    assert!(
        !text.contains("TG Run Temp"),
        "the temporary raiser is no entry of the guarded subscriber: {text}"
    );
    // A page's implicit `Rec` is temporary under `SourceTableTemporary`: its
    // action's `Rec.Insert()`, and a user's insert in the page (the page
    // object's lifecycle into its source table's events, reached by a run of
    // the page), raise the event on a temporary record.
    assert!(text.contains("TG Page\\\""), "{text}");
    assert!(text.contains("TG Open Page"), "{text}");
    assert!(!text.contains("TG Temp Page"), "{text}");
    assert!(!text.contains("TG Open Temp Page"), "{text}");
    // A subscriber whose guard also calls, one whose `#if` arms disagree, and one with an `#if`
    // inside its guard's condition are reached from both.
    for sub in [
        "TG Subscribers::BeforeInsertCall",
        "TG Subscribers::AfterInsertArm",
        "TG Subscribers::AfterInsertArmElse",
        "TG If Guard::AfterInsertIf",
    ] {
        let v = alsem_json(&[
            "impact",
            &format!("--routine={sub}"),
            "--no-tests",
            "--format=json",
            "--",
            w,
        ]);
        let text = v.to_string();
        assert!(
            text.contains("TG Run Persistent") && text.contains("TG Run Temp"),
            "{sub}: {text}"
        );
    }
}

/// ENG-1227: a subscriber that only may leave for a temporary record can run from a caller that has one,
/// so `impact` lists that caller and `tests` a test on it. `Sure` leaves in every build and lists neither.
#[test]
fn a_caller_the_subscriber_may_run_from_stays_listed() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let mut source = r#"tableextension 50774 "ML Ext" extends "ML Own" { procedure IsTemporary(): Boolean begin exit(false); end; }
codeunit 50775 "ML Runs Kept" { trigger OnRun() var S: Record "ML Sure"; M: Record "ML May"; O: Record "ML Own"; begin S.Insert(); M.Insert(); O.Insert(); end; }
codeunit 50776 "ML Runs Temp" { trigger OnRun() var S: Record "ML Sure" temporary; M: Record "ML May" temporary; O: Record "ML Own" temporary; begin S.Insert(); M.Insert(); O.Insert(); end; }
codeunit 50777 "ML Tests"
{
    Subtype = Test;
    [Test] procedure WithKept() begin Codeunit.Run(Codeunit::"ML Runs Kept"); end;
    [Test] procedure WithTemp() begin Codeunit.Run(Codeunit::"ML Runs Temp"); end;
}
"#
    .to_string();
    let varies = "\n#if X\n; RunTrigger: Boolean\n#endif\n";
    let tables = [("Sure", ""), ("May", varies), ("Own", "")];
    for (i, (table, tail)) in tables.into_iter().enumerate() {
        source += &format!(
            r#"table {t} "ML {table}" {{ fields {{ field(1; K; Integer) {{ }} }} }}
codeunit {c} "ML Hears {table}"
{{
    [EventSubscriber(ObjectType::Table, Database::"ML {table}", 'OnAfterInsertEvent', '', false, false)]
    local procedure Hears(var Rec: Record "ML {table}"{tail}) begin if Rec.IsTemporary() then exit; Work(); end;
    local procedure Work() begin end;
}}
"#,
            t = 50771 + i,
            c = 50778 + i
        );
    }
    std::fs::write(ws.join("src/listed.al"), source).unwrap();
    let w = ws.to_str().unwrap();
    for (table, temp) in [("Sure", false), ("May", true), ("Own", true)] {
        let routine = format!("ML Hears {table}::Work");
        let impact = alsem_json(&["impact", "--routine", &routine, "--format=json", "--", w]);
        let tests = alsem_json(&["tests", w, "--routine", &routine, "--format", "json"]);
        for (what, out, kept, of_temp) in [
            ("impact", impact, "ML Runs Kept", "ML Runs Temp"),
            ("tests", tests, "WithKept", "WithTemp"),
        ] {
            let text = out.to_string();
            assert!(text.contains(kept), "{what} {table}: {text}");
            assert_eq!(text.contains(of_temp), temp, "{what} {table}: {text}");
        }
    }
}

/// ENG-534 (measured on BC 28.4): a table's own `[IntegrationEvent] OnAfterDeleteEvent` hides the
/// platform's event, so its subscriber doesn't run on `Delete`. The same subscriber on a table
/// without such an event does. Only `OnAfterDeleteEvent` was measured.
///
/// Two places hide it, each on its own: `inject_platform_event_publishers` adds no platform event
/// beside a declared one, and the subscriber binds to the event with as many parameters as its own.
/// So a break has to undo both.
#[test]
fn a_tables_own_on_after_delete_event_hides_the_platforms() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let own = r#"
    [IntegrationEvent(false, false)]
    procedure OnAfterDeleteEvent(var Rec: Record "OE Own"; RunTrigger: Boolean)
    begin
    end;
"#;
    let mut source = r#"table 50760 "OE Log" { fields { field(1; Id; Integer) { } } }"#.to_string();
    for (id, name, event) in [(50761, "OE Own", own), (50762, "OE Plain", "")] {
        source += &format!(
            r#"
table {id} "{name}"
{{
    fields {{ field(1; Id; Integer) {{ }} }}
{event}}}
codeunit {id} "{name} Sub"
{{
    [EventSubscriber(ObjectType::Table, Database::"{name}", 'OnAfterDeleteEvent', '', false, false)]
    local procedure AfterDelete(var Rec: Record "{name}"; RunTrigger: Boolean)
    var
        W: Record "OE Log";
    begin
        W.Insert();
    end;

    procedure Go()
    var
        R: Record "{name}";
    begin
        R.Delete();
    end;
}}
"#
        );
    }
    std::fs::write(ws.join("src/own.al"), source).unwrap();
    let w = ws.to_str().unwrap();
    let ask = |routine: &str| prove_answer(w, routine, "writes-table:OE Log");
    assert_eq!(ask("OE Own Sub::Go"), "no");
    assert_eq!(ask("OE Plain Sub::Go"), "yes");
}
