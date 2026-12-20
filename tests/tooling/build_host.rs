//! ⟨TLS-414⟩ `scripts/build-host`: a lane's working tree (committed or not) goes to
//! server1 over ssh, runs there in the lane's worktree with the tree's own grammar and
//! the host's caps, and comes back as a log and the fetched paths. Exit: the command's
//! own, read from the run's last line (so its 255 is not ssh's); 75 when nothing ran.
//! Here "server1" is a scratch home folder, and a stub `ssh` runs the command line
//! there (git's pushes too).
//!
//! Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls414/proofs.md.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The stub: logs its argv, refuses with 255 under SSH_DOWN, else runs the remote
/// command line with bash in FAKE_HOME (HOME too), as sshd would with the login shell.
/// Under SSH_DROP_RUN a `run` call loses its connection (255) after the script ended.
/// Under SSH_PUSH_FAILS=N the first N pushes (git-receive-pack) fail, as a push racing
/// another run's did on server1 (TLS-420).
const SSH: &str = r#"#!/bin/bash
echo "$*" >> "$STUB_DIR/ssh-calls"
if [ -n "${SSH_DOWN:-}" ]; then echo "ssh: connect to host 100.100.153.108 port 22: Connection refused" >&2; exit 255; fi
case "$*" in *git-receive-pack*)
    n=$(cat "$STUB_DIR/push-fails" 2>/dev/null || echo 0)
    if [ "$n" -lt "${SSH_PUSH_FAILS:-0}" ]; then
        echo $((n + 1)) > "$STUB_DIR/push-fails"
        echo "remote: fatal: SHA1 COLLISION FOUND (stub)" >&2; exit 1
    fi ;;
esac
while [ $# -gt 0 ]; do case "$1" in -F|-i|-o|-p) shift 2 ;; -*) shift ;; *) break ;; esac; done
shift
cd "$FAKE_HOME" || exit 255
HOME="$FAKE_HOME" bash -c "$*"
rc=$?
case "${SSH_DROP_RUN:-}:$*" in 1:*"build-host 'run'"*) exit 255 ;; esac
exit $rc
"#;

struct Host {
    dir: tempfile::TempDir,
    repo: PathBuf,
    grammar: String,
}

