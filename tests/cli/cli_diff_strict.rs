//! `alsem diff --strict` in workspace mode (#89), and a refused side (ENG-268).
//!
//! `--strict` promises "Exit 1 on any error-severity analyzer diagnostic
//! (workspace mode)". These cases drive the real `alsem` binary (with
//! `RUST_LOG=off`, so a logger line can never add to stderr) over tempdir
//! workspaces:
//!   - a CLEAN workspace: a copy of `tests/fixtures/ws-diff-removed-field/a`;
//!   - a REFUSED workspace: the same plus `sub/Dup.al` declaring a second
//!     `table 50100`. alc refuses it (AL0264). Until ENG-268 it built a model
//!     with a duplicate-object error diagnostic, which was this file's error
//!     workspace; now the side is refused before any model, with or without
//!     `--strict`.
//!
//! No workspace can carry an error-severity workspace diagnostic beside a
//! model any more, so the strict gate itself is pinned at unit level
//! (`strict_stops_on_an_error_line_only`, `strict_gate_lines_*`), and the CLI
//! keeps the clean-workspace case (T5) and the refused side.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::copy_dir;
use al_sem::engine::gate::diff::CoveragePolicy;
use al_sem::engine::gate::diff::cli::{DiffCliOptions, run_diff};

/// The refusal `refused_ws` gets (ENG-268), its start: the declarations by
/// file and line, then alc's code.
pub(crate) const REFUSAL: &str = "Table 50100 is declared twice in this app: \
     src/customer.al:1 (\"Customer\") and sub/Dup.al:1 (\"CustomerDup\"). alc refuses this \
     (AL0264)";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixture_side(side: &str) -> PathBuf {
    repo_root()
        .join("tests")
        .join("fixtures")
        .join("ws-diff-removed-field")
        .join(side)
}

fn diff_goldens_dir() -> PathBuf {
    repo_root().join("tests").join("cli-b-goldens").join("diff")
}

/// A clean workspace under `root/name`.
pub(crate) fn clean_ws(root: &Path, name: &str) -> PathBuf {
    let ws = root.join(name);
    copy_dir(&fixture_side("a"), &ws);
    ws
}

/// A clean workspace plus a second `table 50100` (a duplicate object id),
/// which every command refuses (ENG-268). Also `cli_strict_events_policy`'s
/// and `cli_decision7_precedence`'s refused workspace.
pub(crate) fn refused_ws(root: &Path, name: &str) -> PathBuf {
    let ws = clean_ws(root, name);
    let sub = ws.join("sub");
    std::fs::create_dir_all(&sub).expect("mkdir sub");
    std::fs::write(
        sub.join("Dup.al"),
        "table 50100 CustomerDup\n{\n    fields\n    {\n        field(1; X; Integer) { }\n    }\n}\n",
    )
    .expect("write the duplicate table");
    ws
}

pub(crate) fn alsem_diff(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("diff")
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("run alsem diff")
}

fn s(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

fn stderr_lines(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(str::to_string)
        .collect()
}

/// A refused side: exit 1, no stdout, and the load-failure line naming the
/// side's folder and the refusal.
fn assert_refused(out: &Output, side: &Path) {
    let lines = stderr_lines(out);
    assert_eq!(out.status.code(), Some(1), "exit 1; stderr={lines:?}");
    assert!(out.stdout.is_empty(), "no stdout; got {:?}", out.stdout);
    let want = format!(
        "failed to load snapshot: workspace '{}': {REFUSAL}",
        s(side)
    );
    assert!(
        lines.iter().any(|l| l.starts_with(&want)),
        "want a line starting {want:?}; stderr={lines:?}"
    );
}

/// T1: a refused NEW side exits 1, prints the refusal, writes nothing.
#[test]
fn t1_refused_new_side_exits_1_and_writes_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let old = clean_ws(tmp.path(), "old");
    let new = refused_ws(tmp.path(), "new");

    // An existing --out file is left byte-unchanged.
    let sentinel = tmp.path().join("sentinel.txt");
    std::fs::write(&sentinel, b"SENTINEL").expect("write sentinel");
    let out = alsem_diff(&[
        &s(&old),
        &s(&new),
        "--strict",
        "--deterministic",
        "--out",
        &s(&sentinel),
    ]);
    assert_refused(&out, &new);
    assert_eq!(
        std::fs::read(&sentinel).expect("read sentinel"),
        b"SENTINEL",
        "--out must not be touched"
    );

    // An absent --out file is not created.
    let absent = tmp.path().join("absent.txt");
    let out = alsem_diff(&[
        &s(&old),
        &s(&new),
        "--strict",
        "--deterministic",
        "--out",
        &s(&absent),
    ]);
    assert_refused(&out, &new);
    assert!(!absent.exists(), "--out must not be created");
}

