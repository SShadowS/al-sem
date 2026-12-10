//! ⟨TLS-290⟩ `scripts/remote-gate`: `ci-steps test` on the owner's laptop over
//! ssh, a local run on 75 or 255, and the gate stamp only on a checked green.
//!
//! A scratch repo holds copies of the real `ci-steps`, `build-entry`,
//! `remote-gate` and `tree-stamp`; the other helper scripts and `cargo` are
//! stubs (the stub's `cargo nextest run` is "the local suite" and logs that it
//! ran). `ssh` is a stub first on PATH (remote-gate has no ssh, host or port
//! override): for git's push it runs `git receive-pack` on a scratch bare repo,
//! and for `run-test <sha> <grammar>` (and TLS-294's `run-task untimed <sha>
//! <grammar>`) it answers as `gate-cmd` does in the mode
//! MODE names (64 when the commit was never pushed), ending with `TESTED <sha>
//! <tree>` read from the bare repo. `tee` and `mktemp` are pass-through stubs
//! that fail on request (TEE_FAIL, MKTEMP_FAIL).
//!
//! Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls290/proofs.md.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const HOST: &str = "gate@192.168.2.164";

const SSH_STUB: &str = r#"
echo "ARGV $*" >> "$SSH_LOG"
while [ $# -gt 0 ]; do case "$1" in -F|-i|-o|-p) shift 2 ;; -n) shift ;; *) break ;; esac; done
shift
cmd="$*"
echo "$cmd" >> "$SSH_LOG"
case "$cmd" in
git-receive-pack*)
    if [ "${PUSH_RC:-0}" != 0 ]; then echo "ssh: connect to host stub port 22: Connection refused" >&2; exit "$PUSH_RC"; fi
    if [ -n "${PUSH_GARBAGE:-}" ]; then echo "not a pack line"; exit 0; fi
    if [ -n "${PUSH_HANG:-}" ]; then exec sleep 30; fi
    exec git receive-pack "$BARE" ;;
run-test\ *|run-task\ untimed\ *)
    set -- $cmd
    # TLS-294: gate-cmd runs `ci-steps untimed` for run-task, whose verdict comes last.
    verdict=""
    [ "$1" = run-task ] && { shift; verdict="${UNTIMED_VERDICT:-ci-steps: PASS (untimed, 8 steps)}"; }
    sha=$2
    git -C "$BARE" rev-parse -q --verify "refs/gate/$sha" >/dev/null || { echo "gate-cmd: $sha is not in the gate repo"; exit 64; }
    tree=$(git -C "$BARE" rev-parse "$sha^{tree}")
    other=0123456789abcdef0123456789abcdef01234567
    echo "Summary: 9 tests run: 9 passed"
    case "${MODE:-pass}" in
        pass) [ -z "$verdict" ] || echo "$verdict"; echo "TESTED $sha $tree" ;;
        testpass) echo "ci-steps: PASS (1 step)"; echo "TESTED $sha $tree" ;;
        fail) echo "FAIL [1.0s] al-sem::tooling broken"; echo "TESTED $sha $tree"; exit 1 ;;
        busy) echo "gate-cmd: no image for rust-toolchain channel 1.97.0"; exit 75 ;;
        refused) echo "gate-cmd: refused"; exit 64 ;;
        drop) echo "Timeout, server stub not responding." >&2; exit 255 ;;
        hang) exec sleep 30 ;;
        # TLS-291 item 5: queued behind another run (it waits up to 20 min); its pid kept.
        queue) echo "gate-cmd: waiting for the run ahead"; echo $$ >> "$QUEUE_PIDS"; exec sleep 300 ;;
        tree) echo "TESTED $sha $other" ;;
        commit) echo "TESTED $other $tree" ;;
        missing) ;;
        notlast) echo "TESTED $sha $tree"; echo "one more line" ;;
        blank) echo "TESTED $sha $tree"; echo ;;
        cr) printf 'TESTED %s %s\r\n' "$sha" "$tree" ;;
    esac
    exit 0 ;;
esac
exit 64
"#;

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

/// The first `name` on this process's PATH (what a pass-through stub runs).
fn real(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no {name} on PATH"))
}

