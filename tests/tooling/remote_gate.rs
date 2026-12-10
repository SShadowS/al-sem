//! ⟨TLS-290⟩ `scripts/remote-gate`: `ci-steps test` on the owner's laptop over
//! ssh, a local run on 75 or 255, and the gate stamp only on a checked green.
//!
//! A scratch repo holds copies of the real `ci-steps`, `build-entry`,
//! `remote-gate` and `tree-stamp`; the other helper scripts and `cargo` are
//! stubs (the stub's `cargo nextest run` is "the local suite" and logs that it
//! ran). `ssh` is a stub too (`ALSEM_REMOTE_GATE_SSH`): for git's push it runs
//! `git receive-pack` on a scratch bare repo, and for `run-test <sha> <grammar>`
//! it answers as `gate-cmd` does in the mode MODE names (64 when the commit was
//! never pushed), ending with `TESTED <sha> <tree>` read from the bare repo.
//!
//! Proofs (with Edit, each reverted; /work/.al-sem/tools-notes/tls290/proofs.md):
//! see that file for the four breaks and both outcomes of each.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const SSH_STUB: &str = r#"
echo "ARGV $*" >> "$SSH_LOG"
while [ $# -gt 0 ]; do case "$1" in -i|-o|-p) shift 2 ;; -n) shift ;; *) break ;; esac; done
shift
cmd="$*"
echo "$cmd" >> "$SSH_LOG"
case "$cmd" in
git-receive-pack*)
    if [ "${PUSH_RC:-0}" != 0 ]; then echo "ssh: connect to host stub port 22: Connection refused" >&2; exit "$PUSH_RC"; fi
    if [ -n "${PUSH_GARBAGE:-}" ]; then echo "not a pack line"; exit 0; fi
    exec git receive-pack "$BARE" ;;
