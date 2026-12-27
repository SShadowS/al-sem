//! ENG-1014: a call al-sem could not decide is no "no call". `Dep Row` is a table of an app that may not
//! be loaded, and may have a procedure of the name a bare call in a trigger of its record names. Then
//! d32 calls no parameter dead that such a call may pass another value, d14 no procedure that it may run,
//! and `explain` does not say that it knows every caller. `alsem events contract` has the same case in
//! `cli_events_contract`.

use std::path::Path;
use std::process::Command;

const DEP_GUID: &str = "22222222-0000-0000-0000-000000001014";

const AL: &str = r#"
report 50100 "Rep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(D; "Dep Row")
        {
            trigger OnAfterGetRecord()
            begin
                Bare(true);
            end;
        }
    }
    trigger OnPreReport()
    var
        C: Codeunit "Dep Cu";
    begin
        if N < 0 then
            Error('Not below zero.');
        Bare(false);
        Bare(false);
        Seen(false);
        Seen(false);
        C.Seen(true);
    end;

    local procedure Bare(DoIt: Boolean)
    var
        O: Record "Own Row";
    begin
        if DoIt then
            Message('1');
        O.ByBare := 1;
        O.Insert();
    end;

    local procedure Seen(DoIt: Boolean)
    var
        O: Record "Own Row";
    begin
        if DoIt then
            Message('2');
        O.BySeen := 1;
        O.Insert();
    end;

    var
        N: Integer;
}
codeunit 50101 "Job"
{
    TableNo = "Dep Row";

    trigger OnRun()
    var
        C: Codeunit "Dep Cu";
    begin
        Called();
        C.Lonely();
    end;

    local procedure Called()
    begin
        Deeper();
    end;

    local procedure Deeper()
    begin
        Message('3');
    end;

    local procedure Lonely()
    begin
        Message('4');
    end;
}
table 50102 "Own Row"
{
    fields { field(1; K; Integer) { } field(2; ByBare; Integer) { } field(3; BySeen; Integer) { } }
}
pageextension 50103 "Dep Page Ext" extends "Dep Page"
{
    internal procedure SetMode(DoIt: Boolean)
    begin
        Message('5');
    end;

    internal procedure Lonely2()
    begin
        Message('6');
    end;
}
codeunit 50104 "Opener"
{
    procedure Open()
    var
        P: Page "Dep Page";
    begin
        P.SetMode(true);
    end;
}
"#;

/// `Card`, `Mail` and `Unused` have a procedure of each name that a platform call or an interface call here
/// has too. None of those calls runs one, and nothing is missing.
const DECIDED: &str = r#"
table 50100 "Own Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify()
    begin
        K += 1;
    end;
}
page 50101 "Card"
{
    SourceTable = "Own Row";

    trigger OnOpenPage()
    begin
        if N < 0 then
            Error('Not below zero.');
        Update(false);
        Update(false);
        ChangeRow();
    end;

    local procedure ChangeRow()
    begin
        Rec.V := 7;
        CurrPage.Update(true);
    end;

    local procedure Update(DoIt: Boolean)
    begin
        if DoIt then
            Message('1');
    end;

    var
        N: Integer;
}
interface "Sender"
{
    procedure Send(DoIt: Boolean);
}
codeunit 50102 "Mail"
{
    procedure Go(NewSender: Interface "Sender"; NewField: FieldRef)
    begin
        S := NewSender;
        F := NewField;
        Send(false);
        Send(false);
        Delete(false);
        Delete(false);
    end;

    local procedure Send(DoIt: Boolean)
    begin
        if DoIt then
            S.Send(true);
    end;

    local procedure Delete(DoIt: Boolean)
    begin
        if DoIt then
            F.Record().Delete(true);
    end;

    var
        S: Interface "Sender";
        F: FieldRef;
}
codeunit 50103 "Unused"
{
    internal procedure Update(DoIt: Boolean)
    begin
        Message('2');
    end;

    internal procedure Send(DoIt: Boolean)
    begin
        Message('3');
    end;
}
"#;

