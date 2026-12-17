//! ⟨TLS-374⟩ `scripts/flow-mark`: a lane's flow phases as JSON lines, and the
//! per-phase report over them (land's own rows included).

use std::path::Path;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/flow-mark");

fn mark(log: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    // Bounded: a write that blocks (a FIFO's open) fails the test with 124, never hangs it.
    let out = crate::clean_env::command("timeout")
        .args(["20", "bash", SCRIPT])
        .args(args)
        .env("FLOW_LOG", log)
        .output()
        .expect("spawn bash");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn ok(log: &Path, args: &[&str]) -> String {
    let (code, out, err) = mark(log, args);
    assert_eq!(code, Some(0), "{args:?}: {err}");
    out
}

fn lines(log: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l:?}")))
        .collect()
}

#[test]
fn flow_mark_writes_a_card_id_as_a_string() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("flow.jsonl");
    ok(
        &log,
        &["TLS-374", "build", "start", "--at", "2026-12-16T10:00:00Z"],
    );
    ok(
        &log,
        &[
            "ENG-7",
            "gate",
            "end",
            "--rc",
            "1",
            "--detail",
            "a \"quoted\" note",
            "--run",
            "002",
        ],
    );
    let v = lines(&log);
    assert_eq!(v.len(), 2);
    assert_eq!(
        v[0],
        serde_json::json!({"ts": "2026-12-16T10:00:00Z", "issue": "TLS-374", "step": "lane",
            "run_id": "-", "phase": "build", "event": "start"})
    );
    assert_eq!(v[1]["issue"], "ENG-7");
    assert_eq!(v[1]["rc"], 1);
    assert_eq!(v[1]["detail"], "a \"quoted\" note");
    assert_eq!(v[1]["run_id"], "002");
    assert!(v[1]["ts"].as_str().unwrap().ends_with('Z'), "{}", v[1]);

    // r1: a long text is cut to 500 characters, so a row stays one short write.
    let long = format!("{}{}", "a".repeat(500), "b".repeat(100));
    ok(&log, &["TLS-374", "gate", "mark", "--detail", &long]);
    assert_eq!(lines(&log)[2]["detail"], "a".repeat(500));
}

