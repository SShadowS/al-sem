//! `alsem_impact` through the MCP server (agent-tasks design §8.4, B-8): its
//! stdout is `alsem impact`'s bytes but for the comparison tuple's inputs
//! stamp (a resident revision has one, a one-shot CLI run none), it runs as
//! a composite request (the production engine for the main and up parts, a
//! test engine for the select part), and an answer over the inline cap goes
//! to a file with its summary.
//!
//! Fixture: `tests/fixtures/test-universe`, copied into a temporary folder
//! with a `.git` marker (as `cli_impact` does).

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

fn cli(ws: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("impact")
        .arg(ws)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The text with the run clause of the comparison line made equal: the one
/// place a resident answer differs from a one-shot run.
fn without_run(s: &str) -> String {
    s.replace("one-shot run (no resident revision)", "<run>")
        .lines()
        .map(|l| match l.find("; revision al-sem-manifest-v1:") {
            Some(i) => format!("{}; <run>", &l[..i]),
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The byte contract (but for the inputs stamp) in human and JSON; the JSON
/// tuple's `head.inputsStamp` is the revision the envelope names; the
/// composite used a test engine; `tests: false` starts no test part.
///
/// DISCRIMINATION (2026-11-05): not handing the main part's revision to the
/// tuple (since TLS-253: `stamp: &|| None` in `Pool::run_impact`'s `Serve`;
/// then: `orchestrate_with(…, &|| None)` there) prints
/// "one-shot run" in the MCP answer: fails at the comparison line's
/// `revision al-sem-manifest-v1:` assertion (before the JSON's
/// `head.inputsStamp` one); restored, passes.
#[test]
fn alsem_impact_answers_the_clis_bytes() {
    let t = repo();
    let ws = t.path().join("App");
    let mut s = Server::ready(&ws, None);
    let r = s.call(1, "alsem_impact", json!({"routines": ["TU Core::Post"]}));
    let env = envelope(&r);
    let (stdout, _, exit) = cli_bytes(&env);
    assert_eq!(exit, 0);
    let mcp = String::from_utf8(stdout).unwrap();
    // Output validation §6.1: the front end passes `--surface=mcp`.
    let want = cli(&ws, &["--routine", "TU Core::Post", "--surface=mcp"]);
    assert_eq!(without_run(&mcp), without_run(&want), "the CLI's bytes");
    // The comparison line follows the four header lines (§5.2).
    assert!(
        mcp.lines()
            .nth(4)
            .unwrap()
            .contains("revision al-sem-manifest-v1:"),
        "{mcp}"
    );
    assert!(
        env["revisions"]["production"]["revision"].is_object(),
        "{env}"
    );
    let parts = env["revisions"]["parts"].as_array().unwrap();
    assert!(
        parts
            .iter()
            .any(|p| p["universe"].as_str().unwrap().starts_with("tests:")),
        "a test engine answered a part: {env}"
    );

    let r = s.call(
        2,
        "alsem_impact",
        json!({"routines": ["TU Core::Calc"], "format": "json", "tests": false}),
    );
    let env = envelope(&r);
    let (stdout, _, _) = cli_bytes(&env);
    // The MCP answer is one `--from-json` renders: its digest is its own
    // (TLS-249 r3), revision stamp included.
    let saved = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(saved.path(), &stdout).unwrap();
    let (human, err, code) = crate::cli_impact::from_json(saved.path());
    assert_eq!(code, 0, "{err}");
    assert!(!human.is_empty() && err.is_empty(), "{human}{err}");
    let mut mcp: Value = serde_json::from_slice(&stdout).unwrap();
    let stamp = env["revision"]["inputsStamp"].clone();
    assert!(stamp.is_string(), "{env}");
    assert_eq!(
        mcp["comparison"]["head"]["inputsStamp"], stamp,
        "the revision's stamp"
    );
    mcp["comparison"]["head"]["inputsStamp"] = Value::Null;
    let mut want: Value = serde_json::from_str(&cli(
        &ws,
        &[
            "--routine",
            "TU Core::Calc",
            "--format",
            "json",
            "--no-tests",
            "--surface=mcp",
        ],
    ))
    .unwrap();
    // The digest covers the stamp the CLI answer cannot have; the MCP one was
    // checked by `--from-json` above.
    for v in [&mut mcp, &mut want] {
        v["result"]["computation"]["digest"] = Value::Null;
    }
    assert_eq!(mcp, want);
    assert_eq!(
        env["revisions"]["parts"].as_array().unwrap().len(),
        2,
        "main and up only"
    );
    assert!(s.finish().success());
}

/// TLS-253: a panic while an answer is composed ends the compose child,
/// never the server: `alsem_impact` and `alsem_tests` are each answered
/// `kind: "failed"` naming the child and its stderr, and the next call is
/// answered with the CLI's bytes. The hook (`panic-in-compose`) panics in
/// the child right before it sends its answer, after every part ran.
#[test]
fn a_compose_child_that_panics_fails_its_call_and_the_server_serves_on() {
    let t = repo();
    let ws = t.path().join("App");
    let mut s = Server::ready(&ws, Some("panic-in-compose"));
    for (id, tool, child) in [(1, "alsem_impact", "impact"), (2, "alsem_tests", "tests")] {
        let r = s.call(id, tool, json!({"routines": ["TU Core::Calc"]}));
        let env = envelope(&r);
        assert_eq!(env["kind"], "failed", "{tool}: {env}");
        assert_eq!(env["outcome"], "engineError", "{tool}: {env}");
        let m = env["message"].as_str().unwrap();
        assert!(
            m.contains(&format!("the {child} child ended without an answer")),
            "{tool}: {m}"
        );
        assert!(m.contains("test seam"), "{tool}: the child's stderr: {m}");
    }
    let r = s.call(3, "alsem_explain", json!({"routines": ["TU Core::Calc"]}));
    let env = envelope(&r);
    assert_eq!(env["kind"], "cli", "the server serves on: {env}");
    assert_eq!(env["exitCode"], 0, "{env}");
    assert!(s.finish().success());
}

/// TLS-253 (sol r1, sol and Fable r2): a cancel kills a compose child busy
/// with its own work (no part running, so no part's cancel reaches it), and
/// its base copy goes with it. The hook makes the child sleep 60 s once the
/// copy exists, before it asks for the base; after the cancel the call's id
/// is free again (its next use is answered, not refused as a duplicate still
/// in flight) and the base cache's `work/` folder holds nothing.
#[test]
fn a_cancel_kills_a_compose_child_and_its_base_copy_goes() {
    use crate::cli_impact_base::{BASE_POST, repo};
    let r = repo(BASE_POST);
    r.write(
        "src/Core.al",
        &BASE_POST.replace("Commit();", "One.Insert();"),
    );
    let cache = tempfile::tempdir().unwrap();
    let mut s = Server::ready_env(
        &r.ws(),
        Some("sleep-in-compose:60000"),
        &[],
        &[("AL_SEM_IMPACT_BASE_CACHE", cache.path())],
    );
    s.send(
        json!(7),
        "tools/call",
        json!({"name": "alsem_impact", "arguments": {"base": "HEAD", "tests": false}}),
    );
    let work = cache.path().join("work");
    let copied = |w: &std::path::Path| walk_files(w).iter().any(|f| f.ends_with("Core.al"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !copied(&work) {
        assert!(std::time::Instant::now() < deadline, "no base copy made");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    s.notify(
        "notifications/cancelled",
        json!({"requestId": 7, "reason": "test"}),
    );
    // Past the hook's late writer (2 s after the copy; sol r3: a `tar`
    // still extracting): killed with the child's group, it writes nothing.
    std::thread::sleep(std::time::Duration::from_millis(3000));
    // The cancelled call sent nothing; the next response is this one's.
    let resp = s.call(7, "alsem_status", json!({}));
    assert!(resp.get("content").is_some(), "id 7 is free again: {resp}");
    assert!(
        walk_files(&work).is_empty(),
        "the base copy is removed, and nothing writes there after: {:?}",
        walk_files(&work)
    );
    assert!(s.finish().success());
}

/// TLS-253 (sol r5): a compose child whose server crashed keeps its call
/// folder while it lives: it holds the folder's lock itself, so the next
/// server's sweep leaves it. (Unix: the child outlives the server there; on
/// Windows the job dies with the server.)
///
/// DISCRIMINATION (2026-12-07, proofs.md 12): the child taking no lock in
/// `Parent::open` fails it at "the live child's folder stays"; restored,
/// passes.
#[cfg(unix)]
#[test]
fn a_crashed_servers_live_child_keeps_its_call_folder() {
    use crate::cli_impact_base::{BASE_POST, repo};
    let r = repo(BASE_POST);
    r.write(
        "src/Core.al",
        &BASE_POST.replace("Commit();", "One.Insert();"),
    );
    let cache = tempfile::tempdir().unwrap();
    let mut s = Server::ready_env(
        &r.ws(),
        Some("sleep-in-compose:15000"),
        &[],
        &[("AL_SEM_IMPACT_BASE_CACHE", cache.path())],
    );
    s.send(
        json!(7),
        "tools/call",
        json!({"name": "alsem_impact", "arguments": {"base": "HEAD", "tests": false}}),
    );
    let work = cache.path().join("work");
    let copied = |w: &std::path::Path| walk_files(w).iter().any(|f| f.ends_with("Core.al"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !copied(&work) {
        assert!(std::time::Instant::now() < deadline, "no base copy made");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    s.crash();
    // Past the hand-off time (sol r6), so only the child's own lock keeps
    // the folder: age it after the hook's late writer (2 s) touched it.
    std::thread::sleep(std::time::Duration::from_millis(2500));
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(60 * 60);
    for e in std::fs::read_dir(&work).unwrap().flatten() {
        std::fs::File::open(e.path())
            .unwrap()
            .set_modified(then)
            .unwrap();
    }
    // A new server's base call sweeps the folder.
    let mut s = Server::ready_env(
        &r.ws(),
        None,
        &[],
        &[("AL_SEM_IMPACT_BASE_CACHE", cache.path())],
    );
    let _ = s.call(1, "alsem_impact", json!({"base": "HEAD", "tests": false}));
    assert!(
        copied(&work),
        "the live child's folder stays: {:?}",
        walk_files(&work)
    );
    assert!(s.finish().success());
}

/// TLS-253 (sol and Fable r3): only a call with a base makes a scratch
/// folder, and a scratch folder that cannot be made answers as the CLI does
/// (the call does not fail for it).
#[test]
fn the_scratch_folder_is_made_only_for_a_base_and_never_fails_a_call() {
    use crate::cli_impact_base::{BASE_POST, repo};
    let r = repo(BASE_POST);
    r.write(
        "src/Core.al",
        &BASE_POST.replace("Commit();", "One.Insert();"),
    );
    let cache = tempfile::tempdir().unwrap();
    let mut s = Server::ready_env(
        &r.ws(),
        None,
        &[],
        &[("AL_SEM_IMPACT_BASE_CACHE", cache.path())],
    );
    let env = envelope(&s.call(
        1,
        "alsem_impact",
        json!({"files": ["src/Core.al"], "tests": false}),
    ));
    assert_eq!(env["kind"], "cli", "{env}");
    assert!(
        !cache.path().join("work").exists(),
        "no scratch folder without a base"
    );
    assert!(s.finish().success());
    // A state folder below a file cannot be made.
    let file = cache.path().join("a-file");
    std::fs::write(&file, "").unwrap();
    let below = file.join("cache");
    let cli = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("impact")
        .arg(r.ws())
        .args(["--base", "HEAD", "--no-tests", "--surface=mcp"])
        .env("AL_SEM_IMPACT_BASE_CACHE", &below)
        .output()
        .unwrap();
    let mut s = Server::ready_env(
        &r.ws(),
        None,
        &[],
        &[("AL_SEM_IMPACT_BASE_CACHE", below.as_path())],
    );
    let env = envelope(&s.call(2, "alsem_impact", json!({"base": "HEAD", "tests": false})));
    if cli.status.code() == Some(1) {
        assert_eq!(env["kind"], "failed", "{env}");
        let message = String::from_utf8(cli.stderr).unwrap();
        assert_eq!(
            Some(env["message"].as_str().unwrap()),
            message.trim_end().strip_prefix("al-sem "),
            "the CLI's own message: {env}"
        );
    } else {
        let (stdout, _, exit) = cli_bytes(&env);
        assert_eq!(Some(i32::from(exit)), cli.status.code(), "{env}");
        assert_eq!(
            without_run(&String::from_utf8(stdout).unwrap()),
            without_run(&String::from_utf8(cli.stdout).unwrap()),
            "the CLI's bytes"
        );
    }
    assert!(s.finish().success());
}

/// Every file below `dir` (none when it is missing).
fn walk_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk_files(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// TLS-253 (Fable r1): the base side goes through the parent (`Ask::Base`):
/// an `alsem_impact {base}` answer is the CLI's bytes, its before/after
/// included, and a base git cannot resolve is answered with the CLI's own
/// message. Each side has its own empty base cache, so both build the base
/// (a cached base would never ask the parent, and the base line names the
/// cache's status).
///
/// DISCRIMINATION (2026-12-07): answering every `Ask::Base` with an error in
/// `compose::serve_asks` fails it (see proofs.md); restored, passes.
#[test]
fn alsem_impact_with_a_base_answers_the_clis_bytes() {
    use crate::cli_impact_base::{BASE_POST, repo};
    let r = repo(BASE_POST);
    r.write(
        "src/Core.al",
        &BASE_POST.replace(
            "        One.Modify();\n        Commit();\n",
            "        One.Modify();\n        One.Insert();\n",
        ),
    );
    let cache = r.cache();
    let mcp_cache = tempfile::tempdir().unwrap();
    let cli_base = |rev: &str| {
        Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("impact")
            .arg(r.ws())
            .args(["--base", rev, "--no-tests", "--surface=mcp"])
            .env("AL_SEM_IMPACT_BASE_CACHE", &cache)
            .output()
            .unwrap()
    };
    let want = cli_base("HEAD");
    let mut s = Server::ready_env(
        &r.ws(),
        None,
        &[],
        &[("AL_SEM_IMPACT_BASE_CACHE", mcp_cache.path())],
    );
    let env = envelope(&s.call(1, "alsem_impact", json!({"base": "HEAD", "tests": false})));
    let (stdout, _, exit) = cli_bytes(&env);
    assert_eq!(Some(i32::from(exit)), want.status.code(), "{env}");
    let mcp = String::from_utf8(stdout).unwrap();
    let want = String::from_utf8(want.stdout).unwrap();
    assert_eq!(without_run(&mcp), without_run(&want), "the CLI's bytes");
    assert!(mcp.contains("FX One Insert"), "the before/after: {mcp}");
    let bad = cli_base("no-such-rev");
    let cli_message = String::from_utf8(bad.stderr).unwrap();
    let env = envelope(&s.call(
        2,
        "alsem_impact",
        json!({"base": "no-such-rev", "tests": false}),
    ));
    assert_eq!(env["kind"], "failed", "{env}");
    assert_eq!(env["outcome"], "engineError", "{env}");
    assert_eq!(
        Some(env["message"].as_str().unwrap()),
        cli_message.trim_end().strip_prefix("al-sem "),
        "the CLI's own message: {env}"
    );
    assert!(s.finish().success());
}

/// B-8's mechanism on the fixture: an answer over the inline cap goes to a
/// file, and the envelope carries the summary (the comparison, the
/// accounting line, the first routines, the tests line) with the full
/// counts.
#[test]
fn an_answer_over_the_cap_goes_to_a_file_with_its_summary() {
    let t = repo();
    let ws = t.path().join("App");
    let mut s = Server::ready(&ws, None);
    let r = s.call(
        1,
        "alsem_impact",
        json!({"routines": ["TU Core::Post", "TU Core::Calc"], "maxInlineBytes": 200}),
    );
    let env = envelope(&r);
    assert!(env.get("stdoutFile").is_some(), "{env}");
    let summary = env["summary"]["text"].as_str().unwrap();
    assert!(
        summary.starts_with("impact of the named routines"),
        "{summary}"
    );
    assert!(
        summary.contains("input: 2 changed routines resolved"),
        "{summary}"
    );
    assert!(summary.contains("tests: "), "{summary}");
    let (stdout, _, _) = cli_bytes(&env);
    assert!(stdout.len() > 200);
    assert!(s.finish().success());
}

/// Spec §12.1's refusals reach the client as invalid arguments.
#[test]
fn refused_combinations() {
    let t = repo();
    let ws = t.path().join("App");
    let mut s = Server::ready(&ws, None);
    for (i, args) in [
        json!({"base": "HEAD", "diff": "x", "delta": false}),
        json!({"routines": ["X"], "delta": true}),
        json!({"routines": ["X"], "files": ["y.al"]}),
        json!({"routines": ["X"], "diffRoot": "."}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = s.request(
            json!(i),
            "tools/call",
            json!({"name": "alsem_impact", "arguments": args}),
        );
        let text = r.to_string();
        assert!(
            text.contains("'delta: false' drops it")
                || text.contains("'delta' goes with 'base'")
                || text.contains("exactly one of")
                || text.contains("goes with 'diff'"),
            "{text}"
        );
    }
    assert!(s.finish().success());
}
