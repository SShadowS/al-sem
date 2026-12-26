//! ENG-1138: a `local` event raised only with a temporary record makes its subscriber's parameter a
//! temporary one, but only while nothing calls the subscriber itself: such a call may pass a stored
//! record, and the subscriber's write is then a write to the database. Each guard:
//! `program::model::event_param_temp::tests`.

use crate::cli_eng1091_event_raises_not_seen::{answer, lib};
use std::process::Command;

/// `prove <ask>`, where `Sub.Direct` runs `call` and `Sub.Handle` subscribes to `Pub.OnX`.
fn prove(call: &str, ask: &[&str]) -> String {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"11380000-0000-4000-8000-0000000000aa","name":"Ws","publisher":"probe","version":"1.0.0.0","runtime":"13.0"}"#,
    )
    .unwrap();
    let ws = format!(
        r#"table 50100 Row
{{
    fields {{ field(1; K; Integer) {{ }} }}
    keys {{ key(PK; K) {{ }} }}
}}
codeunit 50100 Pub
{{
    [IntegrationEvent(false, false)]
    local procedure OnX(var Row: Record Row)
    begin
    end;

    procedure Raise()
    var
        TempRow: Record Row temporary;
    begin
        OnX(TempRow);
    end;
}}
codeunit 50101 Sub
{{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnX', '', false, false)]
    local procedure Handle(var Row: Record Row)
    begin
        Row.Insert();
        After();
    end;

    procedure Direct()
    var
        Row: Record Row;
    begin
        {call}
    end;

    local procedure After()
    begin
    end;
}}
"#
    );
    std::fs::write(t.path().join("Ws.al"), ws).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(t.path())
        .args(ask)
        .args(["--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
    let r = &v["payload"]["result"];
    r["answer"].as_str().unwrap_or_else(|| panic!("{v}")).into()
}

/// Break: without `may_be_called`, the first two rows say `no`. The raise passes a temporary record all the
/// same, so the raiser still writes nothing.
#[test]
fn a_direct_call_with_a_stored_record_writes_it() {
    let writes = |routine| [routine, "writes-table:Row"];
    let pending = [
        "Sub.After",
        "callers-have-pending-writes",
        "--no-dependents",
    ];
    let answers = [
        prove("Handle(Row);", &writes("Sub.Direct")),
        prove("Handle(Row);", &pending),
        prove("Handle(Row);", &writes("Pub.Raise")),
        prove("", &writes("Sub.Direct")),
        prove("", &pending),
    ];
    assert_eq!(answers, ["yes", "yes", "no", "no", "no"]);
}

/// A dependency's subscriber, called by a routine of its object that the workspace never reaches, so that
/// caller is not in the model. Break: without `complete` in `may_be_called`, the last row says `no`.
#[test]
fn a_call_the_model_leaves_out_may_pass_a_stored_record() {
    let with = |call: &str| {
        let lib = lib("");
        let end = "        OnDone();\n    end;\n";
        assert_eq!(lib.matches(end).count(), 1);
        let other = format!(
            "{end}\n    procedure Other()\n    var\n        Row: Record \"Row\";\n    begin\n        {call}\n    end;\n"
        );
        answer(&lib.replace(end, &other), "R.Temporary();")
    };
    assert_eq!(with(""), "no");
    assert_eq!(with("WriteRow(Row);"), "unknown");
}

/// The same, but the subscriber is not `local`, and the call is in another object and does not resolve: nothing
/// in the model names it. Break: without the question whether the subscriber is a dependency's in
/// `may_be_called`, it says `no`.
#[test]
fn an_unread_call_from_another_object_may_pass_a_stored_record() {
    let lib = lib("");
    let local = "local procedure WriteRow";
    assert_eq!(lib.matches(local).count(), 1);
    let far = r#"codeunit 70103 "Far"
{
    procedure Go()
    var
        Row: Record "Row";
        W: Codeunit "Writer";
    begin
        with W do
            WriteRow(Row);
    end;
}
"#;
    let lib = lib.replace(local, "procedure WriteRow") + far;
    assert_eq!(answer(&lib, "R.Temporary();"), "unknown");
}
