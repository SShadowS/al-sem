//! ⟨TLS-279⟩ `scripts/nightly-pick --decide`: the nightly's commit, publish and skip
//! decisions, judged on literal API answers the test writes (master's commits, each commit's
//! ci.yml runs, the tag refs, the release), never on GitHub.
//!
//! Discrimination proofs (one per guard; `cargo test --test tooling nightly_pick::`), recorded
//! in /work/.al-sem/tools-notes/tls279/proofs.md.
#![cfg(unix)]

use std::path::Path;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/nightly-pick");

pub(crate) fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

pub(crate) fn commit(c: char, date: &str) -> String {
    format!(
        r#"{{"sha":"{}","commit":{{"committer":{{"date":"{date}T01:02:03Z"}}}}}}"#,
        sha(c)
    )
}

/// A ci.yml run on commit `c`, started by `event` on `branch`.
fn run_on(c: char, conclusion: &str, event: &str, branch: &str, name: &str) -> String {
    format!(
        r#"{{"head_sha":"{}","conclusion":"{conclusion}","event":"{event}","head_branch":"{branch}","name":"{name}","html_url":"https://runs/{name}/{c}"}}"#,
        sha(c)
    )
}

/// A ci.yml run on commit `c` started by a push to master.
pub(crate) fn run(c: char, conclusion: &str) -> String {
    run_on(c, conclusion, "push", "master", "CI")
}

fn tag(name: &str, c: char) -> String {
    format!(
        r#"{{"ref":"refs/tags/{name}","object":{{"sha":"{}","type":"commit"}}}}"#,
        sha(c)
    )
}

/// A published nightly release whose completion line names `done` (None: no line).
fn release(done: Option<char>, prerelease: bool) -> String {
    let body = done.map_or(String::new(), |c| {
        format!("notes\n<!-- nightly-published: {} -->\n", sha(c))
    });
    format!(
        r#"{{"draft":false,"prerelease":{prerelease},"body":{},"assets":[]}}"#,
        serde_json::Value::String(body)
    )
}

/// Write master's commits into `dir`, and for each listed commit its ci.yml runs (the answer
/// to `runs?...&head_sha=<sha>`).
pub(crate) fn write_answers(dir: &Path, commits: &[String], runs: &[(char, Vec<String>)]) {
    std::fs::create_dir_all(dir.join("runs")).unwrap();
    std::fs::write(dir.join("commits.json"), format!("[{}]", commits.join(","))).unwrap();
    for (c, list) in runs {
        std::fs::write(
            dir.join("runs").join(format!("{}.json", sha(*c))),
            format!(r#"{{"workflow_runs":[{}]}}"#, list.join(",")),
        )
        .unwrap();
    }
}

fn answers(commits: &[String], runs: &[(char, Vec<String>)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    write_answers(d.path(), commits, runs);
    d
}

/// `nightly-pick --decide <dir> --event <event> --ref <ref> --publish <publish>`:
/// (exit, stdout, stderr).
pub(crate) fn pick(
    dir: &Path,
    event: &str,
    r#ref: &str,
    publish: &str,
) -> (Option<i32>, String, String) {
    let out = crate::clean_env::command("bash")
        .arg(SCRIPT)
        .args([
            "--decide",
            dir.to_str().unwrap(),
            "--event",
            event,
            "--ref",
            r#ref,
        ])
        .args(["--publish", publish])
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

pub(crate) fn value<'a>(out: &'a str, key: &str) -> &'a str {
    out.lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key}= in {out}"))
}

pub(crate) const MASTER: &str = "refs/heads/master";

/// Newest first: c has only a FAILED run, b a green one, a a green one: b. The pick looks at
/// no commit older than it (a has no answer file; reading it would exit 2).
#[test]
fn picks_the_newest_green_commit() {
    let d = answers(
        &[
            commit('c', "2026-12-09"),
            commit('b', "2026-12-08"),
            commit('a', "2026-12-07"),
        ],
        &[
            ('c', vec![run('c', "failure")]),
            ('b', vec![run('b', "success")]),
        ],
    );
    let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(value(&out, "sha"), sha('b'));
    assert_eq!(value(&out, "date"), "2026-12-08");
    assert_eq!(value(&out, "run_url"), "https://runs/CI/b");
    assert_eq!(value(&out, "run_name"), "CI");
    assert_eq!(
        value(&out, "version_build"),
        "nightly.20261208.bbbbbbbbbbbb"
    );
}

/// Every newer commit is asked about: one with no answer file (a query the search skipped)
/// stops the pick instead of falling through to an older commit.
#[test]
fn the_search_asks_about_every_newer_commit() {
    let d = answers(
        &[commit('c', "2026-12-09"), commit('b', "2026-12-08")],
        &[('b', vec![run('b', "success")])],
    );
    let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
    assert_eq!(code, Some(2), "{out}");
    assert!(
        err.contains(&format!("runs/{}.json is missing", sha('c'))),
        "{err}"
    );
}

