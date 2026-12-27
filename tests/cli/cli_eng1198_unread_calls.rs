//! ENG-1198: `commit-between` gives no firm `no` past a call that al-sem can't follow, wherever it stands
//! in the routine's reach: the code behind it may run A, commit and run B itself.

use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;

/// The two interfaces: every implementation of `Quiet` does nothing, one of `Busy` runs A, commits and
/// runs B of `Open`. `Orphan` has no loaded implementation. `Not Loaded` is a codeunit that no loaded app has.
const AROUND: &str = r#"
interface "Orphan" { procedure Act(); }
interface "Quiet" { procedure Act(); }
interface "Busy" { procedure Act(); }
codeunit 50101 "Quiet One" implements "Quiet"
{
    procedure Act() begin end;
}
codeunit 50102 "Busy One" implements "Busy"
{
    procedure Act()
    var
        O: Codeunit "Open";
    begin
        O.HelpA();
        Commit();
        O.HelpB();
    end;
}
table 50104 "Row"
{
    fields { field(1; K; Integer) { } }
    trigger OnInsert() begin end;
}
"#;

const WHERE: [(&str, &str); 3] = [
    ("First", "{x} HelpA(); HelpB(); Commit();"),
    ("Last", "HelpA(); HelpB(); Commit(); {x}"),
    (
        "Aside",
        "HelpA(); if C then begin {x} exit; end; HelpB(); Commit();",
    ),
];

const CALLS: [(&str, &str); 7] = [
    ("Nothing", ""),
    ("Run", "Codeunit.Run(Id);"),
    ("Lost", "Missing.DoIt();"),
    // Any table's insert: that of `Row` has code.
    ("Ref", "Ref.Insert(true);"),
    ("Quiet", "Q.Act();"),
    ("Busy", "B.Act();"),
    ("Orphan", "O.Act();"),
];

