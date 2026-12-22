//! ENG-837: a page run raises the page's platform events (`OnOpenPageEvent`, …), so AL a
//! subscriber holds is reached from the routine that opens the page. Before it, `query touches`
//! answered a false "no" for the subscriber's writes, and a write pending between the page's
//! triggers and its event subscribers was not seen. Measured on the BC 28.4 Linux sidecar, not
//! confirmed on Windows (ENG-868).

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"
table 50100 "W Open" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50101 "W Silent" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50102 "W Row" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

page 50110 "P Plain" { SourceTable = "W Row"; }

page 50111 "P OpenWrites"
{
    trigger OnOpenPage()
    var
        R: Record "W Row";
    begin
        R.Insert();
    end;
}

page 50112 "P CloseChecks"
{
    trigger OnClosePage()
    begin
        if Codeunit.Run(Codeunit::"C Worker") then;
    end;
}

page 50113 "P Clean" { }

page 50115 "P Commits" { }

page 50116 "P Subs" { }

page 50117 "P Rows" { SourceTable = "W Row"; }

page 50118 "P Extended" { }

page 50122 "P Twice" { }

pageextension 50119 "P Extension" extends "P Extended"
{
    trigger OnOpenPage()
    begin
        if Codeunit.Run(Codeunit::"C Worker") then;
    end;
}

page 50114 "P OpenChecks"
{
    trigger OnOpenPage()
    begin
        if Codeunit.Run(Codeunit::"C Worker") then;
    end;
}

codeunit 50120 "C Worker"
{
    trigger OnRun()
    begin
    end;
}

codeunit 50121 "C Subs"
{
    [EventSubscriber(ObjectType::Page, Page::"P Plain", 'OnOpenPageEvent', '', false, false)]
    local procedure PlainOpened(var Rec: Record "W Row")
    var
        T: Record "W Open";
    begin
        T.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P Plain", 'OnInsertRecordEvent', '', false, false)]
    local procedure PlainInserted(var Rec: Record "W Row"; BelowxRec: Boolean; var xRec: Record "W Row"; var AllowInsert: Boolean)
    var
        T: Record "W Silent";
    begin
        T.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P OpenWrites", 'OnClosePageEvent', '', false, false)]
    local procedure ChecksAfterTheTrigger()
    begin
        if Codeunit.Run(Codeunit::"C Worker") then;
    end;

    [EventSubscriber(ObjectType::Page, Page::"P CloseChecks", 'OnOpenPageEvent', '', false, false)]
    local procedure WritesBeforeTheTrigger()
    var
        R: Record "W Row";
    begin
        R.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P OpenChecks", 'OnOpenPageEvent', '', false, false)]
    local procedure WritesAfterTheTrigger()
    var
        R: Record "W Row";
    begin
        R.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P OpenChecks", 'OnClosePageEvent', '', false, false)]
    local procedure WritesAtClose()
    var
        R: Record "W Row";
    begin
        R.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P Clean", 'OnClosePageEvent', '', false, false)]
    local procedure ChecksWithNothingPending()
    begin
        if Codeunit.Run(Codeunit::"C Worker") then;
    end;

    [EventSubscriber(ObjectType::Page, Page::"P Subs", 'OnOpenPageEvent', '', false, false)]
    local procedure ChecksAtOpen()
    begin
        if Codeunit.Run(Codeunit::"C Worker") then;
    end;

    [EventSubscriber(ObjectType::Page, Page::"P Subs", 'OnClosePageEvent', '', false, false)]
    local procedure WritesAfterTheCheck()
    var
        R: Record "W Row";
    begin
        R.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P Extended", 'OnOpenPageEvent', '', false, false)]
    local procedure WritesAfterTheExtension()
    var
        R: Record "W Row";
    begin
        R.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P Twice", 'OnOpenPageEvent', '', false, false)]
    [EventSubscriber(ObjectType::Page, Page::"P Twice", 'OnClosePageEvent', '', false, false)]
    local procedure ChecksThenWritesTwice()
    var
        T: Record "W Open";
    begin
        if Codeunit.Run(Codeunit::"C Worker") then;
        T.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P Rows", 'OnAfterGetRecordEvent', '', false, false)]
    local procedure ChecksThenWrites(var Rec: Record "W Row")
    var
        T: Record "W Open";
    begin
        if Codeunit.Run(Codeunit::"C Worker") then;
        T.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"P Commits", 'OnOpenPageEvent', '', false, false)]
    local procedure CommitsAtOpen()
    begin
        Commit();
    end;
}

