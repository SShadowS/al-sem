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

pub(crate) const NAMES: [&str; 6] = [
    "al-call-hierarchy-linux-x64",
    "al-call-hierarchy-windows-x64.exe",
    "alsem-linux-x64",
    "alsem-windows-x64.exe",
    "aldump-linux-x64",
    "aldump-windows-x64.exe",
];

/// A sha256 digest stand-in for build `c` (a hex digit).
fn digest(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

/// The completion line nightly-publish writes for commit `c` with the assets of build `c`.
fn completion_line(c: char) -> String {
    let d: Vec<String> = NAMES.iter().map(|n| format!("{n}={}", digest(c))).collect();
    format!("<!-- nightly-published: {} {} -->", sha(c), d.join(" "))
}

/// A published nightly release (id 1) holding the six assets of build `done` (or `a`), each
/// `uploaded`; its notes END with the completion line for `done` (None: no line).
pub(crate) fn release(done: Option<char>, prerelease: bool) -> serde_json::Value {
    let build = done.unwrap_or('a');
    let assets: Vec<serde_json::Value> = NAMES
        .iter()
        .map(|n| serde_json::json!({"name": n, "size": 1, "state": "uploaded", "digest": digest(build)}))
        .collect();
    let body = done.map_or("notes\n".to_string(), |c| {
        format!("notes\n{}\n", completion_line(c))
    });
    serde_json::json!({"id": 1, "draft": false, "prerelease": prerelease, "body": body, "assets": assets})
}

/// Write master's commits into `dir`, and for each listed commit its ci.yml runs (the answer
/// to `runs?...&head_sha=<sha>`) and its place against the nightly floor (the answer to
/// `compare/<floor>...<sha>`): `ahead`, so at or after the floor, unless `floor` changes it.
pub(crate) fn write_answers(dir: &Path, commits: &[String], runs: &[(char, Vec<String>)]) {
    std::fs::create_dir_all(dir.join("runs")).unwrap();
    std::fs::write(dir.join("commits.json"), format!("[{}]", commits.join(","))).unwrap();
    for (c, list) in runs {
        std::fs::write(
            dir.join("runs").join(format!("{}.json", sha(*c))),
            format!(r#"{{"workflow_runs":[{}]}}"#, list.join(",")),
        )
        .unwrap();
        floor(dir, *c, Some("ahead"));
    }
}

/// Commit `c`'s compare answer against the floor: `{"status": <status>}`, or none (None).
fn floor(dir: &Path, c: char, status: Option<&str>) {
    let f = dir.join("compare").join(format!("{}.json", sha(c)));
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    match status {
        Some(s) => std::fs::write(f, format!(r#"{{"status":"{s}"}}"#)).unwrap(),
        None => {
            let _ = std::fs::remove_file(f);
        }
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

/// ⟨TLS-285⟩ The floor: a green commit that is not the first commit with nightly support or a
/// descendant of it (compare `behind` or `diverged`) is skipped with a message, and an older
/// green commit at or after the floor wins; with none, exit 1. A compare answer that is not
/// one of GitHub's four statuses stops the pick (fail closed). The first dry run picked
/// 4af59fa51, which predates TLS-279, and both builds exited 127.
#[test]
fn the_floor_skips_a_green_commit_without_nightly_support() {
    let commits = [
        commit('c', "2026-12-09"),
        commit('b', "2026-12-08"),
        commit('a', "2026-12-07"),
    ];
    let runs = [
        ('c', vec![run('c', "success")]),
        ('b', vec![run('b', "success")]),
        ('a', vec![run('a', "success")]),
    ];
    for (c_status, b_status, want) in [
        ("behind", "ahead", 'b'),
        ("diverged", "identical", 'b'),
        ("behind", "behind", 'a'),
    ] {
        let d = answers(&commits, &runs);
        floor(d.path(), 'c', Some(c_status));
        floor(d.path(), 'b', Some(b_status));
        let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
        assert_eq!(code, Some(0), "{c_status} {b_status}: {err}");
        assert_eq!(value(&out, "sha"), sha(want), "{c_status} {b_status}");
        assert!(
            err.contains(&format!("skipping {}", sha('c'))) && err.contains("no nightly support"),
            "{err}"
        );
    }
    // No green commit at or after the floor: exit 1, nothing to build.
    let d = answers(&commits, &runs);
    for c in ['c', 'b', 'a'] {
        floor(d.path(), c, Some("behind"));
    }
    let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
    assert_eq!(code, Some(1), "{out}");
    assert!(!out.contains("sha="), "{out}");
    assert!(err.contains("nightly support (at or after"), "{err}");
    // An answer without a known status fails closed; it never falls through to b.
    for bad in [r#"{"status":"weird"}"#, r#"{"message":"x"}"#, "[]"] {
        let d = answers(&commits, &runs);
        std::fs::write(
            d.path().join("compare").join(format!("{}.json", sha('c'))),
            bad,
        )
        .unwrap();
        let (code, out, err) = pick(d.path(), "workflow_dispatch", MASTER, "false");
        assert_eq!(code, Some(1), "{bad}: {out}");
        assert!(out.is_empty(), "{out}");
        assert!(err.contains("not ahead/identical/behind/diverged"), "{err}");
    }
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
    let s = |v: serde_json::Value| v.to_string();
    let cases = [
        (tag("nightly", 'a'), s(release(Some('a'), true)), "true"),
        (tag("nightly", 'f'), s(release(Some('a'), true)), "false"),
        (String::new(), s(release(Some('a'), true)), "false"),
        (tag("nightly", 'a'), "null".to_string(), "false"),
        (tag("nightly", 'a'), s(release(Some('f'), true)), "false"),
        (tag("nightly", 'a'), s(release(None, true)), "false"),
        (tag("nightly", 'a'), s(release(Some('a'), false)), "false"),
        (
            tag("nightly-old", 'a'),
            s(release(Some('a'), true)),
            "false",
        ),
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

/// The skip for a publish of `a` (tag at `a`) on this release.
fn skips(rel: &serde_json::Value) -> String {
    let d = answers(
        &[commit('a', "2026-12-07")],
        &[('a', vec![run('a', "success")])],
    );
    std::fs::write(
        d.path().join("tag-refs.json"),
        format!("[{}]", tag("nightly", 'a')),
    )
    .unwrap();
    std::fs::write(d.path().join("release.json"), rel.to_string()).unwrap();
    let (code, out, err) = pick(d.path(), "schedule", MASTER, "false");
    assert_eq!(code, Some(0), "{err}");
    value(&out, "skip").to_string()
}

/// The completion line counts only with the live assets it records: exactly the six names,
/// each `uploaded` with the recorded digest. No assets (sol r2: the old fixture skipped with
/// `assets: []`), one missing (a failed clobber), one changed, one not uploaded, or a seventh:
/// redone (review r2, sol blocker 1 and Fable m2).
#[test]
fn skip_only_while_the_recorded_assets_are_live() {
    assert_eq!(skips(&release(Some('a'), true)), "true");
    type Break = fn(&mut Vec<serde_json::Value>);
    let broken: [(&str, Break); 5] = [
        ("no assets", |a| a.clear()),
        ("one missing", |a| {
            a.remove(2);
        }),
        ("one changed", |a| a[1]["digest"] = digest('f').into()),
        ("one not uploaded", |a| a[0]["state"] = "open".into()),
        ("a seventh", |a| {
            a.push(serde_json::json!({"name": "x", "size": 1, "state": "uploaded", "digest": digest('a')}))
        }),
    ];
    for (what, f) in broken {
        let mut rel = release(Some('a'), true);
        f(rel["assets"].as_array_mut().unwrap());
        assert_eq!(skips(&rel), "false", "{what}");
    }
}

/// Only the completion line at the END of the notes counts: one earlier in the body (say, in
/// a CI run's name quoted in the notes) followed by a stale line is not read (Fable r2, m1).
#[test]
fn only_the_last_line_of_the_notes_is_the_completion_line() {
    let mut rel = release(Some('f'), true);
    for a in rel["assets"].as_array_mut().unwrap() {
        a["digest"] = digest('a').into();
    }
    rel["body"] = format!(
        "Gated on: [CI {}]\n{}\n",
        completion_line('a'),
        completion_line('f')
    )
    .into();
    assert_eq!(skips(&rel), "false");
}

/// The stub `gh` for the live mode: answers from the same files `--decide` reads; a missing
/// file is an HTTP 404.
const PICK_GH: &str = r#"#!/bin/bash
d=${STUB_GH_DIR:?}
[ "$1" = api ] || exit 9
case "$2" in
    "repos/o/r/commits?"*) f=$d/commits.json ;;
    "repos/o/r/actions/workflows/ci.yml/runs?"*) s=${2#*head_sha=}; f=$d/runs/${s%%&*}.json ;;
    repos/o/r/compare/419fecdb112bb7590f449620577f6251ae13305a...*) f=$d/compare/${2##*...}.json ;;
    repos/o/r/git/matching-refs/tags/nightly) f=$d/tag-refs.json ;;
    repos/o/r/releases/tags/nightly) f=$d/release.json ;;
    *) echo "stub gh: unknown call $2" >&2; exit 9 ;;
esac
[ -f "$f" ] || { echo '{"message":"Not Found"}'; echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
cat "$f"
"#;

/// Live mode: a CI run lookup that fails with a 404 stops the pick (exit 1, no output) and
/// never reads as "no green run" that lets an older commit win (review r2, sol important). A
/// missing release is still "none" (a first publish).
#[test]
fn a_failed_ci_lookup_stops_the_live_pick() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("gh"), PICK_GH).unwrap();
    std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let state = d.path().join("gh");
    let live = |publish: &str| {
        let out = crate::clean_env::command("bash")
            .arg(SCRIPT)
            .args([
                "--repo",
                "o/r",
                "--event",
                "workflow_dispatch",
                "--ref",
                MASTER,
            ])
            .args(["--publish", publish])
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .env("STUB_GH_DIR", &state)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // c's run list 404s, b has a green run.
    write_answers(
        &state,
        &[commit('c', "2026-12-09"), commit('b', "2026-12-08")],
        &[('b', vec![run('b', "success")])],
    );
    let (code, out, err) = live("false");
    assert_eq!(code, Some(1), "{out}");
    assert!(out.is_empty(), "{out}");
    assert!(
        err.contains("ci.yml/runs") && err.contains("HTTP 404"),
        "{err}"
    );
    // With c's runs answered, the live pick works; no release yet (a 404) is "none".
    write_answers(
        &state,
        &[commit('c', "2026-12-09"), commit('b', "2026-12-08")],
        &[
            ('c', vec![run('c', "success")]),
            ('b', vec![run('b', "success")]),
        ],
    );
    let (code, out, err) = live("true");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(value(&out, "sha"), sha('c'));
    assert_eq!(value(&out, "skip"), "false");
    // ⟨TLS-285⟩ The floor lookup for the green c fails (a 404): the pick stops, fail closed;
    // it neither takes c nor falls through to b.
    floor(&state, 'c', None);
    let (code, out, err) = live("false");
    assert_eq!(code, Some(1), "{out}");
    assert!(out.is_empty(), "{out}");
    assert!(
        err.contains("compare/") && err.contains("HTTP 404"),
        "{err}"
    );
}
