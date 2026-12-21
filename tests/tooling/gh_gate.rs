//! ⟨TLS-412⟩ `scripts/gh-gate`: a lane's gate run on GitHub (gate.yml), believed only
//! through the API and its receipt; 75 (the laptop may run it) only while no run exists.
//!
//! A scratch repo whose origin is the pinned GitHub URL holds copies of the real
//! `gh-gate` and `gh-run`; `privacy-scan` is a stub (PRIV_RC, its argv logged). Two stubs
//! go first on PATH: `git`, which hands every call to the real git with the pinned URL
//! replaced by a local bare repo (GitHub's stand-in), and `gh`, which answers as GitHub
//! would for one dispatch: the run list, `run view`, the run, cache and artifact API
//! calls and the receipt download, each bent by one switch (GH_*), every call logged.
//!
//! Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls412/proofs.md.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const URL: &str = "https://github.com/SShadowS/al-sem.git";

const GH_STUB: &str = r#"
echo "GH $*" >> "$GH_LOG"
S=$GH_STATE
inp() { sed -n "s/^$1=//p" "$S/inputs" 2>/dev/null; }
master() { git -C "$BARE" rev-parse refs/heads/master; }
title() { echo "gate $(inp sha) $(inp request) $(inp nonce)"; }
case "$1 $2" in
"auth status") exit "${GH_AUTH_RC:-0}" ;;
"workflow run")
    [ "${GH_DISPATCH_RC:-0}" = 0 ] || { echo "HTTP 422: dispatch refused" >&2; exit "$GH_DISPATCH_RC"; }
    : > "$S/inputs"
    while [ $# -gt 0 ]; do if [ "$1" = -f ]; then echo "$2" >> "$S/inputs"; shift; fi; shift; done
    # What GitHub holds when the run starts: the pushed refs.
    git -C "$BARE" for-each-ref --format='%(refname)' refs/gate > "$S/refs-at-dispatch"
    exit 0 ;;
"run list")
    # GH_LIST_FAILS: that many status lists fail first.
    case " $* " in *" --json status "*)
        n=$(cat "$S/listed" 2>/dev/null || echo 0); echo $((n + 1)) > "$S/listed"
        [ "$n" -ge "${GH_LIST_FAILS:-0}" ] || { echo "HTTP 502" >&2; exit 1; }
        jq -n --argjson n "${GH_BUSY:-0}" '[range($n) | {status: "in_progress"}]'; exit 0 ;; esac
    if [ ! -s "$S/inputs" ] || [ -n "${GH_NORUN:-}" ]; then echo '[]'; exit 0; fi
    jq -n --arg m "$(master)" --arg t "$(title)" '[{databaseId: 77, headSha: $m, displayTitle: $t},
        {databaseId: 78, headSha: $m, displayTitle: "gate someone else"}]' ;;
"run view")
    case " $* " in *" --log-failed "*)
        [ -z "${GH_LOG_RC:-}" ] || exit "$GH_LOG_RC"
        printf '%s\n' "${GH_FAILED_LOG:-}"; exit 0 ;; esac
    tl=skipped; [ "$(inp request)" = task ] && tl=success
    jq -n --arg m "$(master)" --arg t "$(title)" --arg c "${GH_CONCL-success}" --arg tl "${GH_TASKLINT:-$tl}" \
        --arg j "${GH_JOIN:-suite / suite-join}" \
        --argjson a "${GH_ATTEMPT:-1}" \
        '{headSha: $m, displayTitle: $t, status: "completed", conclusion: $c, url: "https://x/77", attempt: $a,
          jobs: [{name: "check", conclusion: "success"}, {name: "task-lint", conclusion: $tl},
                 {name: $j, conclusion: (if $c == "failure" then $c else "success" end)}, {name: "receipt", conclusion: "success"}]}' ;;