codeunit 50130 "C Opener"
{
    procedure GoPlain()
    begin
        Page.Run(Page::"P Plain");
    end;

    procedure GoOpenWrites()
    begin
        Page.Run(Page::"P OpenWrites");
    end;

    procedure GoCloseChecks()
    begin
        Page.Run(Page::"P CloseChecks");
    end;

    procedure GoOpenChecks()
    begin
        Page.Run(Page::"P OpenChecks");
    end;

    procedure GoClean()
    begin
        Page.Run(Page::"P Clean");
    end;

    procedure GoCommits()
    begin
        Page.Run(Page::"P Commits");
    end;

    procedure GoSubs()
    begin
        Page.Run(Page::"P Subs");
    end;

    procedure GoExtended()
    begin
        Page.Run(Page::"P Extended");
    end;

    procedure GoTwice()
    begin
        Page.Run(Page::"P Twice");
    end;

    procedure GoRows()
    begin
        Page.Run(Page::"P Rows");
    end;

    procedure GoNoPage()
    var
        R: Record "W Row";
    begin
        R.Insert();
    end;
}
"#;

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"83783783-0000-4000-8000-000000000001","name":"W837","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), SOURCE).unwrap();
    t
}

fn alsem(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

fn touches_down(ws: &Path, table: &str) -> serde_json::Value {
    alsem(&[
        "query",
        "touches",
        ws.to_str().unwrap(),
        "--table",
        table,
        "--from",
        "Codeunit C Opener::GoPlain",
        "--direction",
        "down",
        "--format",
        "json",
    ])["payload"]["down"]
        .clone()
}

/// The opener reaches the write of an `OnOpenPageEvent` subscriber of a page that declares no
/// trigger. An event only a user raises (`OnInsertRecordEvent`) is not raised by the run: `no`.
///
/// Discrimination (2026-12-22): no page events raised -> the write is not reached;
/// `OnInsertRecordEvent` raised too -> `W Silent` is reached. Each restored, it passes.
#[test]
fn the_opener_reaches_the_open_subscribers_write_only() {
    let t = workspace();
    let open = touches_down(t.path(), "W Open");
    assert_eq!(open["touches"], true, "{open:#}");
    let silent = touches_down(t.path(), "W Silent");
    assert_eq!(silent["touches"], false, "{silent:#}");
    assert_eq!(silent["absence"]["answer"], "no", "{silent:#}");
}

/// The assumption line under a `no` says the loaded subscribers of the page's events were
/// followed. It is true: the same question on a page whose loaded subscriber commits is `yes`.
/// It also says that what a user then does on the page is not followed, so the `no` about
/// `W Silent`, which an `OnInsertRecordEvent` subscriber writes, states its limit. An answer
/// that opens no page does not say it.
///
/// Discrimination (2026-12-22): no page events raised -> `GoCommits` is not `yes`; the label
/// added without a page -> `GoNoPage` carries it. Each restored, it passes.
#[test]
fn prove_follows_the_loaded_subscribers_its_assumption_names() {
    let t = workspace();
    let prove = |routine: &str, question: &str, format: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args([
                "prove",
                t.path().to_str().unwrap(),
                routine,
                question,
                "--format",
                format,
            ])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let labels = |routine: &str, question: &str| {
        let v: serde_json::Value = serde_json::from_str(&prove(routine, question, "json")).unwrap();
        v["payload"]["result"]["assumptions"].clone()
    };
    const LIMIT: &str = "what a user then does on it is not followed";
    for question in ["may-commit", "writes-table:W Silent"] {
        let no = prove("Codeunit \"C Opener\"::GoPlain", question, "human");
        assert!(no.contains("answer: no"), "{no}");
        assert_eq!(
            no.matches(&format!("1 page opened ({LIMIT})")).count(),
            1,
            "{no}"
        );
        assert!(no.contains("the analysis follows the loaded ones"), "{no}");
        assert_eq!(
            labels("Codeunit \"C Opener\"::GoPlain", question),
            serde_json::json!(["loaded-subscribers", "page-user-actions-not-followed"])
        );
    }
    let no_page = prove("Codeunit \"C Opener\"::GoNoPage", "may-commit", "human");
    assert!(no_page.contains("answer: no"), "{no_page}");
    assert!(
        no_page.contains("the analysis follows the loaded ones"),
        "{no_page}"
    );
    assert!(!no_page.contains("a user then does"), "{no_page}");
    assert_eq!(
        labels("Codeunit \"C Opener\"::GoNoPage", "may-commit"),
        serde_json::json!(["loaded-subscribers"])
    );
    let yes = prove("Codeunit \"C Opener\"::GoCommits", "may-commit", "human");
    assert!(yes.contains("answer: yes"), "{yes}");
    assert!(labels("Codeunit \"C Opener\"::GoCommits", "may-commit").is_null());
}

/// ENG-876: the assumption line under a `no` names what the routine's call opens. A `StrMenu` opens
/// no page and raises no event, so nothing rests on it; a report run is no page.
///
/// Discrimination: every window-opening call counted as a page -> the `StrMenu` and the report
/// rows fail; a report without a request page read as one with it -> the `Quiet` row fails.
#[test]
fn a_menu_or_a_report_is_not_a_page_opened() {
    let t = workspace();
    std::fs::write(
        t.path().join("src/Windows.al"),
        r#"report 50190 "R Windows"
{
}

codeunit 50191 "C Windows"
{
    procedure Menu()
    begin
        if StrMenu('A,B') = 1 then;
    end;

    procedure Rep()
    begin
        Report.Run(Report::"R Windows");
    end;

    procedure Quiet()
    begin
        Report.Run(Report::"R Windows", false);
    end;

    procedure Both()
    begin
        if StrMenu('A,B') = 1 then;
        Page.Run(Page::"P Menu");
    end;
}

page 50192 "P Menu" { }

codeunit 50193 "C Arms"
{
#if MENU
    procedure Arms()
    begin
        if StrMenu('A,B') = 1 then;
    end;
#else
    procedure Arms()
    begin
        Page.Run(Page::"P Menu");
    end;
#endif
}
"#,
    )
    .unwrap();
    let prove = |routine: &str, format: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", t.path().to_str().unwrap()])
            .args([routine, "may-commit"])
            .args(["--format", format])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let page = "1 page opened (what a user then does on it is not followed)";
    let report = "1 report run (what a user then does on a request page is not followed)";
    let both = serde_json::json!(["loaded-subscribers", "page-user-actions-not-followed"]);
    for (routine, words, labels) in [
        ("C Windows::Menu", None, serde_json::Value::Null),
        ("C Windows::Rep", Some(report), both.clone()),
        (
            "C Windows::Quiet",
            Some("1 report run"),
            serde_json::json!(["loaded-subscribers"]),
        ),
        ("C Windows::Both", Some(page), both.clone()),
        // One routine, two `#if` arms: the arm that opens a page counts.
        ("C Arms::Arms", Some(page), both),
    ] {
        let no = prove(routine, "human");
        assert!(no.contains("answer: no"), "{no}");
        for w in [page, report] {
            assert_eq!(no.contains(w), words == Some(w), "{routine}: {no}");
        }
        assert!(no.contains(words.unwrap_or("answer")), "{routine}: {no}");
        let v: serde_json::Value = serde_json::from_str(&prove(routine, "json")).unwrap();
        assert_eq!(
            v["payload"]["result"]["assumptions"], labels,
            "{routine}: {v}"
        );
    }
}

/// Cross-app `commit-between`: DEPENDENCY code opens the page, whose calls the model does not
/// keep. The workspace subscriber of its `OnQueryClosePageEvent` may still run twice: never `no`.
///
/// Discrimination (2026-12-22): an event counted as raised once -> `no`. Each restored, it
/// passes.
#[test]
fn a_page_event_raised_again_by_a_dependency_opener_blocks_commit_between() {
    const SUB: &str = r#"codeunit 50130 "C Subs"
{
    procedure Go()
    var
        O: Codeunit "D Opener";
    begin
        O.Open();
    end;

    [EventSubscriber(ObjectType::Page, Page::"D Page", 'OnQueryClosePageEvent', '', false, false)]
    local procedure QueryClose(var AllowClose: Boolean)
    var
        L: Record "D Tab";
        M: Record "D Tab";
    begin
        L.Insert(); // B
        M.Modify(); // A
        Commit();
        AllowClose := false;
    end;
}
"#;
    let t = two_apps(
        r#"table 50200 "D Tab" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

page 50201 "D Page" { }

codeunit 50202 "D Opener"
{
    procedure Open()
    begin
        Page.RunModal(Page::"D Page");
    end;
}
"#,
        SUB,
    );
    let at = |tag: &str| {
        let l = SUB.lines().position(|l| l.ends_with(tag)).unwrap() + 1;
        format!("W.al:{l}")
    };
    let v = alsem(&[
        "prove",
        t.path().join("ws").to_str().unwrap(),
        "Codeunit \"C Subs\"::Go",
        "commit-between",
        "--after",
        &at("// A"),
        "--before",
        &at("// B"),
        "--format",
        "json",
    ]);
    let raw = v.to_string();
    assert_eq!(v["payload"]["result"]["answer"], "unknown", "{raw}");
    assert!(raw.contains("repeated-trigger-on-route"), "{raw}");
}

/// Cross-app: the page, its subscriber and the table are a dependency's. Only the page run
/// leads to the subscriber, so its body is loaded because the workspace opens the page.
///
/// Discrimination (2026-12-22): no page events raised -> not reached. Each restored, it passes.
#[test]
fn a_dependency_subscriber_is_reached_through_the_page_run() {
    let t = two_apps(
        r#"table 50200 "D Tab" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

page 50201 "D Page" { }

codeunit 50202 "D Subs"
{
    [EventSubscriber(ObjectType::Page, Page::"D Page", 'OnOpenPageEvent', '', false, false)]
    local procedure Opened()
    var
        T: Record "D Tab";
    begin
        T.Insert();
    end;
}
"#,
        "codeunit 50130 \"C Opener\"\n{\n    procedure GoPlain()\n    begin\n        Page.Run(Page::\"D Page\");\n    end;\n}\n",
    );
    let down = touches_down(&t.path().join("ws"), "D Tab");
    assert_eq!(down["touches"], true, "{down:#}");
}

/// A workspace `ws` of file `W.al` = `w`, on a dependency with source `d`.
fn two_apps(d: &str, w: &str) -> tempfile::TempDir {
    const D: &str = "83783783-0000-4000-8000-0000000000d1";
    let t = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let p = t.path().join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write(
        "d/app.json",
        &format!(
            r#"{{"id":"{D}","name":"D837","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}}"#
        ),
    );
    write("d/src/D.al", d);
    write(
        "ws/app.json",
        &format!(
            r#"{{"id":"83783783-0000-4000-8000-000000000002","name":"W837","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{D}","name":"D837","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    );
    write("ws/al-sem.dependencies.json", r#"{"sources":["../d"]}"#);
    write("ws/src/W.al", w);
    t
}

/// The verdicts of the checked runs' own errors in `prove <routine> throws-error`.
fn pending_run_verdicts(ws: &Path, routine: &str) -> Vec<String> {
    let v = alsem(&[
        "prove",
        ws.to_str().unwrap(),
        routine,
        "throws-error",
        "--format",
        "json",
    ]);
    v["payload"]["result"]["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["trap"]["kind"] == "checked-run-pending-write")
        .map(|e| e["trap"]["verdict"].as_str().unwrap_or("").to_string())
        .collect()
}

/// `prove`'s trap search: the page's trigger and its event subscribers run at one site, so what
/// one wrote may be pending in the other, both ways, in the page's own order (open trigger, open
/// event, ..., close trigger, close event); with no write before the check there is none.
///
/// Discrimination (2026-12-22): trigger and event not joined -> the pending write is missed;
/// the page's order ignored -> a later write reads as pending. Each restored, it passes. The
/// repeated event not read as entered again -> `GoRows` answers nothing pending; the extended page
/// not known -> `GoExtended` answers pending. Each restored, it passes.
#[test]
fn a_write_in_a_trigger_or_a_subscriber_is_pending_in_the_other() {
    let t = workspace();
    for (routine, expected) in [
        ("GoOpenWrites", vec!["escapes-if-write-pending"]),
        ("GoCloseChecks", vec!["escapes-if-write-pending"]),
        // Only what runs after the check writes: its own event, and the close event.
        ("GoOpenChecks", vec![]),
        ("GoSubs", vec![]),
        // The event comes after the page extension's trigger too (measured).
        ("GoExtended", vec![]),
        ("GoClean", vec![]),
        ("GoTwice", vec!["escapes-if-write-pending"]),
        // Raised once per record: the second time, its own insert is pending.
        ("GoRows", vec!["escapes-if-write-pending"]),
    ] {
        let got = pending_run_verdicts(t.path(), &format!("Codeunit \"C Opener\"::{routine}"));
        assert_eq!(got, expected, "{routine}");
    }
}

/// The transaction spans (d50) see the same siblings.
///
/// Discrimination (2026-12-22): trigger and event not joined -> no finding; the page's order
/// ignored -> `OnOpenPage` is reported too. Each restored, it passes. The open event not read as
/// raised once -> `ChecksAtOpen` is reported; the extended page not known -> the extension's
/// `OnOpenPage` is. Each restored, it passes.
#[test]
fn d50_sees_the_write_across_the_trigger_and_the_subscriber() {
    const D50: &str = "d50-checked-run-implicit-commit";
    let t = workspace();
    let v = alsem(&[
        "analyze",
        t.path().to_str().unwrap(),
        "--detector",
        D50,
        "--format",
        "json",
        "--deterministic",
        "--scope",
        "all",
    ]);
    let mut found: Vec<&str> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == D50)
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap())
        .collect();
    found.sort_unstable();
    // Not `ChecksAtOpen` (the write is in the close event's subscriber), and not the page
    // extension's `OnOpenPage` (the write is in the open event's).
    assert_eq!(
        found,
        [
            "ChecksAfterTheTrigger",
            "ChecksThenWrites",
            "ChecksThenWritesTwice",
            "OnClosePage"
        ],
        "{v:#}"
    );
}