/// A codeunit with one routine per place and call. A and B are calls in `HelpA` and `HelpB`.
fn object(id: u32, name: &str, access: &str) -> String {
    let mut al = format!("codeunit {id} \"{name}\"\n{{\n");
    for (at, body) in WHERE {
        for (call, x) in CALLS {
            let body = body.replace("{x}", x);
            writeln!(
                al,
                "    {access}procedure {at}{call}(C: Boolean; Id: Integer; Ref: RecordRef; Q: Interface \
                 \"Quiet\"; B: Interface \"Busy\"; O: Interface \"Orphan\")\n    var\n        Missing: Codeunit \"Not Loaded\";\n    \
                 begin\n        {body}\n    end;\n"
            )
            .unwrap();
        }
    }
    write!(
        al,
        "    {access}procedure HelpA() begin DoA(); end; // {name}A\n    {access}procedure HelpB() begin DoB(); \
         end; // {name}B\n    {access}procedure DoA() begin end;\n    {access}procedure DoB() begin end;\n}}\n"
    )
    .unwrap();
    al
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The answer for `routine`, between the lines that end in `// {marks}A` and `// {marks}B` of `file`.
fn ask(ws: &Path, (file, source): (&str, &str), routine: &str, marks: &str, closed: bool) -> Value {
    let line = |mark: String| {
        let at = source.lines().position(|l| l.ends_with(&mark)).unwrap();
        format!("{file}:{}", at + 1)
    };
    let (a, b) = (line(format!("// {marks}A")), line(format!("// {marks}B")));
    let mut args = vec!["commit-between", "--after", &a, "--before", &b];
    args.extend(closed.then_some("--closed-world"));
    prove(ws, routine, &args)
}

/// The answer to `question` for `routine`.
fn prove(ws: &Path, routine: &str, question: &[&str]) -> Value {
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", ws.to_str().unwrap(), routine])
        .args(question)
        .args(["--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("alsem runs");
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{routine}: {e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["result"].clone()
}

/// What `r` says: "no", "no: " and what it assumes, or what blocks it.
fn said(r: &Value) -> String {
    match r["answer"].as_str() {
        Some("no") if !r["assumptions"].is_null() => format!("no: {}", r["assumptions"]),
        Some("unknown") => (r["blockedBy"].as_array().into_iter().flatten())
            .filter_map(|b| b["kind"].as_str())
            .collect::<Vec<_>>()
            .join(" "),
        other => other.unwrap_or("no answer").to_string(),
    }
}

#[test]
fn a_call_that_is_not_followed_blocks_a_no_wherever_it_stands() {
    let source = [
        object(50100, "Open", ""),
        object(50103, "Shut", "local "),
        AROUND.to_string(),
    ]
    .concat();
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("app.json"),
        r#"{"id":"11980000-0000-4000-8000-000000001198","name":"Unread","publisher":"t","version":"1.0.0.0"}"#,
    );
    write(&dir.path().join("src/a.al"), &source);

    let mut wrong = Vec::new();
    for (at, _) in WHERE {
        for (call, _) in CALLS {
            for (object, closed) in [
                ("Open", false),
                ("Open", true),
                ("Shut", false),
                ("Shut", true),
            ] {
                let want = match (call, closed) {
                    ("Nothing", _) => "no",
                    ("Run" | "Lost", _) => "cone-unresolved-call",
                    ("Ref", _) => "record-table-unresolved",
                    // The loaded implementation runs the A and B of `Open`.
                    ("Busy", _) if object == "Open" => "yes",
                    // The option closes an interface over its loaded implementations: here are none.
                    ("Orphan", _) | (_, false) => "open-world-dispatch",
                    (_, true) => r#"no: ["closed-world"]"#,
                };
                let routine = format!("{object}::{at}{call}");
                let is = said(&ask(
                    dir.path(),
                    ("src/a.al", &source),
                    &routine,
                    object,
                    closed,
                ));
                let right = is == want || (want.contains('-') && is.split(' ').any(|k| k == want));
                if !right {
                    wrong.push(format!(
                        "{routine}, closed world {closed}: {is}, want {want}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-201's exception stands beside `closed-world`: the option says nothing about the global trigger
/// that the stored write may run.
#[test]
fn a_no_of_the_closed_world_keeps_the_exception_for_global_triggers() {
    const AL: &str = r#"
interface "Quiet" { procedure Act(); }
codeunit 50101 "Quiet One" implements "Quiet"
{
    procedure Act() begin end;
}
table 50104 "Row" { fields { field(1; K; Integer) { } } }
codeunit 50100 "Work"
{
    procedure Go(Q: Interface "Quiet"; R: Record "Row")
    begin
        Q.Act();
        HelpA(); HelpB();
        R.Insert(true);
        Commit();
    end;

    local procedure HelpA() begin DoA(); end; // GoA
    local procedure HelpB() begin DoB(); end; // GoB
    local procedure DoA() begin end;
    local procedure DoB() begin end;
}
codeunit 50110 "Setup"
{
    EventSubscriberInstance = Manual;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure Turn(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    begin
        if TableId = Database::"Row" then
            OnDatabaseInsert := true;
    end;
}
codeunit 50111 "Runs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseInsert', '', false, false)]
    local procedure DbInsert(RecRef: RecordRef)
    begin
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("app.json"),
        r#"{"id":"11980000-0000-4000-8000-000000001198","name":"Unread","publisher":"t","version":"1.0.0.0"}"#,
    );
    write(&dir.path().join("src/a.al"), AL);
    let file = ("src/a.al", AL);
    let open = said(&ask(dir.path(), file, "Go", "Go", false));
    assert!(open.contains("open-world-dispatch"), "{open}");
    let closed = said(&ask(dir.path(), file, "Go", "Go", true));
    let want = r#"no: ["closed-world","global-triggers-not-followed"]"#;
    assert_eq!(closed, want);
}

/// Only subscribers register a `Telemetry Logger` of System Application, so "no other subscribers" is
/// enough for a `no` there. Past a `COMMIT` elsewhere the routine must ask for it: without
/// `--closed-world` the answer stays `unknown`.
#[test]
fn a_logger_that_subscribers_register_needs_the_option_too() {
    const AL: &str = r#"
interface "Telemetry Logger" { procedure LogMessage(Msg: Text); }
codeunit 50100 "Work"
{
    procedure Go(Logger: Interface "Telemetry Logger")
    begin
        Logger.LogMessage('x');
        HelpA(); HelpB(); Commit();
    end;

    // Whether it commits is not known: the number says which table `Load` holds.
    procedure Behind(Logger: Interface "Telemetry Logger"; TableNo: Integer)
    var
        Load: RecordRef;
    begin
        Logger.LogMessage('x');
        HelpA(); HelpB();
        Load.Open(TableNo);
        CommitForCrate(Load);
    end;

    local procedure CommitForCrate(var Load: RecordRef)
    begin
        if Load.Number <> Database::"Crate" then
            exit;
        Commit();
    end;

    local procedure HelpA() begin DoA(); end; // LogA
    local procedure HelpB() begin DoB(); end; // LogB
    local procedure DoA() begin end;
    local procedure DoB() begin end;
}
codeunit 50101 "Logger" implements "Telemetry Logger"
{
    procedure LogMessage(Msg: Text) begin end;
}
table 50102 "Crate" { fields { field(1; K; Integer) { } } }
"#;
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("app.json"),
        r#"{"id":"63ca2fa4-4f03-4f2b-a480-172fef340d3f","name":"System Application","publisher":"Microsoft","version":"1.0.0.0"}"#,
    );
    write(&dir.path().join("src/a.al"), AL);

    let open = ask(dir.path(), ("src/a.al", AL), "Go", "Log", false);
    assert_eq!(said(&open), "open-world-dispatch", "{open:#}");
    let commits = prove(dir.path(), "Behind", &["may-commit"]);
    assert_eq!(commits["answer"], "unknown", "{commits:#}");
    // The option gives `Go` a `no`. Where may-commit itself is `unknown`, the `no` is as old as the question.
    // Each names the weakest assumption that is enough.
    for (routine, closed) in [("Go", true), ("Behind", false), ("Behind", true)] {
        let r = ask(dir.path(), ("src/a.al", AL), routine, "Log", closed);
        assert_eq!(r["answer"], "no", "{routine} {closed}: {r:#}");
        assert_eq!(
            r["assumptions"],
            serde_json::json!(["loaded-subscribers"]),
            "{routine} {closed}: {r:#}"
        );
    }
}

/// Ways from a call that isn't followed to A and B that no edge shows, though only `local` and `internal`
/// procedures lead there: a call in a dependency's own code, an extension of ours that declares the
/// procedure called on a page whose app isn't loaded, or that such a page starts as a part, a call that
/// is another one in another build, and a notification's action, which the platform starts by the name
/// in a text while a page is open.
#[test]
fn no_shape_of_the_code_around_a_and_b_makes_the_no_firm() {
    const DEP: &str = r#"
codeunit 60000 "D Work"
{
    procedure Some() begin HelpA(); HelpB(); Commit(); end;
    procedure Both() begin HelpA(); Commit(); HelpB(); end;
    local procedure HelpA() begin DoA(); end; // DepA
    local procedure HelpB() begin DoB(); end; // DepB
    local procedure DoA() begin end;
    local procedure DoB() begin end;
}
"#;
    const WS: &str = r#"
codeunit 50100 "Work"
{
    internal procedure InDependency()
    var
        Missing: Codeunit "Not Loaded";
        W: Codeunit "D Work";
    begin
        Missing.DoIt();
        W.Some();
    end;

    internal procedure ByExtension()
    var
        P: Page "Page Not Loaded";
    begin
        P.Both();
        HelpA(); HelpB(); Commit();
    end;

    internal procedure ByPart()
    begin
        Page.RunModal(Page::"Host");
        HelpA(); HelpB(); Commit();
    end;

    internal procedure ByAction()
    var
        Missing: Codeunit "Not Loaded";
        N: Notification;
    begin
        N.AddAction('Go', Codeunit::"Work", 'OnClick');
        N.Send();
        Missing.DoIt();
        HelpA(); HelpB(); Commit();
    end;

    internal procedure ByActionOnPage()
    var
        N: Notification;
    begin
        N.AddAction('Go', Codeunit::"Work", 'OnClick');
        N.Send();
        Page.RunModal(Page::"Own");
        HelpA(); HelpB(); Commit();
    end;

    internal procedure OnClick(N: Notification)
    begin
        HelpA(); Commit(); HelpB();
    end;

    internal procedure HelpA() begin DoA(); end; // WsA
    internal procedure HelpB() begin DoB(); end; // WsB
    local procedure DoA() begin end;
    local procedure DoB() begin end;
}
page 50101 "Own" { }
pageextension 50103 "Not Loaded Ext" extends "Page Not Loaded"
{
    internal procedure Both()
    var
        W: Codeunit "Work";
    begin
        W.HelpA(); Commit(); W.HelpB();
    end;
}
page 50102 "Host"
{
    layout { area(Content) { part(P; "Part Not Loaded") { } } }
}
pageextension 50104 "Not Loaded Part Ext" extends "Part Not Loaded"
{
    trigger OnOpenPage()
    var
        W: Codeunit "Work";
    begin
        W.HelpA(); Commit(); W.HelpB();
    end;
}
codeunit 50105 "Quiet"
{
    procedure Act() begin end;
}
codeunit 50106 "Busy"
{
    procedure Act()
    var
        W: Codeunit "Work";
    begin
        W.HelpA(); Commit(); W.HelpB();
    end;
}
codeunit 50107 "Builds"
{
    // al-sem reads one of the two arms: in one of these routines that is the harmless one.
    internal procedure QuietFirst(
#if OLD
        H: Codeunit "Quiet"
#else
        H: Codeunit "Busy"
#endif
    )
    var
        W: Codeunit "Work";
    begin
        H.Act();
        W.HelpA(); W.HelpB(); Commit();
    end;

    internal procedure BusyFirst(
#if OLD
        H: Codeunit "Busy"
#else
        H: Codeunit "Quiet"
#endif
    )
    var
        W: Codeunit "Work";
    begin
        H.Act();
        W.HelpA(); W.HelpB(); Commit();
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(
        &dir.path().join("dep/app.json"),
        r#"{"id":"11980000-0000-4000-8000-000000001199","name":"Dep","publisher":"t","version":"1.0.0.0"}"#,
    );
    write(&dir.path().join("dep/src/dep.al"), DEP);
    write(
        &ws.join("app.json"),
        r#"{"id":"11980000-0000-4000-8000-000000001198","name":"Ways","publisher":"t","version":"1.0.0.0",
            "dependencies":[{"id":"11980000-0000-4000-8000-000000001199","name":"Dep","publisher":"t","version":"1.0.0.0"}]}"#,
    );
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../dep"]}"#,
    );
    write(&ws.join("src/ws.al"), WS);

    let mut wrong = Vec::new();
    for closed in [false, true] {
        for (routine, file, marks, want) in [
            (
                "InDependency",
                ("dep.al", DEP),
                "Dep",
                "cone-unresolved-call",
            ),
            ("ByExtension", ("ws.al", WS), "Ws", "cone-unresolved-call"),
            ("ByPart", ("ws.al", WS), "Ws", "coverage-incomplete"),
            ("ByAction", ("ws.al", WS), "Ws", "cone-unresolved-call"),
        ] {
            let is = said(&ask(&ws, file, routine, marks, closed));
            if !is.contains(want) {
                wrong.push(format!(
                    "{routine}, closed world {closed}: {is}, want {want}"
                ));
            }
        }
        let builds =
            ["QuietFirst", "BusyFirst"].map(|r| said(&ask(&ws, ("ws.al", WS), r, "Ws", closed)));
        if builds.iter().any(|is| is.starts_with("no"))
            || !builds.contains(&"coverage-incomplete".to_string())
        {
            wrong.push(format!("builds, closed world {closed}: {builds:?}"));
        }
        // Every call is followed here. What the user does on the page isn't, and the `no` says so.
        let r = ask(&ws, ("ws.al", WS), "ByActionOnPage", "Ws", closed);
        let label = r["assumptions"]
            .to_string()
            .contains("page-user-actions-not-followed");
        if r["answer"] != "no" || !label {
            wrong.push(format!("ByActionOnPage, closed world {closed}: {r:#}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
