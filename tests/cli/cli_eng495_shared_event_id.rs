//! ENG-495 (sol r1 P3): one event id with two publishers, from source to `alsem events fanout`. Two `#if` arms
//! declare the event with other parameters (alc 18.0.41 compiles each build; probes in
//! `/work/.al-sem/engine-notes/eng495/`), so the model holds two event symbols with one id. The unit tests in
//! `event_flow::tests` state that shape by hand; this one asks the source → model step for it, so a model
//! that kept one symbol per id fails here. (A subscriber of such an event is bound to neither publisher today:
//! the binder reads the two arms as a "publisher overload ambiguous", carded ENG-571; not this test's subject.)
//!
//! Proof (2026-12-10, `cargo test --test cli cli_eng495_shared_event_id::`): `program::model::events` keeping
//! one symbol per event id (the `#if` rows' symbols reduced to the first) fails it with one entry; reverted,
//! green.

use serde_json::Value;
use std::process::Command;

#[test]
fn both_publishers_of_an_event_id_reach_events_fanout() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"49549549-0000-4000-8000-000000000495","name":"E495","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(
        t.path().join("src/E.al"),
        r#"codeunit 50495 "E495 Pub"
{
#if ENG495A
    [IntegrationEvent(false, false)]
    procedure OnIf(A: Integer)
    begin
    end;
#else
    [IntegrationEvent(false, false)]
    procedure OnIf(A: Text)
    begin
    end;
#endif
}
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "fanout"])
        .arg(t.path())
        .args(["--format", "json", "--deterministic"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).expect("json");
    let entries = v["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 2, "one entry per publisher: {v:#}");
    assert_eq!(
        entries[0]["eventId"], entries[1]["eventId"],
        "one event id: {v:#}"
    );
    assert_ne!(
        entries[0]["publisher"], entries[1]["publisher"],
        "two publishers: {v:#}"
    );
}