impl Host {
    fn new() -> Host {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        crate::gate_scripts::copy_gate_scripts(&repo);
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/build-host");
        std::fs::copy(from, repo.join("scripts/build-host")).unwrap();
        crate::git::run(&repo, &["init", "-q", "-b", "master"]);
        crate::git::run(&repo, &["config", "user.name", "t"]);
        crate::git::run(&repo, &["config", "user.email", "t@example.invalid"]);
        let grammar_dir = dir.path().join("grammar");
        std::fs::create_dir_all(&grammar_dir).unwrap();
        crate::git::run(&grammar_dir, &["init", "-q", "-b", "main"]);
        let grammar = crate::grammar_commit(&grammar_dir, "g", "g");
        crate::stamp_grammar(&repo, &grammar, "g");
        crate::git::run(&repo, &["add", "-A"]);
        crate::git::run(&repo, &["commit", "-qm", "base"]);
        let h = Host { dir, repo, grammar };
        for d in ["bin", "home/work", "home/data/ws", "out"] {
            std::fs::create_dir_all(h.path(d)).unwrap();
        }
        // The --cdo workspace, named only in server1's own config file.
        std::fs::write(
            h.path("home/work/build-host.conf"),
            format!(
                "# server1 only\ncdo_ws={}\n",
                h.path("home/data/ws").display()
            ),
        )
        .unwrap();
        std::fs::write(h.path("bin/ssh"), SSH).unwrap();
        std::fs::set_permissions(h.path("bin/ssh"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        h
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn cmd(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut cmd = crate::clean_env::command("bash");
        let path = format!(
            "{}:{}",
            self.path("bin").display(),
            std::env::var("PATH").unwrap()
        );
        cmd.arg(self.repo.join("scripts/build-host"))
            .args(args)
            .current_dir(&self.repo)
            .env("PATH", path)
            .env("STUB_DIR", self.dir.path())
            .env("FAKE_HOME", self.path("home"))
            .env("TREE_SITTER_AL_PATH", self.path("grammar"))
            .env("ALSEM_BUILD_HOST_OUT", self.path("out"))
            .env("ALSEM_BUILD_HOST_MEM_MIN_GB", "0")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            // The lane's own CDO setting never reaches server1's run.
            .env("CDO_WS", "/lane/cdo");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd
    }

    /// (exit, stdout + stderr).
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
        let out = self.cmd(args, env).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    }

    /// The refs/build/* refs left in server1's bare repos.
    fn build_refs(&self) -> String {
        ["home/work/alsem.git", "home/work/grammar.git"]
            .iter()
            .map(|r| {
                let out = crate::git::run(&self.path(r), &["for-each-ref", "refs/build"]);
                String::from_utf8_lossy(&out.stdout).into_owned()
            })
            .collect()
    }

    /// The run folders made here.
    fn runs(&self) -> Vec<PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(self.path("out"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        v.sort();
        v
    }
}

/// A dirty working tree (an untracked file) runs there as it is, with the tree's own
/// grammar, the host's caps and no CDO_WS; the command's exit (255 here, not ssh's)
/// comes back, with its log and a fetched file; no refs/build/* is left there, and
/// the lane's checkout is untouched. Then a committed tree with `--cdo`: the same
/// worktree, now with CDO_WS at server1's baseline and the CDO slot held.
#[test]
fn run_sends_the_working_tree_and_returns_the_commands_exit() {
    let h = Host::new();
    std::fs::write(h.repo.join("new.txt"), "fresh\n").unwrap();
    // An ignored file (a target/ or scratch folder) is never sent.
    std::fs::write(h.repo.join(".git/info/exclude"), "scratch/\n").unwrap();
    std::fs::create_dir_all(h.repo.join("scratch")).unwrap();
    std::fs::write(h.repo.join("scratch/private.txt"), "local only\n").unwrap();
    let head = crate::git::run(&h.repo, &["rev-parse", "HEAD"]).stdout;
    let script = "cat new.txt; test -e scratch || echo ignored-not-sent; \
                  echo \"grammar=$TREE_SITTER_AL_PATH\"; \
                  echo \"jobs=$CARGO_BUILD_JOBS\"; echo \"cdo=${CDO_WS:-none}\"; \
                  echo hi > out.txt; exit 255";
    let (code, text) = h.run(
        &["run", "--fetch", "out.txt", "--", "sh", "-c", script],
        &[],
    );
    assert_eq!(code, Some(255), "{text}");
    let home = h.path("home");
    for want in [
        "fresh".to_string(),
        "ignored-not-sent".to_string(),
        format!("grammar={}/work/grammar-wt/{}", home.display(), h.grammar),
        "cdo=none".to_string(),
        "build-host: exit 255".to_string(),
    ] {
        assert!(text.contains(&want), "want {want:?}: {text}");
    }
    assert!(text.contains("jobs="), "{text}");
    let runs = h.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    let log = std::fs::read_to_string(runs[0].join("log")).unwrap();
    assert!(
        log.contains("fresh") && log.ends_with("build-host: exit 255\n"),
        "{log}"
    );
    assert_eq!(
        std::fs::read_to_string(runs[0].join("out.txt")).unwrap(),
        "hi\n"
    );
    assert_eq!(h.build_refs(), "", "refs/build/* left on server1");
    // The lane's checkout: same HEAD, its file still untracked, nothing staged.
    assert_eq!(
        crate::git::run(&h.repo, &["rev-parse", "HEAD"]).stdout,
        head
    );
    let status = crate::git::run(&h.repo, &["status", "--porcelain"]).stdout;
    assert_eq!(String::from_utf8_lossy(&status), "?? new.txt\n");

    // A committed tree, --cdo: the snapshot's untracked file is gone there too.
    std::fs::remove_file(h.repo.join("new.txt")).unwrap();
    let (code, text) = h.run(
        &[
            "run",
            "--cdo",
            "--",
            "sh",
            "-c",
            "test ! -e new.txt && echo \"cdo=$CDO_WS\" && pwd",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(&format!("cdo={}/data/ws", home.display())),
        "{text}"
    );
    assert!(text.contains("CDO slot held"), "{text}");
    assert!(
        text.contains(&format!("{}/work/wt/repo\n", home.display())),
        "the lane's own worktree: {text}"
    );
    assert_eq!(h.build_refs(), "");

    // A global git config that reroutes server1's URL elsewhere is not read by the
    // pushes; a --fetch path that leaves the worktree by a symlink is refused there.
    let elsewhere = h.path("elsewhere.git");
    crate::git::run(h.dir.path(), &["init", "-q", "--bare", "elsewhere.git"]);
    let gcfg = h.path("hostile.gitconfig");
    std::fs::write(
        &gcfg,
        format!(
            "[url \"{}/\"]\n\tinsteadOf = alsem-build@100.100.153.108:work/\n",
            h.dir.path().display()
        ),
    )
    .unwrap();
    std::fs::write(h.path("home/data/secret.txt"), "server1 only\n").unwrap();
    let before = h.runs();
    let (code, text) = h.run(
        &[
            "run",
            "--fetch",
            "esc/secret.txt",
            "--fetch",
            "in.txt",
            "--",
            "sh",
            "-c",
            "ln -s \"$HOME/data\" esc && echo kept > in.txt",
        ],
        &[("GIT_CONFIG_GLOBAL", gcfg.to_str().unwrap())],
    );
    assert_eq!(code, Some(0), "{text}");
    let out = h.runs().into_iter().find(|r| !before.contains(r)).unwrap();
    assert_eq!(
        std::fs::read_to_string(out.join("in.txt")).unwrap(),
        "kept\n"
    );
    assert!(
        !out.join("esc").exists(),
        "fetched through a symlink: {text}"
    );
    assert!(
        text.contains("fetch esc/secret.txt: outside the worktree, refused"),
        "{text}"
    );
    let rerouted = crate::git::run(&elsewhere, &["for-each-ref"]).stdout;
    assert!(rerouted.is_empty(), "a push went elsewhere");

    // status: one line, naming the lane.
    let (code, text) = h.run(&["status"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(
        text.starts_with("build-host: up, ") && text.contains("lanes: repo"),
        "{text}"
    );
}

/// ⟨TLS-420⟩ Every lane pushes the one grammar commit, and often one alsem commit: each run
/// pushes to a ref of its own and drops only that, so concurrent runs never meet on a name;
/// and a push that failed beside another (a race in the objects) is tried again.
#[test]
fn concurrent_runs_of_one_commit_each_push_their_own_ref() {
    let h = Host::new();
    let ok = ["run", "--", "true"];
    let (code, text) = h.run(&ok, &[]);
    assert_eq!(code, Some(0), "{text}");

    // Another run's ref in the way of a shared `refs/build/<sha>` (a ref under that name
    // makes a push to it fail, as a concurrent run's push or delete did).
    let head = crate::git::run(&h.repo, &["rev-parse", "HEAD"]).stdout;
    let head = String::from_utf8_lossy(&head).trim().to_string();
    let other = |r: &str, sha: &str| {
        let name = format!("refs/build/{sha}/another-run");
        crate::git::run(&h.path(r), &["update-ref", &name, sha]);
        name
    };
    let theirs = [
        ("home/work/alsem.git", other("home/work/alsem.git", &head)),
        (
            "home/work/grammar.git",
            other("home/work/grammar.git", &h.grammar),
        ),
    ];
    let (code, text) = h.run(&ok, &[]);
    assert_eq!(code, Some(0), "{text}");
    for (r, name) in &theirs {
        crate::git::run(&h.path(r), &["update-ref", "-d", name]);
    }

    // Refs no run will drop: an ended run's (over a day old) and the shared one of before
    // TLS-420 go at the next run; a run still going (today's) keeps its own.
    let g = h.path("home/work/grammar.git");
    let today = String::from_utf8(
        Command::new("date")
            .args(["-u", "+%Y%m%dT%H%M%SZ"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let live = format!("refs/build/{}-l9-1/{}", today.trim(), h.grammar);
    for name in [
        format!("refs/build/20200101T000000Z-old-1/{}", h.grammar),
        format!("refs/build/{}", h.grammar),
        live.clone(),
    ] {
        crate::git::run(&g, &["update-ref", &name, &h.grammar]);
    }
    let (code, text) = h.run(&ok, &[]);
    assert_eq!(code, Some(0), "{text}");
    let left = String::from_utf8(
        crate::git::run(&g, &["for-each-ref", "--format=%(refname)", "refs/build"]).stdout,
    )
    .unwrap();
    assert_eq!(left.trim(), live, "the sweep");
    crate::git::run(&g, &["update-ref", "-d", &live]);

    // Three lanes at once, one commit and one grammar: all run, no ref is left.
    let mut kids: Vec<_> = ["l1", "l2", "l3"]
        .iter()
        .map(|l| {
            h.cmd(&["run", "--lane", l, "--", "true"], &[])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for k in kids.drain(..) {
        let out = k.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{text}");
    }
    assert_eq!(h.build_refs(), "", "refs/build/* left on server1");

    // A push that fails once (beside another run's) is tried again.
    let (code, text) = h.run(&ok, &[("SSH_PUSH_FAILS", "1")]);
    assert_eq!(code, Some(0), "{text}");
    // The pushes' own output, with the retry note, is the run's `push` file.
    let push = std::fs::read_to_string(h.runs().last().unwrap().join("push")).unwrap();
    assert!(push.contains("failed (try 1), trying again"), "{push}");
    assert_eq!(h.build_refs(), "", "refs/build/* left on server1");
}

/// Nothing runs, and 75 says so: server1 unreachable (ssh's 255), a busy CDO slot or
/// too little memory past the wait, a run dropped before its last line. Bad names
/// refuse with 2 before anything is sent.
#[test]
fn nothing_ran_is_75_and_bad_arguments_are_2() {
    let h = Host::new();
    let ran = h.path("home/work/wt/repo/ran");
    let touch = ["run", "--cdo", "--", "touch", "ran"];

    let (code, text) = h.run(&touch, &[("SSH_DOWN", "1")]);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("server1 unavailable"), "{text}");
    let (code, text) = h.run(&["status"], &[("SSH_DOWN", "1")]);
    assert_eq!(code, Some(75), "{text}");

    // The CDO slot held by another run there.
    let locks = h.path("home/work/locks");
    std::fs::create_dir_all(&locks).unwrap();
    let mut holder = Command::new("flock")
        .arg("-o")
        .arg(locks.join("cdo.lock"))
        .args(["sleep", "60"])
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (code, text) = h.run(&touch, &[("ALSEM_BUILD_HOST_WAIT_S", "1")]);
    holder.kill().unwrap();
    let _ = holder.wait();
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("the CDO slot stayed busy"), "{text}");
    assert!(!ran.exists());
    // ⟨TLS-420⟩ A run that fails there drops its own refs (each run's are its own).
    assert_eq!(h.build_refs(), "", "a failed run left refs/build/*");

    // Another run of the same lane (its worktree would move under it).
    let mut holder = Command::new("flock")
        .arg("-o")
        .arg(locks.join("lane-repo.lock"))
        .args(["sleep", "60"])
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (code, text) = h.run(&touch, &[("ALSEM_BUILD_HOST_WAIT_S", "1")]);
    holder.kill().unwrap();
    let _ = holder.wait();
    assert_eq!(code, Some(75), "{text}");
    assert!(
        text.contains("another run of lane repo stayed busy"),
        "{text}"
    );
    assert!(!ran.exists());

    // A --cdo run with no workspace in server1's config: nothing runs.
    let conf = h.path("home/work/build-host.conf");
    let kept = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, "# no cdo_ws line\n").unwrap();
    let (code, text) = h.run(&touch, &[]);
    std::fs::write(&conf, kept).unwrap();
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("no CDO workspace"), "{text}");
    assert!(!ran.exists());

    // Too little memory.
    let (code, text) = h.run(
        &touch,
        &[
            ("ALSEM_BUILD_HOST_WAIT_S", "1"),
            ("ALSEM_BUILD_HOST_MEM_MIN_GB", "100000"),
        ],
    );
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("100000 GB needed"), "{text}");
    assert!(!ran.exists());

    // Dropped mid-run: the run's shell killed, so no `build-host: exit` line.
    let (code, text) = h.run(&["run", "--", "sh", "-c", "kill -9 $PPID"], &[]);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("server1 dropped the run"), "{text}");

    // A last line that reads like the end, then the connection lost: ssh's 255 wins.
    let (code, text) = h.run(&["run", "--", "true"], &[("SSH_DROP_RUN", "1")]);
    assert_eq!(code, Some(75), "{text}");
    assert!(
        text.contains("server1 dropped the run (ssh exit 255)"),
        "{text}"
    );

    for bad in [
        vec!["run", "--lane", "../x", "--", "true"],
        // ⟨TLS-420⟩ `..` is no part of a git ref name (refs/build/<run>/<sha>).
        vec!["run", "--lane", "a..b", "--", "true"],
        vec!["run", "--fetch", "../x", "--", "true"],
        vec!["run", "--fetch", "/etc/passwd", "--", "true"],
        vec!["run", "--"],
        vec!["nope"],
    ] {
        let calls = std::fs::read_to_string(h.path("ssh-calls")).unwrap_or_default();
        let (code, text) = h.run(&bad, &[]);
        assert_eq!(code, Some(2), "{bad:?}: {text}");
        let after = std::fs::read_to_string(h.path("ssh-calls")).unwrap_or_default();
        assert_eq!(calls, after, "{bad:?} called ssh");
    }
}