/// Only a green ci.yml run that a push to master started on that exact sha counts: not a
/// pull_request run (it tested a merge ref), not a landing/* dispatch or push, not a run of
/// another sha in the answer.
#[test]
fn only_a_master_push_run_on_the_exact_sha_counts() {
    let d = answers(
        &[commit('c', "2026-12-09"), commit('a', "2026-12-07")],
        &[
            (
                'c',
                vec![
                    run_on('c', "success", "pull_request", "master", "CI"),
                    run_on('c', "success", "workflow_dispatch", "landing/x", "CI"),
                    run_on('c', "success", "push", "landing/x", "CI"),
                    run('e', "success"),
                ],
            ),
            ('a', vec![run('a', "success")]),
        ],
    );
    let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(value(&out, "sha"), sha('a'));
}

/// No commit with a green run: exit 1, nothing to build.
#[test]
fn no_green_commit_fails() {
    let d = answers(
        &[commit('b', "2026-12-08")],
        &[('b', vec![run('b', "failure")])],
    );
    let (code, out, err) = pick(d.path(), "schedule", MASTER, "false");
    assert_eq!(code, Some(1), "{out}");
    assert!(err.contains("no commit among master's newest 1"), "{err}");
    assert!(!out.contains("sha="), "{out}");
}

/// A run's name with a newline cannot add a line to $GITHUB_OUTPUT (review r1, M1).
#[test]
fn api_text_cannot_forge_an_output_line() {
    let forged = format!("CI\\nsha={}", sha('e'));
    let d = answers(
        &[commit('a', "2026-12-07")],
        &[('a', vec![run_on('a', "success", "push", "master", &forged)])],
    );
    let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(
        out.lines().filter(|l| l.starts_with("sha=")).count(),
        1,
        "{out}"
    );
    assert_eq!(value(&out, "sha"), sha('a'));
}

/// Publish: the schedule and a `publish: true` dispatch, on master only; anything else is a
/// dry run, and `publish: true` (or a schedule) off master is refused.
#[test]
fn publish_only_on_master() {
    let d = answers(
        &[commit('a', "2026-12-07")],
        &[('a', vec![run('a', "success")])],
    );
    std::fs::write(d.path().join("tag-refs.json"), "[]").unwrap();
    std::fs::write(d.path().join("release.json"), "null").unwrap();
    for (event, r, publish, want) in [
        ("schedule", MASTER, "false", "true"),
        ("workflow_dispatch", MASTER, "true", "true"),
        ("workflow_dispatch", MASTER, "false", "false"),
        ("workflow_dispatch", "refs/heads/tools/x", "false", "false"),
        ("push", "refs/heads/tools/x", "false", "false"),
    ] {
        let (code, out, err) = pick(d.path(), event, r, publish);
        assert_eq!(code, Some(0), "{event} {r} {publish}: {err}");
        assert_eq!(value(&out, "publish"), want, "{event} {r} {publish}");
    }
    for (event, r, publish) in [
        ("workflow_dispatch", "refs/heads/tools/x", "true"),
        ("schedule", "refs/heads/tools/x", "false"),
        ("workflow_dispatch", "refs/tags/v9.9.9", "true"),
    ] {
        let (code, out, err) = pick(d.path(), event, r, publish);
        assert_eq!(code, Some(2), "{event} {r} {publish}: {out}");
        assert!(err.contains("only on refs/heads/master"), "{err}");
    }
}

/// Skip only a publish the last run COMPLETED: the tag at the pick AND a published prerelease
/// whose completion line names it. A tag moved without its release (r1's first-publish
/// failure), a stale or missing line, or a non-prerelease is redone. Only the exact tag
/// `nightly` counts (matching-refs also lists `nightly-old`). A dry run never skips.
#[test]
fn skip_only_a_completed_publish_of_the_pick() {
    let cases = [
        (tag("nightly", 'a'), release(Some('a'), true), "true"),
        (tag("nightly", 'f'), release(Some('a'), true), "false"),
        (String::new(), release(Some('a'), true), "false"),
        (tag("nightly", 'a'), "null".to_string(), "false"),
        (tag("nightly", 'a'), release(Some('f'), true), "false"),
        (tag("nightly", 'a'), release(None, true), "false"),
        (tag("nightly", 'a'), release(Some('a'), false), "false"),
        (tag("nightly-old", 'a'), release(Some('a'), true), "false"),
    ];
    for (tags, rel, want) in cases {
        let d = answers(
            &[commit('a', "2026-12-07")],
            &[('a', vec![run('a', "success")])],
        );
        std::fs::write(d.path().join("tag-refs.json"), format!("[{tags}]")).unwrap();
        std::fs::write(d.path().join("release.json"), &rel).unwrap();
        let (code, out, err) = pick(d.path(), "schedule", MASTER, "false");
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(value(&out, "skip"), want, "{tags} {rel}");
    }
    // A dry run never skips (and reads neither the tag nor the release).
    let d = answers(
        &[commit('a', "2026-12-07")],
        &[('a', vec![run('a', "success")])],
    );
    let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(value(&out, "skip"), "false");
}
