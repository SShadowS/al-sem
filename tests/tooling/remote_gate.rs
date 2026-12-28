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

const HOST: &str = "runner@gate-one.invalid";

const SSH_STUB: &str = r#"
echo "ARGV $*" >> "$SSH_LOG"
# `-n`: stdin from /dev/null, as real ssh does (TLS-391).
while [ $# -gt 0 ]; do case "$1" in -F|-i|-o|-p) shift 2 ;; -n) exec </dev/null; shift ;; *) break ;; esac; done
dest=$1
shift
cmd="$*"
echo "$cmd" >> "$SSH_LOG"
case "$cmd" in
git-receive-pack*)
    # TLS-322: PUSH_HOST limits PUSH_RC to one destination.
    if [ "${PUSH_RC:-0}" != 0 ] && [ "${PUSH_HOST:-$dest}" = "$dest" ]; then echo "ssh: connect to host stub port 22: Connection refused" >&2; exit "$PUSH_RC"; fi
    if [ -n "${PUSH_GARBAGE:-}" ]; then echo "not a pack line"; exit 0; fi
    # TLS-394: its pid kept; it outlasts every wait of the tests.
    if [ -n "${PUSH_HANG:-}" ]; then echo $$ >> "${QUEUE_PIDS:-/dev/null}"; exec sleep 90; fi
    exec git receive-pack "$BARE" ;;
