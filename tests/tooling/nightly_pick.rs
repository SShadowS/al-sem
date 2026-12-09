//! ⟨TLS-279⟩ `scripts/nightly-pick --decide`: the nightly's commit, publish and skip
//! decisions, judged on literal API answers the test writes (commits, both workflows'
//! successful runs, the tag refs), never on GitHub.
//!
//! Discrimination proofs (one per guard; `cargo test --test tooling nightly_pick::`), recorded
//! in /work/.al-sem/tools-notes/tls279/proofs.md:
//! - the `select(.conclusion == "success")` dropped -> `picks_the_newest_green_commit` (red);
//! - `$deploy[0].workflow_runs` left out of the union -> `a_build_and_deploy_run_counts` (red);
//! - the "no commit" exit removed -> `no_green_commit_fails` (red);
//! - the refs/heads/master check removed -> `publish_only_on_master` (red);
//! - skip without `[ "$publish" = true ]` -> `skip_only_a_publish_of_the_tag_commit`'s dry-run
//!   case (red); the tag ref's exact-name filter dropped -> its `nightly-old` case (red).
#![cfg(unix)]

use std::path::Path;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/nightly-pick");

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

fn commit(c: char, date: &str) -> String {
    format!(
        r#"{{"sha":"{}","commit":{{"committer":{{"date":"{date}T01:02:03Z"}}}}}}"#,
        sha(c)
    )
}

fn run(c: char, conclusion: &str, name: &str) -> String {
    format!(
        r#"{{"head_sha":"{}","conclusion":"{conclusion}","name":"{name}","html_url":"https://runs/{name}/{c}"}}"#,
        sha(c)
    )
}

fn runs(list: &[String]) -> String {
    format!(r#"{{"workflow_runs":[{}]}}"#, list.join(","))
}

fn tag(name: &str, c: char) -> String {
    format!(
        r#"{{"ref":"refs/tags/{name}","object":{{"sha":"{}","type":"commit"}}}}"#,
        sha(c)
    )
}

/// The four API answers in a fresh folder.
fn answers(
    commits: &[String],
    ci: &[String],
    deploy: &[String],
    tags: &[String],
) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let w = |f: &str, s: String| std::fs::write(d.path().join(f), s).unwrap();
    w("commits.json", format!("[{}]", commits.join(",")));
    w("ci-runs.json", runs(ci));
    w("deploy-runs.json", runs(deploy));
    w("tag-refs.json", format!("[{}]", tags.join(",")));
    d
}

/// `nightly-pick --decide <dir> --event <event> --ref <ref> --publish <publish>`:
/// (exit, stdout, stderr).
fn pick(dir: &Path, event: &str, r#ref: &str, publish: &str) -> (Option<i32>, String, String) {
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

fn value<'a>(out: &'a str, key: &str) -> &'a str {
    out.lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key}= in {out}"))
}

const MASTER: &str = "refs/heads/master";

/// Newest first: c has only a FAILED run, b a green one, a a green one: b.
#[test]
fn picks_the_newest_green_commit() {
    let d = answers(
        &[
            commit('c', "2026-12-09"),
            commit('b', "2026-12-08"),
            commit('a', "2026-12-07"),
        ],
        &[
            run('c', "failure", "CI"),
            run('b', "success", "CI"),
            run('a', "success", "CI"),
        ],
        &[],
        &[],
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

/// A green build-and-deploy.yml run gates a commit as a green ci.yml run does.
#[test]
fn a_build_and_deploy_run_counts() {
    let d = answers(
        &[commit('b', "2026-12-08"), commit('a', "2026-12-07")],
        &[run('a', "success", "CI")],
        &[run('b', "success", "Build and Deploy Binaries")],
        &[],
    );
    let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(value(&out, "sha"), sha('b'));
    assert_eq!(value(&out, "run_name"), "Build and Deploy Binaries");
}

/// No commit with a green run: exit 1, nothing to build.
#[test]
fn no_green_commit_fails() {
    let d = answers(
        &[commit('b', "2026-12-08")],
        &[run('b', "failure", "CI"), run('z', "success", "CI")],
        &[],
        &[],
    );
    let (code, out, err) = pick(d.path(), "schedule", MASTER, "false");
    assert_eq!(code, Some(1), "{out}");
    assert!(err.contains("no commit among master's newest 1"), "{err}");
    assert!(!out.contains("sha="), "{out}");
}

/// Publish: the schedule and a `publish: true` dispatch, on master only; anything else is a
/// dry run, and `publish: true` (or a schedule) off master is refused.
#[test]
fn publish_only_on_master() {
    let d = answers(
        &[commit('a', "2026-12-07")],
        &[run('a', "success", "CI")],
        &[],
        &[],
    );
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

/// Skip: a publishing run whose commit already is the `nightly` tag's. A dry run never
/// skips, and only the exact tag `nightly` counts (matching-refs also lists `nightly-old`).
#[test]
fn skip_only_a_publish_of_the_tag_commit() {
    let commits = [commit('a', "2026-12-07")];
    let green = [run('a', "success", "CI")];
    for (tags, event, publish, want) in [
        (vec![tag("nightly", 'a')], "schedule", "false", "true"),
        (vec![tag("nightly", 'f')], "schedule", "false", "false"),
        (vec![], "schedule", "false", "false"),
        (
            vec![tag("nightly", 'a')],
            "workflow_dispatch",
            "false",
            "false",
        ),
        (vec![tag("nightly-old", 'a')], "schedule", "false", "false"),
    ] {
        let d = answers(&commits, &green, &[], &tags);
        let (code, out, err) = pick(d.path(), event, MASTER, publish);
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(value(&out, "skip"), want, "{tags:?} {event}");
    }
}