/// T2: the refusal is no `--strict` gate: without it the side is refused too.
#[test]
fn t2_same_inputs_without_strict_are_refused_too() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let old = clean_ws(tmp.path(), "old");
    let new = refused_ws(tmp.path(), "new");
    let out = alsem_diff(&[&s(&old), &s(&new), "--deterministic"]);
    assert_refused(&out, &new);
}

/// T3: a refused OLD side alone exits 1.
#[test]
fn t3_refused_old_side_exits_1() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let old = refused_ws(tmp.path(), "old");
    let new = clean_ws(tmp.path(), "new");
    let out = alsem_diff(&[&s(&old), &s(&new), "--strict", "--deterministic"]);
    assert_refused(&out, &old);
}

/// T4 (control): snapshot-input mode is byte-identical with and without --strict.
#[test]
fn t4_snapshot_input_strict_is_a_no_op() {
    let snaps = diff_goldens_dir().join("snapshots");
    let old = s(&snaps.join("schema-field-removed-old.snap.json"));
    let new = s(&snaps.join("schema-field-removed-new.snap.json"));
    for format in ["json", "human", "sarif"] {
        let run = |strict: bool| {
            run_diff(&DiffCliOptions {
                old_arg: &old,
                new_arg: &new,
                format,
                out: None,
                coverage_policy: CoveragePolicy::Loose,
                renames_path: None,
                fail_on: None,
                strict,
                deterministic: true,
                driver_version: "cli-b-v1",
                raise: None,
            })
        };
        let plain = run(false);
        let strict = run(true);
        assert!(plain.output.is_some(), "{format}: a diff is produced");
        assert_eq!(plain.output, strict.output, "{format}: output");
        assert_eq!(plain.stderr_lines, strict.stderr_lines, "{format}: stderr");
        assert_eq!(plain.exit_code, strict.exit_code, "{format}: exit");
        assert_eq!(
            plain.error_message, strict.error_message,
            "{format}: error message"
        );
    }
}

/// T5 (control): a clean ws pair under --strict prints exactly the ws-mode goldens.
#[test]
fn t5_clean_ws_pair_strict_matches_ws_mode_goldens() {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("diff")
        .arg(fixture_side("a"))
        .arg(fixture_side("b"))
        .args(["--strict", "--deterministic", "--format", "human"])
        .env("RUST_LOG", "off")
        .env("ALCH_DRIVER_VERSION_OVERRIDE", "cli-b-v1")
        .output()
        .expect("run alsem diff");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "exit 0; stderr={stderr}");
    let read = |name: &str| {
        std::fs::read_to_string(diff_goldens_dir().join(name))
            .unwrap_or_else(|e| panic!("read golden {name}: {e}"))
    };
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        read("ws-mode-schema-field-removed.stdout.txt"),
        "stdout"
    );
    assert_eq!(
        stderr,
        read("ws-mode-schema-field-removed.stderr.txt"),
        "stderr is exactly the note"
    );
}

/// T6 (mixed): a clean snapshot file as old, the refused workspace as new.
#[test]
fn t6_snapshot_old_refused_ws_new_exits_1() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let old = diff_goldens_dir()
        .join("snapshots")
        .join("schema-field-removed-old.snap.json");
    let new = refused_ws(tmp.path(), "new");
    let out = alsem_diff(&[&s(&old), &s(&new), "--strict", "--deterministic"]);
    assert_refused(&out, &new);
}

/// T9 (position): a refused side stops the run before the --renames overlay
/// is loaded.
#[test]
fn t9_refusal_comes_before_rename_overlay_load() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let old = clean_ws(tmp.path(), "old");
    let new = refused_ws(tmp.path(), "new");
    let missing = tmp.path().join("no-such-overlay.json");
    let out = alsem_diff(&[
        &s(&old),
        &s(&new),
        "--strict",
        "--deterministic",
        "--renames",
        &s(&missing),
    ]);
    let lines = stderr_lines(&out);
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("failed to load rename overlay")),
        "the overlay must not be loaded; stderr={lines:?}"
    );
    assert_refused(&out, &new);
}