#[test]
fn flow_mark_refuses_bad_arguments_and_an_unwritable_log() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("flow.jsonl");
    for args in [
        &["374", "build", "start"][..],
        &["tls-374", "build", "start"],
        &["TLS-374", "Build", "start"],
        &["TLS-374", "build", "go"],
        &["TLS-374", "build", "end", "--rc", "x"],
        &["TLS-374", "build", "end", "--rc"],
        &["TLS-374", "build", "end", "--at", "yesterday"],
        // r1: the shape of a time, but no time (report could not read it).
        &["TLS-374", "build", "end", "--at", "2026-13-01T10:00:00Z"],
        &["TLS-374", "build", "end", "--run", "a b"],
        // r2: bounded lengths.
        &["TLS-374", "build", "end", "--run", "r".repeat(65).as_str()],
        &["TLS-1234567890", "build", "start"],
        &["ABCDEFGHIJKLMNOPQ-1", "build", "start"],
        &["TLS-374", format!("b{}", "x".repeat(40)).as_str(), "start"],
        &["TLS-374", "build", "end", "--what", "x"],
        &["TLS-374", "build"],
        &["report", "TLS-374", "extra"],
    ] {
        let (code, _, err) = mark(&log, args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
    }
    assert!(!log.exists(), "a refused call wrote the log");
    // A folder, and a path under a missing folder: exit 1, nothing else. r1: a FIFO
    // (its open would block until a reader came), and a file in a git work tree (it
    // would make a gate's tree unclean): exit 1 at once, and no file is made.
    let fifo = dir.path().join("flow.fifo");
    assert!(
        crate::clean_env::command("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    crate::git::run(&repo, &["init", "-q"]);
    std::fs::create_dir(repo.join("sub")).unwrap();
    // r2: a symlink outside the checkout to a log in it; a path inside its .git.
    let link = dir.path().join("link.jsonl");
    std::os::unix::fs::symlink(repo.join("linked.jsonl"), &link).unwrap();
    // r2 (sol P1-2): a hard link outside the checkout to a file in it.
    std::fs::write(repo.join("hard.jsonl"), "").unwrap();
    let hard = dir.path().join("hard.jsonl");
    std::fs::hard_link(repo.join("hard.jsonl"), &hard).unwrap();
    for bad in [
        hard,
        link,
        repo.join(".git/flow.jsonl"),
        dir.path().to_path_buf(),
        dir.path().join("no/flow.jsonl"),
        fifo,
        repo.join("flow.jsonl"),
        repo.join("sub/flow.jsonl"),
    ] {
        let (code, _, err) = mark(&bad, &["TLS-374", "build", "start"]);
        assert_eq!(code, Some(1), "{}: {err}", bad.display());
        assert!(
            err.contains("flow-mark: cannot")
                || err.contains("is not a plain file")
                || err.contains("is inside a git work tree")
                || err.contains("has other names (hard links)"),
            "{err}"
        );
    }
    assert_eq!(std::fs::read(repo.join("hard.jsonl")).unwrap(), b"");
    for made in [
        "flow.jsonl",
        "sub/flow.jsonl",
        "linked.jsonl",
        ".git/flow.jsonl",
    ] {
        assert!(!repo.join(made).exists(), "{made}");
    }
}

#[test]
fn flow_mark_report_totals_pairs_per_phase_and_shows_open_ones() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("flow.jsonl");
    let at = |t: &str| format!("2026-12-16T{t}Z");
    for (card, phase, event, t, run) in [
        ("TLS-374", "build", "start", "10:00:00", "-"),
        ("TLS-374", "build", "end", "10:10:00", "-"),
        ("TLS-374", "build", "start", "11:00:00", "-"),
        ("TLS-374", "build", "end", "11:05:30", "-"),
        // Two runs of one phase pair by run id, not by order.
        ("TLS-374", "gate", "start", "12:00:00", "a"),
        ("TLS-374", "gate", "start", "12:01:00", "b"),
        ("TLS-374", "gate", "end", "12:31:00", "b"),
        ("TLS-374", "gate", "end", "12:40:00", "a"),
        ("TLS-374", "wait-land", "start", "13:00:00", "-"),
        // An end with no start is ignored.
        ("TLS-374", "review", "end", "12:50:00", "-"),
        ("ENG-1", "build", "start", "09:00:00", "-"),
        ("ENG-1", "build", "end", "09:30:00", "-"),
    ] {
        ok(&log, &[card, phase, event, "--at", &at(t), "--run", run]);
    }
    // scripts/land's own rows (step "land"), a torn line and a foreign one.
    let mut text = std::fs::read_to_string(&log).unwrap();
    text.push_str(concat!(
        r#"{"ts":"2026-12-16T13:10:00Z","issue":"TLS-374","step":"land","run_id":"r1","phase":"ci","event":"start"}"#,
        "\n",
        r#"{"ts":"2026-12-16T13:15:00Z","issue":"TLS-374","step":"land","run_id":"r1","phase":"ci","event":"end","rc":0}"#,
        "\n",
        r#"{"ts":"2026-12-16T13:16:00Z","iss"#,
        "\n",
        // r2: a batched landing's rows name all its cards; a phase that is no string.
        r#"{"ts":"2026-12-16T13:20:00Z","issue":"TLS-374,ENG-9","step":"land","run_id":"r2","phase":"merge","event":"start"}"#,
        "\n",
        r#"{"ts":"2026-12-16T13:22:00Z","issue":"TLS-374,ENG-9","step":"land","run_id":"r2","phase":"merge","event":"end"}"#,
        "\n",
        r#"{"ts":"2026-12-16T12:55:00Z","issue":"TLS-374","step":"lane","run_id":"-","phase":7,"event":"mark"}"#,
        "\n",
        // r1: rows whose ts is no UTC time (a hand-made or foreign row) are skipped.
        r#"{"ts":"2026-13-01T10:00:00Z","issue":"TLS-374","step":"lane","run_id":"-","phase":"build","event":"start"}"#,
        "\n",
        r#"{"ts":5,"issue":"TLS-374","step":"lane","run_id":"-","phase":"build","event":"end"}"#,
        "\n",
        "not json\n",
    ));
    std::fs::write(&log, text).unwrap();

    let out = ok(&log, &["report", "TLS-374"]);
    assert_eq!(
        out,
        "TLS-374  span 202 min  (2026-12-16T10:00:00Z .. 2026-12-16T13:22:00Z)\n\
         \x20 land ci  5 min  x1\n\
         \x20 land merge  2 min  x1\n\
         \x20 lane build  15.5 min  x2\n\
         \x20 lane gate  70 min  x2\n\
         \x20 lane wait-land  0 min  x0  open\n",
    );
    // With no card, each issue string is its own group (the batch's rows apart).
    let all = ok(&log, &["report"]);
    assert!(all.starts_with("ENG-1  span 30 min"), "{all}");
    assert!(all.contains("\nTLS-374  span 195 min"), "{all}");
    assert!(all.contains("\nTLS-374,ENG-9  span 2 min"), "{all}");
}

#[test]
fn flow_mark_concurrent_writers_leave_whole_lines() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("flow.jsonl");
    // The longest a row's text may be (r1: cut to 500 characters).
    let detail = "x".repeat(500);
    let kids: Vec<_> = (0..8)
        .map(|i| {
            let (log, detail) = (log.clone(), detail.clone());
            std::thread::spawn(move || {
                for _ in 0..20 {
                    ok(
                        &log,
                        &[
                            "TLS-1",
                            "build",
                            "mark",
                            "--run",
                            &i.to_string(),
                            "--detail",
                            &detail,
                        ],
                    );
                }
            })
        })
        .collect();
    for k in kids {
        k.join().unwrap();
    }
    let v = lines(&log);
    assert_eq!(v.len(), 160);
    assert!(
        v.iter()
            .all(|l| l["detail"].as_str() == Some(detail.as_str()))
    );
}