"run cancel") echo "$3" >> "$S/cancelled" ;;
"run download")
    while [ $# -gt 0 ] && [ "$1" != -D ]; do shift; done
    mkdir -p "$2"
    sha=$(inp sha)
    tree=${GH_RECEIPT_TREE:-$(git -C "$BARE" rev-parse "$sha^{tree}")}
    {
        echo "contract=${GH_CONTRACT:-1}"
        echo "request=$(inp request) sha=$sha tree=$tree grammar=$(inp grammar) run=77 attempt=${GH_ATTEMPT:-1} nonce=$(inp nonce)"
        if [ "$(inp request)" = task ]; then
            for s in ${GH_LINT_STEPS:-fmt clippy-dev gen-syntax locale gate-env gate-inert}; do echo "=== ci-steps: $s ==="; done
            echo "${GH_LINT_PASS:-ci-steps: PASS (task-lint, 6 steps)}"
        fi
        [ -n "${GH_EXTRA_LINE:-}" ] && echo "$GH_EXTRA_LINE"
        echo "${GH_SUITE_LINE-suite: PASS}"
        echo "TESTED $sha ${GH_TESTED_TREE:-$tree}"
    } > "$2/gate-receipt.txt" ;;
"api "*)
    case "$2" in
    */actions/runs/77)
        jq -n --arg m "$(master)" --arg t "$(title)" '{path: ".github/workflows/gate.yml", event: "workflow_dispatch",
            head_branch: "master", head_sha: $m, display_title: $t, run_attempt: '"${GH_ATTEMPT:-1}"', conclusion: "success"}' \
            | jq "${GH_RUN_PATCH:-.}" ;;
    *"/actions/caches?key="*)
        k=${2#*key=}
        # GH_PROBE_SAVED: a pattern; the probe keys it matches were saved.
        case "$k" in ${GH_PROBE_SAVED:-no-key-matches-this}) jq -n --arg k "$k" '{actions_caches: [{key: $k}]}' ;;
        *) echo '{"actions_caches": []}' ;; esac ;;
    *"/artifacts?name=gate-receipt")
        jq -n --argjson n "${GH_ARTIFACTS:-1}" '{artifacts: [range($n) | {name: "gate-receipt", expired: false}]}' ;;
    *) exit 1 ;;
    esac ;;
*) exit 1 ;;
esac
"#;

/// Among a run's environment: start gh-gate with `--wait`.
const WAIT: (&str, &str) = ("GATE_WAIT", "1");

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    bare: PathBuf,
    path: String,
}