fn text(out: std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (repo, bin, grammar, bare) = (
            root.join("repo"),
            root.join("bin"),
            root.join("grammar"),
            root.join("bare.git"),
        );
        for d in [repo.join("scripts"), bin.clone(), grammar.join("src")] {
            std::fs::create_dir_all(d).unwrap();
        }
        for s in ["ci-steps", "build-entry", "remote-gate", "tree-stamp"] {
            let to = repo.join("scripts").join(s);
            std::fs::copy(format!("{}/scripts/{s}", env!("CARGO_MANIFEST_DIR")), &to).unwrap();
        }
        for s in [
            "require-rttime",
            "nextest-priority-check",
            "check-parse-path-locale",
            "gate-env",
            "gate-inert",
            // TLS-294: `untimed`'s build step checks the binaries it built.
            "check-ir-image",
        ] {
            exe(&repo.join("scripts").join(s), "echo stub");
        }
        exe(
            &bin.join("cargo"),
            r#"if [ "$1" = nextest ] && [ "$2" = run ]; then echo "LOCAL nextest run"; echo ran >> "$LOCAL_LOG"; exit "${NEXTEST_RC:-0}"; fi; exit 0"#,
        );
        exe(&bin.join("ssh"), SSH_STUB);
        exe(
            &bin.join("tee"),
            &format!(
                r#"if [ -n "${{TEE_FAIL:-}}" ]; then cat > "$1"; exit 1; fi; exec {:?} "$@""#,
                real("tee")
            ),
        );
        exe(
            &bin.join("mktemp"),
            &format!(
                r#"if [ -n "${{MKTEMP_FAIL:-}}" ] && [ "$1" = -d ]; then exit 1; fi; exec {:?} "$@""#,
                real("mktemp")
            ),
        );
        std::fs::write(repo.join("file.txt"), "one\n").unwrap();
        crate::git::run(&repo, &["init", "-q", "-b", "work"]);
        crate::git::run(&repo, &["add", "."]);
        crate::git::run(&repo, &["commit", "-q", "-m", "c1"]);
        std::fs::write(grammar.join("src/node-types.json"), "[]").unwrap();
        crate::git::run(&grammar, &["init", "-q"]);
        crate::git::run(&grammar, &["add", "."]);
        crate::git::run(&grammar, &["commit", "-q", "-m", "g"]);
        crate::git::run(&root, &["init", "-q", "--bare", "bare.git"]);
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

    fn stamp_file(&self) -> PathBuf {
        self.repo.join(".git/gate-stamp")
    }

    /// The refs in the laptop's bare repo, one `<sha> <ref>` a line.
    fn bare_refs(&self) -> String {
        text(crate::git::run(
            &self.bare,
            &["for-each-ref", "--format=%(objectname) %(refname)"],
        ))
    }

    /// `bash scripts/<argv>` with <env>; stdout and stderr on one pipe. Returns
    /// the exit, the text, the stamp (if any), the ssh stub's log, and whether
    /// the local suite ran. The stamp, the logs and the local mark start empty.
    fn run(&self, argv: &[&str], env: &[(&str, &str)]) -> Run {
        let out = self.command(argv, env).output().expect("spawn bash");
        Run {
            code: out.status.code(),
            text: String::from_utf8_lossy(&out.stdout).into_owned(),
            stamp: std::fs::read_to_string(self.stamp_file()).ok(),
            ssh: std::fs::read_to_string(self.root.join("ssh.log")).unwrap_or_default(),
            local: self.root.join("local.log").exists(),
        }
    }

    /// `run`'s command, not started (the logs and the stamp already removed).
    fn command(&self, argv: &[&str], env: &[(&str, &str)]) -> std::process::Command {
        let (ssh_log, local_log) = (self.root.join("ssh.log"), self.root.join("local.log"));
        for f in [&ssh_log, &local_log, &self.stamp_file()] {
            let _ = std::fs::remove_file(f);
        }
        let mut cmd = crate::clean_env::command("bash");
        cmd.args(["-c", r#"exec bash "$@" 2>&1"#, "bash"])
            .arg(self.repo.join("scripts").join(argv[0]))
            .args(&argv[1..])
            .current_dir(&self.repo)
            .env("PATH", &self.path)
            .env("TREE_SITTER_AL_PATH", self.root.join("grammar"))
            .env("CARGO_TARGET_DIR", self.root.join("target"))
            .env("CDO_SLOT_DIR", "/proc/no-slot-here")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("BARE", &self.bare)
            .env("SSH_LOG", &ssh_log)
            .env("LOCAL_LOG", &local_log);
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd
    }
}

struct Run {
    code: Option<i32>,
    text: String,
    stamp: Option<String>,
    ssh: String,
    local: bool,
}

fn last_line(text: &str) -> &str {
    text.lines().last().unwrap_or_default()
}

/// ⟨TLS-290 r1⟩ `scripts/tree-stamp` sees an edit git can only find by its racy-entry
/// check: same size, and a file mtime equal to the index's (an edit in the second of
/// the last index write). Hand-stated so no clock decides it: `core.checkStat=minimal`
/// (mtime seconds and size only), the edited file's mtime put back to its old value,
/// the index's mtime set to the file's, then a wait past that second. A copy of the
/// index that drops its mtime (plain `cp`) is then a later second than the file, so
/// git trusts the stale entry and the stamp names HEAD's tree while the disk holds
/// another (with ALSEM_REMOTE_GATE=1 the laptop would test a tree that is not on disk).
/// Without the wait a plain copy made in the same second is racy itself and hides it.
#[test]
fn tree_stamp_sees_a_same_second_same_size_edit() {
    let f = Fixture::new();
    f.git(&["config", "core.checkStat", "minimal"]);
    f.git(&["config", "core.trustctime", "false"]);
    let file = f.repo.join("file.txt");
    let old_mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
    std::fs::write(&file, "two\n").unwrap(); // the size of "one\n"
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();
    let index = f.repo.join(".git/index");
    std::fs::File::options()
        .write(true)
        .open(&index)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let out = crate::clean_env::command("bash")
        .arg(f.repo.join("scripts/tree-stamp"))
        .current_dir(&f.repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let stamp = text(out);
    let blob = f.git(&["hash-object", "file.txt"]);
    assert_ne!(
        stamp,
        f.git(&["rev-parse", "HEAD^{tree}"]),
        "the stamp missed the edit"
    );
    assert_eq!(f.git(&["rev-parse", &format!("{stamp}:file.txt")]), blob);
}

const REMOTE: (&str, &str) = ("ALSEM_REMOTE_GATE", "1");

#[test]
fn remote_gate_falls_back_only_when_unavailable_and_stamps_only_a_checked_green() {
    let f = Fixture::new();
    let sha = f.git(&["rev-parse", "HEAD"]);
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);

    // ALSEM_REMOTE_GATE unset: the local suite, as before; nothing over ssh.
    let r = f.run(&["ci-steps", "test"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (1 step)", "{}", r.text);
    assert!(r.local && r.ssh.is_empty(), "{}", r.text);
    assert!(!r.text.contains("remote-gate"), "{}", r.text);
    let local_stamp = r.stamp.expect("a local green run stamps");
    assert_eq!(local_stamp, format!("{tree}\n"));

    // Remote green (scripts/remote-gate itself): pushed, tested, stamped, the
    // stamp equal to the local run's; the local suite never ran.
    let r = f.run(&["remote-gate"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (1 step)", "{}", r.text);
    assert!(!r.local, "a remote green ran the local suite: {}", r.text);
    let grammar_sha = text(crate::git::run(
        &f.root.join("grammar"),
        &["rev-parse", "HEAD"],
    ));
    // The card's ssh options, exactly, after `-F /dev/null`, on both calls (the
    // push's before git's own).
    let opts = "-F /dev/null -i /run/kraken-secrets/laptop-gate.key -o IdentitiesOnly=yes \
                -o UserKnownHostsFile=/run/kraken-secrets/laptop-gate.known_hosts \
                -o StrictHostKeyChecking=yes -o ConnectTimeout=10 -o BatchMode=yes \
                -o ServerAliveInterval=30 -o ServerAliveCountMax=4";
    assert!(
        r.ssh.contains(&format!(
            "ARGV {opts} -n {HOST} run-test {sha} {grammar_sha}"
        )),
        "{}",
        r.ssh
    );
    assert!(
        r.ssh
            .lines()
            .any(|l| l.starts_with(&format!("ARGV {opts} "))
                && l.contains(&format!(
                    "{HOST} git-receive-pack '/srv/alsem-gate/alsem.git'"
                ))),
        "{}",
        r.ssh
    );
    assert_eq!(r.stamp.as_deref(), Some(local_stamp.as_str()), "{}", r.text);
    assert_eq!(f.bare_refs(), format!("{sha} refs/gate/{sha}"));

    // `ci-steps task` takes its test step there too: the stamp yes, but no
    // gate-passed record (merge-and-push trusts it; r2). A local task writes one.
    let passed = f.repo.join(".git/gate-passed").join(&tree);
    let r = f.run(&["ci-steps", "task"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(passed.exists(), "a local task records its pass: {}", r.text);
    std::fs::remove_file(&passed).unwrap();
    let r = f.run(&["ci-steps", "task"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (7 steps)", "{}", r.text);
    assert!(!r.local && r.ssh.contains("run-test "), "{}", r.text);
    assert_eq!(r.stamp.as_deref(), Some(local_stamp.as_str()), "{}", r.text);
    assert!(
        !passed.exists(),
        "a remote task wrote gate-passed: {}",
        r.text
    );

    // 75 (no image for the toolchain): one line with the reason, then the local run.
    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("MODE", "busy")]);
    let note = "remote-gate: laptop unavailable (rc 75) (gate-cmd: no image for rust-toolchain channel 1.97.0), running locally";
    assert_eq!(
        r.text.matches("laptop unavailable").count(),
        1,
        "{}",
        r.text
    );
    assert!(r.text.lines().any(|l| l == note), "{}", r.text);
    assert!(r.local && r.code == Some(0), "{}", r.text);
    assert_eq!(r.stamp.as_deref(), Some(local_stamp.as_str()), "{}", r.text);

    // 255 mid-stream (ServerAlive gave up; the stub exits at once: the real
    // 30 s x 4 timeout is not exercised here): the output so far, the note, the
    // local run.
    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("MODE", "drop")]);
    assert!(
        r.text.contains("Summary: 9 tests run: 9 passed"),
        "{}",
        r.text
    );
    assert!(
        r.text.contains("remote-gate: laptop unavailable (rc 255) (Timeout, server stub not responding.), running locally"),
        "{}",
        r.text
    );
    assert!(r.local && r.code == Some(0), "{}", r.text);

    // 255 on the push (git itself exits 128): the same fallback, no run-test.
    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("PUSH_RC", "255")]);
    assert!(r.text.contains("laptop unavailable (rc 255) (ssh: connect to host stub port 22: Connection refused), running locally"), "{}", r.text);
    assert!(r.local && !r.ssh.contains("run-test"), "{}", r.text);

    // A push the laptop refuses (64), and one git fails while its ssh exits 0:
    // no run-test, no fallback, no stamp, never a 0.
    for (k, v) in [("PUSH_RC", "64"), ("PUSH_GARBAGE", "1")] {
        let r = f.run(&["ci-steps", "test"], &[REMOTE, (k, v)]);
        assert!(r.code.is_some_and(|c| c != 0), "{k}: {}", r.text);
        assert!(!r.local && !r.ssh.contains("run-test"), "{k}: {}", r.text);
        assert!(!r.text.contains("laptop unavailable"), "{k}: {}", r.text);
        assert_eq!(r.stamp, None, "{k}: stamped: {}", r.text);
    }

    // A test failure and a 64: passed through with one line, no fallback, no stamp.
    for (mode, code) in [("fail", 1), ("refused", 64)] {
        let r = f.run(&["ci-steps", "test"], &[REMOTE, ("MODE", mode)]);
        assert_eq!(r.code, Some(code), "{mode}: {}", r.text);
        assert!(!r.local, "{mode}: fell back: {}", r.text);
        assert!(!r.text.contains("laptop unavailable"), "{mode}: {}", r.text);
        assert!(
            r.text.contains(&format!(
                "remote-gate: the laptop's run failed (rc {code}); no fallback"
            )),
            "{mode}: {}",
            r.text
        );
        assert_eq!(r.stamp, None, "{mode}: stamped: {}", r.text);
        assert_eq!(
            last_line(&r.text),
            "ci-steps: FAILED (1 of 1 step: test)",
            "{mode}: {}",
            r.text
        );
    }

    // rc 0 but the output's last line is not exactly `TESTED <sha> <claimed tree>`
    // (another tree or commit, none, a line after it, a blank line after it, a CR
    // in it), or the output was not saved whole: not green, no fallback, no stamp.
    for (k, v) in [
        ("MODE", "tree"),
        ("MODE", "commit"),
        ("MODE", "missing"),
        ("MODE", "notlast"),
        ("MODE", "blank"),
        ("MODE", "cr"),
        ("TEE_FAIL", "1"),
    ] {
        let r = f.run(&["ci-steps", "test"], &[REMOTE, (k, v)]);
        assert_eq!(r.code, Some(1), "{v}: {}", r.text);
        assert!(r.text.contains("not green"), "{v}: {}", r.text);
        assert!(!r.local, "{v}: fell back: {}", r.text);
        assert_eq!(r.stamp, None, "{v}: stamped: {}", r.text);
    }
}

/// ⟨r1 item 5⟩ A staged and an unstaged change (the usual stage-then-gate flow):
/// the laptop tests a commit of the claimed tree on HEAD, pushed as
/// `refs/gate/<its sha>` and run as `run-test <its sha>`; the stamp names the tree,
/// as a local green's does on the same tree.
#[test]
fn remote_gate_tests_an_uncommitted_tree_as_a_commit_of_it() {
    let f = Fixture::new();
    let head = f.git(&["rev-parse", "HEAD"]);
    std::fs::write(f.repo.join("staged.txt"), "s\n").unwrap();
    f.git(&["add", "staged.txt"]);
    // Another size than "one\n", so this test is not about the racy same-size edit
    // (tree_stamp_sees_a_same_second_same_size_edit pins that).
    std::fs::write(f.repo.join("file.txt"), "two two\n").unwrap();
    let r = f.run(&["ci-steps", "test"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    let local_stamp = r.stamp.expect("a local green stamps");
    let claimed = local_stamp.trim().to_string();
    assert_ne!(claimed, f.git(&["rev-parse", "HEAD^{tree}"]));

    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!r.local, "{}", r.text);
    assert_eq!(r.stamp.as_deref(), Some(local_stamp.as_str()), "{}", r.text);
    let refs = f.bare_refs();
    let (sha, name) = refs.split_once(' ').expect("one ref");
    assert_eq!(name, format!("refs/gate/{sha}"), "{refs}");
    assert!(sha.len() == 40 && sha != head, "{refs}");
    let in_bare = |rev: &str| text(crate::git::run(&f.bare, &["rev-parse", rev]));
    assert_eq!(in_bare(&format!("{sha}^{{tree}}")), claimed);
    assert_eq!(in_bare(&format!("{sha}^")), head);
    assert!(r.ssh.contains(&format!("run-test {sha} ")), "{}", r.ssh);
    assert!(
        r.text
            .contains(&format!("PASS on the laptop: TESTED {sha} {claimed}")),
        "{}",
        r.text
    );
    // The working tree and the index are untouched.
    let st = crate::git::run(&f.repo, &["status", "--porcelain"]).stdout;
    assert_eq!(String::from_utf8_lossy(&st), " M file.txt\nA  staged.txt\n");
}

/// ⟨r1 items 1, 9⟩ `--in-run <tree>`: the laptop attests the tree ci-steps claims.
/// A tree now that is not the claimed one (A-B-A: claimed A, the tree is B) runs
/// locally, nothing pushed; so does no claim at all. Any other argument: usage.
#[test]
fn remote_gate_tests_only_the_claimed_tree() {
    let f = Fixture::new();
    let a = f.git(&["rev-parse", "HEAD^{tree}"]);
    std::fs::write(f.repo.join("file.txt"), "B\n").unwrap();
    let r = f.run(&["remote-gate", "--in-run", &a], &[]);
    assert_eq!(r.code, Some(75), "{}", r.text);
    assert!(
        r.text
            .contains(&format!("not the claimed {a}, running locally")),
        "{}",
        r.text
    );
    assert!(r.ssh.is_empty() && f.bare_refs().is_empty(), "{}", r.text);

    let r = f.run(&["remote-gate", "--in-run", ""], &[]);
    assert_eq!(r.code, Some(75), "{}", r.text);
    assert!(r.text.contains("no tree to test"), "{}", r.text);
    assert!(r.ssh.is_empty(), "{}", r.text);

    for argv in [&["remote-gate", "--help"][..], &["remote-gate", "--in-run"]] {
        let r = f.run(argv, &[]);
        assert_eq!(r.code, Some(2), "{argv:?}: {}", r.text);
        assert!(r.text.contains("usage: scripts/remote-gate"), "{}", r.text);
        assert!(r.ssh.is_empty() && !r.local, "{argv:?}: {}", r.text);
    }
}

/// ⟨r1 item 2⟩ The rule: no override can replace the laptop or its ssh options.
/// remote-gate reads no ssh, host or port variable (the old test-only names set
/// here change nothing): the run goes to `gate@192.168.2.164` with the card's
/// options through the `ssh` on PATH.
#[test]
fn remote_gate_honours_no_host_or_ssh_override() {
    let f = Fixture::new();
    let marker = f.root.join("evil-ran");
    exe(
        &f.root.join("evil-ssh"),
        &format!("touch {:?}; echo TESTED; exit 0", marker),
    );
    let evil = f.root.join("evil-ssh");
    let r = f.run(
        &["ci-steps", "test"],
        &[
            REMOTE,
            ("ALSEM_REMOTE_GATE_SSH", evil.to_str().unwrap()),
            ("ALSEM_REMOTE_GATE_HOST", "evil@example"),
            ("ALSEM_REMOTE_GATE_PORT", "2222"),
        ],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!marker.exists(), "the override ran: {}", r.text);
    assert!(
        !r.ssh.contains("evil") && !r.ssh.contains("-p 2222"),
        "{}",
        r.ssh
    );
    assert!(r.ssh.contains(&format!("-n {HOST} run-test ")), "{}", r.ssh);
}

/// ⟨r1 item 6, r2 item 1⟩ The push sends the one `refs/gate/<sha>` ref: not a tag at
/// HEAD, even with `push.followTags` on in the repo's config; and it runs no git hook
/// (a pre-push hook that would refuse, and mark that it ran, is not run).
#[test]
fn remote_gate_pushes_one_ref_only() {
    let f = Fixture::new();
    let sha = f.git(&["rev-parse", "HEAD"]);
    f.git(&["config", "push.followTags", "true"]);
    f.git(&["tag", "-a", "-m", "t", "v-local"]);
    let (hooks, marker) = (f.root.join("hooks"), f.root.join("hook-ran"));
    std::fs::create_dir_all(&hooks).unwrap();
    exe(
        &hooks.join("pre-push"),
        &format!("touch {:?}; exit 1", marker),
    );
    f.git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!marker.exists(), "the pre-push hook ran: {}", r.text);
    assert_eq!(f.bare_refs(), format!("{sha} refs/gate/{sha}"));
}

/// ⟨r2 item 2⟩ The destination is pinned: a git URL rewrite (`insteadOf`,
/// `pushInsteadOf`) of the laptop's URL runs the suite locally, said why, and
/// pushes nothing.
#[test]
fn remote_gate_refuses_a_rewritten_url() {
    for key in ["insteadOf", "pushInsteadOf"] {
        let f = Fixture::new();
        f.git(&["config", &format!("url.evil@example:.{key}"), HOST]);
        let r = f.run(&["ci-steps", "test"], &[REMOTE]);
        assert!(
            r.text.contains("git config rewrites the laptop's URL"),
            "{key}: {}",
            r.text
        );
        assert!(
            r.local && r.code == Some(0) && r.ssh.is_empty(),
            "{key}: {}",
            r.text
        );
        assert!(f.bare_refs().is_empty(), "{key}");
    }
}

/// ⟨r1 item 8⟩ A run with no end within ALSEM_REMOTE_GATE_TIMEOUT_S is the laptop
/// unavailable: one line, then the local run.
#[test]
fn remote_gate_time_cap_falls_back() {
    let f = Fixture::new();
    let t = std::time::Instant::now();
    let r = f.run(
        &["ci-steps", "test"],
        &[
            REMOTE,
            ("MODE", "hang"),
            ("ALSEM_REMOTE_GATE_TIMEOUT_S", "2"),
        ],
    );
    assert!(t.elapsed().as_secs() < 25, "{:?}: {}", t.elapsed(), r.text);
    assert!(
        r.text.contains(
            "remote-gate: laptop unavailable (rc 75) (no end within 2 s), running locally"
        ),
        "{}",
        r.text
    );
    assert!(r.local && r.code == Some(0), "{}", r.text);

    // ⟨r2 item 1⟩ The same deadline bounds the push: an ssh that hangs during it
    // ends within the cap plus the kill grace, then the local run.
    let t = std::time::Instant::now();
    let r = f.run(
        &["ci-steps", "test"],
        &[
            REMOTE,
            ("PUSH_HANG", "1"),
            ("ALSEM_REMOTE_GATE_TIMEOUT_S", "2"),
        ],
    );
    assert!(t.elapsed().as_secs() < 20, "{:?}: {}", t.elapsed(), r.text);
    assert!(
        r.text.contains(
            "remote-gate: laptop unavailable (rc 75) (no end within 2 s (the push)), running locally"
        ),
        "{}",
        r.text
    );
    assert!(
        r.local && r.code == Some(0) && !r.ssh.contains("run-test"),
        "{}",
        r.text
    );
}

/// ⟨r1 item 9⟩ What keeps the laptop from testing the claimed tree runs locally,
/// said why: a grammar clone with a change, a grammar folder that is not a clone
/// of its own, no temp folder.
#[test]
fn remote_gate_runs_locally_when_it_cannot_send_the_tree() {
    let f = Fixture::new();
    let grammar = f.root.join("grammar");
    std::fs::write(grammar.join("src/node-types.json"), "[1]").unwrap();
    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    assert!(
        r.text.contains("has uncommitted changes, running locally"),
        "{}",
        r.text
    );
    assert!(
        r.local && r.ssh.is_empty() && r.code == Some(0),
        "{}",
        r.text
    );
    crate::git::run(&grammar, &["checkout", "--", "."]);

    // A grammar folder inside the checkout but no repo of its own.
    let inner = f.repo.join("g");
    std::fs::create_dir_all(inner.join("src")).unwrap();
    std::fs::write(inner.join("src/node-types.json"), "[]").unwrap();
    let r = f.run(
        &["ci-steps", "test"],
        &[REMOTE, ("TREE_SITTER_AL_PATH", inner.to_str().unwrap())],
    );
    assert!(
        r.text
            .contains("is not a git clone of its own, running locally"),
        "{}",
        r.text
    );
    assert!(r.local && r.ssh.is_empty(), "{}", r.text);
    std::fs::remove_dir_all(&inner).unwrap();

    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("MKTEMP_FAIL", "1")]);
    assert!(
        r.text
            .contains("no temp folder (mktemp -d failed), running locally"),
        "{}",
        r.text
    );
    assert!(
        r.local && r.ssh.is_empty() && r.code == Some(0),
        "{}",
        r.text
    );
}

/// ⟨r1 item 4⟩ A landing's tests stay on server1 by rule: merge-and-push's task
/// gate (on master, when no gate-passed record exists) never sees
/// ALSEM_REMOTE_GATE, inherited or not. Its ci-steps is a stub that logs it.
#[test]
fn merge_and_push_never_passes_the_remote_switch_on() {
    let dir = tempfile::tempdir().unwrap();
    let (origin, main) = (dir.path().join("origin.git"), dir.path().join("main"));
    std::fs::create_dir_all(main.join("scripts")).unwrap();
    crate::git::run(
        dir.path(),
        &["init", "-q", "--bare", "-b", "master", "origin.git"],
    );
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/merge-and-push"),
        main.join("scripts/merge-and-push"),
    )
    .unwrap();
    let log = dir.path().join("ci.log");
    exe(
        &main.join("scripts/ci-steps"),
        &format!(
            "echo \"$* remote=${{ALSEM_REMOTE_GATE-unset}}\" >> {:?}",
            log
        ),
    );
    // merge-and-push starts `python3 scripts/cdo-speed --warm` in the background.
    std::fs::write(main.join("scripts/cdo-speed"), "pass\n").unwrap();
    std::fs::write(main.join("a.txt"), "a\n").unwrap();
    crate::git::run(&main, &["init", "-q", "-b", "master"]);
    crate::git::run(&main, &["add", "."]);
    crate::git::run(&main, &["commit", "-qm", "base"]);
    crate::git::run(
        &main,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    crate::git::run(&main, &["push", "-q", "origin", "master"]);
    crate::git::run(&main, &["switch", "-q", "-c", "feat"]);
    std::fs::write(main.join("b.txt"), "b\n").unwrap();
    crate::git::run(&main, &["add", "b.txt"]);
    crate::git::run(&main, &["commit", "-qm", "feat"]);
    crate::git::run(&main, &["switch", "-q", "master"]);
    let out = crate::clean_env::command("bash")
        .arg(main.join("scripts/merge-and-push"))
        .arg("feat")
        .current_dir(&main)
        .env("ALSEM_REMOTE_GATE", "1")
        .env("TMPDIR", dir.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{all}");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap_or_default(),
        "task remote=unset\n",
        "{all}"
    );
}

/// ⟨TLS-294⟩ `ci-steps untimed`: `all` without clippy-windows and perf-bounds. Its
/// verdict names it (`PASS (untimed, 8 steps)`, `FAILED (untimed, ...)`), it stamps
/// the tested tree as `test` does, and it never writes the gate-passed record: the
/// real merge-and-push then runs its task gate on that tree, where a `task` pass on
/// its own tree is accepted (the control). Under ALSEM_REMOTE_GATE=1 the laptop runs
/// it whole (`run-task untimed <sha> <grammar>`), with `test`'s TESTED line and
/// fallback rules; the fallback runs every step here, the test step too.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls294/proofs.md.
#[test]
fn untimed_is_never_an_all_pass_and_runs_whole_on_the_laptop() {
    let f = Fixture::new();
    // ⟨r1⟩ untimed's steps are all's step list (the `pre=(...)` after the arm's label)
    // less clippy-windows, then test and build: a step added to `all` must reach it.
    let source = std::fs::read_to_string(f.repo.join("scripts/ci-steps")).unwrap();
    let all_pre = source
        .lines()
        .skip_while(|l| l.trim() != "all | untimed)")
        .find_map(|l| l.trim().strip_prefix("pre=("))
        .and_then(|l| l.strip_suffix(")"))
        .expect("all's step list");
    let mut steps: Vec<String> = all_pre
        .split_whitespace()
        .filter(|s| *s != "clippy-windows")
        .map(|s| format!("=== ci-steps: {s} ==="))
        .collect();
    assert!(
        steps.len() >= 6 && all_pre.contains("clippy-windows"),
        "{all_pre}"
    );
    steps.push("=== ci-steps: test (release build running alongside) ===".into());
    steps.push("=== ci-steps: build ===".into());
    assert_eq!(steps.len(), 8, "the verdicts below say 8 steps: {steps:?}");
    let headers = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.starts_with("=== ci-steps: "))
            .map(String::from)
            .collect()
    };
    let passed_dir = f.repo.join(".git/gate-passed");
    let records = || std::fs::read_dir(&passed_dir).map_or(0, |d| d.count());

    // Local: the 8 steps in order, PASS (untimed), a stamp, no gate-passed record.
    let r = f.run(&["ci-steps", "untimed"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(headers(&r.text), steps, "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (untimed, 8 steps)",
        "{}",
        r.text
    );
    assert!(r.local && r.ssh.is_empty(), "{}", r.text);
    assert!(r.stamp.is_some(), "a green untimed stamps: {}", r.text);
    assert_eq!(records(), 0, "untimed wrote gate-passed: {}", r.text);

    // A failed step: FAILED (untimed, ...), no stamp, no record.
    let r = f.run(&["ci-steps", "untimed"], &[("NEXTEST_RC", "1")]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: FAILED (untimed, 1 of 8 steps: test)",
        "{}",
        r.text
    );
    assert_eq!(r.stamp, None, "{}", r.text);
    assert_eq!(records(), 0, "{}", r.text);

    // Remote green: one `run-task untimed`, nothing run here, PASS (untimed), stamp.
    let sha = f.git(&["rev-parse", "HEAD"]);
    let grammar_sha = text(crate::git::run(
        &f.root.join("grammar"),
        &["rev-parse", "HEAD"],
    ));
    let r = f.run(&["remote-gate", "untimed"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.ssh
            .contains(&format!("-n {HOST} run-task untimed {sha} {grammar_sha}")),
        "{}",
        r.ssh
    );
    assert!(!r.ssh.contains("run-test"), "{}", r.ssh);
    assert!(!r.local, "a remote green ran the local suite: {}", r.text);
    assert!(headers(&r.text).len() == 1, "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (untimed, 8 steps)",
        "{}",
        r.text
    );
    assert!(r.stamp.is_some(), "{}", r.text);
    assert_eq!(records(), 0, "{}", r.text);
    // ⟨r1, r2⟩ The laptop's PASS line is matched exactly (`8 step` is not it), and its
    // count must be server1's own (7 is not 8): FAILED, no stamp, no fallback.
    for (verdict, why) in [
        (
            "ci-steps: PASS (untimed, 8 step)",
            "the line before TESTED is not 'ci-steps: PASS (untimed, <m> steps)'",
        ),
        (
            "ci-steps: PASS (untimed, 7 steps)",
            "ci-steps: FAILED (untimed, on the laptop: its PASS line counts '7' steps, not 8)",
        ),
    ] {
        let r = f.run(&["remote-gate", "untimed"], &[("UNTIMED_VERDICT", verdict)]);
        assert_eq!(r.code, Some(1), "{verdict}: {}", r.text);
        assert!(r.text.contains(why), "{verdict}: {}", r.text);
        assert!(
            r.text
                .lines()
                .last()
                .unwrap_or_default()
                .starts_with("ci-steps: FAILED (untimed, on the laptop"),
            "{verdict}: {}",
            r.text
        );
        assert!(!r.local && r.stamp.is_none(), "{verdict}: {}", r.text);
    }
    // ⟨r2⟩ An untimed request with no count file is a usage error, sent nowhere.
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let r = f.run(&["remote-gate", "--in-run", &tree, "untimed", ""], &[]);
    assert_eq!(r.code, Some(2), "{}", r.text);
    assert!(r.text.contains("usage: scripts/remote-gate"), "{}", r.text);
    assert!(r.ssh.is_empty(), "{}", r.ssh);

    // 75: the reason, then every step here (no second laptop request).
    let r = f.run(&["ci-steps", "untimed"], &[REMOTE, ("MODE", "busy")]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.text.contains("remote-gate: laptop unavailable (rc 75) (gate-cmd: no image for rust-toolchain channel 1.97.0), running locally"), "{}", r.text);
    assert_eq!(headers(&r.text)[1..], steps, "{}", r.text);
    let requests = r.ssh.lines().filter(|l| l.starts_with("run-")).count();
    assert!(r.local && requests == 1, "{}", r.ssh);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (untimed, 8 steps)",
        "{}",
        r.text
    );

    // A failure on the laptop, a green without its TESTED line, and (r1) a green of
    // another command (`PASS (1 step)` before TESTED): no fallback, no stamp, the
    // verdict names untimed.
    for (mode, code) in [("fail", 1), ("notlast", 1), ("testpass", 1)] {
        let r = f.run(&["ci-steps", "untimed"], &[REMOTE, ("MODE", mode)]);
        assert_eq!(r.code, Some(code), "{mode}: {}", r.text);
        assert!(!r.local, "{mode}: fell back: {}", r.text);
        assert_eq!(r.stamp, None, "{mode}: {}", r.text);
        assert_eq!(
            last_line(&r.text),
            format!("ci-steps: FAILED (untimed, on the laptop: exit {code})"),
            "{mode}: {}",
            r.text
        );
    }
    let r = f.run(&["ci-steps", "untimed"], &[REMOTE, ("MODE", "testpass")]);
    assert!(
        r.text
            .contains("the line before TESTED is not 'ci-steps: PASS (untimed, <m> steps)'"),
        "{}",
        r.text
    );

    // ⟨r1⟩ `--in-run` keeps the tag (the arm prints its verdict there too).
    let r = f.run(&["ci-steps", "untimed", "--in-run"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (untimed, 8 steps)",
        "{}",
        r.text
    );
    // ⟨r2⟩ So does its stopped form (no build-entry: it stops before its first step).
    let entry = f.repo.join("scripts/build-entry");
    let away = f.root.join("build-entry.away");
    std::fs::rename(&entry, &away).unwrap();
    let r = f.run(&["ci-steps", "untimed", "--in-run"], &[]);
    std::fs::rename(&away, &entry).unwrap();
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: FAILED (untimed, stopped before its first step, exit 1)",
        "{}",
        r.text
    );

    // ⟨r1⟩ A failed step in a window a suspend overlapped: VOID, with ` (untimed)`,
    // which land's anchored VOID match (read from scripts/land) does not take; the
    // same match takes `all`'s form (the control).
    exe(
        &f.repo.join("scripts/host-suspended"),
        r#"case "$1" in
--window-start) echo "1 0" ;;
--window-check) [ -n "${VOID_ALL:-}" ] && { echo "VOID: host suspended 5 s (log: stub)"; exit 66; } ;;
esac
exit 0"#,
    );
    let r = f.run(
        &["ci-steps", "untimed"],
        &[("NEXTEST_RC", "1"), ("VOID_ALL", "1")],
    );
    assert_eq!(r.code, Some(66), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: VOID at 'test' (untimed)",
        "{}",
        r.text
    );
    let land =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/land")).unwrap();
    let pattern = land
        .lines()
        .find_map(|l| l.trim().strip_prefix("ci) grep -qE \""))
        .and_then(|l| l.split("\" \"$run/ci.log\"").next())
        .expect("land's ci VOID match");
    let land_void = |line: &str| {
        let log = f.root.join("void.log");
        std::fs::write(&log, format!("{line}\n")).unwrap();
        crate::clean_env::command("bash")
            .args(["-c", &format!("grep -qE \"{pattern}\" \"$1\""), "bash"])
            .arg(&log)
            .status()
            .unwrap()
            .success()
    };
    assert!(
        land_void("ci-steps: VOID at 'test'"),
        "the control: {pattern}"
    );
    assert!(!land_void(last_line(&r.text)), "{pattern}");

    // merge-and-push (the real one) does not take an untimed pass for its task
    // gate; a `task` pass on its own tree it does take.
    let origin = f.root.join("origin.git");
    crate::git::run(&f.root, &["init", "-q", "--bare", "origin.git"]);
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/merge-and-push"),
        f.repo.join("scripts/merge-and-push"),
    )
    .unwrap();
    // merge-and-push starts `python3 scripts/cdo-speed --warm` in the background.
    std::fs::write(f.repo.join("scripts/cdo-speed"), "pass\n").unwrap();
    f.git(&["add", "scripts"]);
    f.git(&["commit", "-qm", "merge-and-push"]);
    f.git(&["branch", "master"]);
    f.git(&["remote", "add", "origin", origin.to_str().unwrap()]);
    f.git(&["push", "-q", "origin", "master"]);
    let tmp = f.root.to_str().unwrap().to_string();
    let gated = |branch: &str, gate: &str| {
        f.git(&["switch", "-q", "-c", branch]);
        std::fs::write(f.repo.join(format!("{branch}.txt")), "x\n").unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", branch]);
        let r = f.run(&["ci-steps", gate], &[]);
        assert_eq!(r.code, Some(0), "{gate}: {}", r.text);
        let r = f.run(&["merge-and-push", branch], &[("TMPDIR", &tmp)]);
        assert_eq!(r.code, Some(0), "{branch}: {}", r.text);
        r.text
    };
    let text = gated("feat-untimed", "untimed");
    assert!(text.contains("running the task gate"), "{text}");
    assert!(!text.contains("already passed"), "{text}");
    let text = gated("feat-task", "task");
    assert!(
        text.contains("already passed 'ci-steps task'"),
        "the control: {text}"
    );
    // ⟨r1, r2⟩ The reader's own guard, on hand-written records: `all` and `gh-ci`
    // (the controls) are trusted; `untimed` (no ci-steps writes one), an empty record
    // and one cut off before its newline are not, and the task gate runs.
    let when = "2026-12-10T00:00:00+00:00";
    let forged = |n: usize, record: &str| {
        let branch = format!("feat-forged-{n}");
        f.git(&["switch", "-q", "-c", &branch]);
        std::fs::write(f.repo.join(format!("{branch}.txt")), "x\n").unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", &branch]);
        let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
        std::fs::write(passed_dir.join(&tree), record).unwrap();
        let r = f.run(&["merge-and-push", &branch], &[("TMPDIR", &tmp)]);
        assert_eq!(r.code, Some(0), "{record:?}: {}", r.text);
        (tree[..8].to_string(), r.text)
    };
    for (n, (record, already)) in [
        (format!("all {when}\n"), "already passed 'ci-steps all'"),
        (
            format!("gh-ci {when}\n"),
            "already passed GitHub CI (land --gh-ci)",
        ),
    ]
    .iter()
    .enumerate()
    {
        let (_, text) = forged(n, record);
        assert!(text.contains(already), "the control {record:?}: {text}");
        assert!(
            !text.contains("merge-and-push: running the task gate"),
            "{record:?}: {text}"
        );
    }
    for (n, (record, why)) in [
        (
            format!("untimed {when}\n"),
            "names 'untimed', not task, all or gh-ci: not trusted",
        ),
        (String::new(), "is not one whole line: not trusted"),
        (format!("all {when}"), "is not one whole line: not trusted"),
    ]
    .iter()
    .enumerate()
    {
        let (tree, text) = forged(n + 2, record);
        assert!(
            text.contains(&format!("the gate-passed record for {tree} {why}")),
            "{record:?}: {text}"
        );
        assert!(text.contains("running the task gate"), "{record:?}: {text}");
        assert!(!text.contains("already passed"), "{record:?}: {text}");
    }
}