run-test\ *)
    set -- $cmd
    sha=$2
    git -C "$BARE" rev-parse -q --verify "refs/gate/$sha" >/dev/null || { echo "gate-cmd: $sha is not in the gate repo"; exit 64; }
    tree=$(git -C "$BARE" rev-parse "$sha^{tree}")
    other=0123456789abcdef0123456789abcdef01234567
    echo "Summary: 9 tests run: 9 passed"
    case "${MODE:-pass}" in
        pass) echo "TESTED $sha $tree" ;;
        fail) echo "FAIL [1.0s] al-sem::tooling broken"; echo "TESTED $sha $tree"; exit 1 ;;
        busy) echo "gate-cmd: no image for rust-toolchain channel 1.97.0"; exit 75 ;;
        refused) echo "gate-cmd: refused"; exit 64 ;;
        drop) echo "Timeout, server stub not responding." >&2; exit 255 ;;
        tree) echo "TESTED $sha $other" ;;
        commit) echo "TESTED $other $tree" ;;
        missing) ;;
        notlast) echo "TESTED $sha $tree"; echo "one more line" ;;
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
        ] {
            exe(&repo.join("scripts").join(s), "echo stub");
        }
        exe(
            &bin.join("cargo"),
            r#"if [ "$1" = nextest ] && [ "$2" = run ]; then echo "LOCAL nextest run"; echo ran >> "$LOCAL_LOG"; exit "${NEXTEST_RC:-0}"; fi; exit 0"#,
        );
        exe(&bin.join("ssh-stub"), SSH_STUB);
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
        let out = crate::git::run(&self.repo, args);
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn stamp_file(&self) -> PathBuf {
        self.repo.join(".git/gate-stamp")
    }

    /// `bash scripts/<argv>` with <env>; stdout and stderr on one pipe. Returns
    /// the exit, the text, the stamp (if any), the ssh stub's log, and whether
    /// the local suite ran. The stamp, the logs and the local mark start empty.
    fn run(&self, argv: &[&str], env: &[(&str, &str)]) -> Run {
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
            .env("ALSEM_REMOTE_GATE_SSH", self.root.join("bin/ssh-stub"))
            .env("ALSEM_REMOTE_GATE_HOST", "gate@stub")
            .env("BARE", &self.bare)
            .env("SSH_LOG", &ssh_log)
            .env("LOCAL_LOG", &local_log);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("spawn bash");
        Run {
            code: out.status.code(),
            text: String::from_utf8_lossy(&out.stdout).into_owned(),
            stamp: std::fs::read_to_string(self.stamp_file()).ok(),
            ssh: std::fs::read_to_string(&ssh_log).unwrap_or_default(),
            local: local_log.exists(),
        }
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

#[test]
fn remote_gate_falls_back_only_when_unavailable_and_stamps_only_a_checked_green() {
    let f = Fixture::new();
    let sha = f.git(&["rev-parse", "HEAD"]);
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let remote = [("ALSEM_REMOTE_GATE", "1")];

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
    assert!(
        r.ssh
            .contains("git-receive-pack '/srv/alsem-gate/alsem.git'"),
        "{}",
        r.ssh
    );
    let grammar_sha = crate::git::run(&f.root.join("grammar"), &["rev-parse", "HEAD"]);
    let grammar_sha = String::from_utf8_lossy(&grammar_sha.stdout)
        .trim()
        .to_string();
    assert!(
        r.ssh.contains(&format!("run-test {sha} {grammar_sha}")),
        "{}",
        r.ssh
    );
    // The card's ssh options, exactly, on both calls (the push's after git's own -o).
    let opts = "-i /run/kraken-secrets/laptop-gate.key -o IdentitiesOnly=yes \
                -o UserKnownHostsFile=/run/kraken-secrets/laptop-gate.known_hosts \
                -o StrictHostKeyChecking=yes -o ConnectTimeout=10 -o BatchMode=yes \
                -o ServerAliveInterval=30 -o ServerAliveCountMax=4";
    assert!(
        r.ssh.contains(&format!(
            "ARGV {opts} -n gate@stub run-test {sha} {grammar_sha}"
        )),
        "{}",
        r.ssh
    );
    assert!(
        r.ssh
            .lines()
            .any(|l| l.starts_with(&format!("ARGV {opts} ")) && l.contains("git-receive-pack")),
        "{}",
        r.ssh
    );
    assert_eq!(r.stamp.as_deref(), Some(local_stamp.as_str()), "{}", r.text);
    let pushed = crate::git::run(&f.bare, &["rev-parse", &format!("refs/gate/{sha}")]);
    assert_eq!(String::from_utf8_lossy(&pushed.stdout).trim(), sha);

    // `ci-steps task` takes its test step there too.
    let r = f.run(&["ci-steps", "task"], &remote);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (7 steps)", "{}", r.text);
    assert!(!r.local && r.ssh.contains("run-test "), "{}", r.text);
    assert_eq!(r.stamp.as_deref(), Some(local_stamp.as_str()), "{}", r.text);

    // 75 (no image for the toolchain): one line with the reason, then the local run.
    let r = f.run(&["ci-steps", "test"], &[remote[0], ("MODE", "busy")]);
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

    // 255 mid-stream (ServerAlive gave up): the output so far, the note, the local run.
    let r = f.run(&["ci-steps", "test"], &[remote[0], ("MODE", "drop")]);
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
    let r = f.run(&["ci-steps", "test"], &[remote[0], ("PUSH_RC", "255")]);
    assert!(r.text.contains("laptop unavailable (rc 255) (ssh: connect to host stub port 22: Connection refused), running locally"), "{}", r.text);
    assert!(r.local && !r.ssh.contains("run-test"), "{}", r.text);

    // A push the laptop refuses (64), and one git fails while its ssh exits 0:
    // no run-test, no fallback, no stamp, never a 0.
    for (k, v) in [("PUSH_RC", "64"), ("PUSH_GARBAGE", "1")] {
        let r = f.run(&["ci-steps", "test"], &[remote[0], (k, v)]);
        assert!(r.code.is_some_and(|c| c != 0), "{k}: {}", r.text);
        assert!(!r.local && !r.ssh.contains("run-test"), "{k}: {}", r.text);
        assert!(!r.text.contains("laptop unavailable"), "{k}: {}", r.text);
        assert_eq!(r.stamp, None, "{k}: stamped: {}", r.text);
    }

    // A test failure and a 64: passed through, no fallback, no stamp.
    for (mode, code) in [("fail", 1), ("refused", 64)] {
        let r = f.run(&["ci-steps", "test"], &[remote[0], ("MODE", mode)]);
        assert_eq!(r.code, Some(code), "{mode}: {}", r.text);
        assert!(!r.local, "{mode}: fell back: {}", r.text);
        assert!(!r.text.contains("laptop unavailable"), "{mode}: {}", r.text);
        assert_eq!(r.stamp, None, "{mode}: stamped: {}", r.text);
        assert_eq!(
            last_line(&r.text),
            "ci-steps: FAILED (1 of 1 step: test)",
            "{mode}: {}",
            r.text
        );
    }

    // rc 0 but no TESTED line naming this commit and its tree as the last line:
    // not green, no fallback, no stamp.
    for mode in ["tree", "commit", "missing", "notlast"] {
        let r = f.run(&["ci-steps", "test"], &[remote[0], ("MODE", mode)]);
        assert_eq!(r.code, Some(1), "{mode}: {}", r.text);
        assert!(r.text.contains("not green"), "{mode}: {}", r.text);
        assert!(!r.local, "{mode}: fell back: {}", r.text);
        assert_eq!(r.stamp, None, "{mode}: stamped: {}", r.text);
    }

    // An uncommitted change: never tested remotely under HEAD's name; run here.
    std::fs::write(f.repo.join("file.txt"), "two\n").unwrap();
    let r = f.run(&["ci-steps", "test"], &remote);
    assert!(
        r.text
            .contains("remote-gate: the tree has uncommitted changes"),
        "{}",
        r.text
    );
    assert!(
        r.local && r.ssh.is_empty() && r.code == Some(0),
        "{}",
        r.text
    );
    f.git(&["checkout", "--", "file.txt"]);

    // A landing branch: land's test stays on server1.
    f.git(&["switch", "-q", "-c", "landing/x"]);
    let r = f.run(&["ci-steps", "test"], &remote);
    assert!(
        r.text
            .contains("on landing/x: land's test stays on server1"),
        "{}",
        r.text
    );
    assert!(r.local && r.ssh.is_empty(), "{}", r.text);
    f.git(&["switch", "-q", "work"]);
}