fn exe(p: &Path, body: &str) {
    std::fs::write(p, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn real(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no {name} on PATH"))
}

fn text(out: std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Run {
    code: Option<i32>,
    out: String,
    receipt: Option<String>,
    count: Option<String>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (repo, bin, bare, state) = (
            root.join("repo"),
            root.join("bin"),
            root.join("github.git"),
            root.join("gh-state"),
        );
        for d in [
            repo.join("scripts"),
            bin.clone(),
            state,
            root.join("grammar"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        for s in ["gh-gate", "gh-run"] {
            std::fs::copy(
                format!("{}/scripts/{s}", env!("CARGO_MANIFEST_DIR")),
                repo.join("scripts").join(s),
            )
            .unwrap();
        }
        exe(
            &repo.join("scripts/privacy-scan"),
            r#"echo "$*" >> "$PRIV_LOG"; echo "privacy-scan: stub says ${PRIV_RC:-0}"; exit "${PRIV_RC:-0}""#,
        );
        exe(&bin.join("gh"), GH_STUB);
        exe(
            &bin.join("git"),
            &format!(
                r#"a=(); for x in "$@"; do [ "$x" = {URL:?} ] && x=$BARE; a+=("$x"); done
case " $* " in *" push "*) echo "$*" >> "$GIT_PUSH_LOG" ;; esac
exec {:?} "${{a[@]}}""#,
                real("git")
            ),
        );
        std::fs::write(repo.join("file.txt"), "one\n").unwrap();
        crate::git::run(&repo, &["init", "-q", "-b", "work"]);
        crate::git::run(&repo, &["add", "."]);
        crate::git::run(&repo, &["commit", "-q", "-m", "c1"]);
        crate::git::run(&root, &["init", "-q", "--bare", "github.git"]);
        crate::git::run(
            &repo,
            &[
                "push",
                "-q",
                bare.to_str().unwrap(),
                "HEAD:refs/heads/master",
            ],
        );
        crate::git::run(&repo, &["remote", "add", "origin", URL]);
        std::fs::write(repo.join("file.txt"), "two\n").unwrap();
        crate::git::run(&repo, &["commit", "-q", "-am", "the lane's commit"]);
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        Fixture {
            _dir: dir,
            root,
            repo,
            bare,
            path,
        }
    }

    fn git(&self, args: &[&str]) -> String {
        text(crate::git::run(&self.repo, args))
    }

    fn head(&self) -> (String, String) {
        (
            self.git(&["rev-parse", "HEAD"]),
            self.git(&["rev-parse", "HEAD^{tree}"]),
        )
    }

    fn master(&self) -> String {
        text(crate::git::run(
            &self.bare,
            &["rev-parse", "refs/heads/master"],
        ))
    }

    fn gate_refs(&self) -> String {
        text(crate::git::run(
            &self.bare,
            &["for-each-ref", "--format=%(refname)", "refs/gate"],
        ))
    }

    fn state(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join("gh-state").join(name)).unwrap_or_default()
    }

    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(name)).unwrap_or_default()
    }

    fn journals(&self) -> usize {
        std::fs::read_dir(self.repo.join(".git/gh-gate"))
            .map(|d| d.count())
            .unwrap_or(0)
    }

    /// `bash scripts/gh-gate <sha> <tree> <grammar> <request> <receipt> [<count>]`.
    fn run(&self, request: &str, env: &[(&str, &str)]) -> Run {
        let (sha, tree) = self.head();
        self.run_on(&sha, &tree, request, env)
    }

    fn run_on(&self, sha: &str, tree: &str, request: &str, env: &[(&str, &str)]) -> Run {
        let (receipt, count) = (self.root.join("receipt"), self.root.join("count"));
        for f in [&receipt, &count] {
            let _ = std::fs::remove_file(f);
        }
        let mut cmd = self.command(request, sha, tree, &receipt, &count, env);
        let out = cmd.output().expect("spawn bash");
        Run {
            code: out.status.code(),
            out: String::from_utf8_lossy(&out.stdout).into_owned(),
            receipt: std::fs::read_to_string(&receipt).ok(),
            count: std::fs::read_to_string(&count).ok(),
        }
    }

    fn command(
        &self,
        request: &str,
        sha: &str,
        tree: &str,
        receipt: &Path,
        count: &Path,
        env: &[(&str, &str)],
    ) -> std::process::Command {
        let gsha = "ab".repeat(20);
        let mut cmd = crate::clean_env::command("bash");
        cmd.args(["-c", r#"exec bash "$@" 2>&1"#, "bash"])
            .arg(self.repo.join("scripts/gh-gate"))
            .args(env.contains(&WAIT).then_some("--wait"))
            .args([sha, tree, gsha.as_str(), request])
            .arg(receipt);
        if request == "task" {
            cmd.arg(count);
        }
        cmd.current_dir(&self.repo)
            .env("PATH", &self.path)
            .env("TMPDIR", &self.root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("BARE", &self.bare)
            .env("GH_LOG", self.root.join("gh.log"))
            .env("GH_STATE", self.root.join("gh-state"))
            .env("PRIV_LOG", self.root.join("priv.log"))
            .env("GIT_PUSH_LOG", self.root.join("push.log"))
            .env("ALSEM_GH_GATE_POLL_S", "1")
            .env("ALSEM_GH_GATE_FIND_S", "2")
            .env("ALSEM_GH_GATE_TIMEOUT_S", "60");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd
    }
}

/// The dispatch's inputs, as `key=value` lines.
fn input<'a>(inputs: &'a str, key: &str) -> &'a str {
    inputs
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no input {key} in {inputs:?}"))
}

#[test]
fn a_green_test_run_writes_the_receipt_and_leaves_no_ref() {
    let f = Fixture::new();
    let (sha, tree) = f.head();
    let r = f.run("run-test", &[]);
    assert_eq!(r.code, Some(0), "{}", r.out);
    let inputs = f.state("inputs");
    let nonce = input(&inputs, "nonce");
    assert!(
        nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()),
        "{inputs}"
    );
    assert_eq!(input(&inputs, "sha"), sha);
    assert_eq!(input(&inputs, "request"), "test");
    let gate_ref = format!("refs/gate/{sha}/{nonce}");
    assert_eq!(input(&inputs, "ref"), gate_ref);
    // The ref existed when the run started, and is gone after it; so is the journal.
    assert_eq!(f.state("refs-at-dispatch").trim(), gate_ref);
    assert_eq!(f.gate_refs(), "", "{}", r.out);
    assert_eq!(f.journals(), 0);
    // Dispatched on master, of gate.yml, in the pinned repository.
    assert!(
        f.log("gh.log").lines().any(|l| l.starts_with(
            "GH workflow run gate.yml --repo SShadowS/al-sem --ref master "
        )),
        "{}",
        f.log("gh.log")
    );
    // Only the one ref, with no tags; the privacy scan first, from origin's master.
    let push = f.log("push.log");
    assert!(
        push.contains("--no-follow-tags") && push.contains(&format!("{sha}:{gate_ref}")),
        "{push}"
    );
    assert_eq!(f.log("priv.log").trim(), format!("{} {sha}", f.master()));
    // ⟨TLS-424⟩ A passing scan's verdict line is shown: it says what was not checked.
    assert!(r.out.contains("privacy-scan: stub says 0"), "{}", r.out);
    let gsha = "ab".repeat(20);
    assert_eq!(
        r.receipt.as_deref(),
        Some(
            format!(
                "repo={URL} sha={sha} tree={tree} grammar={gsha} request=run-test source=github run=77 attempt=1\n"
            )
            .as_str()
        ),
        "{}",
        r.out
    );
}