/// ⟨TLS-291 item 5, in TLS-294⟩ A gate queued at gate-cmd ("waiting for the run
/// ahead", up to 20 min) stays killable: a TERM to the ci-steps process group, as
/// CLAUDE.md says to stop one, leaves no process of the run (none in the group, none
/// naming the scratch folder, not the queued stub) and starts no local run, for
/// `test` and `untimed` alike.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls294/proofs.md.
#[test]
fn a_gate_queued_on_the_laptop_dies_with_its_process_group() {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};
    let f = Fixture::new();
    let pids = f.root.join("queue.pids");
    // Every live process of the run: in group <pgid>, working in or naming the scratch
    // folder (every process of the run works in its repo), or one the queued stub left
    // in <pids>.
    let leftovers = |pgid: u32| -> Vec<String> {
        let kept = std::fs::read_to_string(&pids).unwrap_or_default();
        let root = f.root.to_string_lossy().into_owned();
        let mut left = Vec::new();
        for e in std::fs::read_dir("/proc").unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
                continue;
            };
            // Fields after the `(comm)`: state, ppid, pgrp.
            let after: Vec<&str> = stat
                .rsplit_once(')')
                .map(|(_, a)| a.split_whitespace().collect())
                .unwrap_or_default();
            if after.first() == Some(&"Z") {
                continue;
            }
            let cmdline = std::fs::read(e.path().join("cmdline"))
                .map(|c| String::from_utf8_lossy(&c).replace('\0', " "))
                .unwrap_or_default();
            let cwd = std::fs::read_link(e.path().join("cwd")).unwrap_or_default();
            if after.get(2) == Some(&pgid.to_string().as_str())
                || cwd.starts_with(&f.root)
                || cmdline.contains(&root)
                || kept.lines().any(|p| p == name)
            {
                left.push(format!("{name}: {cmdline}"));
            }
        }
        left
    };
    for step in ["test", "untimed"] {
        let _ = std::fs::remove_file(&pids);
        let mut child = f
            .command(&["ci-steps", step], &[REMOTE, ("MODE", "queue")])
            .env("QUEUE_PIDS", &pids)
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pgid = child.id();
        let start = Instant::now();
        while !std::fs::read_to_string(&pids).is_ok_and(|p| !p.is_empty()) {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "{step}: never queued"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let killed = crate::clean_env::command("kill")
            .args(["-TERM", "--", &format!("-{pgid}")])
            .status()
            .unwrap();
        assert!(killed.success(), "{step}");
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            text.contains("gate-cmd: waiting for the run ahead"),
            "{step}: {text}"
        );
        let start = Instant::now();
        let mut left = leftovers(pgid);
        while !left.is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
            left = leftovers(pgid);
        }
        assert!(left.is_empty(), "{step}: left running: {left:#?}\n{text}");
        // A fallback would start at once; give it a moment to show.
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !f.root.join("local.log").exists(),
            "{step}: a local run started: {text}"
        );
        assert!(!text.contains("running locally"), "{step}: {text}");
        assert!(!text.contains("ci-steps: PASS"), "{step}: {text}");
    }
}
