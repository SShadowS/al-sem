//! ENG-784: a loop's own `Next` is its own also when the resolver, not the body walk, makes the
//! record operation: on a base object's `protected var` and on a call's result. Such an operation
//! always said "not in the `until`", so d10 read `until P.Next() = 0` as an extra advance, and d1
//! and d2 as a database read in the loop.
//!
//! Each `Prot…` row has an `Own…` partner on the extension's own global, which the body walk sees.

use std::collections::BTreeSet;
use std::process::Command;

const SOURCE: &str = r#"table 50940 "N Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Note; Text[50]) { }
    }
    keys { key(PK; "No.") { Clustered = true; } }
}
page 50941 "N Page"
{
    SourceTable = "N Row";
    protected var
        P: Record "N Row";
}
pageextension 50942 "N Page Ext" extends "N Page"
{
    var
        G: Record "N Row";
        N: Integer;

    procedure OwnUntil()
    begin
        if G.FindSet(true) then
            repeat
                G.Delete();
            until G.Next() = 0;
    end;
    procedure ProtUntil()
    begin
        if P.FindSet(true) then
            repeat
                P.Delete();
            until P.Next() = 0;
    end;
    procedure OwnWhile()
    begin
        if G.FindSet(true) then
            while G.Next() <> 0 do
                G.Delete();
    end;
    procedure ProtWhile()
    begin
        if P.FindSet(true) then
            while P.Next() <> 0 do
                P.Delete();
    end;
    // An extra advance in the body still fires.
    procedure OwnExtra()
    begin
        if G.FindSet(true) then
            repeat
                G.Delete();
                G.Next();
            until G.Next() = 0;
    end;
    procedure ProtExtra()
    begin
        if P.FindSet(true) then
            repeat
                P.Delete();
                P.Next();
            until P.Next() = 0;
    end;
    // Opened elsewhere, so only the `until` says the `Next` is the loop's own.
    procedure OwnDrain()
    begin
        repeat
            N += 1;
        until G.Next() = 0;
    end;
    procedure ProtDrain()
    begin
        repeat
            N += 1;
        until P.Next() = 0;
    end;
    // The inner loop's `until` is not the outer loop's step.
    procedure OwnNested()
    begin
        if G.FindSet(true) then
            repeat
                G.Delete();
                repeat
                    N += 1;
                until G.Next() = 0;
            until G.Next() = 0;
    end;
    procedure ProtNested()
    begin
        if P.FindSet(true) then
            repeat
                P.Delete();
                repeat
                    N += 1;
                until P.Next() = 0;
            until P.Next() = 0;
    end;
    procedure Done(): Boolean
    begin
        exit(N > 5);
    end;
    // Several calls in one `until`: only a `Next` is the loop's step, a `Get` is a read.
    procedure OwnTwoCalls()
    begin
        repeat
            N += 1;
        until (G.Next() = 0) or Done();
    end;
    procedure ProtTwoCalls()
    begin
        repeat
            N += 1;
        until (P.Next() = 0) or Done();
    end;
    procedure OwnUntilGet()
    begin
        repeat
            N += 1;
        until (G.Next() = 0) or G.Get('x');
    end;
    procedure ProtUntilGet()
    begin
        repeat
            N += 1;
        until (P.Next() = 0) or P.Get('x');
    end;
    procedure OwnDrainExtra()
    begin
        repeat
            G.Next();
        until G.Next() = 0;
    end;
    procedure ProtDrainExtra()
    begin
        repeat
            P.Next();
        until P.Next() = 0;
    end;
}
codeunit 50943 "N Events"
{
    var
        Kept: Record "N Row";
        N: Integer;

    [IntegrationEvent(false, false)]
    procedure OnDrained()
    begin
    end;
    [IntegrationEvent(false, false)]
    procedure OnRead()
    begin
    end;
    procedure GetRow(): Record "N Row"
    begin
        exit(Kept);
    end;
    procedure RaisesDrained()
    var
        I: Integer;
    begin
        for I := 1 to 9 do
            OnDrained();
    end;
    procedure RaisesRead()
    var
        I: Integer;
    begin
        for I := 1 to 9 do
            OnRead();
    end;
}
codeunit 50944 "N Subs"
{
    var
        Ev: Codeunit "N Events";
        N: Integer;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"N Events", 'OnDrained', '', false, false)]
    local procedure Drains()
    begin
        repeat
            N += 1;
        until Ev.GetRow().Next() = 0;
    end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"N Events", 'OnRead', '', false, false)]
    local procedure Reads()
    begin
        repeat
            Ev.GetRow().Next();
        until Ev.GetRow().Next() = 0;
    end;
}
"#;

/// The rows of `among` that `detector` reports with `reason` in the text, found as words of its
/// findings' texts.
fn firing(ws: &std::path::Path, detector: &str, reason: &str, among: &[&str]) -> BTreeSet<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("analyze")
        .arg(ws)
        .args(["--detector", detector, "--format", "json", "--scope", "all"])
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
                if m.get("detector").and_then(|d| d.as_str()) == Some(detector)
                    && let Some(text) = m.get("rootCause").and_then(|r| r.as_str())
                    && text.contains(reason)
                {
                    names.extend(
                        text.split(|c: char| !c.is_alphanumeric())
                            .filter(|w| among.contains(w))
                            .map(str::to_string),
                    );
                }
                stack.extend(m.values());
            }
            serde_json::Value::Array(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    names
}

/// Discrimination, each break alone:
/// - the operation's `in_until_condition` back to `false`: fails `ProtUntil`, `ProtDrain` and
///   `RaisesDrained`;
/// - the `while` operations not added to the loop: fails `ProtWhile`;
/// - d10 takes any loop's `until` for this loop's: fails `OwnNested` and `ProtNested`.
#[test]
fn a_loops_own_next_is_its_own_on_a_protected_record_and_a_call_result() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7840784-0000-4000-8000-0000000000aa","name":"ENG784","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), SOURCE).unwrap();
    let rows =
        |names: &[&str]| -> BTreeSet<String> { names.iter().map(|n| (*n).to_string()).collect() };
    let got = (
        firing(
            t.path(),
            "d10-self-modifying-loop",
            // d10 may report a global's loop for another reason (it cannot see the key).
            "also runs Next on",
            &[
                "OwnUntil",
                "ProtUntil",
                "OwnWhile",
                "ProtWhile",
                "OwnExtra",
                "ProtExtra",
                "OwnNested",
                "ProtNested",
            ],
        ),
        firing(
            t.path(),
            "d1-db-op-in-loop",
            "",
            &[
                "OwnDrain",
                "ProtDrain",
                "OwnDrainExtra",
                "ProtDrainExtra",
                "OwnTwoCalls",
                "ProtTwoCalls",
                "OwnUntilGet",
                "ProtUntilGet",
            ],
        ),
        firing(
            t.path(),
            "d2-event-fanout-in-loop",
            "",
            &["RaisesDrained", "RaisesRead"],
        ),
    );
    assert_eq!(
        got,
        (
            rows(&["OwnExtra", "ProtExtra", "OwnNested", "ProtNested"]),
            rows(&[
                "OwnDrainExtra",
                "ProtDrainExtra",
                "OwnUntilGet",
                "ProtUntilGet",
            ]),
            rows(&["RaisesRead"]),
        ),
        "(d10, d1, d2)"
    );
}