#[test]
fn a_green_task_run_counts_task_lints_steps() {
    let f = Fixture::new();
    let r = f.run("task", &[]);
    assert_eq!(r.code, Some(0), "{}", r.out);
    assert!(
        r.receipt
            .as_deref()
            .unwrap_or_default()
            .contains(" request=task source=github "),
        "{:?}",
        r.receipt
    );
    let want: String = std::iter::once("6".to_string())
        .chain(
            [
                "fmt",
                "clippy-dev",
                "gen-syntax",
                "locale",
                "gate-env",
                "gate-inert",
            ]
            .iter()
            .map(|s| format!("=== ci-steps: {s} ===")),
        )
        .map(|l| l + "\n")
        .collect();
    assert_eq!(r.count.as_deref(), Some(want.as_str()));
}

/// No run exists in each of these: 75, so the laptop may run it, and no ref is left.
#[test]
fn no_run_means_75_and_no_ref_left() {
    for (env, why) in [
        (("GH_AUTH_RC", "1"), "gh is not logged in"),
        (("PRIV_RC", "2"), "the privacy scan could not run"),
        (("GH_DISPATCH_RC", "1"), "the dispatch failed"),
        (("GH_NORUN", "1"), "no run named"),
    ] {
        let f = Fixture::new();
        let r = f.run("run-test", &[env]);
        assert_eq!(r.code, Some(75), "{env:?}: {}", r.out);
        assert!(r.out.contains(why), "{env:?}: {}", r.out);
        assert_eq!(f.gate_refs(), "", "{env:?}");
        assert_eq!(f.journals(), 0, "{env:?}");
        assert_eq!(r.receipt, None, "{env:?}");
    }
}

