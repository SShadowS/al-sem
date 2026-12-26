//! `prove commit-between` through a table event's subscriber: two reasons why it may not run, told
//! apart. A `Manual` one may be unbound, or bound as several instances that each run; one that exits
//! first thing for a temporary record runs once or not at all.

use std::process::Command;

const SRC: &str = r#"table 50100 "G Guarded" { fields { field(1; "No."; Code[20]) { } } }
table 50101 "G Manual" { fields { field(1; "No."; Code[20]) { } } }
table 50102 "G Both" { fields { field(1; "No."; Code[20]) { } } }
table 50103 "G Quiet" { fields { field(1; "No."; Code[20]) { } } }
table 50104 "G Quiet Manual" { fields { field(1; "No."; Code[20]) { } } }
codeunit 50100 "G Automatic"
{
    [EventSubscriber(ObjectType::Table, Database::"G Guarded", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnGuarded(var Rec: Record "G Guarded")
    begin
        if Rec.IsTemporary() then
            exit;
        Commit();
    end;

    [EventSubscriber(ObjectType::Table, Database::"G Quiet", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnQuiet(var Rec: Record "G Quiet")
    var
        S: Codeunit "G Steps";
    begin
        if Rec.IsTemporary() then
            exit;
        S.One(); // in-guarded
    end;

    [EventSubscriber(ObjectType::Table, Database::"G Quiet", 'OnBeforeModifyEvent', '', false, false)]
    [EventSubscriber(ObjectType::Table, Database::"G Quiet", 'OnAfterModifyEvent', '', false, false)]
    local procedure OnTwoEvents(var Rec: Record "G Quiet")
    var
        S: Codeunit "G Steps";
    begin
        if Rec.IsTemporary() then
            exit;
        Commit();
        S.One(); // in-two-events
    end;
}
#if AUTOMATIC
codeunit 50104 "G Either"
{
    [EventSubscriber(ObjectType::Table, Database::"G Quiet", 'OnAfterDeleteEvent', '', false, false)]
    local procedure OnEither(var Rec: Record "G Quiet")
    begin
        if Rec.IsTemporary() then
            exit;
    end;
}
#else
codeunit 50104 "G Either"
{
    EventSubscriberInstance = Manual;

    [EventSubscriber(ObjectType::Table, Database::"G Quiet", 'OnAfterDeleteEvent', '', false, false)]
    local procedure OnEither(var Rec: Record "G Quiet")
    var
        S: Codeunit "G Steps";
    begin
        if Rec.IsTemporary() then
            exit;
        S.One(); // in-either
    end;
}
#endif
codeunit 50101 "G By Hand"
{
    EventSubscriberInstance = Manual;

    [EventSubscriber(ObjectType::Table, Database::"G Manual", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnManual(var Rec: Record "G Manual")
    begin
        Commit();
    end;

    [EventSubscriber(ObjectType::Table, Database::"G Both", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnBoth(var Rec: Record "G Both")
    begin
        if Rec.IsTemporary() then
            exit;
        Commit();
    end;

    [EventSubscriber(ObjectType::Table, Database::"G Quiet Manual", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnQuietManual(var Rec: Record "G Quiet Manual")
    var
        S: Codeunit "G Steps";
    begin
        if Rec.IsTemporary() then
            exit;
        S.One(); // in-manual
    end;
}
codeunit 50102 "G Steps"
{
    procedure One() begin end;
    procedure Two() begin end;
}
codeunit 50103 "G Work"
{
    var
        S: Codeunit "G Steps";

    procedure Guarded(var Row: Record "G Guarded")
    begin
        S.One(); // guarded-a
        Row.Insert();
        S.Two(); // guarded-b
    end;

    procedure Manual()
    var
        Row: Record "G Manual";
    begin
        S.One(); // manual-a
        Row.Insert();
        S.Two(); // manual-b
    end;

    procedure Both(var Row: Record "G Both")
    begin
        S.One(); // both-a
        Row.Insert();
        S.Two(); // both-b
    end;

    procedure Outer(var Row: Record "G Guarded")
    begin
        S.One(); // outer-a
        Row.Insert();
        Commit();
        S.Two(); // outer-b
    end;

    procedure FromGuarded(var Row: Record "G Quiet")
    begin
        Commit();
        Row.Insert();
        S.Two(); // from-guarded-b
    end;

    procedure FromTwoEvents(var Row: Record "G Quiet")
    begin
        Row.Modify();
        S.Two(); // from-two-events-b
    end;

    procedure FromEither(var Row: Record "G Quiet")
    begin
        Commit();
        Row.Delete();
        S.Two(); // from-either-b
    end;

    procedure FromManual(var Row: Record "G Quiet Manual")
    begin
        Commit();
        Row.Insert();
        S.Two(); // from-manual-b
    end;

    procedure AfterGuarded(var Row: Record "G Quiet")
    begin
        Row.Insert();
        Commit();
        S.Two(); // after-guarded-b
    end;
}
"#;

/// The answer, and each blocker as `kind: detail`.
fn ask(routine: &str, a: &str, b: &str) -> (String, Vec<String>) {
    let at = |tag: &str| {
        let tag = format!("// {tag}");
        let line = SRC.lines().position(|l| l.ends_with(&tag));
        format!("a.al:{}", line.unwrap_or_else(|| panic!("no {tag}")) + 1)
    };
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e1074000-0000-4000-8000-0000000000de","name":"E1074","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("a.al"), SRC).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", t.path().to_str().unwrap()])
        .args([&format!("G Work::{routine}"), "commit-between"])
        .args(["--after", &at(a), "--before", &at(b)])
        .args(["--single-app", "--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
    let r = &v["payload"]["result"];
    let blockers = r["blockedBy"].as_array().into_iter().flatten();
    let text = |x: &serde_json::Value| x.as_str().unwrap_or_default().to_string();
    (
        r["answer"]
            .as_str()
            .unwrap_or_else(|| panic!("{v:#}"))
            .into(),
        blockers
            .map(|b| format!("{}: {}", text(&b["kind"]), text(&b["detail"])))
            .collect(),
    )
}

/// The guard is the only reason given, and it names the record and the subscriber.
fn assert_unknown_by_guard((answer, why): (String, Vec<String>), subscriber: &str) {
    assert_eq!(answer, "unknown", "{why:#?}");
    assert_eq!(why.len(), 1, "{why:#?}");
    assert!(
        why[0].starts_with("temp-state-depends-on-caller: "),
        "{why:#?}"
    );
    assert!(why[0].contains("Row in"), "{why:#?}");
    assert!(why[0].contains(subscriber), "{why:#?}");
}

/// The commit runs only if the subscriber passes its guard.
#[test]
fn a_commit_behind_an_undecided_guard_is_unknown_and_names_the_guard() {
    assert_unknown_by_guard(ask("Guarded", "guarded-a", "guarded-b"), "OnGuarded");
    assert_unknown_by_guard(ask("Both", "both-a", "both-b"), "OnBoth");
}

/// The commit is outside; A is reached only if the subscriber passes its guard.
#[test]
fn a_site_behind_an_undecided_guard_names_the_guard() {
    let got = ask("AfterGuarded", "in-guarded", "after-guarded-b");
    assert_unknown_by_guard(got, "OnQuiet");
}

#[test]
fn a_commit_that_may_run_whatever_the_guard_decides_stays_yes() {
    for (routine, a, b) in [
        ("Manual", "manual-a", "manual-b"),
        ("Outer", "outer-a", "outer-b"),
    ] {
        let (answer, why) = ask(routine, a, b);
        assert_eq!(answer, "yes", "{routine}: {why:#?}");
    }
}

/// The only commit runs before A. A guard cannot make the subscriber run twice, so nothing comes
/// between; a manual binding can (one run per instance).
#[test]
fn only_a_manual_binding_may_run_a_subscriber_twice() {
    let (answer, why) = ask("FromGuarded", "in-guarded", "from-guarded-b");
    assert_eq!(answer, "no", "{why:#?}");
    for (routine, a, b) in [
        ("FromManual", "in-manual", "from-manual-b"),
        // Bound by hand in one build only.
        ("FromEither", "in-either", "from-either-b"),
    ] {
        let (answer, why) = ask(routine, a, b);
        assert_eq!(answer, "unknown", "{routine}: {why:#?}");
        assert!(why.iter().any(|w| w.contains("bound manually")), "{why:#?}");
    }
}

/// Commit, A, Commit, A, B: the subscriber runs for the operation's OnBefore and its OnAfter event.
#[test]
fn a_subscriber_of_two_events_of_one_operation_runs_twice() {
    let (answer, why) = ask("FromTwoEvents", "in-two-events", "from-two-events-b");
    assert_eq!(answer, "unknown", "{why:#?}");
    assert!(why.iter().any(|w| w.contains("several events")), "{why:#?}");
}
