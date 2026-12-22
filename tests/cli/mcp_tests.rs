//! `alsem_tests` through the MCP server (agent-tasks design §4.6-4.7, C-7,
//! C-10's revision vector): its stdout is `alsem tests`' bytes, it runs as a
//! composite request over the production engine and one test-universe engine
//! per test app, and explain never starts a test engine.
//!
//! Fixture: `tests/fixtures/test-universe`, copied into a temporary folder
//! with a `.git` marker (as `cli_tests_selection` does).

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::mcp_server::{Server, cli_bytes, envelope};

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
        }
    }
}

fn repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    copy_dir(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test-universe"),
        t.path(),
    );
    std::fs::create_dir(t.path().join(".git")).unwrap();
    t
}

fn cli(ws: &Path, args: &[&str]) -> (Vec<u8>, u8) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("tests")
        .args(args)
        .arg("--")
        .arg(ws)
        .output()
        .unwrap();
    (out.stdout, out.status.code().unwrap_or(255) as u8)
}

fn engines(s: &mut Server, id: i64) -> Vec<Value> {
    // Output validation §5.4: the text block is the compact status; the
    // full document is `structuredContent`.
    let r = s.call(id, "alsem_status", json!({}));
    r["structuredContent"]["engines"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The byte contract and the composite: `alsem_tests` answers exactly what
/// `alsem tests` prints (human and JSON); the envelope's `revisions` names the
/// production revision and the test universe's (`tests:<key>`); after it,
/// status lists a test engine. Before it, an explain call starts none (C-7).
///
/// DISCRIMINATION (2026-11-05): starting the select part on the production
/// engine (the `Target::Tests` arm keyed like `Target::Production`) is
/// refused by that engine ("workspace '…/Test' is not this session's"): the
/// answer is `test-app-not-analyzed` and the byte comparison fails;
/// reverted, passes.
#[test]
fn alsem_tests_answers_the_clis_bytes_through_two_engines() {
    let t = repo();
    let ws = t.path().join("App");
    let mut s = Server::ready(&ws, None);
    let r = s.call(1, "alsem_explain", json!({"routines": ["TU Core::Post"]}));
    let human = envelope(&r)["stdoutText"].as_str().unwrap().to_string();
    assert!(human.contains("1 test app discovered (TU Production Tests); not analyzed"));
    let before = engines(&mut s, 2);
    assert_eq!(before.len(), 1, "explain starts no test engine: {before:?}");

    for (i, (args, cli_args)) in [
        (
            json!({"routines": ["TU Core::Post"]}),
            vec!["--routine=TU Core::Post", "--tier=local", "--format=human"],
        ),
        (
            json!({"routines": ["TU Core::Audited"], "format": "json"}),
            vec![
                "--routine=TU Core::Audited",
                "--tier=local",
                "--format=json",
            ],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let r = s.call(10 + i as i64, "alsem_tests", args);
        let env = envelope(&r);
        let (stdout, _, exit) = cli_bytes(&env);
        // Output validation §6.1: the front end passes `--surface=mcp`.
        let mut cli_args = cli_args;
        cli_args.push("--surface=mcp");
        let (want, want_exit) = cli(&ws, &cli_args);
        assert_eq!(
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&want),
            "the CLI's bytes"
        );
        assert_eq!(exit, want_exit);
        let revs = &env["revisions"];
        assert!(revs["production"]["revision"].is_object(), "{env}");
        assert_eq!(revs["tests"].as_array().unwrap().len(), 1, "{env}");
        assert!(
            revs["tests"][0]["universe"]
                .as_str()
                .unwrap()
                .starts_with("tests:"),
            "{env}"
        );
    }
    let after = engines(&mut s, 20);
    assert_eq!(
        after.len(),
        2,
        "the production and the test engine: {after:?}"
    );
    assert!(s.finish().success());
}

/// Milestone C item 3, the `test-config` freshness category: after an
/// `alsem_tests` answer, a change of `.al-sem.json` `testApps` shows in
/// `alsem_status` on the production engine (category `test-config`, the
/// headline's "Test scope changed"), while the engine itself stays fresh
/// (it is no input of its revision). The next `alsem_tests` rediscovers (the
/// scope is off: no test universe is asked), the status agrees again, and
/// the test engine the earlier discovery started is retired with its
/// descriptor (the cached discovery is invalidated).
///
/// DISCRIMINATION (2026-11-05): (a) not recording the scope
/// (`record_test_scope` returning at its start) fails at the first status
/// call (no `testScope` on the check: `null` where `false` is due); (c)
/// `apply_test_config` never seeing a change (`changed` forced false) fails
/// at "the testApps change shows"; (b)
/// skipping the retire (`dropped` forced empty) fails at "the out-of-scope
/// test engine is retired"; each restored, passes.
#[test]
fn a_test_apps_change_shows_in_status_and_is_rediscovered() {
    let t = repo();
    let ws = t.path().join("App");
    let mut s = Server::ready(&ws, None);
    let production = |list: &[Value]| -> Value {
        list.iter()
            .find(|e| e["universe"] != "tests")
            .cloned()
            .unwrap_or_else(|| panic!("a production engine: {list:?}"))
    };
    let env = envelope(&s.call(1, "alsem_tests", json!({"routines": ["TU Core::Post"]})));
    assert_eq!(
        env["revisions"]["tests"].as_array().map(Vec::len),
        Some(1),
        "{env}"
    );
    let p = production(&engines(&mut s, 2));
    assert_eq!(p["check"]["testScope"]["changed"], false, "{p}");
    assert_eq!(p["check"]["fresh"], true, "{p}");

    std::fs::write(ws.join(".al-sem.json"), r#"{"testApps": []}"#).unwrap();
    let p = production(&engines(&mut s, 3));
    let check = &p["check"];
    assert_eq!(
        check["testScope"]["changed"], true,
        "the testApps change shows: {p}"
    );
    assert_eq!(check["testScope"]["now"], json!([]), "{p}");
    assert!(
        check["categories"]
            .as_array()
            .is_some_and(|c| c.contains(&json!("test-config"))),
        "{p}"
    );
    assert_eq!(
        check["fresh"], true,
        "the engine's own inputs did not move: {p}"
    );
    assert!(
        check["refreshClass"]["class"].is_null(),
        "no refresh of this engine: {p}"
    );
    assert!(
        p["headline"]
            .as_str()
            .is_some_and(|h| h.contains("Test scope changed")),
        "{p}"
    );

    let env = envelope(&s.call(4, "alsem_tests", json!({"routines": ["TU Core::Post"]})));
    assert_eq!(
        env["revisions"]["tests"],
        json!([]),
        "rediscovered: off: {env}"
    );
    let list = engines(&mut s, 5);
    let p = production(&list);
    assert_eq!(p["check"]["testScope"]["changed"], false, "{p}");
    let test_engine = list
        .iter()
        .find(|e| e["universe"] == "tests")
        .expect("the test worker is still listed");
    assert!(
        test_engine["details"]["engine"].is_null(),
        "the out-of-scope test engine is retired: {test_engine}"
    );
    assert!(s.finish().success());
}

/// Milestone C item 2: a client's cancel of `alsem_tests` reaches its parts.
/// The parts are sub-requests with ids of their own; the cancel names the
/// call's id. Every child sleeps 1.5 s on each ask (`sleep-on-ask`), so the
/// cancel lands while the roots part runs on the production engine: that
/// part is stopped (`session/cancel`), the select part is never queued (no
/// test engine starts), and the call is never answered, as MCP asks. Its id
/// is free again after, and a second call with it is answered normally.
///
/// ENG-522: the cancel waits until status lists the production engine with the
/// part running. A fixed wait was too short on a loaded machine: a cancel after
/// the call is registered and before its first part is queued starts no engine,
/// and the list was empty.
///
/// DISCRIMINATION (2026-11-05, again 2026-12-22): queueing the parts with flags of their own
/// (`self.enqueue(sub_id, request, Some(tx), None)` in `run_composite`)
/// fails it at "the cancelled roots part built no revision" (the roots part
/// ran on and published generation 1; the call is still not answered and no
/// test engine starts, because the coordinator checks the call's flag
/// between parts, so only the revision tells a stopped part from one run to
/// its end); restored, passes.
#[test]
fn a_cancelled_tests_call_stops_its_parts_and_is_not_answered() {
    let t = repo();
    let ws = t.path().join("App");
    let mut s = Server::ready(&ws, Some("sleep-on-ask:1500"));
    s.send(
        json!(7),
        "tools/call",
        json!({"name": "alsem_tests", "arguments": {"routines": ["TU Core::Post"]}}),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut poll = 100;
    while !engines(&mut s, poll)
        .iter()
        .any(|e| e["universe"] != "tests" && e["details"]["running"].is_string())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the roots part never ran"
        );
        poll += 1;
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    s.notify(
        "notifications/cancelled",
        json!({"requestId": 7, "reason": "test"}),
    );
    // Long enough for an uncancelled call to run all its parts (each ask
    // sleeps 1.5 s; the fixture builds in well under a second).
    std::thread::sleep(std::time::Duration::from_millis(6000));
    // The next response is the status call's: the cancelled call sent none.
    let list = engines(&mut s, 8);
    assert_eq!(
        list.len(),
        1,
        "no test engine started after the cancel: {list:?}"
    );
    // The roots part itself was stopped: the child reads the cancel at its
    // first phase, before it pins (builds) a revision, so none is published.
    assert!(
        list[0]["check"].is_null(),
        "the cancelled roots part built no revision: {list:?}"
    );
    let env = envelope(&s.call(
        7,
        "alsem_tests",
        json!({"routines": ["TU Core::Post"], "format": "json"}),
    ));
    assert_eq!(env["kind"], "cli", "{env}");
    assert_eq!(
        env["revisions"]["tests"].as_array().map(Vec::len),
        Some(1),
        "the second call ran every part: {env}"
    );
    assert!(s.finish().success());
}

/// ENG-920: a composite call is registered before the server reads the next
/// message, so a cancel or a second call with its id, written together with
/// it, finds it: the cancelled call starts no engine and is not answered,
/// the second call is refused.
///
/// DISCRIMINATION: `Pool::register` moved into the call's thread, for either
/// tool, fails at the status call: the next response is the cancelled call's.
#[test]
fn a_composite_call_is_registered_before_the_next_message_is_read() {
    for tool in ["alsem_tests", "alsem_impact"] {
        let t = repo();
        let ws = t.path().join("App");
        let mut s = Server::ready(&ws, None);
        let args = json!({"routines": ["TU Core::Post"]});
        let call = |id: i64| {
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": tool, "arguments": args}})
        };
        let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": 7}});
        s.raw(format!("{}\n{cancel}\n", call(7)).as_bytes());
        // Long enough for a call that was not cancelled to start its engine.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        // Reads the next response: the cancelled call sent none before it.
        let list = engines(&mut s, 8);
        assert!(list.is_empty(), "{tool}: no engine started: {list:?}");

        s.raw(format!("{0}\n{0}\n", call(9)).as_bytes());
        let refused = s.response();
        assert_eq!(refused["id"], 9, "{tool}: {refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("still in flight")),
            "{tool}: the second call is refused: {refused}"
        );
        let answered = s.response();
        assert_eq!(answered["id"], 9, "{tool}: {answered}");
        let env = envelope(&answered["result"]);
        assert_eq!(env["kind"], "cli", "{tool}: {env}");
        assert!(s.finish().success());
    }
}

/// Engine limits wave 0 (B8): a composite answer's header says how fresh
/// its parts were. Unedited, `alsem_tests` is served
/// `fresh-by-size-and-time` with that check's residual; after an edit, asked
/// `latest-built`, the production part answers from the old revision, so
/// the composite says `stale: true`, `served: latest-built` and names the
/// edited file. The precondition is stated: the edit changes the file's
/// size, so the stat check sees it.
///
/// DISCRIMINATION (2026-11-09): `PartsFreshness::note` ignoring the part's
/// `stale` (the old composite header, `stale: false` and `served: fresh`
/// whatever the parts said) fails at "a stale part makes the composite
/// stale"; restored, passes.
#[test]
fn a_composite_answer_says_how_fresh_its_parts_were() {
    let t = repo();
    let ws = t.path().join("App");
    let mut s = Server::ready(&ws, None);
    let q = json!({"routines": ["TU Core::Post"], "format": "json"});
    let env = envelope(&s.call(1, "alsem_tests", q.clone()));
    assert_eq!(env["kind"], "cli", "{env}");
    assert_eq!(env["stale"], false, "{env}");
    assert_eq!(
        env["freshness"]["served"], "fresh-by-size-and-time",
        "{env}"
    );
    assert!(
        env["freshness"]["residual"]
            .as_str()
            // TLS-56: the stat check's residual on every platform (Unix:
            // a rewrite within one timestamp tick; Windows: any keeping
            // size and mtime); `verified` and `latest-built` never say it.
            .is_some_and(|r| r.contains("seen only with freshness: verify")),
        "{env}"
    );
    let core = ws.join("src/Core.al");
    let text = std::fs::read_to_string(&core).unwrap();
    let edited = text.replace(
        "        Item.Qty := Item.Qty + 1;",
        "        Item.Qty := Item.Qty + 2; // edited",
    );
    assert_ne!(edited.len(), text.len(), "precondition: the size moves");
    std::fs::write(&core, edited).unwrap();
    let mut stale = q.clone();
    stale["freshness"] = json!("latest-built");
    let env = envelope(&s.call(2, "alsem_tests", stale));
    assert_eq!(env["kind"], "cli", "{env}");
    assert_eq!(
        env["stale"], true,
        "a stale part makes the composite stale: {env}"
    );
    assert_eq!(env["freshness"]["requested"], "latest-built", "{env}");
    assert_eq!(env["freshness"]["served"], "latest-built", "{env}");
    assert!(
        env["changedPaths"].as_array().is_some_and(|p| p
            .iter()
            .any(|p| p.as_str().is_some_and(|p| p.ends_with("Core.al")))),
        "{env}"
    );
    assert!(s.finish().success());
}

/// TLS-78: a composite (`alsem_tests`) joins its parts' `engineStderr`: the
/// `stray-stdout-on-ask` hook prints one line per engine ask, and the
/// production and test parts each ask once, so the composite carries both
/// lines, counted exactly. A composite whose parts printed nothing has none.
///
/// DISCRIMINATION (2026-11-16): see the TLS-78 commit message.
#[test]
fn a_composite_answer_carries_its_parts_engine_stderr() {
    use crate::mcp_server::STRAY_LINE;
    let t = repo();
    let ws = t.path().join("App");
    let q = json!({"routines": ["TU Core::Post"]});
    let mut s = Server::ready(&ws, Some("stray-stdout-on-ask"));
    let env = envelope(&s.call(1, "alsem_tests", q.clone()));
    assert_eq!(env["kind"], "cli", "{env}");
    let parts = 1 + env["revisions"]["tests"].as_array().map_or(0, Vec::len);
    assert_eq!(
        parts, 2,
        "precondition: a production and a test part: {env}"
    );
    let e = &env["engineStderr"];
    assert_eq!(e["bytes"], parts * STRAY_LINE.len(), "{env}");
    assert_eq!(e["text"], STRAY_LINE.repeat(parts), "{env}");
    assert!(s.finish().success());

    let mut s = Server::ready(&ws, None);
    let env = envelope(&s.call(1, "alsem_tests", q.clone()));
    assert_eq!(env["kind"], "cli", "{env}");
    assert!(env.get("engineStderr").is_none(), "{env}");
    assert!(s.finish().success());

    // A failed part still reports: its child died mid-ask, so its count is
    // unknown, and the failed composite says so.
    let mut s = Server::ready(&ws, Some("abort-on-ask"));
    let env = envelope(&s.call(1, "alsem_tests", q));
    assert_eq!(
        env["kind"], "failed",
        "precondition: the part failed: {env}"
    );
    assert!(
        env["engineStderr"]["unknown"]
            .as_str()
            .is_some_and(|w| w.contains("stopped")),
        "{env}"
    );
    let _ = s.finish();
}

/// ENG-255: `alsem_tests` with `events: true` answers exactly what `alsem tests --events`
/// prints (human and JSON), its event-roots part on the production engine (which reads the
/// production sited graph) and its event-select parts on the test engines.
#[test]
fn alsem_tests_events_answers_the_clis_bytes() {
    let t = tempfile::tempdir().unwrap();
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test-universe-events");
    for f in ["Prod", "Dep", "ProdTest", "ProdTest2"] {
        copy_dir(&fixture.join(f), &t.path().join(f));
    }
    std::fs::create_dir(t.path().join(".git")).unwrap();
    let ws = t.path().join("Prod");
    let mut s = Server::ready(&ws, None);
    for (i, (args, cli_args)) in [
        (json!({"events": true}), vec!["--events", "--format=human"]),
        (
            json!({"events": true, "event": ["OnA"], "format": "json"}),
            vec!["--events", "--event=OnA", "--format=json"],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let r = s.call(1 + i as i64, "alsem_tests", args);
        let env = envelope(&r);
        let (stdout, _, exit) = cli_bytes(&env);
        let mut cli_args = cli_args;
        cli_args.push("--surface=mcp");
        let (want, want_exit) = cli(&ws, &cli_args);
        assert_eq!(
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&want),
            "the CLI's bytes"
        );
        assert_eq!(exit, want_exit);
    }
    assert!(s.finish().success());
}