/// A privacy hit pushes nothing and never falls back.
#[test]
fn a_privacy_hit_pushes_nothing() {
    let f = Fixture::new();
    let r = f.run("run-test", &[("PRIV_RC", "1")]);
    assert_eq!(r.code, Some(1), "{}", r.out);
    assert!(r.out.contains("nothing pushed"), "{}", r.out);
    assert_eq!(f.log("push.log"), "");
    assert_eq!(f.state("inputs"), "");

    // ⟨Opus r1⟩ The scan is origin master's copy, never the lane's: a lane whose own copy
    // passes everything still gets master's verdict.
    let f = Fixture::new();
    exe(&f.repo.join("scripts/privacy-scan"), "exit 0");
    let r = f.run("run-test", &[("PRIV_RC", "1")]);
    assert_eq!(r.code, Some(1), "{}", r.out);
    assert!(r.out.contains("nothing pushed"), "{}", r.out);
    assert_eq!(f.log("push.log"), "");

    // Nor does an override of the private lists come from the lane's shell.
    let f = Fixture::new();
    let r = f.run("run-test", &[("ALSEM_PRIVACY_DIR", "/nonexistent")]);
    assert_eq!(r.code, Some(1), "{}", r.out);
    assert!(r.out.contains("ALSEM_PRIVACY_* is set"), "{}", r.out);
    assert_eq!(f.log("push.log"), "");
    assert_eq!(f.state("inputs"), "");

    // ⟨TLS-447⟩ Not even when the environment is large. In CI, `env | grep -q` under pipefail
    // read 141 when grep stopped at the match before env had written all, and the push went
    // ahead (5 % of runs with a 64 KB environment). A bare `env` on PATH that prints the match,
    // then 1 MB more, makes that cut certain; any other `env` call goes to the real one.
    let f = Fixture::new();
    exe(
        &f.root.join("bin/env"),
        &format!(
            "[ $# -gt 0 ] && exec '{}' \"$@\"\necho ALSEM_PRIVACY_DIR=/nonexistent\nhead -c 1048576 /dev/zero | tr '\\0' x",
            real("env").display()
        ),
    );
    let r = f.run("run-test", &[("ALSEM_PRIVACY_DIR", "/nonexistent")]);
    assert_eq!(r.code, Some(1), "{}", r.out);
    assert!(r.out.contains("ALSEM_PRIVACY_* is set"), "{}", r.out);
    assert_eq!(f.log("push.log"), "");
    assert_eq!(f.state("inputs"), "");
}

