//! #277 T12 (spec D4.1, D7, D9; 12A-17): a view that fails is each job's own
//! failure, in its own command's words; graph still exports off the program
//! the failing view built; the batch's other views run. A view's `log` lines
//! are printed once, on the run's stderr, however many jobs share the view.

use std::path::Path;
use std::process::Command;

use crate::cli_batch_plan::{argv, assert_each_standalone, batch, standalone_in};
use crate::cli_batch_writes::{job, run_manifest};
use crate::cli_build_counters::{count, policy_yaml, write_diff, ws_dep};

/// A workspace whose `app.json` has no `id`: its cross-app view builds the
/// program (graph reads it, D9) and then fails before the model.
fn no_id_ws() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        d.path().join("app.json"),
        r#"{"name":"A","publisher":"p","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(d.path().join("src/A.al"), "codeunit 50100 A { }").unwrap();
    d
}

#[test]
fn batch_view_failure_per_job() {
    let x_dir = no_id_ws();
    let x = x_dir.path().to_string_lossy().into_owned();
    let diff = write_diff(x_dir.path(), "src/A.al", 1, "codeunit 50100 A { }");
    let (_d, y) = ws_dep();
    let policy = policy_yaml();
    let jobs = vec![
        argv(&["digest", &x, "--diff", &diff]),
        argv(&["policy", "check", &x, "--policy", &policy]),
        argv(&["graph", &x]),
        argv(&[
            "analyze",
            &y,
            "--single-app",
            "--format",
            "json",
            "--deterministic",
        ]),
        argv(&["events", "fanout", &y, "--single-app", "--deterministic"]),
    ];
    for j in &jobs[..3] {
        let (_, stderr, exit) = standalone_in(j, None);
        assert_ne!(exit, Some(0), "precondition: {j:?} fails alone");
        assert!(!stderr.is_empty(), "precondition: {j:?} says why");
    }
    let run = batch(&jobs);
    assert_each_standalone(&run, &jobs, None);
    // Y's single-app view only: the failing view (X, no `id`) is refused
    // before any build (ENG-256; graph built X's program first before).
    assert_eq!(
        count(&run.counters, "build.program"),
        1,
        "{:?}",
        run.counters
    );
}

/// #277 R7-8: two jobs spell one workspace differently and share its read
/// (the first job's spelling); graph's missing-`id` error equals standalone's.
/// ENG-256: the shared refusal names no path for the folder, so no spelling
/// can leak from one job into the other.
#[test]
fn graph_error_names_its_own_spelling() {
    let x_dir = no_id_ws();
    let x = x_dir.path().to_string_lossy().into_owned();
    let other = format!("{x}/.");
    let jobs = vec![argv(&["events", "fanout", &x]), argv(&["graph", &other])];
    let (_, stderr, _) = standalone_in(&jobs[1], None);
    let stderr = String::from_utf8_lossy(&stderr);
    assert!(
        stderr.contains("the folder's app.json has no string `id`") && !stderr.contains(&x),
        "precondition: standalone gives the shared refusal, no path: {stderr}"
    );
    let run = batch(&jobs);
    assert_eq!(
        count(&run.counters, "inputs.read"),
        1,
        "precondition: one read"
    );
    assert_each_standalone(&run, &jobs, None);
}

/// #277 final r2 R2-5 (D3): a job that fails before its view never makes its
/// batch read a workspace twice. `policy check --policy bad.yaml` beside an
/// `analyze` of the same workspace: one read, and both jobs equal to their
/// standalone runs.
#[test]
fn failed_policy_job_reads_once() {
    let ws = crate::cli_build_counters::ws_a();
    let d = tempfile::tempdir().unwrap();
    let bad = d.path().join("bad.yaml");
    std::fs::write(&bad, "rules: [").unwrap();
    let jobs = vec![
        argv(&["policy", "check", &ws, "--policy", bad.to_str().unwrap()]),
        argv(&["analyze", &ws, "--format", "json", "--deterministic"]),
    ];
    let run = batch(&jobs);
    assert_each_standalone(&run, &jobs, None);
    assert_eq!(
        run.lines()[0]["exit"],
        1,
        "precondition: the policy job fails"
    );
    assert_eq!(count(&run.counters, "inputs.read"), 1, "{:?}", run.counters);
}

/// The `log::warn!` lines of a shared view build (the snapshot cache, made
/// unwritable here) are view lines: printed once on the run's stderr, as a
/// one-job run prints them, and in no job's stderr file. The line compared
/// is the one per package ("kept as owned text"): a batch run turns the
/// unusable cache off at its check (TLS-116), so it does not also try to
/// make the folder per package as a one-job run does.
#[test]
fn batch_view_log_lines_once() {
    let ws = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lsp-diff-deps")
        .to_string_lossy()
        .into_owned();
    let env = [
        ("XDG_CACHE_HOME", "/dev/null/no-cache"),
        ("RUST_LOG", "warn"),
    ];
    let is_log =
        |l: &&str| l.contains("al_sem::snapshot::cache") && l.contains("kept as owned text");
    let alone = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "fanout", &ws])
        .envs(env)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&alone.stderr);
    let one = stderr.lines().filter(is_log).count();
    assert!(one > 0, "precondition: the view build logs: {stderr}");
    let d = tempfile::tempdir().unwrap();
    let jobs = [
        job(&["events", "fanout", &ws], None, None),
        job(&["events", "chains", &ws], None, None),
    ];
    let (out, _) = run_manifest(d.path(), &jobs, None, &env, None);
    assert_eq!(out.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr.lines().filter(is_log).count(), one, "{stderr}");
    for i in 0..2 {
        let own = std::fs::read_to_string(d.path().join(format!("0.{i}.stderr"))).unwrap();
        assert_eq!(own.lines().filter(is_log).count(), 0, "job {i}: {own}");
    }
}

/// #277 final r1 FR-6 (A12.6): graph and analyze on a workspace with no `id`
/// build no program twice. ENG-256: both are refused before any build (the
/// shared layout check), so none at all; until ENG-256 they shared one build,
/// analyze reading its coverage off graph's program. Each job equals
/// standalone.
#[test]
fn graph_and_analyze_without_an_id_build_once() {
    let (d, ws) = ws_dep();
    let app = d.path().join("app.json");
    let mut doc: serde_json::Value = serde_json::from_slice(&std::fs::read(&app).unwrap()).unwrap();
    assert!(doc.as_object_mut().unwrap().remove("id").is_some());
    std::fs::write(&app, doc.to_string()).unwrap();
    let jobs = vec![
        argv(&["graph", &ws]),
        argv(&["analyze", &ws, "--format", "json", "--deterministic"]),
    ];
    let run = batch(&jobs);
    assert_each_standalone(&run, &jobs, None);
    assert_eq!(
        count(&run.counters, "build.program"),
        0,
        "{:?}",
        run.counters
    );
}