run-test\ *|run-task\ untimed\ *|run-task\ task\ *)
    set -- $cmd
    # TLS-294, TLS-297: gate-cmd runs `ci-steps untimed` or `task` for run-task, whose
    # verdict comes last.
    verdict="${TEST_VERDICT-ci-steps: PASS (1 step)}" heads=""
    if [ "$1" = run-task ]; then
        shift
        case "$1" in
            untimed) verdict="${UNTIMED_VERDICT:-ci-steps: PASS (untimed, 8 steps)}" ;;
            # TLS-297 r1: and its step headers (TASK_STEPS: task-affected's, say).
            task) verdict="${TASK_VERDICT:-ci-steps: PASS (7 steps)}"
                for s in ${TASK_STEPS:-fmt clippy-dev gen-syntax locale gate-env gate-inert test}; do
                    heads+="=== ci-steps: $s ==="$'\n'
                done ;;
        esac
    fi
    sha=$2
    git -C "$BARE" rev-parse -q --verify "refs/gate/$sha" >/dev/null || { echo "gate-cmd: $sha is not in the gate repo"; exit 64; }
    tree=$(git -C "$BARE" rev-parse "$sha^{tree}")
    # TLS-299: a step run during the call (the lane commits, the grammar moves).
    [ -z "${SSH_DURING:-}" ] || eval "$SSH_DURING"
    other=0123456789abcdef0123456789abcdef01234567
    # TLS-374 r2: queued or queue, gate-cmd's queue line comes first (after any ssh warning).
    case "${MODE:-pass}" in queue | queued) ;; *) echo "Summary: 9 tests run: 9 passed" ;; esac
    case "${MODE:-pass}" in
        pass) printf '%s' "$heads"; [ -z "$verdict" ] || echo "$verdict"; echo "TESTED $sha $tree" ;;
        testpass) echo "ci-steps: PASS (1 step)"; echo "TESTED $sha $tree" ;;
        fail) echo "FAIL [1.0s] al-sem::tooling broken"; echo "TESTED $sha $tree"; exit 1 ;;
        busy) echo "gate-cmd: no image for rust-toolchain channel 1.97.0"; exit 75 ;;
        refused) echo "gate-cmd: refused"; exit 64 ;;
        rc69) echo "FAIL [1.0s] al-sem::tooling broken"; echo "TESTED $sha $tree"; exit 69 ;;
        # TLS-322: a process killed for memory; a red that is delivered after the cap.
        oom) echo "gate-cmd: OUT OF MEMORY"; echo "TESTED $sha $tree"; exit 70 ;;
        # TLS-391: the laptop's checkout failed; and a quiet run that reports whether its
        # stdin (gate-cmd's client watch) is still open after a while with no traffic.
        checkout) echo "gate-cmd: checkout failed"; exit 76 ;;
        stdin) IFS= read -r -t 5 first || first="<none>"; echo "stdin first: $first"; sleep 2
            if read -r -t 2 _; then echo "stdin: data"; elif [ $? -gt 128 ]; then echo "stdin: open"; else echo "stdin: eof"; fi
            printf '%s' "$heads"; echo "$verdict"; echo "TESTED $sha $tree" ;;
        late) trap '' TERM; sleep 4; echo "TESTED $sha $tree"; exit 137 ;;
        drop) echo "Timeout, server stub not responding." >&2; exit 255 ;;
        hang) exec sleep 30 ;;
        # TLS-411: a test failed (nextest's line, plain or coloured), the run went on past the cap.
        failhang) printf "${FAIL_LINE:?}\n"; exec sleep 30 ;;
        # TLS-291 item 5: queued behind another run (it waits up to 20 min); its pid kept.
        queue) echo "gate-cmd: waiting for the run ahead"; echo $$ >> "$QUEUE_PIDS"; exec sleep 300 ;;
        # TLS-374: queued for a while, then a green run.
        queued) echo "Warning: Permanently added 'stub' to the list of known hosts." >&2; echo "gate-cmd: waiting for the run ahead (up to 1200 s)"; sleep 3; echo "   Compiling al-sem"; sleep 2; echo "Summary: 9 tests run: 9 passed"; printf '%s' "$heads"; echo "$verdict"; echo "TESTED $sha $tree" ;;
        # TLS-374 r2: the queue's words later in the output; a child that keeps the fds it
        # inherited (not its output) for 20 s after the run.
        echoed) echo "   Compiling al-sem"; echo "gate-cmd: waiting for the run ahead"; sleep 2; printf '%s' "$heads"; echo "$verdict"; echo "TESTED $sha $tree" ;;
        linger) (exec sleep 20 >/dev/null 2>&1 </dev/null &); printf '%s' "$heads"; echo "$verdict"; echo "TESTED $sha $tree" ;;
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
        for d in [
            repo.join("scripts"),
            bin.clone(),
            grammar.join("src"),
            root.join("tmp"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        // TLS-297: `all`'s x86 part runs perf-bounds here, which sources awake-clock.
        for s in [
            "ci-steps",
            "build-entry",
            // TLS-308: build-entry's heal_target runs it.
            "target_heal.py",
            "tree-stamp",
            "awake-clock",
            // TLS-374: remote-gate marks its flow phases through it.
            "flow-mark",
        ] {
            let to = repo.join("scripts").join(s);
            std::fs::copy(format!("{}/scripts/{s}", env!("CARGO_MANIFEST_DIR")), &to).unwrap();
        }
        crate::gate_scripts::copy_with_own_hosts(&repo, "remote-gate");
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
        // TLS-297: EDIT_B_ON / EDIT_A_ON (an argument of a cargo call) write B / the
        // committed text to EDIT_FILE during that call: a tree switch mid-run. r2:
        // UNHIDE_FILE (a path in the checkout) has its assume-unchanged flag cleared and
        // HEAD's copy restored during the test step's `nextest run`; r3: or during the
        // cargo call whose first argument is UNHIDE_ON (e.g. `clippy`, an earlier step).
        // TLS-298: with LOCK_DIR set, `cargo build` and `--no-run` log to BUILD_LOG
        // their start (ns), whether cdo-speed's build lock in LOCK_DIR is held (by
        // another open: `flock -n`), whether this cargo inherited the lock's
        // descriptor, and (TLS-307) its own CARGO_TARGET_DIR (`td=`). NO_RUN_EXE:
        // `--no-run` names that test binary (perf-bounds' build). TLS-299: GEN_NEW makes
        // `cargo run` (gen-syntax) add a new generated file; RECEIPT_PROBE logs any
        // receipt temp in TMPDIR while the local suite runs. TLS-322: ORDER_LOG gets the
        // start of the tests' build (which takes a second there), its end, the suite's
        // start and the release build's, each with what cargo was given; PREBUILD_RC is
        // the tests' build's exit.
        exe(
            &bin.join("cargo"),
            r#"if [ -n "${ORDER_LOG:-}" ]; then given="$* | td=${CARGO_TARGET_DIR:-} cdo=${CDO_WS-unset}"
case "$1 $2 $*" in
"nextest run "*" --no-run") echo "start $given" >> "$ORDER_LOG"; sleep 1; echo "end $given" >> "$ORDER_LOG"; exit "${PREBUILD_RC:-0}" ;;
"nextest run "* | "build "*) echo "start $given" >> "$ORDER_LOG" ;;
esac; fi
[ "$1" = metadata ] && [ -n "${META_TD:-}" ] && { echo "{\"target_directory\":\"$META_TD\"}"; exit 0; }
if [ -n "${LOCK_DIR:-}" ] && { [ "$1" = build ] || [[ " $* " == *" --no-run "* ]]; }; then
{ echo "cargo $1 $(date +%s%N)"; flock -n -E 75 "$LOCK_DIR/.cdo-speed-build.lock" true; case $? in 0) echo lock-free ;; 75) echo lock-held ;; *) echo lock-error ;; esac
ls -l /proc/$$/fd | grep -q cdo-speed-build.lock && echo fd-inherited; echo "td=$CARGO_TARGET_DIR"; } >> "$BUILD_LOG"
[ "$1" = build ] && [ -n "${BUILD_RC:-}" ] && exit "$BUILD_RC"; fi
[ -n "${NO_RUN_EXE:-}" ] && [[ " $* " == *" --no-run "* ]] && { echo "{\"profile\":{\"test\":true},\"target\":{\"name\":\"perf_bounds\"},\"executable\":\"$NO_RUN_EXE\"}"; exit 0; }
[ -n "${EDIT_B_ON:-}" ] && [[ " $* " == *" $EDIT_B_ON "* ]] && printf 'B\n' > "$EDIT_FILE" && [ "$(cat "$EDIT_FILE")" = B ] && [ -n "$(git -C "${EDIT_FILE%/*}" status --porcelain -- "$EDIT_FILE")" ] && echo "saw B" >> "$LOCAL_LOG.aba"
[ -n "${EDIT_A_ON:-}" ] && [[ " $* " == *" $EDIT_A_ON "* ]] && printf 'one\n' > "$EDIT_FILE"
[ -n "${UNHIDE_FILE:-}" ] && { [ "$1 $2" = "nextest run" -a -z "${UNHIDE_ON:-}" ] || [ "$1" = "${UNHIDE_ON:-}" ]; } && git update-index --no-assume-unchanged "$UNHIDE_FILE" && git checkout -q -- "$UNHIDE_FILE"
[ "$1" = run ] && [ -n "${GEN_NEW:-}" ] && { mkdir -p crates/al-syntax/src/raw/generated && echo new > crates/al-syntax/src/raw/generated/new.rs; }
if [ "$1 $2" = "nextest run" ] && [[ " $* " != *" --no-run "* ]]; then [ -z "${RECEIPT_PROBE:-}" ] || { ls "$TMPDIR"/alsem-receipt.* >> "$RECEIPT_PROBE" 2>/dev/null; echo probed >> "$RECEIPT_PROBE"; }; echo "LOCAL nextest run"; echo ran >> "$LOCAL_LOG"; exit "${NEXTEST_RC:-0}"; fi; [ "$1" != fmt ] || exit "${FMT_RC:-0}"; exit 0"#,
        );
        // TLS-297: clippy-windows' tool checks, and a perf_bounds stand-in that
        // lists the one timing test the scratch tests/perf_bounds.rs declares.
        exe(&bin.join("rustup"), "echo x86_64-pc-windows-gnu");
        exe(&bin.join("x86_64-w64-mingw32-gcc"), "exit 0");
        exe(
            &root.join("perf-bounds-bin"),
            r#"if [ "$1" = --list ]; then case " $* " in *" --ignored "*) ;; *) echo "release_checks::t0: test" ;; esac; exit 0; fi
[ -z "${LOCK_DIR:-}" ] || { flock -n -E 75 "$LOCK_DIR/.cdo-speed-build.lock" true; case $? in 0) echo "PERF lock-free" ;; 75) echo "PERF lock-held" ;; *) echo "PERF lock-error" ;; esac; }
echo "PERF ran"; exit "${PERF_RC:-0}""#,
        );
        std::fs::create_dir_all(repo.join("tests")).unwrap();
        std::fs::write(
            repo.join("tests/perf_bounds.rs"),
            "mod release_checks {\n    #[test]\n    fn t0() {}\n}\n",
        )
        .unwrap();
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
        // ⟨TLS-299⟩ The receipt names origin's URL (with_merge_and_push makes the repo
        // there); the operator's designation file names this checkout main; its
        // `tree-sitter-al` is the grammar clone (merge-and-push reads it),
        // excluded so the tree stays clean.
        let real = std::fs::canonicalize(&root).unwrap();
        crate::git::run(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                real.join("origin.git").to_str().unwrap(),
            ],
        );
        std::fs::write(
            repo.join(".git/alsem-designated"),
            format!("main={}\n", real.join("repo").display()),
        )
        .unwrap();
        std::os::unix::fs::symlink(&grammar, repo.join("tree-sitter-al")).unwrap();
        std::fs::write(repo.join(".git/info/exclude"), "tree-sitter-al\n").unwrap();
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

    /// ⟨TLS-299⟩ A local pass's diagnostic for <tree> (`gate-local/<tree>`), if any.
    fn gate_local(&self, tree: &str) -> Option<String> {
        std::fs::read_to_string(self.repo.join(".git/gate-local").join(tree)).ok()
    }

    /// ⟨TLS-299⟩ origin's URL, as the receipts name it.
    fn origin(&self) -> String {
        self.git(&["config", "--get", "remote.origin.url"])
    }

    /// ⟨TLS-299⟩ The grammar clone's HEAD.
    fn gsha(&self) -> String {
        text(crate::git::run(
            &self.root.join("grammar"),
            &["rev-parse", "HEAD"],
        ))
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
        self.run_in(&self.repo, argv, env)
    }

    /// `run`, started in <dir> (TLS-297 r1: a subfolder of the checkout).
    fn run_in(&self, dir: &Path, argv: &[&str], env: &[(&str, &str)]) -> Run {
        let out = self
            .command(argv, env)
            .current_dir(dir)
            .output()
            .expect("spawn bash");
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
            // ⟨TLS-316⟩ perf-bounds sweeps and fills it: never the host's.
            .env("TMPDIR", self.root.join("tmp"))
            .env("CDO_SLOT_DIR", "/proc/no-slot-here")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("BARE", &self.bare)
            .env("SSH_LOG", &ssh_log)
            .env("LOCAL_LOG", &local_log)
            .env("EDIT_FILE", self.repo.join("file.txt"))
            .env(
                "CI_STEPS_PERF_BOUNDS_BIN",
                self.root.join("perf-bounds-bin"),
            )
            .env("CI_STEPS_CPU_PRESSURE_FILE", "/dev/null")
            .env("CDO_SPEED_HOST_PRESSURE_FILE", "/dev/null");
        for (k, v) in env {
            cmd.env(k, v);
        }
        // ⟨TLS-322⟩ On x86-64: `all` and perf-bounds are refused elsewhere.
        crate::on_host(&mut cmd, "x86_64");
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
    // ⟨TLS-299⟩ Its pass writes no stamp, only its gate-local diagnostic.
    let r = f.run(&["ci-steps", "test"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (1 step)", "{}", r.text);
    assert!(r.local && r.ssh.is_empty(), "{}", r.text);
    assert!(!r.text.contains("remote-gate"), "{}", r.text);
    assert_eq!(r.stamp, None, "a local green run stamped: {}", r.text);
    assert!(
        f.gate_local(&tree)
            .is_some_and(|l| l.starts_with("test ") && l.contains(" local run=")),
        "{}",
        r.text
    );

    // Remote green (scripts/remote-gate itself): pushed, tested, stamped from the
    // receipt; the local suite never ran.
    let r = f.run(&["remote-gate"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (1 step)", "{}", r.text);
    assert!(!r.local, "a remote green ran the local suite: {}", r.text);
    let grammar_sha = f.gsha();
    let laptop_stamp = |request: &str| {
        format!(
            "{tree} laptop repo={} sha={sha} grammar={grammar_sha} request={request} run=",
            f.origin()
        )
    };
    // The card's ssh options, exactly, after `-F /dev/null`, on both calls (the
    // push's before git's own).
    let opts = "-F /dev/null -i /run/kraken-secrets/laptop-gate.key -o IdentitiesOnly=yes \
                -o UserKnownHostsFile=/run/kraken-secrets/laptop-gate.known_hosts \
                -o StrictHostKeyChecking=yes -o GlobalKnownHostsFile=none \
                -o HostKeyAlias=gate-key.invalid -o ConnectTimeout=10 -o BatchMode=yes \
                -o ServerAliveInterval=30 -o ServerAliveCountMax=4";
    assert!(
        r.ssh
            .contains(&format!("ARGV {opts} {HOST} run-test {sha} {grammar_sha}")),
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
    assert!(
        r.stamp
            .as_deref()
            .is_some_and(|s| s.starts_with(&laptop_stamp("run-test")) && s.ends_with('\n')),
        "{:?}: {}",
        r.stamp,
        r.text
    );
    assert_eq!(f.bare_refs(), format!("{sha} refs/gate/{sha}"));

    // ⟨TLS-297⟩ `ci-steps task` runs whole there (`run-task task`) and records its
    // tree (task_runs_whole_on_the_laptop pins the rest). ⟨TLS-299⟩ A local task
    // records nothing trusted.
    let passed = f.repo.join(".git/gate-passed").join(&tree);
    let r = f.run(&["ci-steps", "task"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        !passed.exists(),
        "a local task recorded its pass: {}",
        r.text
    );
    assert!(f.gate_local(&tree).is_some_and(|l| l.starts_with("task ")));
    let r = f.run(&["ci-steps", "task"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (on the laptop, 7 steps)",
        "{}",
        r.text
    );
    assert!(
        !r.local && r.ssh.contains("run-task task ") && !r.ssh.contains("run-test"),
        "{}",
        r.text
    );
    assert!(
        r.stamp
            .as_deref()
            .is_some_and(|s| s.starts_with(&laptop_stamp("task"))),
        "{:?}",
        r.stamp
    );
    assert!(
        passed.exists(),
        "a remote task records its pass: {}",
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
    assert_eq!(r.stamp, None, "a fallback stamped: {}", r.text);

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

    // 255 on the push (git itself exits 128): the same fallback, no run-test, and each
    // address's own reason.
    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("PUSH_RC", "255")]);
    let why = "ssh: connect to host stub port 22: Connection refused";
    assert!(
        r.text.contains(&format!(
            "laptop unavailable (rc 255) ({HOST}: {why}; runner@gate-two.invalid: {why}), running locally"
        )),
        "{}",
        r.text
    );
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
        // ⟨TLS-322⟩ No PASS line before TESTED, and another command's.
        ("TEST_VERDICT", ""),
        ("TEST_VERDICT", "ci-steps: PASS (7 steps)"),
    ] {
        let r = f.run(&["ci-steps", "test"], &[REMOTE, (k, v)]);
        assert_eq!(r.code, Some(1), "{v}: {}", r.text);
        assert!(r.text.contains("not green"), "{v}: {}", r.text);
        assert!(!r.local, "{v}: fell back: {}", r.text);
        assert_eq!(r.stamp, None, "{v}: stamped: {}", r.text);
    }
}

/// ⟨TLS-322⟩ The laptop's second address: only for the push, only when the first push's
/// ssh ended with 255, one try; the run goes once, to the address whose push worked, and
/// its 255 is not tried elsewhere. Every call carries the one pinned key's options.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls322/proofs.md.
#[test]
fn remote_gate_tries_the_second_address_only_for_an_unreachable_push() {
    let f = Fixture::new();
    let sha = f.git(&["rev-parse", "HEAD"]);
    // "<kind> <destination>" of each call, in order.
    let calls = |ssh: &str| -> Vec<String> {
        ssh.lines()
            .filter_map(|l| l.strip_prefix("ARGV "))
            // git's own look at which ssh it has (`-G`): it connects nowhere.
            .filter(|l| !l.contains(" -G "))
            .map(|l| {
                assert!(
                    l.contains(" -o GlobalKnownHostsFile=none -o HostKeyAlias=gate-key.invalid "),
                    "{l}"
                );
                let to = l.split(' ').find(|w| w.starts_with("runner@")).unwrap();
                let kind = if l.contains("git-receive-pack") {
                    "push"
                } else {
                    "run"
                };
                format!("{kind} {to}")
            })
            .collect()
    };
    let (first, second) = (HOST, "runner@gate-two.invalid");
    let all = [
        format!("push {first}"),
        format!("push {second}"),
        format!("run {second}"),
    ];

    let only_second = [REMOTE, ("PUSH_RC", "255"), ("PUSH_HOST", first)];
    let r = f.run(&["ci-steps", "test"], &only_second);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!r.local && r.stamp.is_some(), "{}", r.text);
    assert_eq!(calls(&r.ssh), all, "{}", r.text);
    assert_eq!(f.bare_refs(), format!("{sha} refs/gate/{sha}"));

    // The run's session is lost: one request, then the local run.
    let mut env = only_second.to_vec();
    env.push(("MODE", "drop"));
    let r = f.run(&["ci-steps", "test"], &env);
    assert!(r.local && r.code == Some(0), "{}", r.text);
    assert_eq!(calls(&r.ssh), all, "{}", r.text);

    // Neither address answers: one try each, then the local run.
    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("PUSH_RC", "255")]);
    assert!(r.local && r.code == Some(0), "{}", r.text);
    assert_eq!(calls(&r.ssh), all[..2], "{}", r.text);

    // A push that fails any other way goes to the first address only, and is red.
    for rc in ["1", "64"] {
        let env = [REMOTE, ("PUSH_RC", rc), ("PUSH_HOST", first)];
        let r = f.run(&["ci-steps", "test"], &env);
        assert!(r.code.is_some_and(|c| c != 0) && !r.local, "{}", r.text);
        assert_eq!(calls(&r.ssh), all[..1], "{rc}: {}", r.text);
    }
}

/// ⟨TLS-322⟩ A red delivered at the time cap (its last line is gate-cmd's TESTED) is red,
/// not "ran out of time"; and gate-cmd's 70 (a process killed for memory) is red and says
/// to run it again.
#[test]
fn remote_gate_keeps_a_delivered_red_and_names_a_memory_kill() {
    let f = Fixture::new();
    let r = f.run(
        &["ci-steps", "test"],
        &[
            REMOTE,
            ("MODE", "late"),
            ("ALSEM_REMOTE_GATE_TIMEOUT_S", "2"),
        ],
    );
    assert!(
        r.code.is_some_and(|c| c != 0) && !r.local && r.stamp.is_none(),
        "{:?}: {}",
        r.code,
        r.text
    );
    assert!(r.text.contains("the laptop's run failed"), "{}", r.text);

    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("MODE", "oom")]);
    assert_eq!(r.code, Some(70), "{}", r.text);
    assert!(!r.local && r.stamp.is_none(), "{}", r.text);
    assert!(
        r.text.contains(
            "remote-gate: gate-cmd could not judge this run; its own line above says why"
        ),
        "{}",
        r.text
    );
}

/// ⟨TLS-391⟩ gate-cmd's 76 (the laptop could not check the commit out) is red with no
/// local run, and says the gate needs fixing.
#[test]
fn remote_gate_never_falls_back_on_a_failed_laptop_checkout() {
    let f = Fixture::new();
    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("MODE", "checkout")]);
    assert_eq!(r.code, Some(76), "{}", r.text);
    assert!(!r.local && r.stamp.is_none(), "{}", r.text);
    // The fallback's own line ends ", running locally".
    assert!(!r.text.contains(", running locally"), "{}", r.text);
    assert!(
        r.text
            .contains("(rc 76): the gate needs fixing; not running locally"),
        "{}",
        r.text
    );
}

/// ⟨TLS-391⟩ gate-cmd's stdin stays open through a quiet run (no `ssh -n`): gate-cmd
/// takes its EOF as "the client is gone", so silence must never look like one. And the
/// `sleep` that holds it open never outlives remote-gate.
#[test]
fn remote_gate_keeps_the_laptops_stdin_open_and_leaves_no_feeder() {
    let f = Fixture::new();
    let r = f.run(&["ci-steps", "test"], &[REMOTE, ("MODE", "stdin")]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    // It asks to be watched (an older gate-cmd ignores the line), then stays quiet and open.
    assert!(r.text.contains("stdin first: watch"), "{}", r.text);
    assert!(r.text.contains("stdin: open"), "{}", r.text);
    // No process of the run is left: the feeder works in the scratch repo, as every
    // process of the run does.
    let start = std::time::Instant::now();
    let feeders = || -> Vec<String> {
        let mut left = Vec::new();
        for e in std::fs::read_dir("/proc").unwrap().flatten() {
            let cwd = std::fs::read_link(e.path().join("cwd")).unwrap_or_default();
            let cmd = std::fs::read(e.path().join("cmdline"))
                .map(|c| String::from_utf8_lossy(&c).replace('\0', " "))
                .unwrap_or_default();
            if cwd.starts_with(&f.root) && cmd.starts_with("sleep ") {
                left.push(cmd);
            }
        }
        left
    };
    let mut left = feeders();
    while !left.is_empty() && start.elapsed() < std::time::Duration::from_secs(3) {
        std::thread::sleep(std::time::Duration::from_millis(100));
        left = feeders();
    }
    assert!(left.is_empty(), "left running: {left:?}\n{}", r.text);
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
    let claimed = text(
        crate::clean_env::command("bash")
            .arg(f.repo.join("scripts/tree-stamp"))
            .current_dir(&f.repo)
            .output()
            .unwrap(),
    );
    assert_ne!(claimed, f.git(&["rev-parse", "HEAD^{tree}"]));

    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!r.local, "{}", r.text);
    let refs = f.bare_refs();
    let (sha, name) = refs.split_once(' ').expect("one ref");
    // ⟨TLS-299⟩ The stamp names the claimed tree and the commit of it that was sent.
    assert!(
        r.stamp.as_deref().is_some_and(|s| s.starts_with(&format!(
            "{claimed} laptop repo={} sha={sha} grammar={} request=run-test run=",
            f.origin(),
            f.gsha()
        ))),
        "{:?}",
        r.stamp
    );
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
    let rf = f.root.join("receipt");
    let rf = rf.to_str().unwrap();
    let r = f.run(&["remote-gate", "--in-run", &a, rf], &[]);
    assert_eq!(r.code, Some(75), "{}", r.text);
    assert!(
        r.text
            .contains(&format!("not the claimed {a}, running locally")),
        "{}",
        r.text
    );
    assert!(r.ssh.is_empty() && f.bare_refs().is_empty(), "{}", r.text);

    let r = f.run(&["remote-gate", "--in-run", "", rf], &[]);
    assert_eq!(r.code, Some(75), "{}", r.text);
    assert!(r.text.contains("no tree to test"), "{}", r.text);
    assert!(r.ssh.is_empty(), "{}", r.text);
    assert!(!f.root.join("receipt").exists(), "a receipt on a 75");

    // ⟨TLS-299⟩ No receipt file is a usage error too.
    for argv in [
        &["remote-gate", "--help"][..],
        &["remote-gate", "--in-run"],
        &["remote-gate", "--in-run", &a],
    ] {
        let r = f.run(argv, &[]);
        assert_eq!(r.code, Some(2), "{argv:?}: {}", r.text);
        assert!(r.text.contains("usage: scripts/remote-gate"), "{}", r.text);
        assert!(r.ssh.is_empty() && !r.local, "{argv:?}: {}", r.text);
    }
}

/// ⟨r1 item 2⟩ The rule: no override can replace the laptop or its ssh options.
/// remote-gate reads no ssh, host or port variable (the old test-only names set
/// here change nothing): the run goes to the private file's `gate=` address with the card's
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
    assert!(
        r.ssh
            .contains(&format!("ServerAliveCountMax=4 {HOST} run-test ")),
        "{}",
        r.ssh
    );
}

/// ⟨TLS-488⟩ Without the private file, or with a line missing or bad, the run is red: no ssh, and
/// no local run started by a setup fault.
#[test]
fn remote_gate_without_its_private_addresses_starts_no_local_run() {
    let f = Fixture::new();
    let hosts = f.root.join("hosts");
    let whole = std::fs::read_to_string(&hosts).unwrap();
    for bad in [
        whole.replace("gate-key=", "x="),
        whole.replace("gate-docker=", "x="),
        whole.replace("gate=runner@", "gate="),
        format!("{whole}{whole}"),
        whole.replace('\n', "\r\n"),
        "no file".to_owned(),
    ] {
        std::fs::write(&hosts, &bad).unwrap();
        if bad == "no file" {
            std::fs::remove_file(&hosts).unwrap();
        }
        // Never 75 or 255, which start a local run.
        let r = f.run(&["remote-gate", "--hold", "0", "11"], &[]);
        assert_eq!(r.code, Some(2), "{bad:?}: {}", r.text);
        let r = f.run(&["ci-steps", "test"], &[REMOTE]);
        assert!(r.code.is_some_and(|c| c != 0), "{bad:?}: {}", r.text);
        assert!(!r.local && r.ssh.is_empty(), "{bad:?}: {}", r.text);
        assert!(r.stamp.is_none(), "{bad:?}: {}", r.text);
        assert!(
            r.text.contains("no local run is started"),
            "{bad:?}: {}",
            r.text
        );
    }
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
/// pushes nothing. ⟨TLS-322⟩ So does one of the second address, with a space in its base
/// too, and a config git cannot read (a stub `git` whose rewrite read exits 3).
#[test]
fn remote_gate_refuses_a_rewritten_url() {
    let f = Fixture::new();
    exe(
        &f.root.join("bin/git"),
        &format!(
            r#"case " $* " in *insteadof*) exit 3 ;; esac; exec {:?} "$@""#,
            real("git")
        ),
    );
    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    assert!(
        r.text
            .contains("cannot read git's URL rewrites (git config exit 3), running locally"),
        "{}",
        r.text
    );
    assert!(r.local && r.ssh.is_empty(), "{}", r.text);

    for (base, key, host) in [
        ("evil@example:", "insteadOf", HOST),
        ("evil@example:", "pushInsteadOf", HOST),
        (
            "evil@example:a b",
            "pushInsteadOf",
            "runner@gate-two.invalid",
        ),
    ] {
        let f = Fixture::new();
        f.git(&["config", &format!("url.{base}.{key}"), host]);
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

    // ⟨TLS-411⟩ After a failed test the cap's end is red, with no second run here; a
    // passing test whose name says FAIL is no failed test.
    for (line, red) in [
        (r"        FAIL [   1.0s] al-sem::tooling broken", true),
        (
            r"\033[31;1m        FAIL\033[0m [   1.0s] al-sem::tooling broken",
            true,
        ),
        (r" FAIL + LEAK [   1.0s] al-sem::tooling broken", true),
        (r"ci-steps: FAILED at 'fmt'", true),
        (r"        PASS [   1.0s] al-sem::tooling FAIL [x]", false),
    ] {
        let r = f.run(
            &["ci-steps", "test"],
            &[
                REMOTE,
                ("MODE", "failhang"),
                ("FAIL_LINE", line),
                ("ALSEM_REMOTE_GATE_TIMEOUT_S", "2"),
            ],
        );
        assert_eq!(r.local, !red, "{line}: {}", r.text);
        assert_eq!(r.code, Some(i32::from(red)), "{line}: {}", r.text);
        assert_eq!(
            r.text.contains("a test or step had already failed"),
            red,
            "{line}: {}",
            r.text
        );
    }

    // ⟨r2 item 1⟩ The same deadline bounds the push: an ssh that hangs during it
    // ends within the cap plus the kill grace, then the local run.
    let pids = f.root.join("push.pids");
    let t = std::time::Instant::now();
    let r = f.run(
        &["ci-steps", "test"],
        &[
            REMOTE,
            ("PUSH_HANG", "1"),
            ("QUEUE_PIDS", pids.to_str().unwrap()),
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
    // ⟨TLS-394⟩ And the push's ssh is ended too (at most its 10 s kill grace later): it
    // would hold the laptop's push lock. Break (run 2026-12-22, red as said): --ssh-rc's own
    // `timeout` dropped -> red (the push's --foreground timeout ends git only).
    let kept = std::fs::read_to_string(&pids).unwrap();
    assert_eq!(kept.lines().count(), 1, "one hung ssh: {kept:?}");
    let stat = format!("/proc/{}/stat", kept.trim());
    let t = std::time::Instant::now();
    while std::fs::read_to_string(&stat).is_ok_and(|s| !s.contains(") Z ")) {
        assert!(
            t.elapsed().as_secs() < 15,
            "the push's ssh outlived the cap: {kept}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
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

/// ⟨TLS-512⟩ A tree names its grammar in tree-sitter-al.commit: the gate is asked for that
/// commit, the hook and merge-and-push judge by it, and where the grammar clone here stands
/// (another commit, an edit in it) changes nothing. A file that names no commit is sent nowhere.
/// (A tree without the file: every other test here.)
#[test]
fn the_gate_builds_the_grammar_the_tree_names() {
    let named = "a".repeat(40);
    let pin = |f: &Fixture, text: &str| {
        std::fs::write(f.repo.join("tree-sitter-al.commit"), text).unwrap();
        std::fs::write(f.root.join("grammar/src/node-types.json"), "[1]").unwrap();
    };

    let f = Fixture::new();
    f.with_hook();
    std::fs::create_dir_all(f.repo.join("src")).unwrap();
    std::fs::write(f.repo.join("src/x.txt"), "x\n").unwrap();
    pin(&f, "main\n");
    f.git(&["add", "src/x.txt", "tree-sitter-al.commit"]);
    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    assert!(
        r.text.contains("does not hold one commit of 40 hex digits") && r.ssh.is_empty(),
        "{}",
        r.text
    );
    // As a checkout on Windows may write it.
    pin(&f, &format!("{named}\r\n"));
    f.git(&["add", "tree-sitter-al.commit"]);
    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.ssh
            .lines()
            .any(|l| l.contains(" run-test ") && l.contains(&named)),
        "{}",
        r.ssh
    );
    let stamp = r.stamp.expect("the laptop's pass stamps");
    let (_, text, ran) = f.hook(&[]);
    assert!(!ran && text.contains("passed a trusted gate"), "{text}");
    std::fs::write(f.stamp_file(), stamp.replace(&named, &f.gsha())).unwrap();
    let (_, text, ran) = f.hook(&[]);
    assert!(
        ran && text.contains("is not the one in tree-sitter-al.commit"),
        "{text}"
    );
    // A commit of that file alone can move goldens too.
    f.git(&["commit", "-qm", "the file"]);
    pin(&f, &format!("{}\n", "b".repeat(40)));
    f.git(&["add", "tree-sitter-al.commit"]);
    let (_, text, ran) = f.hook(&[]);
    assert!(ran, "{text}");

    let f = Fixture::new();
    f.with_merge_and_push();
    pin(&f, &format!("{named}\n"));
    f.git(&["add", "tree-sitter-al.commit"]);
    f.git(&["commit", "-qm", "the file"]);
    f.git(&["push", "-q", "origin", "master"]);
    let tree = f.branch("feat-names");
    let sha = f.git(&["rev-parse", "HEAD"]);
    let record = |grammar: &str| {
        let dir = f.repo.join(".git/gate-passed");
        std::fs::create_dir_all(&dir).unwrap();
        let line =
            format!("all 2026-12-10T00:00:00+00:00 land sha={sha} tree={tree} grammar={grammar}\n");
        std::fs::write(dir.join(&tree), line).unwrap();
    };
    // The clone's own commit is not the tree's: the laptop is asked, for the tree's.
    record(&f.gsha());
    f.git(&["branch", "again"]);
    let before = f.git(&["rev-parse", "master"]);
    let text = f.merge("feat-names");
    assert!(
        text.contains("is not the merged tree's tree-sitter-al.commit")
            && text.contains("the laptop's task gate passed on"),
        "{text}"
    );
    // Master back where it was (a scratch repo): with the tree's own grammar it is trusted.
    f.git(&["reset", "-q", "--hard", &before]);
    f.git(&["push", "-q", "--force", "origin", "master"]);
    record(&named);
    let text = f.merge("again");
    assert!(
        text.contains("already passed 'ci-steps all' in scripts/land"),
        "{text}"
    );

    // A merge that moves the grammar: only along its public main, and never without an answer.
    let moves = |branch: &str, to: &str| {
        pin(&f, to);
        f.branch(branch);
        f.git(&["switch", "-q", "master"]);
    };
    let refused = |branch: &str, why: &str| {
        let before = f.git(&["rev-parse", "master"]);
        let r = f.run(&["merge-and-push", branch], &[]);
        assert_eq!(r.code, Some(1), "{}", r.text);
        assert!(r.text.contains(why) && r.ssh.is_empty(), "{}", r.text);
        assert_eq!(f.git(&["rev-parse", "master"]), before);
    };
    moves("feat-bad", "main\n");
    refused("feat-bad", "does not hold one commit of 40 hex digits");
    moves("feat-moves", &format!("{}\n", f.gsha()));
    refused("feat-moves", "can't be told: git fetch");
    let (grammar, public) = (f.root.join("grammar"), f.root.join("public.git"));
    let public = public.to_str().unwrap();
    crate::git::run(&f.root, &["init", "-q", "--bare", public]);
    crate::git::run(&grammar, &["remote", "add", "origin", public]);
    let empty = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    let out = crate::git::run(&grammar, &["commit-tree", empty, "-m", "other"]).stdout;
    let other = format!("{}:refs/heads/main", String::from_utf8(out).unwrap().trim());
    crate::git::run(&grammar, &["push", "-q", "origin", &other]);
    refused("feat-moves", "is not on the grammar's public main");
    crate::git::run(&grammar, &["push", "-qf", "origin", "HEAD:refs/heads/main"]);
    f.merge("feat-moves");

    // A merge that deletes the file: no clone's HEAD stands in for it.
    f.git(&["switch", "-q", "-c", "feat-deletes"]);
    f.git(&["rm", "-q", "tree-sitter-al.commit"]);
    f.git(&["commit", "-qm", "gone"]);
    f.git(&["switch", "-q", "master"]);
    refused("feat-deletes", "deletes tree-sitter-al.commit");
}

/// ⟨r1 item 4, TLS-299⟩ merge-and-push never runs a gate on server1: with no trusted
/// record it runs the laptop's task gate on the merge commit (`remote-gate
/// --commit`), and takes only that run's receipt. Every refusal (the laptop
/// unavailable, a failed or another run, a receipt for another commit, tree, grammar
/// or repository; no designation, another copy) leaves master and origin's master
/// exactly as they were. The control passes and pushes the merge.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn merge_and_push_gates_only_on_the_laptop_and_moves_nothing_on_refusal() {
    let f = Fixture::new();
    // remote-gate behind a wrapper that, given FORGE_FROM, rewrites that text of a
    // green run's receipt (a lying or stale laptop run): FORGE_FROM=grammar= with
    // FORGE_TO=grammar=0 names another grammar.
    let scripts = f.repo.join("scripts");
    std::fs::copy(
        scripts.join("remote-gate"),
        scripts.join("remote-gate.real"),
    )
    .unwrap();
    exe(
        &scripts.join("remote-gate"),
        r#"bash "$(dirname "$0")/remote-gate.real" "$@"; rc=$?
if [ "$rc" = 0 ] && [ -n "${FORGE_FROM:-}" ]; then r=$(cat "$3"); printf '%s\n' "${r/"$FORGE_FROM"/"$FORGE_TO"}" > "$3"; fi
exit "$rc""#,
    );
    f.with_merge_and_push();
    let tmp = f.root.to_str().unwrap().to_string();
    let master = || f.git(&["rev-parse", "master"]);
    let remote = || f.git(&["ls-remote", "origin", "refs/heads/master"]);
    let refused = |branch: &str, env: &[(&str, &str)], why: &str| {
        let (m, o) = (master(), remote());
        let mut all = vec![("TMPDIR", tmp.as_str())];
        all.extend_from_slice(env);
        let r = f.run(&["merge-and-push", branch], &all);
        assert_eq!(r.code, Some(1), "{branch} {env:?}: {}", r.text);
        assert!(
            r.text.contains(why),
            "{branch} {env:?}: want {why:?}: {}",
            r.text
        );
        assert_eq!(master(), m, "{env:?}: master moved: {}", r.text);
        assert_eq!(remote(), o, "{env:?}: origin moved: {}", r.text);
        assert!(!r.local, "a gate ran on server1: {}", r.text);
        r
    };
    f.branch("feat");
    let merged_tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    f.git(&["switch", "-q", "master"]);
    let unchanged = "nothing pushed";
    // The laptop unavailable: busy (75) and the connection lost (255).
    for mode in ["busy", "drop"] {
        let r = refused("feat", &[("MODE", mode)], "the laptop is unavailable");
        assert!(
            r.text.contains("land it instead (scripts/land)"),
            "{}",
            r.text
        );
        assert!(r.text.contains(unchanged), "{}", r.text);
    }
    // A failure there, another command's run (task-affected's headers), and a
    // receipt that is not for this commit, tree, grammar, repository or request.
    refused("feat", &[("MODE", "fail")], "the laptop's task gate failed");
    refused(
        "feat",
        &[(
            "TASK_STEPS",
            "fmt clippy-dev-all gen-syntax locale gate-env gate-inert task-affected-tests",
        )],
        "the laptop's run is not 'ci-steps task'",
    );
    for (from, to) in [
        ("sha=", "sha=0"),
        ("tree=", "tree=0"),
        ("grammar=", "grammar=0"),
        ("repo=", "repo=/elsewhere"),
        ("request=task", "request=untimed"),
    ] {
        refused(
            "feat",
            &[("FORGE_FROM", from), ("FORGE_TO", to)],
            "the laptop's receipt is not for task on",
        );
    }
    // No trusted record was written by any refusal.
    assert!(
        !f.repo.join(".git/gate-passed").join(&merged_tree).exists(),
        "a refusal recorded"
    );
    // Another copy of merge-and-push (a lane's), and no designation file.
    let lane_copy = f.root.join("lane-merge-and-push");
    std::fs::copy(f.repo.join("scripts/merge-and-push"), &lane_copy).unwrap();
    let (m, o) = (master(), remote());
    let out = crate::clean_env::command("bash")
        .arg(&lane_copy)
        .arg("feat")
        .current_dir(&f.repo)
        .env("PATH", &f.path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("not the designated checkout"), "{text}");
    assert_eq!((master(), remote()), (m, o));
    let designation = f.repo.join(".git/alsem-designated");
    let saved = std::fs::read_to_string(&designation).unwrap();
    std::fs::remove_file(&designation).unwrap();
    refused("feat", &[], "no designation file");
    std::fs::write(&designation, &saved).unwrap();
    // ⟨TLS-299 r1⟩ A relative core.hooksPath (each worktree's own hook), and a
    // checkout not on master (nothing switches it).
    let hooks = f.git(&["config", "--get", "core.hooksPath"]);
    f.git(&["config", "core.hooksPath", "scripts/git-hooks"]);
    refused("feat", &[], "core.hooksPath is not");
    f.git(&["config", "core.hooksPath", &hooks]);
    f.git(&["switch", "-q", "--detach", "master"]);
    refused("feat", &[], "is not on master; switch it there first");
    f.git(&["switch", "-q", "master"]);
    // The checkout switched to another branch at master's commit during the laptop's
    // wait: nothing moves, that branch neither.
    let switch = format!("git -C '{}' switch -q -c other", f.repo.display());
    refused(
        "feat",
        &[("SSH_DURING", &switch)],
        "the checkout left master meanwhile",
    );
    assert_eq!(
        f.git(&["rev-parse", "other"]),
        master(),
        "the other branch moved"
    );
    f.git(&["switch", "-q", "master"]);
    f.git(&["branch", "-q", "-D", "other"]);
    // Master itself moved during the wait (a commit made there): the compare-and-swap
    // refuses; master keeps that commit, origin is untouched.
    let (m0, o0) = (master(), remote());
    let commit = format!(
        "git -C '{}' commit -q --allow-empty -m moved",
        f.repo.display()
    );
    let r = f.run(
        &["merge-and-push", "feat"],
        &[("TMPDIR", tmp.as_str()), ("SSH_DURING", &commit)],
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains("master moved from"), "{}", r.text);
    let m1 = master();
    assert!(m1 != m0, "the commit was not made");
    assert_eq!(
        f.git(&["rev-parse", "master^"]),
        m0,
        "master is not the moved one"
    );
    assert_eq!(remote(), o0, "{}", r.text);
    f.git(&["reset", "-q", "--keep", &m0]);
    // ⟨TLS-299 r2⟩ A failure AFTER the compare-and-swap: an untracked `feat.txt` (the
    // file the merge adds) put in the way during the wait. Master has moved locally,
    // so the run says so loudly with the recovery, exits 1 and pushes nothing.
    let obstruct = format!("echo mine > '{}'", f.repo.join("feat.txt").display());
    let r = f.run(
        &["merge-and-push", "feat"],
        &[("TMPDIR", tmp.as_str()), ("SSH_DURING", &obstruct)],
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text.contains("LOCAL MASTER MOVED, CHECKOUT NOT UPDATED")
            && r.text.contains("read-tree -m -u")
            && r.text.contains("nothing pushed"),
        "{}",
        r.text
    );
    assert_eq!(f.git(&["rev-parse", "master^{tree}"]), merged_tree);
    assert_eq!(
        remote(),
        o0,
        "pushed after a failed checkout update: {}",
        r.text
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("feat.txt")).unwrap(),
        "mine\n",
        "the obstruction was overwritten"
    );
    // The stated recovery works.
    std::fs::remove_file(f.repo.join("feat.txt")).unwrap();
    f.git(&["read-tree", "-m", "-u", &m0, "master"]);
    assert_eq!(
        f.git(&["status", "--porcelain", "--untracked-files=no"]),
        ""
    );
    f.git(&["reset", "-q", "--keep", &m0]);
    // ⟨TLS-299 fix check⟩ The checkout leaves master right AFTER the swap (the test
    // hook between `update-ref` and the symref re-read): the run says so loudly,
    // exits 1, pushes nothing, and leaves the other branch and its files alone.
    f.git(&["branch", "-q", "other", &m0]);
    let leave = format!(
        "git -C '{}' symbolic-ref HEAD refs/heads/other",
        f.repo.display()
    );
    let r = f.run(
        &["merge-and-push", "feat"],
        &[
            ("TMPDIR", tmp.as_str()),
            ("MERGE_AND_PUSH_TEST_AFTER_CAS", &leave),
        ],
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text.contains("TEST HOOK: MERGE_AND_PUSH_TEST_AFTER_CAS")
            && r.text.contains("LOCAL MASTER MOVED, CHECKOUT NOT UPDATED")
            && r.text.contains("the checkout left master meanwhile")
            && r.text.contains("nothing pushed"),
        "{}",
        r.text
    );
    assert_eq!(f.git(&["rev-parse", "master^{tree}"]), merged_tree);
    assert_eq!(f.git(&["rev-parse", "other"]), m0, "the other branch moved");
    assert_eq!(
        remote(),
        o0,
        "pushed after the checkout left master: {}",
        r.text
    );
    assert!(!f.repo.join("feat.txt").exists(), "{}", r.text);
    // The stated recovery works.
    f.git(&["switch", "-q", "master"]);
    f.git(&["read-tree", "-m", "-u", &m0, "master"]);
    assert_eq!(
        f.git(&["status", "--porcelain", "--untracked-files=no"]),
        ""
    );
    assert!(f.repo.join("feat.txt").exists());
    f.git(&["reset", "-q", "--keep", &m0]);
    f.git(&["branch", "-q", "-D", "other"]);

    // The control: the laptop passes task on the merge commit; master moves to it and
    // it is pushed; the checkout is on it, its files with it.
    let text = f.merge("feat");
    assert!(text.contains("running the laptop's task gate"), "{text}");
    assert!(text.contains("the laptop's task gate passed on"), "{text}");
    assert_eq!(f.git(&["rev-parse", "master^{tree}"]), merged_tree);
    assert!(remote().starts_with(&master()), "{text}");
    assert_eq!(f.git(&["symbolic-ref", "HEAD"]), "refs/heads/master");
    assert_eq!(
        f.git(&["status", "--porcelain", "--untracked-files=no"]),
        ""
    );
    assert_eq!(f.git(&["write-tree"]), merged_tree, "the index follows");
}

/// ⟨TLS-322⟩ `untimed` and `all` build the tests before the release build starts (the
/// two at once need too much memory), with exactly what the suite's own call is given,
/// so it finds them built. A failed build of the tests is a failed `test` step: no test
/// runs, the release build still runs and reports, and the steps count as before.
/// ⟨TLS-338⟩ Each time the libs' test builds go first, alone.
#[test]
fn ci_steps_builds_the_tests_before_the_release_build() {
    let f = Fixture::new();
    let log = f.root.join("order.log");
    let order = |step: &str, prebuild_rc: &str| {
        let _ = std::fs::remove_file(&log);
        let r = f.run(
            &["ci-steps", step],
            &[
                ("ORDER_LOG", log.to_str().unwrap()),
                ("PREBUILD_RC", prebuild_rc),
                ("CDO_WS", "/nowhere"),
                (
                    "NO_RUN_EXE",
                    f.root.join("perf-bounds-bin").to_str().unwrap(),
                ),
            ],
        );
        let calls = std::fs::read_to_string(&log).unwrap_or_default();
        (r, calls)
    };
    for (step, pass, fail) in [
        (
            "untimed",
            "ci-steps: PASS (untimed, 8 steps)",
            "ci-steps: FAILED (untimed, 1 of 8 steps: test)",
        ),
        (
            "all",
            "ci-steps: PASS (10 steps)",
            "ci-steps: FAILED (1 of 10 steps: test)",
        ),
    ] {
        let (r, calls) = order(step, "0");
        assert_eq!(r.code, Some(0), "{step}: {}", r.text);
        assert_eq!(last_line(&r.text), pass, "{}", r.text);
        let lines: Vec<&str> = calls.lines().collect();
        assert!(
            lines.len() == 8
                && lines[0].starts_with("start nextest run --workspace --lib --no-run |")
                && lines[1].starts_with("end nextest run --workspace --lib --no-run |")
                && lines[2].starts_with("start nextest run --workspace --no-run |")
                && lines[3].starts_with("end nextest run --workspace --no-run |"),
            "{step}: the tests' build runs alone, first, the libs' before the rest: {calls}"
        );
        let suite = lines[2].replace(" --no-run", "");
        assert!(suite.ends_with(" cdo=unset"), "{calls}");
        // ⟨TLS-338⟩ The `test` step has no other build before its suite.
        let at = |line: &str| lines[4..].iter().position(|l| *l == line);
        assert!(
            at(lines[1]).is_some_and(|libs| at(&suite).is_some_and(|suite| libs < suite)),
            "{step}: the suite is given what its build was, after the libs' build: {calls}"
        );
        assert!(
            lines[4..]
                .iter()
                .any(|l| l.starts_with("start build --profile release-fast |")),
            "{step}: {calls}"
        );

        let (r, calls) = order(step, "101");
        assert_eq!(r.code, Some(1), "{step}: {}", r.text);
        assert_eq!(last_line(&r.text), fail, "{}", r.text);
        assert!(r.text.contains("ci-steps: FAILED at 'test'"), "{}", r.text);
        assert!(!r.local, "{step}: a test ran: {}", r.text);
        let lines: Vec<&str> = calls.lines().collect();
        assert!(
            lines.len() == 3 && lines[2].starts_with("start build --profile release-fast |"),
            "{step}: the release build still runs, after: {calls}"
        );
    }
}

/// ⟨TLS-325⟩ The pre-commit hook when its goldens are NOT RUN (check-goldens' exit 69):
/// the commit is refused in those words, with the way out, and a fmt failure of the
/// same commit is still said. (The way out's last step, a commit on the gate's stamp, is
/// the_hook_skips_its_goldens_only_on_a_laptop_stamp_of_the_staged_tree.) A golden that
/// fails keeps today's words, nextest's own 69 too.
#[test]
fn the_hook_says_when_its_goldens_were_not_run() {
    let f = Fixture::new();
    f.with_hook();
    f.with_small_hold();
    std::fs::create_dir_all(f.repo.join("src")).unwrap();
    std::fs::write(f.repo.join("src/x.rs"), "fn x() {}\n").unwrap();
    f.git(&["add", "src/x.rs"]);
    let slot = ("CDO_SLOT_DIR", f.root.join("slot"));
    let slot = (slot.0, slot.1.to_str().unwrap());
    for (fmt_rc, fmt_said) in [("0", false), ("1", true)] {
        let held = ("HELD_AT", "check-goldens");
        let (code, text, ran) = f.hook(&[slot, held, ("FMT_RC", fmt_rc)]);
        assert_eq!((code, ran), (Some(1), false), "{text}");
        for says in [
            "check-goldens: local build not started: the CDO slot is held by land (x)",
            "\npre-commit: goldens NOT RUN, commit refused",
            "ALSEM_REMOTE_GATE=1 scripts/ci-steps test",
        ] {
            assert!(text.contains(says), "{says}: {text}");
        }
        assert!(!text.contains("golden verification FAILED"), "{text}");
        assert_eq!(text.contains("fix that first"), fmt_said, "{text}");
    }
    let free = ("HELD_AT", "no such command");
    let (code, text, ran) = f.hook(&[slot, free, ("NEXTEST_RC", "69")]);
    assert_eq!((code, ran), (Some(1), true), "{text}");
    assert!(!text.contains("NOT RUN"), "{text}");
    let (code, text, _) = f.hook(&[slot, free]);
    assert_eq!(code, Some(0), "{text}");
}

/// ⟨TLS-325⟩ Under another run's hold in a small container a local fallback is NOT RUN, exit
/// 69, with no stamp; the remote gate itself is not stopped and its pass stamps as ever.
/// In `all` a refused build of the tests starts no release build, a refused release build
/// stops the run before perf-bounds, and a test that really failed beside it wins.
#[test]
fn a_hold_in_a_small_container_stops_the_fallback_not_the_gate() {
    let f = Fixture::new();
    f.with_small_hold();
    let (slot, log) = (f.root.join("slot"), f.root.join("order.log"));
    let run = |argv: &[&str], held_at: &str, env: &[(&str, &str)]| {
        let _ = std::fs::remove_file(&log);
        let base = [
            ("CDO_SLOT_DIR", slot.to_str().unwrap()),
            ("HELD_AT", held_at),
            ("ORDER_LOG", log.to_str().unwrap()),
        ];
        let r = f.run(argv, &[&base, env].concat());
        (r, std::fs::read_to_string(&log).unwrap_or_default())
    };
    let not_run = |step: &str| {
        format!(
            "ci-steps: NOT RUN (stopped during '{step}': the CDO slot allowed no local build, see \
             above)"
        )
    };

    let (r, _) = run(&["ci-steps", "test"], "ci-steps test", &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.stamp.is_some() && !r.local, "{}", r.text);
    // The gate's own 69 is an ordinary failure there, never this host's NOT RUN.
    let (r, _) = run(&["ci-steps", "test"], "", &[REMOTE, ("MODE", "rc69")]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: FAILED (1 of 1 step: test)",
        "{}",
        r.text
    );
    for step in ["task", "untimed"] {
        let (r, _) = run(&["ci-steps", step], "", &[REMOTE, ("MODE", "rc69")]);
        assert_eq!(r.code, Some(1), "{step}: {}", r.text);
        let last = last_line(&r.text);
        assert!(
            last.starts_with("ci-steps: FAILED (") && last.ends_with("exit 69)"),
            "{}",
            r.text
        );
    }
    // A whole run that falls back says so in each of its steps, and only then.
    for (env, what) in [
        (&[REMOTE, ("MODE", "busy")][..], "local fallback"),
        (&[("build_what", "from outside")], "local build"),
    ] {
        let (r, _) = run(&["ci-steps", "task"], "ci-steps clippy-dev", env);
        assert_eq!(r.code, Some(69), "{}", r.text);
        let want = format!("ci-steps clippy-dev: {what} not started: the CDO slot is held");
        assert!(r.text.contains(&want), "{want}: {}", r.text);
    }
    let (r, _) = run(
        &["ci-steps", "test"],
        "ci-steps test",
        &[REMOTE, ("MODE", "busy")],
    );
    assert_eq!(r.code, Some(69), "{}", r.text);
    assert_eq!(last_line(&r.text), not_run("test"), "{}", r.text);
    assert!(
        r.text.contains(
            "ci-steps test: local fallback not started: the CDO slot is held by land (x)"
        ),
        "{}",
        r.text
    );
    assert!(r.stamp.is_none() && !r.local, "{}", r.text);

    let (r, calls) = run(&["ci-steps", "all"], "ci-steps test-build", &[]);
    assert_eq!(r.code, Some(69), "{}", r.text);
    assert_eq!(last_line(&r.text), not_run("test"), "{}", r.text);
    assert_eq!(calls, "", "it built: {}", r.text);

    for (nextest_rc, code, last) in [
        ("0", 69, not_run("build")),
        ("1", 1, "ci-steps: FAILED (1 of 8 steps: test)".to_string()),
    ] {
        let (r, calls) = run(
            &["ci-steps", "all"],
            "ci-steps build",
            &[("NEXTEST_RC", nextest_rc)],
        );
        assert_eq!(r.code, Some(code), "{}", r.text);
        assert_eq!(last_line(&r.text), last, "{}", r.text);
        assert!(!calls.contains("start build "), "{calls}");
        assert!(!r.text.contains("PERF ran"), "{}", r.text);
        assert_eq!(r.stamp, None, "{}", r.text);
    }

    // The other way round, in `untimed`: the tests are not run beside a release build
    // that really fails.
    let build_log = f.root.join("build.log");
    let (r, calls) = run(
        &["ci-steps", "untimed"],
        "ci-steps test --in-run",
        &[
            ("LOCK_DIR", f.root.to_str().unwrap()),
            ("BUILD_LOG", build_log.to_str().unwrap()),
            ("BUILD_RC", "1"),
        ],
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: FAILED (untimed, 1 of 7 steps: build)",
        "{}",
        r.text
    );
    assert!(
        r.text.contains("NOT RUN at 'test'") && !r.local,
        "{}",
        r.text
    );
    assert!(calls.contains("start build "), "{calls}");
}

/// ⟨TLS-294⟩ `ci-steps untimed`: `all` without clippy-windows and perf-bounds. Its
/// verdict names it (`PASS (untimed, 8 steps)`, `FAILED (untimed, ...)`), it stamps
/// the tested tree as `test` does (TLS-299: only from the laptop's receipt), and it
/// never writes the gate-passed record. ⟨TLS-299⟩ The real merge-and-push trusts only
/// a laptop task, land's all or gh-ci record of the merged tree (the controls), and
/// otherwise runs the laptop's task gate on the merge commit. Under ALSEM_REMOTE_GATE=1 the laptop runs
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
    // ⟨TLS-299⟩ A local green: its diagnostic only, no stamp.
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    assert_eq!(r.stamp, None, "a local untimed stamped: {}", r.text);
    assert!(
        f.gate_local(&tree)
            .is_some_and(|l| l.starts_with("untimed "))
    );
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
            .contains(&format!("=4 {HOST} run-task untimed {sha} {grammar_sha}")),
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
    assert!(
        r.stamp
            .as_deref()
            .is_some_and(|s| s.contains(" request=untimed run=")),
        "{:?}: {}",
        r.stamp,
        r.text
    );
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
    let rf = f.root.join("receipt");
    let r = f.run(
        &[
            "remote-gate",
            "--in-run",
            &tree,
            rf.to_str().unwrap(),
            "untimed",
            "",
        ],
        &[],
    );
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

    // ⟨TLS-299⟩ merge-and-push (the real one) takes no local pass, `untimed` or
    // `task`: it runs the laptop's task gate on the merge commit itself.
    f.with_merge_and_push();
    let passed_dir = f.repo.join(".git/gate-passed");
    for gate in ["untimed", "task"] {
        let branch = format!("feat-{gate}");
        f.branch(&branch);
        let r = f.run(&["ci-steps", gate], &[]);
        assert_eq!(r.code, Some(0), "{gate}: {}", r.text);
        let text = f.merge(&branch);
        assert!(
            text.contains("running the laptop's task gate"),
            "{gate}: {text}"
        );
        assert!(!text.contains("already passed"), "{gate}: {text}");
    }
    // ⟨TLS-299⟩ The reader's own guard (judge_record), on hand-written records for the
    // merged tree: @SHA@ is the branch's commit (its tree is the merged tree), @TREE@
    // that tree, @OLD@ master's commit before the merge (another tree), @G@ the
    // grammar's HEAD, @O@ origin's URL. Trusted: a laptop task, land's all, gh-ci.
    let when = "2026-12-10T00:00:00+00:00";
    let (g, o) = (f.gsha(), f.origin());
    let forged = |n: usize, record: &str| {
        let old = f.git(&["rev-parse", "master"]);
        let branch = format!("feat-forged-{n}");
        let tree = f.branch(&branch);
        let sha = f.git(&["rev-parse", "HEAD"]);
        let record = record
            .replace("@SHA@", &sha)
            .replace("@TREE@", &tree)
            .replace("@OLD@", &old)
            .replace("@G@", &g)
            .replace("@O@", &o);
        std::fs::create_dir_all(&passed_dir).unwrap();
        std::fs::write(passed_dir.join(&tree), &record).unwrap();
        (tree[..8].to_string(), record, f.merge(&branch))
    };
    let task = format!(
        "task {when} laptop repo=@O@ sha=@SHA@ tree=@TREE@ grammar=@G@ request=task run=r1\n"
    );
    for (n, (record, already)) in [
        (task.clone(), "already passed 'ci-steps task' on the laptop"),
        (
            format!("all {when} land sha=@SHA@ tree=@TREE@ grammar=@G@\n"),
            "already passed 'ci-steps all' in scripts/land",
        ),
        (
            format!("gh-ci {when} run=7 attempt=1 sha=@SHA@ grammar=@G@\n"),
            "already passed GitHub CI (land --gh-ci)",
        ),
        // ⟨TLS-412⟩ The GitHub gate's task (gate.yml).
        (
            format!(
                "gh-gate {when} run=77 attempt=1 sha=@SHA@ tree=@TREE@ grammar=@G@ request=task\n"
            ),
            "already passed 'ci-steps task' on GitHub (gate.yml)",
        ),
    ]
    .iter()
    .enumerate()
    {
        let (_, record, text) = forged(n, record);
        assert!(text.contains(already), "the control {record:?}: {text}");
        assert!(
            !text.contains("running the laptop's task gate"),
            "{record:?}: {text}"
        );
    }
    const NONE: &str =
        "it is none of the trusted forms (a laptop task, land's all, gh-ci, gh-gate)";
    let gh_gate =
        format!("gh-gate {when} run=77 attempt=1 sha=@SHA@ tree=@TREE@ grammar=@G@ request=task\n");
    const ONE: &str = "it is not one whole line";
    const MERGED: &str = "its commit or tree is not the merged tree";
    for (n, (record, why)) in [
        // The forms before TLS-299 and the local ones: none counts any more.
        (format!("task {when} laptop\n"), NONE),
        (format!("task {when}\n"), NONE),
        (format!("all {when}\n"), NONE),
        (format!("all {when} laptop+x86\n"), NONE),
        (format!("untimed {when}\n"), NONE),
        (format!("task {when} local run=r1\n"), NONE),
        (task.replace("request=task", "request=untimed"), NONE),
        (task.replace("request=task", "request=run-test"), NONE),
        (task.replace(" laptop ", " land "), NONE),
        // A trusted form for something else.
        (
            task.replace("repo=@O@", "repo=/elsewhere.git"),
            "it names another repository (/elsewhere.git)",
        ),
        (
            task.replace("grammar=@G@", &format!("grammar={}", "c".repeat(40))),
            "its grammar cccccccc is not",
        ),
        (task.replace("sha=@SHA@", "sha=@OLD@"), MERGED),
        (
            task.replace("tree=@TREE@", &format!("tree={}", "d".repeat(40))),
            MERGED,
        ),
        (
            format!("all {when} land sha=@OLD@ tree=@TREE@ grammar=@G@\n"),
            MERGED,
        ),
        (
            format!(
                "all {when} land sha=@SHA@ tree=@TREE@ grammar={}\n",
                "c".repeat(40)
            ),
            "its grammar cccccccc is not",
        ),
        (
            format!("gh-ci {when} run=7 attempt=1 sha=@OLD@ grammar=@G@\n"),
            "its commit is not of the merged tree",
        ),
        // ⟨TLS-299 r1⟩ gh-ci with another grammar.
        (
            format!(
                "gh-ci {when} run=7 attempt=1 sha=@SHA@ grammar={}\n",
                "c".repeat(40)
            ),
            "its grammar cccccccc is not",
        ),
        (format!("gh-ci {when}\n"), NONE),
        // ⟨TLS-412⟩ gh-gate: only a task, of the merged tree, with this grammar.
        (gh_gate.replace("request=task", "request=run-test"), NONE),
        (gh_gate.replace(" run=77", ""), NONE),
        (gh_gate.replace("sha=@SHA@", "sha=@OLD@"), MERGED),
        (
            gh_gate.replace("tree=@TREE@", &format!("tree={}", "d".repeat(40))),
            MERGED,
        ),
        (
            gh_gate.replace("grammar=@G@", &format!("grammar={}", "c".repeat(40))),
            "its grammar cccccccc is not",
        ),
        // Not one whole line.
        (String::new(), ONE),
        (task.trim_end().to_string(), ONE),
        (format!("{task}anything\n"), ONE),
        (format!("{task}\n"), ONE),
    ]
    .iter()
    .enumerate()
    {
        let (tree, record, text) = forged(n + 4, record);
        assert!(
            text.contains(&format!(
                "the gate-passed record for {tree} is not trusted: {why}"
            )),
            "{record:?}: {text}"
        );
        assert!(
            text.contains("running the laptop's task gate"),
            "{record:?}: {text}"
        );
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
    // TLS-297: `task` and `all` queue on the laptop too.
    let flow = f.root.join("flow.jsonl");
    for step in ["test", "untimed", "task", "all"] {
        let _ = std::fs::remove_file(&pids);
        let _ = std::fs::remove_file(&flow);
        let mut child = f
            .command(&["ci-steps", step], &[REMOTE, ("MODE", "queue")])
            .env("QUEUE_PIDS", &pids)
            // ⟨TLS-374 r1⟩ With its flow watcher running: it dies with the group too.
            .env("FLOW_CARD", "TLS-1")
            .env("FLOW_LOG", &flow)
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pgid = child.id();
        // Kill only once the "waiting" line has reached OUR stdout: it passes through
        // remote-gate's `ssh | tee`, so the stub's pid file alone does not order it
        // (TLS-297 landing: a TERM caught `tee` before it forwarded the line).
        let (seen, queued) = std::sync::mpsc::channel();
        let mut stdout = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            use std::io::Read;
            let (mut text, mut buf) = (Vec::new(), [0u8; 4096]);
            let mut told = false;
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 {
                    break;
                }
                text.extend_from_slice(&buf[..n]);
                if !told
                    && String::from_utf8_lossy(&text)
                        .contains("gate-cmd: waiting for the run ahead")
                {
                    told = seen.send(()).is_ok();
                }
            }
            String::from_utf8_lossy(&text).into_owned()
        });
        queued
            .recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("{step}: never queued"));
        let start = Instant::now();
        while !std::fs::read_to_string(&pids).is_ok_and(|p| !p.is_empty()) {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "{step}: no pid kept"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        // ⟨TLS-374 r2, sol P3-1⟩ The watcher saw the queue: its wait is marked before the kill.
        let wait_start = r#""phase":"wait-gate","event":"start""#;
        let start = Instant::now();
        while !std::fs::read_to_string(&flow).is_ok_and(|m| m.contains(wait_start)) {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "{step}: no wait-gate start"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let killed = crate::clean_env::command("kill")
            .args(["-TERM", "--", &format!("-{pgid}")])
            .status()
            .unwrap();
        assert!(killed.success(), "{step}");
        child.wait().unwrap();
        let text = reader.join().unwrap();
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
        // ⟨TLS-374 r2⟩ The attempt was marked, and, stopped by the signal, left open: no
        // end with a made-up rc, and no mark started after the kill.
        let marks = std::fs::read_to_string(&flow).unwrap_or_default();
        assert!(
            marks.contains(r#""phase":"laptop-gate","event":"start""#)
                && marks.contains(wait_start)
                && !marks.contains(r#""event":"end""#),
            "{step}: {marks}"
        );
        // A fallback would start at once; give it a moment to show.
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !f.root.join("local.log").exists(),
            "{step}: a local run started: {text}"
        );
        assert!(!text.contains("running locally"), "{step}: {text}");
        assert!(!text.contains("ci-steps: PASS"), "{step}: {text}");
    }
    // ⟨TLS-394⟩ The same while the push hangs: git and its ssh die with the group too (they
    // held the laptop's push lock until the cap). Break (run 2026-12-22, red as said): the push's
    // `timeout` without --foreground -> red (git, its ssh and timeout are left).
    let _ = std::fs::remove_file(&pids);
    let mut child = f
        .command(&["ci-steps", "test"], &[REMOTE, ("PUSH_HANG", "1")])
        .env("QUEUE_PIDS", &pids)
        .stdout(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let pgid = child.id();
    let start = Instant::now();
    while !std::fs::read_to_string(&pids).is_ok_and(|p| !p.is_empty()) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the push never hung"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let killed = crate::clean_env::command("kill")
        .args(["-TERM", "--", &format!("-{pgid}")])
        .status()
        .unwrap();
    assert!(killed.success());
    child.wait().unwrap();
    let start = Instant::now();
    let mut left = leftovers(pgid);
    while !left.is_empty() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
        left = leftovers(pgid);
    }
    assert!(left.is_empty(), "the push left running: {left:#?}");
    // A fallback would start at once; give it a moment to show.
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !f.root.join("local.log").exists(),
        "a local run started after the kill"
    );
}

/// ⟨TLS-374⟩ With FLOW_CARD set, remote-gate logs its gate run, and its wait in the gate
/// container's queue, to FLOW_LOG; unset, it logs nothing. A log it cannot write
/// changes neither its own exit nor ci-steps' verdict and stamp (the orchestrator's
/// condition: logging never changes a gate's result).
#[test]
fn remote_gate_marks_its_flow_only_with_a_card_and_never_fails_on_it() {
    let f = Fixture::new();
    let log = f.root.join("flow.jsonl");
    let flog = log.to_str().unwrap();
    // (phase, event, rc) per row; every row of one attempt carries one run id of its
    // own (r1: two attempts for one card must not pair with each other's).
    let rows = || -> Vec<(String, String, Option<i64>)> {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let v: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).expect(l))
            .collect();
        let run = v.first().map(|r| r["run_id"].clone());
        for r in &v {
            assert_eq!(r["issue"], "TLS-1", "{r}");
            assert_eq!(r["step"], "lane", "{r}");
            assert_eq!(Some(&r["run_id"]), run.as_ref(), "{text}");
            assert_ne!(r["run_id"], "-", "{r}");
        }
        v.iter()
            .map(|r| {
                (
                    r["phase"].as_str().unwrap().to_string(),
                    r["event"].as_str().unwrap().to_string(),
                    r["rc"].as_i64(),
                )
            })
            .collect()
    };
    let row = |p: &str, e: &str, rc: Option<i64>| (p.to_string(), e.to_string(), rc);

    // No card: no log.
    let r = f.run(&["remote-gate"], &[("MODE", "queued"), ("FLOW_LOG", flog)]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!log.exists(), "logged with no card: {}", r.text);

    // A card, queued, then green: the gate's run around the queue wait.
    let card = ("FLOW_CARD", "TLS-1");
    let r = f.run(
        &["remote-gate"],
        &[("MODE", "queued"), ("FLOW_LOG", flog), card],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(
        rows(),
        [
            row("laptop-gate", "start", None),
            row("wait-gate", "start", None),
            row("wait-gate", "end", None),
            row("laptop-gate", "end", Some(0)),
        ],
        "{}",
        r.text
    );
    // The wait ends when the run starts (the stub is queued for 3 s), not when it ends
    // (2 s later).
    let first_run = std::fs::read_to_string(&log).unwrap();
    let ts: Vec<i64> = first_run
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let t = v["ts"].as_str().unwrap();
            let s = |a: usize| t[a..a + 2].parse::<i64>().unwrap();
            s(11) * 3600 + s(14) * 60 + s(17)
        })
        .collect();
    let gap = |a: usize, b: usize| (ts[b] - ts[a]).rem_euclid(86400);
    assert!(gap(1, 2) >= 2, "wait-gate {ts:?}: {}", r.text);
    assert!(gap(2, 3) >= 1, "wait-gate {ts:?}: {}", r.text);

    // A red run, not queued, and a green ssh with no TESTED line: the gate's end
    // carries remote-gate's own exit (r1: not ssh's), and no wait is marked. The next
    // attempt's run id is not the last one's.
    for (mode, want) in [("fail", 1i64), ("missing", 1)] {
        std::fs::remove_file(&log).unwrap();
        let r = f.run(
            &["remote-gate"],
            &[("MODE", mode), ("FLOW_LOG", flog), card],
        );
        assert_eq!(r.code.map(i64::from), Some(want), "{mode}: {}", r.text);
        assert_eq!(
            rows(),
            [
                row("laptop-gate", "start", None),
                row("laptop-gate", "end", Some(want))
            ],
            "{mode}: {}",
            r.text
        );
        let id = |t: &str| {
            serde_json::from_str::<serde_json::Value>(t.lines().next().unwrap()).unwrap()["run_id"]
                .clone()
        };
        assert_ne!(
            id(&std::fs::read_to_string(&log).unwrap()),
            id(&first_run),
            "{mode}"
        );
    }

    // ⟨r2⟩ The queue's words later in the run's output (a test printing them): no wait.
    std::fs::remove_file(&log).unwrap();
    let r = f.run(
        &["remote-gate"],
        &[("MODE", "echoed"), ("FLOW_LOG", flog), card],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(
        rows(),
        [
            row("laptop-gate", "start", None),
            row("laptop-gate", "end", Some(0))
        ],
        "{}",
        r.text
    );

    // ⟨r2⟩ A child of the run that outlives it, with the fds it inherited (20 s): the
    // run holds no copy of the watcher's pipe, so remote-gate still ends at once.
    let start = std::time::Instant::now();
    let r = f.run(
        &["remote-gate"],
        &[("MODE", "linger"), ("FLOW_LOG", flog), card],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(12),
        "{:?}: {}",
        start.elapsed(),
        r.text
    );

    // A log that cannot be written (a folder; a path under a missing folder; r1: a
    // FIFO, whose open would block; a file in the checkout, which would make its tree
    // unclean): the same exit, verdict and stamp as with no card, green and red; only a
    // warning, and no file in the checkout.
    let fifo = f.root.join("flow.fifo");
    assert!(
        crate::clean_env::command("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let inside = f.repo.join("flow.jsonl");
    let same = |s: &Option<String>| {
        s.as_deref()
            .map(|s| s.split(" run=").next().unwrap().to_string())
    };
    // (Not queued: the stub's queue wait would add 5 s to each of these runs.)
    for mode in ["pass", "fail"] {
        let base = f.run(&["ci-steps", "test"], &[REMOTE, ("MODE", mode)]);
        let rg = f.run(&["remote-gate"], &[("MODE", mode)]);
        for bad in [
            f.root.to_str().unwrap(),
            "/proc/no-such-dir/flow.jsonl",
            fifo.to_str().unwrap(),
            inside.to_str().unwrap(),
        ] {
            let env = [REMOTE, ("MODE", mode), ("FLOW_LOG", bad), card];
            let r = f.run(&["ci-steps", "test"], &env);
            assert_eq!(r.code, base.code, "{mode} {bad}: {}", r.text);
            assert_eq!(
                last_line(&r.text),
                last_line(&base.text),
                "{mode} {bad}: {}",
                r.text
            );
            assert_eq!(
                same(&r.stamp),
                same(&base.stamp),
                "{mode} {bad}: {}",
                r.text
            );
            assert!(
                r.text
                    .contains("remote-gate: flow-mark TLS-1 laptop-gate start failed (ignored"),
                "{mode} {bad}: {}",
                r.text
            );
            assert_eq!(
                f.run(&["remote-gate"], &env[1..]).code,
                rg.code,
                "{mode} {bad}"
            );
            assert!(!inside.exists(), "{mode} {bad}: a log in the checkout");
        }
        assert_eq!(
            base.code,
            Some(if mode == "fail" { 1 } else { 0 }),
            "{}",
            base.text
        );
        assert_eq!(base.stamp.is_some(), mode != "fail", "{}", base.text);
    }

    // ⟨r2, sol P1-1⟩ FLOW_LOG is this run's receipt: no marks at all, and the receipt is
    // its one line, as without a card.
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let rf = f.root.join("receipt");
    let rfs = rf.to_str().unwrap();
    let r = f.run(
        &["remote-gate", "--in-run", &tree, rfs],
        &[("MODE", "testpass"), ("FLOW_LOG", rfs), card],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.text
            .contains("FLOW_LOG is this run's receipt or count file: no flow marks"),
        "{}",
        r.text
    );
    let receipt = std::fs::read_to_string(&rf).unwrap();
    assert_eq!(receipt.lines().count(), 1, "{receipt}");
    assert!(receipt.starts_with("repo="), "{receipt}");

    // ⟨Opus r2 P2-1⟩ FLOW_LOG is this run's step-count file: no marks there either.
    let cf = f.root.join("count");
    let cfs = cf.to_str().unwrap();
    let r = f.run(
        &["remote-gate", "--in-run", &tree, rfs, "task", cfs],
        &[("MODE", "pass"), ("FLOW_LOG", cfs), card],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.text
            .contains("FLOW_LOG is this run's receipt or count file: no flow marks"),
        "{}",
        r.text
    );
    let count = std::fs::read_to_string(&cf).unwrap();
    assert!(!count.contains("laptop-gate"), "{count}");
    assert!(
        count
            .lines()
            .next()
            .is_some_and(|l| l.parse::<u32>().is_ok()),
        "{count}"
    );
}

/// The `=== ci-steps: ... ===` step headers of a run, in order.
fn headers(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| l.starts_with("=== ci-steps: "))
        .collect()
}

impl Fixture {
    /// The gate-passed record of <tree>, if any.
    fn record(&self, tree: &str) -> Option<String> {
        std::fs::read_to_string(self.repo.join(".git/gate-passed").join(tree)).ok()
    }

    /// The real merge-and-push in the scratch repo, with `master` and an `origin`.
    fn with_merge_and_push(&self) {
        crate::git::run(&self.root, &["init", "-q", "--bare", "origin.git"]);
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/merge-and-push"),
            self.repo.join("scripts/merge-and-push"),
        )
        .unwrap();
        // merge-and-push starts `python3 scripts/cdo-speed --warm` in the background.
        std::fs::write(self.repo.join("scripts/cdo-speed"), "pass\n").unwrap();
        // ⟨TLS-330⟩ It asks cdo-gate `--may-publish` on every host: here always yes (the
        // question itself: land_script's and timed_host's tests).
        std::fs::write(self.repo.join("scripts/cdo-gate"), "exit 0\n").unwrap();
        self.git(&["add", "scripts"]);
        self.git(&["commit", "-qm", "merge-and-push"]);
        self.git(&["branch", "master"]);
        // ⟨TLS-299⟩ origin was named at the start (the receipts carry its URL).
        self.git(&["push", "-q", "origin", "master"]);
        // ⟨TLS-299 r1⟩ The operator steps merge-and-push checks: the absolute
        // core.hooksPath, and the checkout on master.
        let hooks = std::fs::canonicalize(&self.repo)
            .unwrap()
            .join("scripts/git-hooks");
        self.git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        self.git(&["switch", "-q", "master"]);
    }

    /// A new branch <name> off the current commit with one new file; its tree.
    fn branch(&self, name: &str) -> String {
        self.git(&["switch", "-q", "-c", name]);
        std::fs::write(self.repo.join(format!("{name}.txt")), "x\n").unwrap();
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", name]);
        self.git(&["rev-parse", "HEAD^{tree}"])
    }

    /// merge-and-push <branch>; its text.
    fn merge(&self, branch: &str) -> String {
        // ⟨TLS-299 r1⟩ merge-and-push runs only on master; it switches nothing.
        self.git(&["switch", "-q", "master"]);
        let tmp = self.root.to_str().unwrap().to_string();
        let r = self.run(&["merge-and-push", branch], &[("TMPDIR", &tmp)]);
        assert_eq!(r.code, Some(0), "{branch}: {}", r.text);
        r.text
    }

    /// ⟨TLS-299⟩ The real pre-commit hook at `scripts/git-hooks/pre-commit` and the
    /// REAL `scripts/check-goldens` (its golden folders made, empty, so its coverage
    /// check holds); committed. Its goldens reach the fixture's cargo stub, whose
    /// `nextest run` writes `ran` to LOCAL_LOG.
    fn with_hook(&self) {
        let hooks = self.repo.join("scripts/git-hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/git-hooks/pre-commit"),
            hooks.join("pre-commit"),
        )
        .unwrap();
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/check-goldens"),
            self.repo.join("scripts/check-goldens"),
        )
        .unwrap();
        crate::gate_scripts::make_golden_dirs(&self.repo);
        self.git(&["add", "scripts"]);
        self.git(&["commit", "-qm", "the hook"]);
    }

    /// ⟨TLS-325⟩ A stand-in cdo-slot (ignored by git): a small container, and another
    /// run's hold for a script whose command line holds HELD_AT; every other call passes.
    fn with_small_hold(&self) {
        let ignored = "tree-sitter-al\nscripts/cdo-slot\n";
        std::fs::write(self.repo.join(".git/info/exclude"), ignored).unwrap();
        exe(
            &self.repo.join("scripts/cdo-slot"),
            r#"[ "$1" = probe ] || exit 0
h=0; case "$(tr '\0' ' ' </proc/$PPID/cmdline)" in *"$HELD_AT"*) h=1 ;; esac
echo "held=$h own=0 timed=0 small=1"; [ $h = 0 ] || echo "held by land (x)""#,
        );
    }

    /// ⟨TLS-299⟩ The hook in <dir> on what is staged there, the stamp left as it is:
    /// (exit, text, whether the real check-goldens ran its goldens). A
    /// `("TREE_SITTER_AL_PATH", "")` in <env> unsets that variable.
    fn hook_in(&self, dir: &Path, env: &[(&str, &str)]) -> (Option<i32>, String, bool) {
        self.script_in(&self.repo.join("scripts/git-hooks/pre-commit"), dir, env)
    }

    /// [`Self::hook_in`] for any script (`scripts/check-goldens` run alone).
    fn script_in(
        &self,
        script: &Path,
        dir: &Path,
        env: &[(&str, &str)],
    ) -> (Option<i32>, String, bool) {
        let log = self.root.join("hook.log");
        let _ = std::fs::remove_file(&log);
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(script)
            .current_dir(dir)
            .env_remove("CHECK_GOLDENS_FORCE")
            .env("PATH", &self.path)
            .env("HOME", &self.root)
            .env("TREE_SITTER_AL_PATH", self.root.join("grammar"))
            .env("CARGO_TARGET_DIR", self.root.join("target"))
            .env("CDO_SLOT_DIR", "/proc/no-slot-here")
            .env("LOCAL_LOG", &log)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for (k, v) in env {
            if *k == "TREE_SITTER_AL_PATH" && v.is_empty() {
                cmd.env_remove(k);
            } else {
                cmd.env(k, v);
            }
        }
        let out = cmd.output().expect("spawn the hook");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let ran = std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .any(|l| l == "ran");
        (out.status.code(), text, ran)
    }

    fn hook(&self, env: &[(&str, &str)]) -> (Option<i32>, String, bool) {
        self.hook_in(&self.repo, env)
    }
}

/// ⟨TLS-297⟩ `ci-steps task` under ALSEM_REMOTE_GATE=1: one `run-task task <sha>
/// <grammar>`, nothing run here, the verdict names the laptop, and (TLS-299) the
/// record is the laptop `task` record built from the receipt, for that clean tree
/// only. The laptop's PASS line must be `ci-steps: PASS (<m> steps)` with <m>
/// server1's own count. A fallback runs every step here and records nothing (its
/// gate-local diagnostic only). merge-and-push takes the laptop record for exactly
/// that tree.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls297/proofs.md.
#[test]
fn task_runs_whole_on_the_laptop_and_records_its_tree() {
    let f = Fixture::new();
    let sha = f.git(&["rev-parse", "HEAD"]);
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let grammar_sha = text(crate::git::run(
        &f.root.join("grammar"),
        &["rev-parse", "HEAD"],
    ));
    let r = f.run(&["ci-steps", "task"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.ssh
            .contains(&format!("=4 {HOST} run-task task {sha} {grammar_sha}")),
        "{}",
        r.ssh
    );
    assert_eq!(r.ssh.lines().filter(|l| l.starts_with("run-")).count(), 1);
    // The one header here, then the laptop's own (streamed through).
    let task_steps = [
        "fmt",
        "clippy-dev",
        "gen-syntax",
        "locale",
        "gate-env",
        "gate-inert",
        "test",
    ];
    let mut want = vec!["=== ci-steps: task, on the laptop ===".to_string()];
    want.extend(task_steps.iter().map(|s| format!("=== ci-steps: {s} ===")));
    assert_eq!(headers(&r.text), want, "{}", r.text);
    assert!(!r.local, "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (on the laptop, 7 steps)",
        "{}",
        r.text
    );
    // ⟨r1, TLS-299⟩ The record says where it ran, and carries the receipt.
    let rec = f.record(&tree).expect("a record");
    let origin = f.origin();
    let tail = format!(
        " laptop repo={origin} sha={sha} tree={tree} grammar={grammar_sha} request=task run="
    );
    assert!(
        rec.starts_with("task ") && rec.contains(&tail) && rec.ends_with('\n'),
        "{rec:?}"
    );
    assert!(
        r.stamp.as_deref().is_some_and(|s| s.starts_with(&format!(
            "{tree} laptop repo={origin} sha={sha} grammar={grammar_sha} request=task run="
        ))),
        "{:?}",
        r.stamp
    );

    // ⟨r1⟩ A laptop that ran task-affected (7 steps too, `PASS (7 steps)`, the right
    // TESTED line): its step headers are not task's: FAILED, no record, no stamp.
    let _ = std::fs::remove_dir_all(f.repo.join(".git/gate-passed"));
    let r = f.run(
        &["ci-steps", "task"],
        &[
            REMOTE,
            (
                "TASK_STEPS",
                "fmt clippy-dev-all gen-syntax locale gate-env gate-inert task-affected-tests",
            ),
        ],
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        last_line(&r.text).starts_with(
            "ci-steps: FAILED (on the laptop: its step headers are not this command's"
        ),
        "{}",
        r.text
    );
    assert!(!r.local && r.stamp.is_none(), "{}", r.text);
    assert_eq!(f.record(&tree), None, "{}", r.text);

    // ⟨r1⟩ 64 (gate-cmd refuses the request): FAILED, no fallback, no record, and the
    // line says what to do.
    let r = f.run(&["ci-steps", "task"], &[REMOTE, ("MODE", "refused")]);
    assert_eq!(r.code, Some(64), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: FAILED (on the laptop: exit 64)",
        "{}",
        r.text
    );
    assert!(
        r.text.contains("gate-cmd refused 'run-task task ")
            && r.text
                .contains("or unset ALSEM_REMOTE_GATE to run it on server1"),
        "{}",
        r.text
    );
    assert!(!r.local && r.stamp.is_none(), "{}", r.text);
    assert_eq!(f.record(&tree), None, "{}", r.text);

    // Another count, and another command's PASS line: FAILED, no record, no stamp,
    // no fallback.
    for (verdict, why) in [
        (
            "ci-steps: PASS (6 steps)",
            "ci-steps: FAILED (on the laptop: its PASS line counts '6' steps, not 7)",
        ),
        (
            "ci-steps: PASS (untimed, 7 steps)",
            "the line before TESTED is not 'ci-steps: PASS (<m> steps)'",
        ),
    ] {
        let _ = std::fs::remove_dir_all(f.repo.join(".git/gate-passed"));
        let r = f.run(&["ci-steps", "task"], &[REMOTE, ("TASK_VERDICT", verdict)]);
        assert_eq!(r.code, Some(1), "{verdict}: {}", r.text);
        assert!(r.text.contains(why), "{verdict}: {}", r.text);
        assert!(
            last_line(&r.text).starts_with("ci-steps: FAILED (on the laptop"),
            "{}",
            r.text
        );
        assert!(!r.local && r.stamp.is_none(), "{verdict}: {}", r.text);
        assert_eq!(f.record(&tree), None, "{verdict}: {}", r.text);
    }

    // 75: every step here, the local verdict; ⟨TLS-299⟩ no record, a diagnostic.
    let r = f.run(&["ci-steps", "task"], &[REMOTE, ("MODE", "busy")]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.text.contains("laptop unavailable (rc 75)"), "{}", r.text);
    assert_eq!(headers(&r.text).len(), 8, "{}", r.text);
    assert!(r.local, "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (7 steps)", "{}", r.text);
    assert_eq!(f.record(&tree), None, "{}", r.text);
    assert_eq!(r.stamp, None, "{}", r.text);
    assert!(f.gate_local(&tree).is_some(), "{}", r.text);

    // A staged change: the laptop passes the claimed tree (stamped), but no record:
    // that tree is not HEAD's, and a record names only a clean tree.
    std::fs::write(f.repo.join("staged.txt"), "s\n").unwrap();
    f.git(&["add", "staged.txt"]);
    let staged_tree = f.git(&["write-tree"]);
    let r = f.run(&["ci-steps", "task"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.stamp
            .as_deref()
            .is_some_and(|s| s.starts_with(&format!("{staged_tree} laptop "))),
        "{:?}",
        r.stamp
    );
    assert_eq!(f.record(&staged_tree), None, "{}", r.text);
    f.git(&["rm", "-q", "--cached", "staged.txt"]);
    std::fs::remove_file(f.repo.join("staged.txt")).unwrap();

    // merge-and-push trusts the remote task record of exactly the merged tree.
    f.with_merge_and_push();
    let t = f.branch("feat-task");
    let r = f.run(&["ci-steps", "task"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(f.record(&t).is_some(), "{}", r.text);
    let text = f.merge("feat-task");
    assert!(
        text.contains("already passed 'ci-steps task' on the laptop"),
        "{text}"
    );
    assert!(!text.contains("running the laptop's task gate"), "{text}");
}

/// ⟨TLS-297⟩ `ci-steps all` under ALSEM_REMOTE_GATE=1: the laptop runs `untimed`,
/// then this host runs only clippy-windows, build and perf-bounds, on the same tree.
/// ⟨TLS-299⟩ It never writes a gate-passed record; a whole pass stamps from the
/// laptop's `untimed` receipt, and merge-and-push runs the laptop's task gate on its
/// merge commit: (a) a failed perf-bounds here stamps nothing; (b) an x86 step run on
/// another tree (B during clippy-windows, A again by the build) stamps nothing; a
/// laptop failure runs no x86 step; a fallback runs every step here.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls297/proofs.md.
#[test]
fn all_is_the_laptops_untimed_plus_the_x86_steps_here_on_one_tree() {
    let f = Fixture::new();
    f.with_merge_and_push();
    let x86 = [
        "=== ci-steps: untimed, on the laptop ===",
        "=== ci-steps: clippy-windows (here, x86) ===",
        "=== ci-steps: build (here, x86) ===",
        "=== ci-steps: perf-bounds (here, x86) ===",
    ];

    // Both parts pass: one `run-task untimed`, the x86 steps, the `all` record.
    let t = f.branch("feat-all");
    let r = f.run(&["ci-steps", "all"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(headers(&r.text), x86, "{}", r.text);
    assert!(r.ssh.contains("run-task untimed "), "{}", r.ssh);
    assert_eq!(r.ssh.lines().filter(|l| l.starts_with("run-")).count(), 1);
    assert!(!r.local && r.text.contains("PERF ran"), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (laptop untimed: 8 steps, here: 3 steps)",
        "{}",
        r.text
    );
    // ⟨TLS-299⟩ A split `all` writes no gate-passed record (its x86 steps ran
    // here); its laptop `untimed` receipt stamps the tree. merge-and-push then runs
    // the laptop's task gate on the merge commit itself.
    assert_eq!(f.record(&t), None, "{}", r.text);
    assert!(
        r.stamp.as_deref().is_some_and(
            |s| s.starts_with(&format!("{t} laptop ")) && s.contains(" request=untimed run=")
        ),
        "{:?}",
        r.stamp
    );
    let text = f.merge("feat-all");
    assert!(text.contains("running the laptop's task gate"), "{text}");
    assert!(text.contains("the laptop's task gate passed on"), "{text}");
    assert!(!text.contains("already passed"), "{text}");

    // (a) perf-bounds fails here: no record; merge-and-push runs the laptop's gate.
    let t = f.branch("feat-perf");
    let r = f.run(&["ci-steps", "all"], &[REMOTE, ("PERF_RC", "1")]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: FAILED (laptop untimed: 8 steps, here: 1 of 3 steps: perf-bounds)",
        "{}",
        r.text
    );
    assert_eq!(f.record(&t), None, "{}", r.text);
    assert_eq!(r.stamp, None, "{}", r.text);
    let text = f.merge("feat-perf");
    assert!(text.contains("running the laptop's task gate"), "{text}");
    assert!(!text.contains("already passed"), "{text}");

    // (b) The x86 part on another tree: B during clippy-windows (its --target), A
    // again during the build. Every step passes, the tree ends clean on A, and the
    // claim reading after clippy-windows saw B: no record, no stamp.
    let t = f.branch("feat-aba");
    let r = f.run(
        &["ci-steps", "all"],
        &[
            REMOTE,
            ("EDIT_B_ON", "x86_64-pc-windows-gnu"),
            ("EDIT_A_ON", "build"),
        ],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(f.git(&["status", "--porcelain"]), "", "ends on A");
    assert_eq!(f.record(&t), None, "{}", r.text);
    assert_eq!(r.stamp, None, "{}", r.text);

    // A failure on the laptop: no x86 step, no record.
    let r = f.run(&["ci-steps", "all"], &[REMOTE, ("MODE", "fail")]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: FAILED (the laptop's untimed: exit 1)",
        "{}",
        r.text
    );
    assert_eq!(headers(&r.text), x86[..1], "{}", r.text);
    assert_eq!(f.record(&t), None, "{}", r.text);

    // 75: `all` whole here (the test step too), its own verdict; ⟨TLS-299⟩ only a
    // diagnostic.
    let r = f.run(&["ci-steps", "all"], &[REMOTE, ("MODE", "busy")]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.local && r.text.contains("PERF ran"), "{}", r.text);
    assert_eq!(headers(&r.text).len(), 11, "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (10 steps)",
        "{}",
        r.text
    );
    assert_eq!(f.record(&t), None, "{}", r.text);
    assert!(f.gate_local(&t).is_some_and(|s| s.starts_with("all ")));

    // ⟨TLS-299 r2⟩ land's handoff: a local `all` pass writes CI_STEPS_RESULT with
    // land's token and the tree; a `task` pass, or no token, writes nothing there.
    let result = f.root.join("ci-result");
    let token = "ab".repeat(16);
    for (step, tok, writes) in [
        ("all", token.as_str(), true),
        ("task", token.as_str(), false),
        ("all", "", false),
    ] {
        std::fs::write(&result, "").unwrap();
        let r = f.run(
            &["ci-steps", step],
            &[
                ("CI_STEPS_RESULT", result.to_str().unwrap()),
                ("CI_STEPS_TOKEN", tok),
            ],
        );
        assert_eq!(r.code, Some(0), "{step}: {}", r.text);
        let got = std::fs::read_to_string(&result).unwrap();
        if writes {
            assert!(
                got.starts_with("all ")
                    && got.contains(&format!(" local tree={t} token={token} run="))
                    && got.ends_with('\n')
                    && got.lines().count() == 1,
                "{got:?}"
            );
        } else {
            assert_eq!(got, "", "{step} {tok:?}");
        }
    }
    // ⟨TLS-299 fix check⟩ A hidden entry (an edit git cannot see): the `all` pass
    // writes no handoff either, so the write stays below finish's hidden-entry return.
    f.git(&["update-index", "--assume-unchanged", "file.txt"]);
    std::fs::write(f.repo.join("file.txt"), "edited on disk\n").unwrap();
    std::fs::write(&result, "").unwrap();
    let r = f.run(
        &["ci-steps", "all"],
        &[
            ("CI_STEPS_RESULT", result.to_str().unwrap()),
            ("CI_STEPS_TOKEN", token.as_str()),
        ],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.text
            .contains("this pass writes no gate-passed record and no tree stamp"),
        "{}",
        r.text
    );
    assert_eq!(std::fs::read_to_string(&result).unwrap(), "", "{}", r.text);
}

/// ⟨TLS-291 item 1, in TLS-297⟩ A-B-A: a local `task` starts on A, the tree is B
/// before the test step (clippy-dev writes it), and A again while the tests run
/// (`cargo nextest run --workspace`, after the step's first tree reading).
/// Every step passes and the tree ends clean on A, but the test step saw B, so the
/// run's claim is gone: no gate-passed record (and no stamp). The control, with no
/// switch, records.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls297/proofs.md.
#[test]
fn an_a_b_a_switch_records_nothing() {
    let f = Fixture::new();
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let r = f.run(
        &["ci-steps", "task"],
        &[("EDIT_B_ON", "clippy"), ("EDIT_A_ON", "--workspace")],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (7 steps)", "{}", r.text);
    assert_eq!(f.git(&["status", "--porcelain"]), "", "ends on A");
    assert_eq!(f.record(&tree), None, "{}", r.text);
    assert_eq!(r.stamp, None, "{}", r.text);
    assert_eq!(f.gate_local(&tree), None, "{}", r.text);
    // ⟨TLS-299⟩ The control: a local pass writes its diagnostic only.
    let r = f.run(&["ci-steps", "task"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(f.gate_local(&tree).is_some(), "the control: {}", r.text);
    assert_eq!(f.record(&tree), None, "{}", r.text);
}

/// ⟨TLS-299 r1⟩ ci-steps takes a green laptop run's receipt only for its own request
/// and the tree it claimed: a receipt naming another request (`task` for a `test`
/// run) or another tree writes no stamp, and says why. The control stamps.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn a_receipt_for_another_request_or_tree_stamps_nothing() {
    let f = Fixture::new();
    let scripts = f.repo.join("scripts");
    std::fs::copy(
        scripts.join("remote-gate"),
        scripts.join("remote-gate.real"),
    )
    .unwrap();
    exe(
        &scripts.join("remote-gate"),
        // ci-steps puts `--stage <name>` first: past it, $3 is the receipt.
        r#"bash "$(dirname "$0")/remote-gate.real" "$@"; rc=$?
while [ $# -gt 0 ] && [ "$1" != --in-run ]; do shift; done
if [ "$rc" = 0 ] && [ -n "${FORGE_FROM:-}" ]; then r=$(cat "$3"); printf '%s\n' "${r/"$FORGE_FROM"/"$FORGE_TO"}" > "$3"; fi
exit "$rc""#,
    );
    // The control first: it stamps, and its stamp names the tree the receipt carries.
    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    let stamp = r.stamp.unwrap_or_else(|| panic!("the control: {}", r.text));
    let tree = stamp.split_whitespace().next().unwrap().to_string();
    let (real, other) = (format!("tree={tree}"), format!("tree={}", "0".repeat(40)));
    for (from, to) in [
        ("request=run-test", "request=task"),
        (real.as_str(), other.as_str()),
    ] {
        let r = f.run(
            &["ci-steps", "test"],
            &[REMOTE, ("FORGE_FROM", from), ("FORGE_TO", to)],
        );
        assert_eq!(r.code, Some(0), "{from}: {}", r.text);
        assert_eq!(r.stamp, None, "{from}: {}", r.text);
        assert!(
            r.text
                .contains("its receipt is not remote-gate's for 'run-test'"),
            "{from}: {}",
            r.text
        );
    }
}

/// ⟨TLS-299 r1⟩ An A-B-A wholly inside ONE local step after a fallback (the laptop
/// busy, 75, or the connection lost, 255): the test step's `nextest run` writes B
/// and then A again, so both its tree readings see A and the run passes. A local run
/// cannot see that, which is why it is never trusted: no stamp, no record (its
/// gate-local diagnostic only), and the hook runs the goldens.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn an_a_b_a_inside_one_local_step_is_never_trusted() {
    for mode in ["busy", "drop"] {
        let f = Fixture::new();
        f.with_hook();
        // A change the hook gates (under src/), staged as TB1 does.
        std::fs::create_dir_all(f.repo.join("src")).unwrap();
        std::fs::write(f.repo.join("src/x.txt"), "x\n").unwrap();
        f.git(&["add", "src/x.txt"]);
        let tree = f.git(&["write-tree"]);
        // ⟨TLS-299 r2⟩ The stub logs "saw B" only when the file read B and git saw it
        // changed, before it writes A back: the B really happened.
        let aba = f.root.join("local.log.aba");
        let r = f.run(
            &["ci-steps", "test"],
            &[
                REMOTE,
                ("MODE", mode),
                ("EDIT_B_ON", "--workspace"),
                ("EDIT_A_ON", "--workspace"),
            ],
        );
        assert_eq!(r.code, Some(0), "{mode}: {}", r.text);
        assert!(r.local, "{mode}: no fallback: {}", r.text);
        // (The test step's `nextest run --workspace` and its `test --workspace --doc`
        // each do one B-then-A.)
        let seen = std::fs::read_to_string(&aba).unwrap_or_default();
        assert!(
            !seen.is_empty() && seen.lines().all(|l| l == "saw B"),
            "{mode}: B was never seen ({seen:?}): {}",
            r.text
        );
        std::fs::remove_file(&aba).unwrap();
        assert_eq!(f.git(&["diff", "--name-only"]), "", "{mode}: ends on A");
        assert_eq!(r.stamp, None, "{mode}: {}", r.text);
        assert_eq!(f.record(&tree), None, "{mode}: {}", r.text);
        assert!(f.gate_local(&tree).is_some(), "{mode}: {}", r.text);
        let (code, said, ran) = f.hook(&[]);
        assert_eq!(code, Some(0), "{mode}: {said}");
        assert!(ran, "{mode}: the goldens were skipped: {said}");
    }
}

/// ⟨TLS-291 item 2, in TLS-297; r1⟩ An assume-unchanged or skip-worktree entry, in the
/// checkout (seen from its top, even when the run starts in a subfolder) or in the
/// grammar clone, hides its file's edits from git: the laptop could pass a tree that
/// is not on disk. The run says why and runs locally, sending nothing; and since git
/// cannot see the file edited on disk here, its pass writes no gate-passed record and
/// no tree stamp (status and tree-stamp still name HEAD's tree).
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls297/proofs.md.
#[test]
fn a_hidden_entry_runs_locally() {
    let grammar_file = "src/node-types.json";
    for (in_grammar, flag, from_sub) in [
        (false, "--assume-unchanged", false),
        (false, "--skip-worktree", false),
        (true, "--assume-unchanged", false),
        (true, "--skip-worktree", false),
        (false, "--assume-unchanged", true),
    ] {
        let f = Fixture::new();
        let sub = f.repo.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("x.txt"), "x\n").unwrap();
        f.git(&["add", "sub"]);
        f.git(&["commit", "-qm", "sub"]);
        let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
        let (dir, file) = if in_grammar {
            (f.root.join("grammar"), grammar_file)
        } else {
            (f.repo.clone(), "file.txt")
        };
        crate::git::run(&dir, &["update-index", flag, file]);
        // An edit git cannot see: the disk is not HEAD's tree.
        std::fs::write(dir.join(file), "edited on disk\n").unwrap();
        let case = format!("{flag} {file} from_sub={from_sub}");
        let r = f.run_in(
            if from_sub { &sub } else { &f.repo },
            &["ci-steps", "task"],
            &[REMOTE],
        );
        assert_eq!(r.code, Some(0), "{case}: {}", r.text);
        assert!(
            r.text.contains(&format!(
                "has an assume-unchanged or skip-worktree entry ({file})"
            )) && r.text.contains("running locally"),
            "{case}: {}",
            r.text
        );
        assert!(r.local && r.ssh.is_empty(), "{case}: {}", r.text);
        assert!(f.bare_refs().is_empty(), "{case}");
        assert_eq!(last_line(&r.text), "ci-steps: PASS (7 steps)", "{case}");
        assert!(
            r.text
                .contains("this pass writes no gate-passed record and no tree stamp"),
            "{case}: {}",
            r.text
        );
        assert_eq!(f.record(&tree), None, "{case}: {}", r.text);
        assert_eq!(r.stamp, None, "{case}: {}", r.text);
    }
}

/// ⟨TLS-297 r1⟩ The gate-passed record is published only after its second claim
/// read: a `date` stub (record_gate_pass calls `date -Iseconds` between the first
/// read and the write) removes the claim, as a failing peer run in the checkout
/// would. No record, and no temporary file left. The control, with the claim kept,
/// records.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls297/proofs.md.
#[test]
fn a_claim_dropped_before_publication_records_nothing() {
    let f = Fixture::new();
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let stubs = f.root.join("date-bin");
    std::fs::create_dir_all(&stubs).unwrap();
    exe(
        &stubs.join("date"),
        &format!(
            // ⟨r2⟩ Only on record_gate_pass's own call (`date -Iseconds`): a `date`
            // call added earlier in ci-steps cannot drop it before the first read.
            r#"[ -z "${{DROP_CLAIM:-}}" ] || [ "$*" != -Iseconds ] || rm -f "$DROP_CLAIM"; exec {:?} "$@""#,
            real("date")
        ),
    );
    let path = format!("{}:{}", stubs.display(), f.path);
    let claim = f.repo.join(".git/gate-stamp.run");
    // ⟨TLS-299⟩ On the laptop: only its receipt records.
    let r = f.run(
        &["ci-steps", "task"],
        &[
            REMOTE,
            ("PATH", &path),
            ("DROP_CLAIM", claim.to_str().unwrap()),
        ],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(f.record(&tree), None, "{}", r.text);
    let left: Vec<_> = std::fs::read_dir(f.repo.join(".git/gate-passed"))
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "left behind: {left:?}");
    let r = f.run(&["ci-steps", "task"], &[REMOTE, ("PATH", &path)]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(f.record(&tree).is_some(), "the control: {}", r.text);
}

/// ⟨TLS-297 r2⟩ A hidden entry seen at any claim reading drops the claim: the test
/// step's cargo stub clears the assume-unchanged flag and restores HEAD's copy during
/// `nextest run`, so at the end nothing is hidden and the tree is clean. The run's
/// tests saw the edited copy, so no record and no stamp, on the fallback and on a plain
/// local run alike.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls297/proofs.md.
#[test]
fn a_hidden_entry_cleared_mid_run_records_nothing() {
    for remote in [true, false] {
        let f = Fixture::new();
        let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
        let file = f.repo.join("file.txt");
        f.git(&["update-index", "--assume-unchanged", "file.txt"]);
        std::fs::write(&file, "edited on disk\n").unwrap();
        let unhide = ("UNHIDE_FILE", file.to_str().unwrap());
        let env: &[(&str, &str)] = if remote { &[REMOTE, unhide] } else { &[unhide] };
        let r = f.run(&["ci-steps", "task"], env);
        let case = format!("remote={remote}");
        assert_eq!(r.code, Some(0), "{case}: {}", r.text);
        assert_eq!(last_line(&r.text), "ci-steps: PASS (7 steps)", "{case}");
        assert_eq!(
            f.git(&["ls-files", "-v", "file.txt"]),
            "H file.txt",
            "{case}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n", "{case}");
        assert_eq!(f.record(&tree), None, "{case}: {}", r.text);
        assert_eq!(r.stamp, None, "{case}: {}", r.text);
    }
}

/// ⟨TLS-297 r3⟩ The fallback for a hidden entry drops the claim at once: here the
/// flag is cleared and HEAD's copy restored during `cargo clippy` (clippy-dev, a step
/// before the test step), so the test step's readings see a clean, unhidden tree.
/// Earlier steps ran on the hidden copy, so still no record and no stamp.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls297/proofs.md.
#[test]
fn a_hidden_entry_cleared_before_the_test_step_records_nothing() {
    let f = Fixture::new();
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let file = f.repo.join("file.txt");
    f.git(&["update-index", "--assume-unchanged", "file.txt"]);
    std::fs::write(&file, "edited on disk\n").unwrap();
    let r = f.run(
        &["ci-steps", "task"],
        &[
            REMOTE,
            ("UNHIDE_FILE", file.to_str().unwrap()),
            ("UNHIDE_ON", "clippy"),
        ],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.text.contains("running locally"), "{}", r.text);
    assert_eq!(last_line(&r.text), "ci-steps: PASS (7 steps)");
    assert_eq!(f.git(&["ls-files", "-v", "file.txt"]), "H file.txt");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n");
    assert_eq!(f.record(&tree), None, "{}", r.text);
    assert_eq!(r.stamp, None, "{}", r.text);
}

/// ⟨TLS-298⟩ Another process holding cdo-speed's build lock (`flock -o`, so only
/// `flock` itself holds it; killing it releases it) running `script`; returned once
/// the lock is seen held. Its `Reap` kills and waits on it when dropped, also on a panic.
/// ⟨TLS-400⟩ In a process group of its own (`owned`), so that drop kills `script`'s
/// shell and its children too: without one, `Reap` killed `flock` alone and the `sh -c`
/// (a `sleep`, a `timeout ... until` loop) kept the test's output (nextest's LEAK).
fn hold_build_lock(lock: &Path, script: &str) -> crate::cdo_slot::Reap {
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let child = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(
            std::process::Command::new("flock")
                .arg("-o")
                .arg(lock)
                .args(["-c", script]),
        )
        .spawn()
        .expect("spawn flock"),
    );
    for _ in 0..400 {
        let free = std::process::Command::new("flock")
            .arg("-n")
            .arg(lock)
            .arg("true")
            .status()
            .unwrap()
            .success();
        if !free {
            return child;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("the holder never took {}", lock.display());
}

fn end(holder: crate::cdo_slot::Reap) {
    drop(holder);
}

/// ⟨TLS-298⟩ `ci-steps build` runs cargo only while it holds cdo-speed's build lock
/// in its target folder and never passes the lock to cargo. A holder makes it wait (one
/// line says why; the holder lets go only after that line) and cargo starts only after
/// the holder let go. The wait is bounded and fails closed: past
/// CI_STEPS_BUILD_LOCK_WAIT_S, or with a lock it cannot open, the step fails and runs
/// no cargo build.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls298/proofs.md.
#[test]
fn gate_build_holds_cdo_speeds_build_lock() {
    let f = Fixture::new();
    let target = f.root.join("target");
    let (lock, log) = (
        target.join(".cdo-speed-build.lock"),
        f.root.join("build.log"),
    );
    let read_log = || std::fs::read_to_string(&log).unwrap_or_default();
    let env = |extra: &[(&'static str, String)]| {
        let mut v = vec![
            ("LOCK_DIR", target.display().to_string()),
            ("BUILD_LOG", log.display().to_string()),
        ];
        v.extend_from_slice(extra);
        v
    };
    let run = |extra: &[(&'static str, String)]| {
        let _ = std::fs::remove_file(&log);
        let e = env(extra);
        let e: Vec<(&str, &str)> = e.iter().map(|(k, v)| (*k, v.as_str())).collect();
        f.run(&["ci-steps", "build"], &e)
    };

    // A failed build: the step fails.
    std::fs::create_dir_all(&target).unwrap();
    let r = run(&[("BUILD_RC", "1".into())]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        read_log().starts_with("cargo build "),
        "precondition: cargo ran"
    );

    // Free: cargo runs under the lock, without its descriptor.
    // ⟨TLS-308⟩ A use pin: an empty rlib planted in the gate's profile is gone
    // (the folder was reset by target_heal) before this cargo ran.
    let planted = target.join("release-fast/deps/libz-1.rlib");
    std::fs::create_dir_all(planted.parent().unwrap()).unwrap();
    std::fs::write(&planted, b"").unwrap();
    let r = run(&[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        !planted.exists(),
        "ci-steps build ran on an empty output: {}",
        r.text
    );
    let l = read_log();
    assert!(l.starts_with("cargo build "), "{l}");
    assert!(l.contains("lock-held"), "cargo ran without the lock: {l}");
    assert!(!l.contains("fd-inherited"), "cargo got the lock: {l}");
    assert!(!r.text.contains("waiting for"), "{}", r.text);

    // Held: it waits and says why; the holder lets go only once that line is out
    // (r1, sol 7: no race with a sleep), and cargo starts after that.
    let (released, go, out) = (
        f.root.join("released"),
        f.root.join("go"),
        f.root.join("held.out"),
    );
    let holder = hold_build_lock(
        &lock,
        &format!(
            "timeout 120 sh -c 'until [ -e \"$0\" ]; do sleep 0.05; done' '{}'; date +%s%N > '{}'",
            go.display(),
            released.display()
        ),
    );
    let _ = std::fs::remove_file(&log);
    let e = env(&[]);
    let e: Vec<(&str, &str)> = e.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let mut child = f
        .command(&["ci-steps", "build"], &e)
        .stdout(std::fs::File::create(&out).unwrap())
        .spawn()
        .expect("spawn ci-steps build");
    let wait_line = format!(
        "ci-steps: waiting for cdo-speed's build lock in {}",
        target.display()
    );
    let seen = (0..2400).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::read_to_string(&out).is_ok_and(|t| t.contains(&wait_line))
    });
    std::fs::write(&go, "").unwrap();
    let status = child.wait().unwrap();
    end(holder);
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(seen, "no wait line: {text}");
    assert_eq!(status.code(), Some(0), "{text}");
    let l = read_log();
    let start: u128 = l.lines().next().unwrap()["cargo build ".len()..]
        .parse()
        .unwrap();
    let let_go: u128 = std::fs::read_to_string(&released)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        start > let_go,
        "cargo started before the holder let go: {l}"
    );

    // Not free within the bound: FAILED, no cargo build.
    let holder = hold_build_lock(&lock, "sleep 30");
    let r = run(&[("CI_STEPS_BUILD_LOCK_WAIT_S", "1".into())]);
    end(holder);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text
            .contains("was not taken within 1 s (or flock failed): not building"),
        "{}",
        r.text
    );
    assert_eq!(read_log(), "", "cargo ran without the lock");

    // A lock that cannot be opened (a folder): FAILED, no cargo build.
    let other = f.root.join("other-target");
    std::fs::create_dir_all(other.join(".cdo-speed-build.lock")).unwrap();
    let r = run(&[("CARGO_TARGET_DIR", other.display().to_string())]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text.contains("cannot be opened: not building"),
        "{}",
        r.text
    );
    assert_eq!(read_log(), "", "cargo ran without the lock");
}

/// ⟨TLS-298⟩ `perf-bounds` holds the lock for its `cargo test --no-run` and has let
/// it go before its timing (the timed slot acquire and the test binary): a cdo-speed
/// parked on the lock would otherwise build inside the timing, or keep it waiting.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls298/proofs.md.
#[test]
fn perf_bounds_releases_the_build_lock_before_its_timing() {
    let f = Fixture::new();
    let target = f.root.join("target");
    let log = f.root.join("build.log");
    let out = f
        .command(
            &["ci-steps", "perf-bounds"],
            &[
                ("LOCK_DIR", target.to_str().unwrap()),
                ("BUILD_LOG", log.to_str().unwrap()),
                (
                    "NO_RUN_EXE",
                    f.root.join("perf-bounds-bin").to_str().unwrap(),
                ),
            ],
        )
        .env_remove("CI_STEPS_PERF_BOUNDS_BIN")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(0), "{text}");
    let l = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(l.starts_with("cargo test "), "{l}");
    assert!(
        l.contains("lock-held"),
        "--no-run ran without the lock: {l}"
    );
    assert!(!l.contains("fd-inherited"), "{l}");
    assert!(
        text.contains("PERF lock-free"),
        "the timing ran under the lock: {text}"
    );
}

/// ⟨TLS-316⟩ perf-bounds refuses when it cannot read the built test binary's key
/// (`target_heal.py stat` fails): exit 1 there, and the live binary is never timed.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_refuses_when_its_stat_fails() {
    let f = Fixture::new();
    exe(
        &f.root.join("bin/python3"),
        &format!(
            r#"[ "$2" = stat ] && exit 4; exec {:?} "$@""#,
            real("python3")
        ),
    );
    let out = f
        .command(
            &["ci-steps", "perf-bounds"],
            &[(
                "NO_RUN_EXE",
                f.root.join("perf-bounds-bin").to_str().unwrap(),
            )],
        )
        .env_remove("CI_STEPS_PERF_BOUNDS_BIN")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("no private copy of the test binary: timed nothing"),
        "{text}"
    );
    assert!(!text.contains("PERF ran"), "{text}");
    // It stops there, not at a later check that happens to fail too.
    assert!(!text.contains("the test binary was not built"), "{text}");
}

/// ⟨TLS-316⟩ A perf-bounds step killed during its timing (SIGKILL: no cleanup runs)
/// leaves its private snapshot folder. The next steps keep it while the step or its
/// orphaned test binary lives (they hold its lock), then remove it, never under the
/// build lock. A folder without a lock file (a step killed while making or removing it)
/// goes at the next step. A symlink and a name of another shape always stay.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_collects_a_killed_runs_snapshot() {
    use crate::cdo_slot::{Reap, owned};
    use crate::gate_scripts::{ends_within, lock_free, until};
    let f = Fixture::new();
    let (tmp, bin, started, go, removals) = (
        f.root.join("tmp"),
        f.root.join("blocking-bin"),
        f.root.join("started"),
        f.root.join("go"),
        f.root.join("removals.log"),
    );
    exe(
        &bin,
        r#"if [ "$1" = --list ]; then case " $* " in *" --ignored "*) ;; *) echo "release_checks::t0: test" ;; esac; exit 0; fi
[ -z "${BLOCK:-}" ] || { : > "$BLOCK"; timeout 300 sh -c 'until [ -e "$0" ]; do sleep 0.05; done' "$BLOCK_GO"; }"#,
    );
    // Each removal of a snapshot folder: was the build lock held, or inherited?
    exe(
        &f.root.join("bin/rm"),
        &format!(
            r#"case " $* " in *alsem-perf-bounds.*)
lock="$CARGO_TARGET_DIR/.cdo-speed-build.lock"
if [ ! -e "$lock" ] || flock -n "$lock" true; then echo free; else echo held; fi >> {removals:?}
ls -l /proc/$$/fd | grep -q cdo-speed-build.lock && echo inherited >> {removals:?} ;;
esac; exec {:?} "$@""#,
            real("rm")
        ),
    );
    let folders = || -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&tmp)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("alsem-perf-bounds."))
            .collect();
        v.sort();
        v
    };
    let step = |env: &[(&str, &str)], log: &str| {
        let mut all = vec![("NO_RUN_EXE", bin.to_str().unwrap())];
        all.extend_from_slice(env);
        let mut cmd = f.command(&["ci-steps", "perf-bounds"], &all);
        cmd.env_remove("CI_STEPS_PERF_BOUNDS_BIN")
            .stdout(std::fs::File::create(f.root.join(log)).unwrap());
        Reap(owned(&mut cmd).spawn().unwrap())
    };
    let whole_step = |what: &str| {
        let code = ends_within(&mut step(&[], "step.log"), 120, "the step never ended");
        let text = std::fs::read_to_string(f.root.join("step.log")).unwrap();
        assert_eq!(code, Some(0), "{what}: {text}");
    };

    let mut first = step(
        &[
            ("BLOCK", started.to_str().unwrap()),
            ("BLOCK_GO", go.to_str().unwrap()),
        ],
        "first.log",
    );
    until(60, "the timing never started", || started.exists());
    let left = folders();
    assert_eq!(left.len(), 1, "precondition: the first step's folder");
    let lock = tmp.join(&left[0]).join("lock");
    assert!(!lock_free(&lock), "precondition: its lock is held");

    // Both with a free lock file, so only the name or the link keeps them.
    let (link, other) = ("alsem-perf-bounds.symlnk", "alsem-perf-bounds.notes");
    let no_lock = tmp.join("alsem-perf-bounds.nolock");
    let elsewhere = f.root.join("elsewhere");
    for d in [&elsewhere, &tmp.join(other), &no_lock] {
        std::fs::create_dir(d).unwrap();
    }
    std::fs::write(no_lock.join("perf_bounds"), "").unwrap();
    for d in [&elsewhere, &tmp.join(other)] {
        std::fs::write(d.join("lock"), "").unwrap();
    }
    std::os::unix::fs::symlink(&elsewhere, tmp.join(link)).unwrap();
    let mut planted = vec![link.to_string(), other.into()];
    planted.sort();
    let mut all = planted.clone();
    all.extend(left);
    all.sort();

    whole_step("beside the live step");
    assert_eq!(
        folders(),
        all,
        "the live step's folder stays, the one without a lock goes"
    );
    first.kill().unwrap();
    ends_within(&mut first, 30, "the killed step never ended");
    whole_step("beside the orphan");
    assert_eq!(folders(), all, "the orphaned binary's folder");
    std::fs::write(&go, "").unwrap();
    until(30, "the orphan never ended", || lock_free(&lock));
    whole_step("after the orphan");
    assert_eq!(folders(), planted, "the killed step's folder goes");
    assert!(elsewhere.join("lock").exists(), "the link was followed");
    // Each step's own folder (3) and the two swept ones.
    assert_eq!(
        std::fs::read_to_string(&removals).unwrap(),
        "free\n".repeat(5)
    );
}

/// ⟨TLS-316 r2⟩ perf-bounds sweeps old snapshot folders and makes its own under one
/// lock of the spool. While the test holds it, the sweep removes nothing, and later no
/// new folder appears; it is free again before the copy and while the binary runs. When
/// it cannot be opened, the sweep is skipped and the step refuses.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_makes_and_sweeps_folders_under_one_lock() {
    use crate::cdo_slot::{Reap, owned};
    use crate::gate_scripts::{ends_within, lock_free, until};
    let f = Fixture::new();
    let p = |n: &str| f.root.join(n);
    // SAFETY: geteuid only reads this process's user.
    let uid = unsafe { libc::geteuid() };
    let spool = p(&format!("tmp/alsem-perf-bounds-{uid}.lock"));
    let dead = p("tmp/alsem-perf-bounds.deadxx");
    std::fs::create_dir(&dead).unwrap();
    std::fs::write(dead.join("lock"), "").unwrap();
    let pause = |go: &str| {
        format!(
            "timeout 300 sh -c 'until [ -e \"$0\" ]; do sleep 0.05; done' {:?}",
            p(go)
        )
    };
    exe(
        &p("blocking-bin"),
        &format!(
            r#"if [ "$1" = --list ]; then case " $* " in *" --ignored "*) ;; *) echo "release_checks::t0: test" ;; esac; exit 0; fi
: > {:?}; {}"#,
            p("started"),
            pause("bin-go")
        ),
    );
    // The build waits for `cargo-go`: the sweep is past, no folder is made yet.
    std::fs::rename(p("bin/cargo"), p("bin/cargo-stub")).unwrap();
    exe(
        &p("bin/cargo"),
        &format!(
            r#"[[ " $* " == *" --no-run "* ]] && {{ : > {:?}; {}; }}; exec {:?} "$@""#,
            p("building"),
            pause("cargo-go"),
            p("bin/cargo-stub")
        ),
    );
    // Each bounded wait for a lock, logged before it starts.
    exe(
        &p("bin/flock"),
        &format!(
            r#"[ "$1" = -w ] && echo wait >> {:?}; exec {:?} "$@""#,
            p("waits"),
            real("flock")
        ),
    );
    // Whether the spool lock is free as the copy starts.
    exe(
        &p("bin/python3"),
        &format!(
            r#"[ "$2" = snapshot ] && {{ if {:?} -n {spool:?} true; then echo free; else echo held; fi >> {:?}; }}; exec {:?} "$@""#,
            real("flock"),
            p("at-copy"),
            real("python3")
        ),
    );
    let step = || {
        let mut cmd = f.command(
            &["ci-steps", "perf-bounds"],
            &[("NO_RUN_EXE", p("blocking-bin").to_str().unwrap())],
        );
        cmd.env_remove("CI_STEPS_PERF_BOUNDS_BIN")
            .stdout(std::fs::File::create(p("step.log")).unwrap());
        Reap(owned(&mut cmd).spawn().unwrap())
    };
    let hold = |go: &str| {
        let mut cmd = crate::clean_env::command("flock");
        cmd.arg("-o").arg(&spool).args(["-c", &pause(go)]);
        let h = Reap(owned(&mut cmd).spawn().unwrap());
        until(10, "the test never took the lock", || !lock_free(&spool));
        h
    };
    let read = |n: &str| std::fs::read_to_string(p(n)).unwrap_or_default();
    let waits = || read("waits").lines().count();
    let folders = || -> Vec<PathBuf> {
        std::fs::read_dir(p("tmp"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|d| d.to_string_lossy().contains("/alsem-perf-bounds."))
            .collect()
    };
    let a_second = || std::thread::sleep(std::time::Duration::from_secs(1));

    let _sweep_holder = hold("sweep-go");
    let mut run = step();
    until(60, "the sweep neither waited nor removed", || {
        waits() == 1 || !dead.exists() || p("building").exists()
    });
    a_second();
    assert!(dead.exists(), "swept without the lock");
    assert!(!p("building").exists(), "the sweep did not wait");
    std::fs::write(p("sweep-go"), "").unwrap();
    until(60, "the build never started", || p("building").exists());
    assert!(
        !dead.exists(),
        "the dead folder stayed: {}",
        read("step.log")
    );

    let _alloc_holder = hold("alloc-go");
    std::fs::write(p("cargo-go"), "").unwrap();
    until(60, "the step neither waited nor ran the binary", || {
        waits() == 2 || p("started").exists()
    });
    a_second();
    assert!(folders().is_empty(), "a folder made without the lock");
    std::fs::write(p("alloc-go"), "").unwrap();
    until(60, "the timing never started", || p("started").exists());
    let own = folders();
    assert!(
        own.len() == 1 && !lock_free(&own[0].join("lock")),
        "{own:?}"
    );
    assert_eq!(read("at-copy"), "free\n", "held during the copy");
    assert!(lock_free(&spool), "the spool lock leaked into the timing");
    std::fs::write(p("bin-go"), "").unwrap();
    let code = ends_within(&mut run, 60, "the step never ended");
    assert_eq!(code, Some(0), "{}", read("step.log"));
    assert!(folders().is_empty() && spool.exists());

    // A folder in the lock's place: it cannot be opened.
    std::fs::remove_file(&spool).unwrap();
    std::fs::create_dir(&spool).unwrap();
    std::fs::create_dir(&dead).unwrap();
    std::fs::write(dead.join("lock"), "").unwrap();
    let code = ends_within(&mut step(), 60, "the step never ended");
    let text = read("step.log");
    assert_eq!(code, Some(1), "{text}");
    for line in [
        "was not taken: old snapshot folders not removed",
        "was not taken: no snapshot folder made",
        "no private copy of the test binary: timed nothing",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert_eq!(folders(), [dead], "{text}");
}

/// ⟨TLS-298⟩ `all` under ALSEM_REMOTE_GATE=1: its x86 `build` here takes the lock in
/// `<target>/gate-release` too; held past the bound, the step fails and builds nothing.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls298/proofs.md.
#[test]
fn all_x86_build_takes_the_build_lock() {
    let f = Fixture::new();
    let gate = f.root.join("target/gate-release");
    let log = f.root.join("build.log");
    let env = [
        REMOTE,
        ("LOCK_DIR", gate.to_str().unwrap()),
        ("BUILD_LOG", log.to_str().unwrap()),
    ];
    let r = f.run(&["ci-steps", "all"], &env);
    assert_eq!(r.code, Some(0), "{}", r.text);
    let l = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        l.starts_with("cargo build ") && l.contains("lock-held"),
        "{l}"
    );

    let _ = std::fs::remove_file(&log);
    let holder = hold_build_lock(&gate.join(".cdo-speed-build.lock"), "sleep 30");
    let mut env = env.to_vec();
    env.push(("CI_STEPS_BUILD_LOCK_WAIT_S", "1"));
    let r = f.run(&["ci-steps", "all"], &env);
    end(holder);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains("ci-steps: FAILED at 'build'"), "{}", r.text);
    assert!(
        !std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("cargo build")
    );
}

/// ⟨TLS-308 r2, sol⟩ `all`'s `gate-release` sits under cargo's resolved target dir
/// (here a configured one, answered by `cargo metadata`), not the Git root's
/// `target/`: the x86 build takes its lock there.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md.
#[test]
fn all_puts_gate_release_under_the_resolved_target() {
    let f = Fixture::new();
    let td = f.root.join("configured-target");
    let gate = td.join("gate-release");
    let log = f.root.join("build.log");
    let r = f
        .command(
            &["ci-steps", "all"],
            &[
                REMOTE,
                ("META_TD", td.to_str().unwrap()),
                ("LOCK_DIR", gate.to_str().unwrap()),
                ("BUILD_LOG", log.to_str().unwrap()),
            ],
        )
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&r.stdout);
    assert_eq!(r.status.code(), Some(0), "{text}");
    let l = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        l.starts_with("cargo build ") && l.contains("lock-held"),
        "{l}"
    );
    assert!(!f.repo.join("target/gate-release").exists());
}

/// ⟨TLS-307⟩ A standalone `ci-steps build` with CARGO_TARGET_DIR unset (cargo's
/// configured target, answered by `cargo metadata`): its cargo is given that folder
/// and builds while the build lock there is held. A use pin of build-entry's resolved
/// target (closed by TLS-308).
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls307/proofs.md.
#[test]
fn gate_build_locks_the_resolved_target() {
    let f = Fixture::new();
    let td = f.root.join("configured-target");
    let log = f.root.join("build.log");
    let r = f
        .command(
            &["ci-steps", "build"],
            &[
                ("META_TD", td.to_str().unwrap()),
                ("LOCK_DIR", td.to_str().unwrap()),
                ("BUILD_LOG", log.to_str().unwrap()),
            ],
        )
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&r.stdout);
    assert_eq!(r.status.code(), Some(0), "{text}");
    let l = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(l.starts_with("cargo build "), "{l}");
    assert!(
        l.lines().any(|x| x == format!("td={}", td.display())),
        "{l}"
    );
    assert!(l.contains("lock-held"), "{l}");
}

/// ⟨TLS-307⟩ A profile aliased into another target root (A's
/// `gate-release/release-fast` -> B's) would be built under A's lock while B's
/// builds take B's: `ci-steps build` refuses it and runs no cargo build.
///
/// Linux only: elsewhere target_heal checks nothing (`unchecked`, TLS-315).
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls307/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn aliased_profile_is_refused() {
    let f = Fixture::new();
    let (a, b) = (f.root.join("A/gate-release"), f.root.join("B/gate-release"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(b.join("release-fast")).unwrap();
    std::os::unix::fs::symlink(b.join("release-fast"), a.join("release-fast")).unwrap();
    let log = f.root.join("build.log");
    let r = f.run(
        &["ci-steps", "build"],
        &[
            ("CARGO_TARGET_DIR", a.to_str().unwrap()),
            ("LOCK_DIR", a.to_str().unwrap()),
            ("BUILD_LOG", log.to_str().unwrap()),
        ],
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text.contains("aliased below the target dir"),
        "{}",
        r.text
    );
    assert!(
        !std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("cargo build"),
        "{}",
        r.text
    );
}

/// ⟨TLS-298 r1, sol 4b⟩ No `flock` on PATH: only a Windows shell (MINGW, MSYS,
/// Cygwin by `uname -s`) builds without the lock, and says so; on Linux the step
/// fails and runs no cargo. PATH is the fixture's stubs plus a farm of links to
/// every program on this process's PATH but `flock`.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls298/proofs.md.
#[test]
fn gate_build_without_flock_fails_off_windows() {
    let f = Fixture::new();
    let (farm, win, log) = (
        f.root.join("farm"),
        f.root.join("win"),
        f.root.join("build.log"),
    );
    std::fs::create_dir_all(&farm).unwrap();
    std::fs::create_dir_all(&win).unwrap();
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap()) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let to = farm.join(&name);
            if name != "flock" && !to.exists() && e.path().is_file() {
                let _ = std::os::unix::fs::symlink(e.path(), &to);
            }
        }
    }
    assert!(!farm.join("flock").exists() && farm.join("git").exists());
    exe(&win.join("uname"), "echo MINGW64_NT-10.0-19045");
    let target = f.root.join("target");
    let run = |path: String| {
        let _ = std::fs::remove_file(&log);
        let out = f
            .command(
                &["ci-steps", "build"],
                &[
                    ("LOCK_DIR", target.to_str().unwrap()),
                    ("BUILD_LOG", log.to_str().unwrap()),
                ],
            )
            .env("PATH", path)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            std::fs::read_to_string(&log).unwrap_or_default(),
        )
    };
    let bin = f.root.join("bin");
    // Linux: refused, no cargo build.
    let (code, text, l) = run(format!("{}:{}", bin.display(), farm.display()));
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(
            "no flock on this host: cdo-speed's build lock cannot be taken: not building"
        ),
        "{text}"
    );
    assert!(
        !l.contains("cargo build"),
        "cargo ran without the lock: {l}"
    );
    // A Windows shell: built, and said.
    let (code, text, l) = run(format!(
        "{}:{}:{}",
        bin.display(),
        win.display(),
        farm.display()
    ));
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("no flock on this Windows host: building with no build lock"),
        "{text}"
    );
    assert!(l.starts_with("cargo build "), "{l}");
}

/// ⟨TLS-299 TB1, TB2, TB3⟩ The pre-commit hook skips its goldens only on a trusted gate's
/// stamp of exactly the staged tree. A local green pass writes no stamp (only its
/// gate-local diagnostic), so the goldens run; the laptop's pass stamps from its
/// receipt and the hook trusts it (the control, also with the grammar taken from the
/// designated main checkout). A bare-tree stamp (the old form), a gate-passed record
/// used as a stamp, a stamp cut before its newline or naming another tree, a commit
/// of another tree, another repository, another grammar or an unknown request, or
/// no designation file: the goldens run, the reason said.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn the_hook_skips_its_goldens_only_on_a_laptop_stamp_of_the_staged_tree() {
    let f = Fixture::new();
    f.with_hook();
    std::fs::create_dir_all(f.repo.join("src")).unwrap();
    std::fs::write(f.repo.join("src/x.txt"), "x\n").unwrap();
    f.git(&["add", "src/x.txt"]);
    let tree = f.git(&["write-tree"]);

    // TB1: a local green pass.
    let r = f.run(&["ci-steps", "test"], &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(r.stamp, None, "{}", r.text);
    assert!(f.gate_local(&tree).is_some(), "{}", r.text);
    let (code, text, ran) = f.hook(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(ran && !text.contains("not trusted"), "{text}");

    // TB2: the laptop's pass.
    let r = f.run(&["ci-steps", "test"], &[REMOTE]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    let stamp = r.stamp.expect("the laptop's pass stamps");
    let trusted = "pre-commit: this exact tree passed a trusted gate (laptop or GitHub)";
    let (code, text, ran) = f.hook(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!ran && text.contains(trusted), "{text}");
    let (_, text, ran) = f.hook(&[("TREE_SITTER_AL_PATH", "")]);
    assert!(
        !ran && text.contains(trusted),
        "the checkout's own tree-sitter-al: {text}"
    );
    // ⟨TLS-299 r1⟩ The grammar the build would use: TREE_SITTER_AL_PATH unset, a lane
    // worktree with no tree-sitter-al of its own builds none (the main checkout's
    // clone is not it), so the same stamp there is not trusted.
    let lane = f.root.join("lane-g");
    f.git(&["worktree", "add", "-q", "--detach", lane.to_str().unwrap()]);
    crate::gate_scripts::make_golden_dirs(&lane);
    std::fs::create_dir_all(lane.join("src")).unwrap();
    std::fs::write(lane.join("src/x.txt"), "x\n").unwrap();
    crate::git::run(&lane, &["add", "src/x.txt"]);
    let lane_stamp = self::text(crate::git::run(
        &lane,
        &["rev-parse", "--git-path", "gate-stamp"],
    ));
    std::fs::write(lane.join(lane_stamp), &stamp).unwrap();
    let (_, said, ran) = f.hook_in(&lane, &[("TREE_SITTER_AL_PATH", "")]);
    assert!(
        ran && said.contains(&format!(
            "the grammar clone {}/tree-sitter-al",
            lane.display()
        )),
        "{said}"
    );
    let (_, said, ran) = f.hook_in(&lane, &[]);
    assert!(
        !ran && said.contains(trusted),
        "TREE_SITTER_AL_PATH set: {said}"
    );
    // A grammar clone at the right HEAD with a tracked edit, or a hidden entry.
    let parser = f.root.join("grammar/src/node-types.json");
    let was = std::fs::read(&parser).unwrap();
    std::fs::write(&parser, b"edited").unwrap();
    let (_, said, ran) = f.hook(&[]);
    assert!(
        ran && said.contains("has changes or hidden entries"),
        "{said}"
    );
    std::fs::write(&parser, &was).unwrap();
    let grammar = f.root.join("grammar");
    crate::git::run(
        &grammar,
        &["update-index", "--assume-unchanged", "src/node-types.json"],
    );
    let (_, said, ran) = f.hook(&[]);
    assert!(
        ran && said.contains("has changes or hidden entries"),
        "{said}"
    );
    crate::git::run(
        &grammar,
        &[
            "update-index",
            "--no-assume-unchanged",
            "src/node-types.json",
        ],
    );
    let (_, said, ran) = f.hook(&[]);
    assert!(!ran && said.contains(trusted), "{said}");
    // ⟨TLS-299 r2⟩ An extra build input at the matching HEAD: an untracked
    // src/scanner.cc (build.rs compiles it when present), and the same file ignored.
    let scanner = grammar.join("src/scanner.cc");
    std::fs::write(&scanner, "// leftover\n").unwrap();
    let extra = "has untracked or ignored files under src/";
    let (_, said, ran) = f.hook(&[]);
    assert!(ran && said.contains(extra), "untracked scanner: {said}");
    std::fs::write(grammar.join(".git/info/exclude"), "src/scanner.cc\n").unwrap();
    let (_, said, ran) = f.hook(&[]);
    assert!(ran && said.contains(extra), "ignored scanner: {said}");
    std::fs::remove_file(&scanner).unwrap();
    // A path inside the clone that is not its root.
    let (_, said, ran) = f.hook(&[("TREE_SITTER_AL_PATH", grammar.join("src").to_str().unwrap())]);
    assert!(
        ran && said.contains("is not the root of its git checkout"),
        "{said}"
    );
    let (_, said, ran) = f.hook(&[]);
    assert!(!ran && said.contains(trusted), "{said}");

    // TB3: each changed stamp.
    let sha = stamp
        .split_whitespace()
        .find_map(|w| w.strip_prefix("sha="))
        .unwrap()
        .to_string();
    let (head, head_tree) = (
        f.git(&["rev-parse", "HEAD"]),
        f.git(&["rev-parse", "HEAD^{tree}"]),
    );
    // ⟨TLS-412⟩ A GitHub receipt's stamp (gh-gate) is trusted as the laptop's is.
    let github = stamp.replacen(" laptop repo=", " github repo=", 1);
    assert_ne!(github, stamp);
    std::fs::write(f.stamp_file(), &github).unwrap();
    let (code, text, ran) = f.hook(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!ran && text.contains(trusted), "github stamp: {text}");

    let not_laptop = "it is not a laptop or GitHub receipt's stamp";
    let cases = [
        // ⟨TLS-412⟩ GitHub runs no `untimed`: such a stamp is no GitHub receipt's.
        (
            github.replace("request=run-test", "request=untimed"),
            not_laptop.to_string(),
        ),
        (
            stamp.replacen(" laptop repo=", " server1 repo=", 1),
            not_laptop.to_string(),
        ),
        (format!("{tree}\n"), not_laptop.to_string()),
        (
            format!(
                "task 2026-12-10T00:00:00+00:00 laptop repo={} sha={sha} tree={tree} grammar={} request=task run=x\n",
                f.origin(),
                f.gsha()
            ),
            not_laptop.into(),
        ),
        (
            stamp.replace("request=run-test", "request=all"),
            not_laptop.into(),
        ),
        (
            stamp.trim_end().to_string(),
            "it is not one whole line".into(),
        ),
        (
            stamp.replacen(&tree, &head_tree, 1),
            "it names another tree than the one staged".into(),
        ),
        (
            stamp.replace(&format!("sha={sha}"), &format!("sha={head}")),
            format!("its commit {} is not of that tree", &head[..8]),
        ),
        (
            stamp.replace(&format!("repo={}", f.origin()), "repo=/elsewhere.git"),
            "it names another repository (/elsewhere.git)".into(),
        ),
        (
            stamp.replace(
                &format!("grammar={}", f.gsha()),
                &format!("grammar={}", "c".repeat(40)),
            ),
            "is not on its grammar cccccccc".into(),
        ),
    ];
    for (bad, why) in cases {
        std::fs::write(f.stamp_file(), &bad).unwrap();
        let (code, text, ran) = f.hook(&[]);
        assert_eq!(code, Some(0), "{bad:?}: {text}");
        assert!(ran, "{bad:?}: the goldens were skipped: {text}");
        assert!(
            text.contains("pre-commit: the gate stamp is not trusted (") && text.contains(&why),
            "{bad:?}: want {why:?}: {text}"
        );
    }
    std::fs::write(f.stamp_file(), &stamp).unwrap();
    std::fs::remove_file(f.repo.join(".git/alsem-designated")).unwrap();
    let (_, text, ran) = f.hook(&[]);
    assert!(
        ran && text.contains("no designation file names the main checkout"),
        "{text}"
    );
}

/// ⟨TLS-299 TB8⟩ The stamp carries what remote-gate checked and sent, never what is
/// there after the call: while the laptop runs, the lane's HEAD moves (same tree) and
/// the grammar clone gets a new commit. The stamp names the commit sent (a child of
/// the old HEAD) and the old grammar, so the hook then refuses it (the grammar is no
/// longer that one). After a fallback (75) no receipt file is left, during the local
/// run or after it.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn the_stamp_names_what_was_sent_not_what_is_there_after() {
    let f = Fixture::new();
    f.with_hook();
    std::fs::create_dir_all(f.repo.join("src")).unwrap();
    std::fs::write(f.repo.join("src/x.txt"), "x\n").unwrap();
    f.git(&["add", "src/x.txt"]);
    let (head0, g0) = (f.git(&["rev-parse", "HEAD"]), f.gsha());
    let during = r#"h=$(git -C "$REPO_DIR" commit-tree "$(git -C "$REPO_DIR" rev-parse 'HEAD^{tree}')" -p HEAD -m during) && git -C "$REPO_DIR" update-ref HEAD "$h" && git -C "$GRAMMAR_DIR" commit -q --allow-empty -m moved"#;
    let r = f.run(
        &["ci-steps", "test"],
        &[
            REMOTE,
            ("SSH_DURING", during),
            ("REPO_DIR", f.repo.to_str().unwrap()),
            ("GRAMMAR_DIR", f.root.join("grammar").to_str().unwrap()),
        ],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    let (head1, g1) = (f.git(&["rev-parse", "HEAD"]), f.gsha());
    assert!(head1 != head0 && g1 != g0, "the call moved nothing");
    let stamp = r.stamp.expect("the laptop's pass stamps");
    let sha = stamp
        .split_whitespace()
        .find_map(|w| w.strip_prefix("sha="))
        .unwrap()
        .to_string();
    assert_eq!(f.git(&["rev-parse", &format!("{sha}^")]), head0, "{stamp}");
    // ⟨TLS-299 r1⟩ Exactly the commit and grammar the ssh request named (a moved
    // HEAD is also a child of head0, so the parent check alone cannot tell them apart).
    assert!(
        r.ssh.contains(&format!(" run-test {sha} {g0}")) && sha != head1,
        "{stamp} {}",
        r.ssh
    );
    assert!(stamp.contains(&format!(" grammar={g0} ")), "{stamp}");
    let (_, text, ran) = f.hook(&[]);
    assert!(ran, "{text}");
    assert!(
        text.contains(&format!("is not on its grammar {}", &g0[..8])),
        "{text}"
    );

    // A fallback: no receipt file in TMPDIR during the local run, none after.
    let tmpd = f.root.join("tmpd");
    std::fs::create_dir_all(&tmpd).unwrap();
    let probe = f.root.join("probe");
    let r = f.run(
        &["ci-steps", "test"],
        &[
            REMOTE,
            ("MODE", "busy"),
            ("TMPDIR", tmpd.to_str().unwrap()),
            ("RECEIPT_PROBE", probe.to_str().unwrap()),
        ],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.local && r.stamp.is_none(), "{}", r.text);
    assert_eq!(std::fs::read_to_string(&probe).unwrap(), "probed\n");
    let left: Vec<_> = std::fs::read_dir(&tmpd)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| n.to_string_lossy().starts_with("alsem-receipt."))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// ⟨TLS-299 TB6⟩ gen-syntax fails when it only CREATES a file in the generated
/// folder (untracked, which a tracked-only check missed); the control, creating
/// nothing, passes.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn gen_syntax_fails_on_a_new_generated_file() {
    let f = Fixture::new();
    let r = f.run(&["ci-steps", "gen-syntax"], &[]);
    assert_eq!(r.code, Some(0), "the control: {}", r.text);
    let r = f.run(&["ci-steps", "gen-syntax"], &[("GEN_NEW", "1")]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text.contains("gen-syntax changed the generated files:")
            && r.text
                .contains("?? crates/al-syntax/src/raw/generated/new.rs"),
        "{}",
        r.text
    );
}

/// ⟨TLS-299 TB7⟩ A lane worktree whose own `scripts/git-hooks/pre-commit` is an old
/// hook that trusts a bare-tree stamp. With the absolute core.hooksPath (the
/// operator step) its commit runs the main checkout's hook, which does not trust that
/// stamp: the goldens run. merge-and-push started from the lane's own copy refuses.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn a_lane_with_the_old_hook_still_runs_the_goldens() {
    let f = Fixture::new();
    f.with_hook();
    f.with_merge_and_push();
    let lane = f.root.join("lane");
    f.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "lane",
        lane.to_str().unwrap(),
    ]);
    crate::gate_scripts::make_golden_dirs(&lane);
    // The old hook: a bare-tree stamp of the staged tree skips the goldens; else it
    // runs the lane's check-goldens unforced.
    std::fs::write(
        lane.join("scripts/git-hooks/pre-commit"),
        "#!/usr/bin/env bash\n\
         [ \"$(cat \"$(git rev-parse --git-path gate-stamp)\")\" = \"$(git write-tree)\" ] && exit 0\n\
         exec scripts/check-goldens\n",
    )
    .unwrap();
    // The old check-goldens: its stamp skip (before TLS-299; never for
    // --verify-coverage or --regen) unless forced, then the real script.
    std::fs::rename(
        lane.join("scripts/check-goldens"),
        lane.join("scripts/check-goldens.real"),
    )
    .unwrap();
    exe(
        &lane.join("scripts/check-goldens"),
        r#"s=$(git rev-parse --git-path gate-stamp)
if [ $# -eq 0 ] && [ "${CHECK_GOLDENS_FORCE:-}" != 1 ] && [ -f "$s" ] && [ "$(cat "$s")" = "$("$(dirname "$0")/tree-stamp")" ]; then echo "check-goldens: goldens already verified"; exit 0; fi
exec bash "$(dirname "$0")/check-goldens.real" "$@""#,
    );
    crate::git::run(&lane, &["add", "-A", "scripts"]);
    let main_hooks = f.repo.canonicalize().unwrap().join("scripts/git-hooks");
    // (The old hook in the lane would run now: commit it before core.hooksPath moves.)
    f.git(&["config", "--unset", "core.hooksPath"]);
    crate::git::run(&lane, &["commit", "-qm", "the old hook and check-goldens"]);
    f.git(&["config", "core.hooksPath", main_hooks.to_str().unwrap()]);
    std::fs::create_dir_all(lane.join("src")).unwrap();
    std::fs::write(lane.join("src/y.txt"), "y\n").unwrap();
    crate::git::run(&lane, &["add", "src/y.txt"]);
    let staged = text(crate::git::run(&lane, &["write-tree"]));
    let stamp = text(crate::git::run(
        &lane,
        &["rev-parse", "--git-path", "gate-stamp"],
    ));
    std::fs::write(lane.join(stamp), format!("{staged}\n")).unwrap();
    let log = f.root.join("hook.log");
    let mut cmd = crate::git::scratch(&lane);
    cmd.args(["commit", "-qm", "y"])
        .env("PATH", &f.path)
        .env("HOME", &f.root)
        .env("TREE_SITTER_AL_PATH", f.root.join("grammar"))
        .env("CARGO_TARGET_DIR", f.root.join("target"))
        // TLS-323: no slot folder is fine on x86-64; the laptop's lanes must have one.
        .env("CDO_SLOT_DIR", "/proc/no-slot-here")
        .env("LOCAL_LOG", &log);
    let out = crate::on_host(&mut cmd, "x86_64").output().unwrap();
    let said =
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    // The lane's old check-goldens ran its goldens (the cargo stub's `ran`).
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        calls.lines().any(|l| l == "ran") && !said.contains("goldens already verified"),
        "the goldens were skipped: {calls:?} {said}"
    );
    assert!(said.contains("the gate stamp is not trusted"), "{said}");

    // merge-and-push from the lane's copy, in the lane.
    let (m, o) = (
        f.git(&["rev-parse", "master"]),
        f.git(&["ls-remote", "origin", "refs/heads/master"]),
    );
    let out = crate::clean_env::command("bash")
        .arg(lane.join("scripts/merge-and-push"))
        .arg("lane")
        .current_dir(&lane)
        .env("PATH", &f.path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("not the designated checkout"), "{said}");
    assert_eq!(f.git(&["rev-parse", "master"]), m);
    assert_eq!(f.git(&["ls-remote", "origin", "refs/heads/master"]), o);
}

/// ⟨TLS-299 r1⟩ `scripts/check-goldens` itself never skips on a stamp: run alone,
/// unforced, with a bare-tree stamp of exactly this tree (the form its 2026-10-20
/// skip trusted), it runs the goldens. Only the hook's laptop-stamp check may skip.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn check_goldens_never_skips_on_a_stamp() {
    let f = Fixture::new();
    f.with_hook();
    let stamp = f.git(&["rev-parse", "--git-path", "gate-stamp"]);
    let tree = text(
        crate::clean_env::command("bash")
            .arg(f.repo.join("scripts/tree-stamp"))
            .current_dir(&f.repo)
            .output()
            .unwrap(),
    );
    assert_eq!(tree.len(), 40, "{tree:?}");
    std::fs::write(f.repo.join(stamp), format!("{tree}\n")).unwrap();
    let (code, said, ran) = f.script_in(&f.repo.join("scripts/check-goldens"), &f.repo, &[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        ran && !said.contains("already verified"),
        "the goldens were skipped: {said}"
    );
}

/// ⟨TLS-322⟩ Off x86-64 `ci-steps all` (with ALSEM_REMOTE_GATE=1 and as a multi-step
/// run's part too) and `perf-bounds` by name refuse, exit 2, having done nothing: no
/// step, laptop call or local suite, the stamp kept, no result file, no slot folder.
/// `fmt` still runs there.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls322/proofs.md.
#[test]
fn ci_steps_refuses_the_x86_steps_off_x86_64() {
    let f = Fixture::new();
    let (slot, result) = (f.root.join("slot-322"), f.root.join("result-322"));
    let on_arm = |argv: &[&str], remote: &str| {
        let mut cmd = f.command(
            argv,
            &[
                ("ALSEM_REMOTE_GATE", remote),
                ("CDO_SLOT_DIR", slot.to_str().unwrap()),
                ("CI_STEPS_RESULT", result.to_str().unwrap()),
            ],
        );
        crate::on_host(&mut cmd, "aarch64");
        std::fs::write(f.stamp_file(), "kept\n").unwrap();
        let out = cmd.output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    for (argv, why) in [
        (&["ci-steps", "all"][..], "land with --gh-ci."),
        (&["ci-steps", "all", "--in-run"], "land with --gh-ci."),
        (&["ci-steps", "perf-bounds"], "no timed run here"),
    ] {
        for remote in ["", "1"] {
            let (code, text) = on_arm(argv, remote);
            assert_eq!(code, Some(2), "{argv:?} {remote:?}: {text}");
            assert!(
                text.contains("needs an x86-64 host (this is aarch64)") && text.contains(why),
                "{argv:?}: {text}"
            );
            assert_eq!(text.lines().count(), 1, "{argv:?}: it went on: {text}");
            assert_eq!(std::fs::read_to_string(f.stamp_file()).unwrap(), "kept\n");
            for left in [
                &slot,
                &result,
                &f.root.join("ssh.log"),
                &f.root.join("local.log"),
            ] {
                assert!(!left.exists(), "{argv:?}: {} was made", left.display());
            }
        }
    }
    let mut fmt = f.command(&["ci-steps", "fmt"], &[]);
    let out = crate::on_host(&mut fmt, "aarch64").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
}

/// ⟨TLS-412⟩ A stand-in for scripts/gh-gate (its own tests: gh_gate.rs): GHGATE_MODE
/// pass (a receipt `source=github`, and for task task-lint's 6 headers), count7 (a
/// pass whose count also names `test`), unavailable (75) or red (1); its argv logged.
/// ⟨TLS-421⟩ full: two gates run already (3), and with --wait what GHGATE_WAIT says.
const GH_GATE_STUB: &str = r#"
echo "GHGATE $*" >> "$GHGATE_LOG"
if [ "$1" = --wait ]; then shift; GHGATE_MODE=$GHGATE_WAIT; fi
case "${GHGATE_MODE:-pass}" in
full) echo "gh-gate: 2 gate runs are running on GitHub (at most 2)" >&2; exit 3 ;;
unavailable) echo "gh-gate: GitHub unavailable (stub); trying the laptop" >&2; exit 75 ;;
red) echo "gh-gate: run 77: failure: not green" >&2; exit 1 ;;
esac
steps="fmt clippy-dev gen-syntax locale gate-env gate-inert"
[ "$GHGATE_MODE" != count7 ] || steps="$steps test"
if [ "$4" = task ]; then
    { echo $(echo $steps | wc -w); for s in $steps; do echo "=== ci-steps: $s ==="; done; } > "$6"
fi
echo "repo=$(git config --get remote.origin.url) sha=$1 tree=$2 grammar=$3 request=$4 source=github run=77 attempt=1" > "$5"
"#;

/// ⟨TLS-421⟩ While GitHub is at its limit of gate runs, a run goes to the laptop and says
/// so. When the laptop can't take it (busy: cdo-speed may hold it; unreachable; the cap),
/// it waits for GitHub; it never runs locally, also when GitHub then can't take it. The
/// laptop's red stays red.
#[test]
fn a_run_over_githubs_limit_goes_to_the_laptop_and_never_runs_locally() {
    let f = Fixture::new();
    exe(&f.repo.join("scripts/gh-gate"), GH_GATE_STUB);
    std::fs::write(
        f.repo.join(".git/info/exclude"),
        "tree-sitter-al\nscripts/gh-gate\n",
    )
    .unwrap();
    let ghlog = f.root.join("ghgate.log");
    let flow = f.root.join("flow.jsonl");
    let run = |wait: &str, env: &[(&str, &str)]| {
        for p in [&ghlog, &flow] {
            let _ = std::fs::remove_file(p);
        }
        let mut all = vec![
            ("ALSEM_REMOTE_GATE", "gh"),
            ("GHGATE_LOG", ghlog.to_str().unwrap()),
            ("GHGATE_MODE", "full"),
            ("GHGATE_WAIT", wait),
            ("FLOW_CARD", "TLS-1"),
            ("FLOW_LOG", flow.to_str().unwrap()),
        ];
        all.extend(env);
        let r = f.run(&["ci-steps", "task"], &all);
        assert!(!r.local, "ran locally: {}", r.text);
        assert!(!r.text.contains("running locally"), "{}", r.text);
        let log = std::fs::read_to_string(&ghlog).unwrap();
        (r, log.matches("GHGATE --wait ").count())
    };
    let said = "this run goes to the laptop's gate container";

    let (r, waits) = run("red", &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.text.contains(said), "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (on the laptop, 7 steps)"
    );
    assert_eq!(waits, 0);

    let (r, waits) = run("pass", &[("MODE", "fail")]);
    assert_eq!((r.code, waits), (Some(1), 0), "{}", r.text);

    let cap = ("ALSEM_REMOTE_GATE_TIMEOUT_S", "2");
    for env in [
        &[("MODE", "busy")][..],
        &[("MODE", "drop")],
        &[("PUSH_RC", "255")],
        &[("PUSH_RC", "75")],
        &[("MODE", "hang"), cap],
    ] {
        let (r, waits) = run("pass", env);
        assert_eq!((r.code, waits), (Some(0), 1), "{env:?}: {}", r.text);
        assert!(
            r.text.contains("; waiting for a turn on GitHub"),
            "{env:?}: {}",
            r.text
        );
        assert_eq!(
            last_line(&r.text),
            "ci-steps: PASS (on GitHub, 7 steps)",
            "{env:?}"
        );
        // The laptop's attempt is marked once, ended with its own 75.
        let marks = std::fs::read_to_string(&flow).unwrap();
        let ends: Vec<&str> = marks
            .lines()
            .filter(|l| l.contains("laptop-gate") && l.contains("\"end\""))
            .collect();
        assert!(
            ends.len() == 1 && ends[0].contains("\"rc\":75"),
            "{env:?}: {marks}"
        );
    }
    // The laptop's attempt ends before it starts.
    let (r, waits) = run("pass", &[("MKTEMP_FAIL", "1")]);
    assert_eq!((r.code, waits), (Some(0), 1), "{}", r.text);
    assert!(r.text.contains("mktemp -d failed"), "{}", r.text);

    let (r, waits) = run("unavailable", &[("MODE", "busy")]);
    assert_eq!((r.code, waits), (Some(1), 1), "{}", r.text);
    assert!(r.text.contains("nothing was tested"), "{}", r.text);
    assert_eq!(r.stamp, None);
}

/// ⟨TLS-423⟩ While a run is on GitHub it says it only waits (`cdo-slot quiet wait`), and it is
/// not admitted before (`enter`, which waits out a timing). It is admitted when it leaves
/// GitHub for the laptop, and before a local step on a way that reaches no laptop. One that
/// cannot say it waits, or is refused at that admission, stops: no gate, no local run.
#[test]
fn a_run_on_github_only_waits_and_is_admitted_when_it_leaves() {
    let f = Fixture::new();
    exe(&f.repo.join("scripts/gh-gate"), GH_GATE_STUB);
    exe(
        &f.repo.join("scripts/cdo-slot"),
        r#"case "$1" in
probe) echo "held=0 own=0 timed=0 small=0"; exit 0 ;;
enter) echo "SLOT $*" >> "$GHGATE_LOG"; exit "${ENTER_RC:-0}" ;;
*) echo "SLOT $*" >> "$GHGATE_LOG"; [ "$*" != "${SLOT_FAILS:-}" ] || exit 5 ;;
esac"#,
    );
    std::fs::write(
        f.repo.join(".git/info/exclude"),
        "tree-sitter-al\nscripts/gh-gate\nscripts/cdo-slot\n",
    )
    .unwrap();
    let (log, slot) = (f.root.join("order.log"), f.root.join("slot"));
    let run = |step: &str, env: &[(&str, &str)]| {
        let _ = std::fs::remove_file(&log);
        let base = [
            ("ALSEM_REMOTE_GATE", "gh"),
            ("CDO_SLOT_DIR", slot.to_str().unwrap()),
            ("GHGATE_LOG", log.to_str().unwrap()),
        ];
        let r = f.run(&["ci-steps", step], &[&base, env].concat());
        let calls: Vec<String> = std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .map(|l| match l.strip_prefix("GHGATE ") {
                Some(a) if a.starts_with("--wait") => "gh --wait".to_string(),
                Some(_) => "gh".to_string(),
                None => l.trim_start_matches("SLOT ").to_string(),
            })
            .collect();
        (r, calls)
    };
    for step in ["task", "test"] {
        let enter = format!("enter ci-steps {step}");
        let alone = ["quiet wait", "gh", "quiet off"];
        let left = [&alone[..], &[enter.as_str()]].concat();

        let (r, calls) = run(step, &[]);
        assert_eq!(r.code, Some(0), "{}", r.text);
        assert_eq!(calls, alone, "{step}: {}", r.text);

        let (r, calls) = run(step, &[("GHGATE_MODE", "unavailable")]);
        assert_eq!(r.code, Some(0), "{}", r.text);
        assert_eq!(calls, left, "{step}: {}", r.text);
        assert!(r.ssh.contains("run-") && !r.local, "{}", r.text);

        let full = [
            ("GHGATE_MODE", "full"),
            ("GHGATE_WAIT", "pass"),
            ("MODE", "busy"),
        ];
        let (r, calls) = run(step, &full);
        assert_eq!(r.code, Some(0), "{}", r.text);
        let want = [&left[..], &["quiet wait", "gh --wait", "quiet off"]].concat();
        assert_eq!(calls, want, "{step}: {}", r.text);

        // A timing runs when GitHub has no place: its queue at once, waiting all the time;
        // not the laptop, and never a local run, also when GitHub can't take it then.
        for (wait, code) in [("pass", 0), ("unavailable", 1)] {
            let env = [
                ("GHGATE_MODE", "full"),
                ("GHGATE_WAIT", wait),
                ("ENTER_RC", "3"),
            ];
            let (r, calls) = run(step, &env);
            assert_eq!(r.code, Some(code), "{}", r.text);
            assert_eq!(calls, want, "{step}, {wait}: {}", r.text);
            assert!(!r.ssh.contains("run-") && !r.local, "{}", r.text);
            assert_eq!(
                r.text.contains("nothing was tested"),
                code == 1,
                "{}",
                r.text
            );
        }

        // Refused at the admission (its wait for a timing ran out; or the check failed,
        // which is no timing and asks GitHub no more).
        for mode in ["unavailable", "full"] {
            let (r, calls) = run(step, &[("GHGATE_MODE", mode), ("ENTER_RC", "6")]);
            assert_eq!(r.code, Some(1), "{}", r.text);
            assert_eq!(calls[..4], left, "{step}, {mode}: {}", r.text);
            assert!(calls[4..].iter().all(|c| *c == enter), "{mode}: {calls:?}");
            assert!(!r.ssh.contains("run-") && !r.local, "{}", r.text);
        }

        for (fails, want) in [("quiet wait", &alone[..1]), ("quiet off", &alone[..])] {
            let (r, calls) = run(
                step,
                &[("GHGATE_MODE", "unavailable"), ("SLOT_FAILS", fails)],
            );
            assert_eq!(r.code, Some(1), "{}", r.text);
            assert_eq!(calls, want, "{step}, {fails} fails: {}", r.text);
            assert!(!r.ssh.contains("run-") && !r.local, "{}", r.text);
        }
    }
    // The ways to a local run that never reach GitHub: admitted before the first local step.
    f.git(&["update-index", "--assume-unchanged", "file.txt"]);
    for step in ["task", "test"] {
        let (r, calls) = run(step, &[]);
        assert!(r.local, "{}", r.text);
        assert_eq!(calls[0], format!("enter ci-steps {step}"), "{}", r.text);
        assert!(!calls.iter().any(|c| c.starts_with("gh")), "{calls:?}");
    }
}

/// ⟨TLS-412⟩ ALSEM_REMOTE_GATE=gh: ci-steps' `task` and `test` go to GitHub first
/// (scripts/gh-gate, through remote-gate); a GitHub pass counts task-lint's steps and
/// writes a `gh-gate` record and a `github` stamp; GitHub's 75 goes on to the laptop;
/// its red is final (no laptop, no local run); `untimed` never goes to GitHub; a GitHub
/// receipt whose headers name `test` is no pass.
#[test]
fn gh_runs_task_on_github_first_and_the_laptop_only_on_75() {
    let f = Fixture::new();
    exe(&f.repo.join("scripts/gh-gate"), GH_GATE_STUB);
    // An untracked stand-in would make the tree unclean (no record).
    std::fs::write(
        f.repo.join(".git/info/exclude"),
        "tree-sitter-al\nscripts/gh-gate\n",
    )
    .unwrap();
    let ghlog = f.root.join("ghgate.log");
    let ghlog_s = ghlog.to_str().unwrap().to_string();
    let sha = f.git(&["rev-parse", "HEAD"]);
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let g = f.gsha();
    let origin = f.origin();
    let gh = ("ALSEM_REMOTE_GATE", "gh");
    let run = |mode: &str, argv: &[&str]| {
        let _ = std::fs::remove_file(&ghlog);
        let _ = std::fs::remove_dir_all(f.repo.join(".git/gate-passed"));
        let r = f.run(
            argv,
            &[gh, ("GHGATE_LOG", ghlog_s.as_str()), ("GHGATE_MODE", mode)],
        );
        (r, std::fs::read_to_string(&ghlog).unwrap_or_default())
    };

    // GitHub passes task: no laptop, no local suite.
    let (r, log) = run("pass", &["ci-steps", "task"]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    // Then the receipt and count files: temp paths.
    assert!(
        log.contains(&format!("GHGATE {sha} {tree} {g} task ")),
        "{log}"
    );
    assert!(!r.ssh.contains("run-"), "{}", r.ssh);
    assert!(!r.local, "{}", r.text);
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (on GitHub, 7 steps)",
        "{}",
        r.text
    );
    let rec = f.record(&tree).expect("a gh-gate record");
    assert!(
        rec.starts_with("gh-gate ")
            && rec.ends_with(&format!(
                " run=77 attempt=1 sha={sha} tree={tree} grammar={g} request=task\n"
            )),
        "{rec:?}"
    );
    assert!(
        r.stamp.as_deref().is_some_and(|s| s.starts_with(&format!(
            "{tree} github repo={origin} sha={sha} grammar={g} request=task run="
        ))),
        "{:?}",
        r.stamp
    );

    // GitHub unavailable before a run: the laptop runs it, as under =1.
    let (r, log) = run("unavailable", &["ci-steps", "task"]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(log.starts_with("GHGATE "), "{log}");
    assert!(
        r.ssh.contains(&format!("run-task task {sha} {g}")),
        "{}",
        r.ssh
    );
    assert_eq!(
        last_line(&r.text),
        "ci-steps: PASS (on the laptop, 7 steps)"
    );
    assert!(f.record(&tree).is_some_and(|rec| rec.starts_with("task ")));

    // GitHub's red is final: no laptop, no local suite, no record.
    let (r, _) = run("red", &["ci-steps", "task"]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(!r.ssh.contains("run-"), "{}", r.ssh);
    assert!(!r.local, "{}", r.text);
    assert!(
        last_line(&r.text).starts_with("ci-steps: FAILED (on GitHub or the laptop"),
        "{}",
        r.text
    );
    assert!(r.text.contains("gh-gate: run 77: failure"), "{}", r.text);
    assert_eq!(f.record(&tree), None);

    // A GitHub receipt that counts `test` among task-lint's steps is no pass.
    let (r, _) = run("count7", &["ci-steps", "task"]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert_eq!(f.record(&tree), None);
    assert_eq!(r.stamp, None);

    // `test` alone: GitHub's pass stamps `github` for run-test.
    let (r, log) = run("pass", &["ci-steps", "test"]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    // Then the receipt file: a temp path; no count file for run-test.
    assert!(
        log.starts_with(&format!("GHGATE {sha} {tree} {g} run-test "))
            && log.trim().split(' ').count() == 6,
        "{log}"
    );
    assert!(
        r.stamp.as_deref().is_some_and(|s| s.starts_with(&format!(
            "{tree} github repo={origin} sha={sha} grammar={g} request=run-test run="
        ))),
        "{:?}",
        r.stamp
    );

    // `untimed` never goes to GitHub.
    let (r, log) = run("pass", &["ci-steps", "untimed"]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(log, "", "untimed went to GitHub");
    assert!(r.ssh.contains("run-task untimed"), "{}", r.ssh);
}