fn alsem(ws: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg(args[0])
        .arg(ws)
        .args(&args[1..])
        .env("RUST_LOG", "off")
        .output()
        .expect("alsem runs");
    assert!(!out.stdout.is_empty(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The first word of each finding's root cause: the routine it is about.
fn found(ws: &Path, detector: &str) -> Vec<String> {
    let out = alsem(ws, &["analyze", "--detector", detector, "--format", "json"]);
    let d: serde_json::Value = serde_json::from_str(&out).unwrap();
    let mut names: Vec<String> = d["payload"]["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("{d:#}"))
        .iter()
        .map(|f| f["rootCause"].as_str().unwrap().split(' ').next().unwrap())
        .map(str::to_string)
        .collect();
    names.sort();
    names
}

/// The workspace, with `Dep` not loaded; `load` adds its symbols.
fn workspace(al: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("app.json"),
        format!(
            r#"{{"id":"11111111-0000-0000-0000-000000001014","name":"Undecided","publisher":"PT","version":"1.0.0.0","dependencies":[{{"id":"{DEP_GUID}","name":"Dep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(tmp.path().join("U.al"), al).unwrap();
    tmp
}

fn load(ws: &Path) {
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"Dep","Publisher":"probe","Version":"1.0.0.0","Tables":[{{"Id":50200,"Name":"Dep Row","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"Codeunits":[{{"Id":50201,"Name":"Dep Cu","Methods":[{{"Name":"Seen","Parameters":[{{"Name":"DoIt","TypeDefinition":{{"Name":"Boolean"}}}}]}},{{"Name":"Lonely","Parameters":[]}}]}}],"Pages":[{{"Id":50202,"Name":"Dep Page"}}]}}"#
    );
    std::fs::create_dir_all(ws.join(".alpackages")).unwrap();
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/probe_Dep_1.0.0.0.app"),
        DEP_GUID,
        "Dep",
        "1.0.0.0",
        &symbols,
    );
}

/// Red proof (2026-12-26): without `may_call` in d32, `Bare` is found too; without it in d14, `Called` and
/// `Deeper`.
#[test]
fn no_routine_or_parameter_is_dead_when_an_undecided_call_may_use_it() {
    let tmp = workspace(AL);
    let ws = tmp.path();
    let answers = || {
        (
            found(ws, "d32-constant-boolean-parameter"),
            found(ws, "d14-dead-routine"),
        )
    };
    let only = |a: &str, b: &str| (vec![a.to_string()], vec![b.to_string()]);
    assert_eq!(answers(), only("Seen", "Lonely"), "the app is not loaded");
    // `Bare` varies, `Job` runs `Called`, and the two calls into the app are calls to its codeunit.
    load(ws);
    assert_eq!(answers(), only("Seen", "Lonely"), "the app is loaded");
}

/// A platform call that al-sem decided, but whose triggers it did not, is not one to a procedure of that
/// name; nor is a call on an interface nobody implements one to a codeunit that implements none; nor does
/// a call through anything but `this` run a `local` procedure.
///
/// Red proofs (2026-12-27), each with its rule of `UndecidedCalls` out: d14 loses `Update`, d14 loses `Send`, d32
/// loses `Delete`.
#[test]
fn a_call_that_can_not_run_the_routine_is_no_undecided_call_to_it() {
    let tmp = workspace(DECIDED);
    let ws = tmp.path();
    load(ws);
    assert_eq!(
        found(ws, "d14-dead-routine"),
        ["Send", "Update"],
        "nobody calls the two of `Unused`"
    );
    assert_eq!(
        found(ws, "d32-constant-boolean-parameter"),
        ["Delete", "Send", "Update"],
        "every caller passes false"
    );
    let update = alsem(ws, &["explain", "--routine", "Card::Update"]);
    assert!(
        update.contains("caller rule (checked by 1 caller") && !update.contains("could not decide"),
        "{update}"
    );
}

/// The rule in `OnPreReport` stands before every call it makes, but `Bare` has a caller without it. Red
/// proof (2026-12-26): with `CrossRules::undecided_call_to` false, `Bare` has the rule and no caveat.
/// `SetMode` stands in the project's extension of a page of the app, and is called through a page variable:
/// without that rule it has no caveat (2026-12-27).
#[test]
fn explain_does_not_know_every_caller_beside_an_undecided_call() {
    let tmp = workspace(AL);
    let ws = tmp.path();
    let card = |r: &str| alsem(ws, &["explain", "--routine", r]);
    let field = |f: &str| alsem(ws, &["explain", "--table", "Own Row", "--field", f]);
    const MAY: &str = "a call al-sem could not decide may call it";
    const RULE: &str = "caller rule (checked by 1 caller";
    const EVERY: &str = "every caller applies: rejects when N < 0";

    let bare = card("Rep::Bare");
    assert!(bare.contains(MAY) && !bare.contains(RULE), "{bare}");
    assert!(!field("ByBare").contains(EVERY), "{}", field("ByBare"));
    let called = card("Job::Called");
    assert!(
        called.contains(&format!("callers: none direct; {MAY}")),
        "{called}"
    );
    // The JSON says it too, and only there.
    let json = |r: &str| alsem(ws, &["explain", "--routine", r, "--format", "json"]);
    const FLAG: &str = "\"undecidedCaller\"";
    assert!(json("Job::Called").contains(FLAG));
    assert!(!json("Rep::Seen").contains(FLAG));
    let seen = card("Rep::Seen");
    assert!(!seen.contains(MAY) && seen.contains(RULE), "{seen}");
    assert!(field("BySeen").contains(EVERY), "{}", field("BySeen"));
    let mode = card("Dep Page Ext::SetMode");
    assert!(
        mode.contains(&format!("callers: none direct; {MAY}")),
        "{mode}"
    );
    let lonely = card("Dep Page Ext::Lonely2");
    assert!(!lonely.contains(MAY), "{lonely}");

    load(ws);
    let mode = card("Dep Page Ext::SetMode");
    assert!(
        !mode.contains(MAY) && mode.contains("callers: 1 direct"),
        "{mode}"
    );
    let bare = card("Rep::Bare");
    assert!(!bare.contains(MAY) && bare.contains(RULE), "{bare}");
    assert!(bare.contains("callers: 2 direct"), "{bare}");
    let called = card("Job::Called");
    assert!(!called.contains(MAY), "{called}");
}