/// Once a run exists, every red is 1 (no fallback), the receipt unwritten, the ref gone.
#[test]
fn every_red_after_the_run_exists_is_final() {
    for (env, why) in [
        (("GH_CONCL", "failure"), "failure"),
        // A required job only by a longer name (a prefix match) is missing.
        (
            ("GH_JOIN", "suite / suite-join-old"),
            "it has no job suite / suite-join",
        ),
        (
            ("GH_RUN_PATCH", r#".path = ".github/workflows/ci.yml""#),
            "its workflow is .github/workflows/ci.yml",
        ),
        (
            ("GH_RUN_PATCH", r#".head_branch = "landing/x""#),
            "its branch is landing/x",
        ),
        (("GH_RUN_PATCH", r#".event = "push""#), "its event is push"),
        (
            (
                "GH_RUN_PATCH",
                r#".head_sha = "0000000000000000000000000000000000000000""#,
            ),
            "it ran master at 0000000000",
        ),
        (
            ("GH_RUN_PATCH", r#".display_title = "gate x""#),
            "its name is gate x",
        ),
        (("GH_RUN_PATCH", ".run_attempt = 2"), "its attempt is 2"),
        // A re-run ("Re-run failed jobs") of a red first attempt.
        (("GH_ATTEMPT", "2"), "is attempt 2, a re-run"),
        // Either probe saved: gate.yml's own job, or suite.yml's test-build (lane code).
        (
            ("GH_PROBE_SAVED", "gate-cache-mode-probe-77-*"),
            "cache-mode read does not hold",
        ),
        (
            ("GH_PROBE_SAVED", "gate-cache-mode-probe-suite-*"),
            "cache-mode read does not hold",
        ),
        // The receipt: its TESTED line names our tree, after `suite: PASS`, and nothing else.
        (
            ("GH_TESTED_TREE", "0123456789abcdef0123456789abcdef01234567"),
            "does not end with 'TESTED",
        ),
        (("GH_SUITE_LINE", "suite: FAIL"), "no 'suite: PASS'"),
        (("GH_EXTRA_LINE", "stray"), "extra lines for a test request"),
        (("GH_ARTIFACTS", "2"), "not exactly one gate-receipt"),
        (("GH_CONTRACT", "2"), "unknown contract"),
        (
            (
                "GH_RECEIPT_TREE",
                "0123456789abcdef0123456789abcdef01234567",
            ),
            "says 'request=test",
        ),
    ] {
        let f = Fixture::new();
        let r = f.run("run-test", &[env]);
        assert_eq!(r.code, Some(1), "{env:?}: {}", r.out);
        assert!(r.out.contains(why), "{env:?}: {}", r.out);
        assert_eq!(r.receipt, None, "{env:?}");
        assert_eq!(f.gate_refs(), "", "{env:?}");
    }
}

/// task needs its task-lint job and a PASS line that counts its headers.
#[test]
fn a_task_run_needs_task_lint() {
    for (env, why) in [
        (("GH_TASKLINT", "skipped"), "task-lint skipped"),
        (
            ("GH_LINT_PASS", "ci-steps: PASS (task-lint, 7 steps)"),
            "says 7 steps but lists 6",
        ),
        (
            ("GH_LINT_PASS", "ci-steps: PASS (7 steps)"),
            "no task-lint PASS line",
        ),
    ] {
        let f = Fixture::new();
        let r = f.run("task", &[env]);
        assert_eq!(r.code, Some(1), "{env:?}: {}", r.out);
        assert!(r.out.contains(why), "{env:?}: {}", r.out);
        assert_eq!(r.receipt, None, "{env:?}");
    }
}

/// ⟨TLS-421⟩ A red run names its failed tests, once each, from nextest's lines as `gh`
/// prints them (the escape character as `^[`) or raw; with none there, its failed jobs.
/// What cannot be read changes no verdict.
#[test]
fn a_red_run_names_its_failed_tests() {
    let line = |body: &str| {
        format!("suite / test-shard (3)\tUNKNOWN STEP\t2026-12-20T02:01:49.15Z {body}")
    };
    let log = [
        line("^[[31;1m        FAIL^[[0m [   0.038s] ( 649/2043) ^[[35;1mal-sem::tooling^[[0m ^[[36mgate_scripts^[[0m^[[36m::^[[0m^[[34;1mone^[[0m"),
        line("\x1b[31;1m     TIMEOUT\x1b[0m [  60.001s] (   9/2043) \x1b[35;1mal-sem\x1b[0m \x1b[36mlsp::two\x1b[0m"),
        line("     SIGKILL [   1.000s] al-sem::cli three"),
        line(" FAIL + LEAK [   1.000s] (  10/2043) al-sem::bin/al-call-hierarchy four"),
        // A failed test's own output, not a status line.
        line("    FAIL [1.0s] al-sem::tooling broken"),
        line("^[[32;1m        PASS^[[0m [   0.01s] al-sem::tooling fine::FAIL"),
        line("    test gate_scripts::one ... FAILED"),
        line("^[[31;1m        FAIL^[[0m [   0.038s] ( 649/2043) ^[[35;1mal-sem::tooling^[[0m ^[[36mgate_scripts^[[0m^[[36m::^[[0m^[[34;1mone^[[0m"),
    ]
    .join("\n");
    let red = ("GH_CONCL", "failure");
    let f = Fixture::new();
    let r = f.run("run-test", &[red, ("GH_FAILED_LOG", &log)]);
    assert_eq!(r.code, Some(1), "{}", r.out);
    let said: Vec<&str> = r
        .out
        .lines()
        .skip_while(|l| !l.contains("failed:"))
        .take_while(|l| !l.contains("not green"))
        .collect();
    assert_eq!(
        said,
        [
            "gh-gate: 4 test(s) failed:",
            "gh-gate:   al-sem lsp::two",
            "gh-gate:   al-sem::bin/al-call-hierarchy four",
            "gh-gate:   al-sem::cli three",
            "gh-gate:   al-sem::tooling gate_scripts::one",
        ],
        "{}",
        r.out
    );

    for (env, why) in [
        (("GH_FAILED_LOG", "a lint error"), "no failed test found"),
        (("GH_LOG_RC", "1"), "cannot read the failed jobs' logs"),
    ] {
        let f = Fixture::new();
        let r = f.run("run-test", &[red, env]);
        assert_eq!(r.code, Some(1), "{env:?}: {}", r.out);
        assert!(r.out.contains(why), "{env:?}: {}", r.out);
        assert!(
            r.out.contains("gh-gate:   suite / suite-join (failure)\n"),
            "{env:?}: {}",
            r.out
        );
    }
}

/// ⟨TLS-421⟩ While two gates run, a third ends at once with 3, nothing pushed; with
/// --wait it waits, and goes on to GitHub's 75 at its cap.
#[test]
fn at_most_two_gate_runs() {
    let f = Fixture::new();
    let r = f.run("run-test", &[("GH_BUSY", "2")]);
    assert_eq!(r.code, Some(3), "{}", r.out);
    assert_eq!(f.log("push.log"), "");
    let r = f.run(
        "run-test",
        &[WAIT, ("GH_BUSY", "2"), ("ALSEM_GH_GATE_TIMEOUT_S", "3")],
    );
    assert_eq!(r.code, Some(75), "{}", r.out);
    assert!(
        r.out.contains("2 gate runs are running; waiting"),
        "{}",
        r.out
    );
    assert_eq!(f.log("push.log"), "");
    let r = f.run("run-test", &[("GH_BUSY", "1")]);
    assert_eq!(r.code, Some(0), "{}", r.out);
    // One failed list: no GitHub without --wait; a wait goes on.
    for (wait, want) in [(&[][..], 75), (&[WAIT][..], 0)] {
        let f = Fixture::new();
        let r = f.run("run-test", &[wait, &[("GH_LIST_FAILS", "1")]].concat());
        assert_eq!(r.code, Some(want), "{}", r.out);
    }
    // No run left its temp folder.
    let left = std::fs::read_dir(&f.root)
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("tmp.")
        })
        .count();
    assert_eq!(left, 0);
}

/// Origin must be the pinned repository: anything else never reaches GitHub.
#[test]
fn another_origin_is_75_before_anything() {
    let f = Fixture::new();
    f.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://github.com/someone/al-sem.git",
    ]);
    let r = f.run("run-test", &[]);
    assert_eq!(r.code, Some(75), "{}", r.out);
    assert!(r.out.contains("origin is not SShadowS/al-sem"), "{}", r.out);
    assert_eq!(f.log("gh.log"), "");
    assert_eq!(f.log("push.log"), "");
}

/// A journal left by a dead gh-gate names a ref the next run deletes.
#[test]
fn the_next_run_reaps_a_dead_runs_ref() {
    let f = Fixture::new();
    let (sha, _) = f.head();
    let stale = format!("refs/gate/{sha}/{}", "cd".repeat(16));
    crate::git::run(
        &f.repo,
        &[
            "push",
            "-q",
            f.bare.to_str().unwrap(),
            &format!("{sha}:{stale}"),
        ],
    );
    std::fs::create_dir_all(f.repo.join(".git/gh-gate")).unwrap();
    // PID 999999999 is past pid_max: no such process.
    std::fs::write(
        f.repo.join(".git/gh-gate").join("cd".repeat(16)),
        format!("999999999 {sha} {stale} 1\n"),
    )
    .unwrap();
    let r = f.run("run-test", &[]);
    assert_eq!(r.code, Some(0), "{}", r.out);
    assert_eq!(f.gate_refs(), "");
    assert_eq!(f.journals(), 0);
}

/// A TERM while the run is pending cancels it and deletes the ref.
#[test]
fn a_term_cancels_the_run_and_deletes_the_ref() {
    let f = Fixture::new();
    let (sha, tree) = f.head();
    let (receipt, count) = (f.root.join("receipt"), f.root.join("count"));
    // The run stays pending: `run view` says in_progress.
    let mut cmd = f.command(
        "run-test",
        &sha,
        &tree,
        &receipt,
        &count,
        &[("GH_CONCL", "")],
    );
    let gh = f.root.join("bin/gh");
    let body = std::fs::read_to_string(&gh).unwrap().replace(
        r#"status: "completed""#,
        r#"status: (if $c == "" then "in_progress" else "completed" end)"#,
    );
    assert_eq!(body.matches("in_progress\" else").count(), 1);
    std::fs::write(&gh, body).unwrap();
    let mut child = cmd.spawn().unwrap();
    let start = std::time::Instant::now();
    while !f.log("gh.log").contains("GH run view") {
        assert!(
            start.elapsed().as_secs() < 30,
            "never polled: {}",
            f.log("gh.log")
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // TERM to bash's child (gh-gate), via the wrapper's exec: the child is the script.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(143));
    assert_eq!(f.state("cancelled").trim(), "77");
    assert_eq!(f.gate_refs(), "");
    assert!(!receipt.exists());
}
