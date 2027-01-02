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
/// another run's did on server1 (TLS-420). Under SSH_PUSH_WAITS=<file> a push waits until
/// that file is there. Under SSH_CUT_GOLDENS=N only N bytes of a copy of goldens arrive, under
/// SSH_CUT_FETCH=N only N bytes of the fetched files, and then the connection is lost (TLS-498).
const SSH: &str = r#"#!/bin/bash
echo "$*" >> "$STUB_DIR/ssh-calls"
if [ -n "${SSH_DOWN:-}" ]; then echo "ssh: connect to host server1.invalid port 22: Connection refused" >&2; exit 255; fi
case "$*" in *git-receive-pack*)
    while [ -n "${SSH_PUSH_WAITS:-}" ] && [ ! -e "$SSH_PUSH_WAITS" ]; do sleep 0.1; done
    n=$(cat "$STUB_DIR/push-fails" 2>/dev/null || echo 0)
    if [ "$n" -lt "${SSH_PUSH_FAILS:-0}" ]; then
        echo $((n + 1)) > "$STUB_DIR/push-fails"
        echo "remote: fatal: SHA1 COLLISION FOUND (stub)" >&2; exit 1
    fi
    tap="$STUB_DIR/sent.$(date +%s%N)" ;;
esac
while [ $# -gt 0 ]; do case "$1" in -F|-i|-o|-p) shift 2 ;; -*) shift ;; *) break ;; esac; done
# ⟨TLS-480⟩ The NUC has a home of its own; NUC_DOWN and NUC_DROP_RUN are the two above for it alone.
case "$1" in *@nuc.invalid)
    if [ -n "${NUC_DOWN:-}" ]; then echo "ssh: connect to host nuc.invalid port 22: timed out" >&2; exit 255; fi
    FAKE_HOME=$FAKE_HOME-nuc SSH_DROP_RUN=${NUC_DROP_RUN:-} ;;
*@workstation.invalid) # ⟨TLS-495⟩ the third host, the same way
    if [ -n "${WORKSTATION_DOWN:-}" ]; then echo "ssh: connect to host workstation.invalid port 22: timed out" >&2; exit 255; fi
    if [[ -n "${WORKSTATION_NO_PUSH:-}" && "$*" == *git-receive-pack* ]]; then exit 1; fi
    FAKE_HOME=$FAKE_HOME-workstation
    # WORKSTATION_NO_MEM: its status says that no memory is left.
    if [[ -n "${WORKSTATION_NO_MEM:-}" && "$*" == *"build-host 'status'"* ]]; then
        shift; cd "$FAKE_HOME" || exit 255
        HOME="$FAKE_HOME" bash -c "$*" | sed 's/ [0-9]* GB available/ 0 GB available/'
        exit
    fi ;;
esac
shift
cd "$FAKE_HOME" || exit 255
# In a session of its own, as sshd starts it: a kill of the client's group never reaches it.
# A push's input is kept (`sent.*`): the objects it sent.
if [ -n "${tap:-}" ]; then
    # As ssh, it ends when the command there ends: a refused push leaves its input open, and
    # git waits for ssh, so waiting for `tee` then would never end (TLS-515).
    HOME="$FAKE_HOME" setsid -w bash -c "$*" < <(exec tee "$tap" 2>/dev/null)
    rc=$?
    [ "$rc" != 0 ] || wait $!
elif [[ -n "${SSH_CUT_GOLDENS:-}" && "$*" == *"build-host 'goldens' 'add'"* ]]; then
    head -c "$SSH_CUT_GOLDENS" | HOME="$FAKE_HOME" setsid -w bash -c "$*"
    rc=$?
elif [[ -n "${SSH_CUT_FETCH:-}" && "$*" == *"tar -cf - ."* ]]; then
    HOME="$FAKE_HOME" bash -c "$*" | head -c "$SSH_CUT_FETCH"
    rc=255
else
    HOME="$FAKE_HOME" setsid -w bash -c "$*"
    rc=$?
fi
case "${SSH_DROP_RUN:-}:$*" in 1:*"build-host 'run'"*) exit 255 ;; esac
exit $rc
"#;

struct Host {
    dir: tempfile::TempDir,
    repo: PathBuf,
    grammar: String,
}

/// A test that fails says what its clients said (`client`'s files).
impl Drop for Host {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        for file in std::fs::read_dir(self.dir.path()).into_iter().flatten() {
            let file = file.map(|f| f.path()).unwrap_or_default();
            if file.extension().is_some_and(|e| e == "txt") {
                let said = std::fs::read(&file).unwrap_or_default();
                let said = String::from_utf8_lossy(&said);
                eprintln!("--- {}:\n{said}", file.display());
            }
        }
    }
}

impl Host {
    fn new() -> Host {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        crate::gate_scripts::copy_gate_scripts(&repo);
        crate::gate_scripts::copy_with_own_hosts(&repo, "build-host");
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
        for d in ["bin", "home/work", "home/data/ws", "home-nuc/work", "out"] {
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
        // ⟨TLS-504⟩ The hosts' MemAvailable: `mem-gb` GB, this machine's without that file.
        let awk = "#!/bin/bash\nif [[ \"$*\" == *MemAvailable* && -e \"$STUB_DIR/mem-gb\" ]]; then\n\
                   echo $(($(<\"$STUB_DIR/mem-gb\") * 1048576))\nelse\nexec /usr/bin/awk \"$@\"\nfi\n";
        // ⟨TLS-497⟩ The hosts' disk: `df-gb` GB free, 100 without that file.
        let df = "#!/bin/bash\ngb=$(cat \"$STUB_DIR/df-gb\" 2>/dev/null || echo 100)\n[ \"$gb\" != x ] || exit 1\n\
                  echo Filesystem; echo \"d 1 1 $((gb * 1048576)) 1% /\"\n";
        for (name, text) in [("bin/ssh", SSH), ("bin/df", df), ("bin/awk", awk)] {
            std::fs::write(h.path(name), text).unwrap();
            std::fs::set_permissions(h.path(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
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
            "[url \"{}/\"]\n\tinsteadOf = build@server1.invalid:work/\n",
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

    // status, per host: one line naming the lanes, one naming the waiters. Two places on
    // server1, one on the NUC; a host that is down does not hide the other.
    let (code, text) = h.run(&["status"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(text.lines().count(), 4, "{text}");
    assert!(
        text.starts_with("build-host: server1: up, ")
            && text.contains(", runs free/free; lanes: repo")
            && text.contains("\nbuild-host: nuc: up, ")
            && text.contains(", runs free; lanes: none"),
        "{text}"
    );
    let (code, text) = h.run(&["status"], &[("NUC_DOWN", "1")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("server1: up, ") && text.contains("nuc unavailable"),
        "{text}"
    );
}

/// ⟨TLS-488⟩ The machines' addresses stand in a private file: without one whole line for each,
/// nothing is called.
#[test]
fn nothing_runs_without_both_hosts_in_the_private_file() {
    let h = Host::new();
    let (one, two) = ("server1=build@server1.invalid\n", "nuc=build@nuc.invalid\n");
    for text in [
        String::new(),
        one.into(),
        two.into(),
        format!("{one}nuc=build@-o x\n"),
        format!("{one}{two}{two}"),
    ] {
        std::fs::write(h.path("hosts"), &text).unwrap();
        for args in [&["status"][..], &["run", "--", "true"]] {
            let (code, said) = h.run(args, &[]);
            assert_eq!(code, Some(2), "{text:?}: {said}");
            assert!(said.contains("must name both hosts"), "{text:?}: {said}");
        }
    }
    assert!(!h.path("ssh-calls").exists());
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

/// Waits up to 60 s for `done`; panics with `what`.
fn until(what: &str, done: &dyn Fn() -> bool) {
    let began = std::time::Instant::now();
    while !done() {
        assert!(began.elapsed().as_secs() < 60, "never: {what}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

impl Host {
    /// A client in a process group of its own, its output in `<name>.txt`.
    fn client(&self, name: &str, args: &[&str]) -> crate::cdo_slot::Reap {
        let out = std::fs::File::create(self.path(&format!("{name}.txt"))).unwrap();
        let mut cmd = self.cmd(args, &[]);
        cmd.stderr(out.try_clone().unwrap()).stdout(out);
        crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap())
    }

    /// The run id `client(name)` printed.
    fn run_id(&self, name: &str) -> String {
        let file = self.path(&format!("{name}.txt"));
        let id = || {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let rest = text.split_once("build-host: run ")?.1.to_string();
            Some(rest.split_once(':')?.0.to_string())
        };
        until("the client names its run", &|| id().is_some());
        id().unwrap()
    }

    /// Nobody holds server1's lock `name` (a lock never made is free).
    fn free(&self, name: &str) -> bool {
        let lock = self.path("home/work/locks").join(name);
        !lock.exists()
            || Command::new("flock")
                .arg("-n")
                .arg(lock)
                .arg("true")
                .status()
                .unwrap()
                .success()
    }
}

/// Live processes whose environment names `run`.
fn marked(run: &str) -> Vec<u32> {
    let mark = format!("BUILD_HOST_RUN={run}");
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().to_str()?.parse().ok())
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/environ"))
                .is_ok_and(|env| env.split(|b| *b == 0).any(|v| v == mark.as_bytes()))
        })
        .collect()
}

fn alive(pid_file: &Path) -> bool {
    let pid = std::fs::read_to_string(pid_file).unwrap();
    std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
        .is_ok_and(|s| !s.rsplit_once(')').unwrap().1.starts_with(" Z"))
}

fn kill(target: String, signal: &str) {
    let ok = Command::new("kill")
        .args([signal, "--", &target])
        .status()
        .unwrap();
    assert!(ok.success(), "kill {signal} {target}");
}

/// A command with three processes, each known by one thing only. `a` and `b` left its tree
/// (re-parented, in sessions of their own): `a` carries the run's mark; `b` has an empty
/// environment and only the lane lock it inherited. `c` has neither, but the command
/// started it; it ignores TERM, so it is still there when its parent is gone. Each writes its PID.
/// `b` and `c` end by themselves after 120 s, should a test fail.
/// Its parent is the run's own shell there (`shell.pid`).
const STRAYS: &str = "echo $PPID > \"$1/shell.pid\"; (setsid sh -c 'echo $$ > \"$0/a.pid\"; exec sleep 300' \"$1\" &); \
    (setsid env -i /bin/sh -c 'echo $$ > \"$0/b.pid\"; exec /bin/sleep 120' \"$1\" &); \
    env -i /bin/sh -c 'trap \"\" TERM; echo $$ > \"$0/c.pid\"; i=0; \
        while [ $i -lt 120 ]; do /bin/sleep 1; i=$((i+1)); done' \"$1\" 5>&- & \
    for p in a b c; do while [ ! -s \"$1/$p.pid\" ]; do sleep 0.1; done; done; \
    echo up > \"$1/up\"; sleep 300";

/// Which of `STRAYS`' three processes live.
fn strays(dir: &Path) -> Vec<&'static str> {
    ["a", "b", "c"]
        .into_iter()
        .filter(|p| alive(&dir.join(format!("{p}.pid"))))
        .collect()
}

/// ⟨TLS-426⟩ A run whose client is killed ends there with everything it started, also what
/// left its process tree, and gives back its lane, its run slot and the CDO slot: a running
/// one (the client's whole group killed) and one still waiting for the CDO slot (only the
/// client itself killed, its ssh left). A run of another lane beside them goes on.
#[test]
fn a_killed_client_leaves_nothing_on_server1() {
    let h = Host::new();
    for d in ["one", "other"] {
        std::fs::create_dir_all(h.path(d)).unwrap();
    }
    let one = h.path("one").display().to_string();
    let other = h.path("other").display().to_string();
    let running = h.client(
        "one",
        &["run", "--cdo", "--", "sh", "-c", STRAYS, "sh", &one],
    );
    until("the run is up", &|| h.path("one/up").exists());
    let run = h.run_id("one");
    assert!(!marked(&run).is_empty(), "precondition: marked processes");
    assert!(!h.free("cdo.lock"), "precondition: the CDO slot is held");
    assert!(!h.free("lane-repo.lock"), "precondition: the lane is held");

    // A second lane's run waits for the CDO slot; only its client is killed.
    let waiting = h.client(
        "waits",
        &["run", "--cdo", "--lane", "l2", "--", "touch", "ran"],
    );
    let waits = h.run_id("waits");
    until("it waits for the CDO slot with its lane taken", &|| {
        !h.free("lane-l2.lock")
    });
    // TLS-436: waiting for the CDO slot it holds no run place.
    assert!(
        h.free("build0.lock") || h.free("build1.lock"),
        "a run waiting for the CDO slot holds no run place"
    );
    kill(waiting.0.id().to_string(), "-KILL");
    until("the waiting run is gone", &|| marked(&waits).is_empty());
    assert!(h.free("lane-l2.lock"), "the waiting run's lane");
    assert!(!h.free("cdo.lock"), "the running one still holds its slot");
    assert!(!h.path("home/work/wt/l2/ran").exists());

    let bystander = h.client(
        "other",
        &[
            "run", "--lane", "l9", "--", "sh", "-c", STRAYS, "sh", &other,
        ],
    );
    until("the other lane's run is up", &|| {
        h.path("other/up").exists()
    });
    let other_run = h.run_id("other");

    kill(format!("-{}", running.0.id()), "-KILL");
    until("the run is gone", &|| {
        marked(&run).is_empty() && strays(&h.path("one")).is_empty()
    });
    for lock in ["cdo.lock", "lane-repo.lock"] {
        assert!(h.free(lock), "{lock} is still held");
    }
    let slots = [h.free("build0.lock"), h.free("build1.lock")];
    assert_eq!(
        slots.iter().filter(|f| **f).count(),
        1,
        "only the other lane's run slot is held: {slots:?}"
    );

    // The other lane's run never noticed.
    assert_eq!(strays(&h.path("other")), ["a", "b", "c"]);
    assert!(!marked(&other_run).is_empty() && !h.free("lane-l9.lock"));
    // Its own shell there gets a TERM, with its client alive: the same end.
    let shell = std::fs::read_to_string(h.path("other/shell.pid")).unwrap();
    kill(shell.trim().to_string(), "-TERM");
    until("the other run is gone", &|| {
        marked(&other_run).is_empty()
            && h.free("lane-l9.lock")
            && strays(&h.path("other")).is_empty()
    });
    drop(bystander);
}

/// ⟨TLS-426⟩ `stop <run>` ends a run from the checkout that started it, and says so; from
/// another lane's checkout, for an id this machine never started or for no id it refuses
/// and asks server1 nothing.
#[test]
fn stop_ends_only_the_own_lanes_run() {
    let h = Host::new();
    std::fs::create_dir_all(h.path("one")).unwrap();
    let one = h.path("one").display().to_string();
    let mut client = h.client(
        "one",
        &["run", "--cdo", "--", "sh", "-c", STRAYS, "sh", &one],
    );
    until("the run is up", &|| h.path("one/up").exists());
    let run = h.run_id("one");

    let theirs = h.path("theirs");
    crate::git::run(h.dir.path(), &["init", "-q", "theirs"]);
    let calls = || std::fs::read_to_string(h.path("ssh-calls")).unwrap();
    let before = calls();
    let stop = |dir: &Path, id: &str| {
        let out = h.cmd(&["stop", id], &[]).current_dir(dir).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        (out.status.code(), text)
    };
    let (code, text) = stop(&theirs, &run);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("another lane's checkout"), "{text}");
    for id in ["20260101T000000Z-repo-1", "../one", "repo", ""] {
        let (code, text) = stop(&h.repo, id);
        assert_eq!(code, Some(2), "{id:?}: {text}");
    }
    assert_eq!(calls(), before, "a refused stop called ssh");
    assert_eq!(strays(&h.path("one")), ["a", "b", "c"]);
    assert!(!h.free("cdo.lock"));

    // The lane's next run waits for the lane lock: it has it open, but does not hold it.
    let next_dir = h.path("next-ran").display().to_string();
    let mut next = h.client("next", &["run", "--", "touch", &next_dir]);
    let next_run = h.run_id("next");
    let lock = h.path("home/work/locks/lane-repo.lock");
    until("the next run waits for the lane", &|| {
        marked(&next_run)
            .iter()
            .any(|p| std::fs::read_link(format!("/proc/{p}/fd/5")).is_ok_and(|l| l == lock))
    });

    let (code, text) = stop(&h.repo, &run);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(&format!("run {run}: ended ")), "{text}");
    assert_eq!(strays(&h.path("one")), [""; 0], "{text}");
    assert!(marked(&run).is_empty() && h.free("cdo.lock"), "{text}");
    // Its client says so, with a code of its own; the waiting one now has the lane, and runs.
    assert_eq!(client.0.wait().unwrap().code(), Some(77));
    assert_eq!(next.0.wait().unwrap().code(), Some(0));
    assert!(h.path("next-ran").exists());
}

/// ⟨TLS-426⟩ What `stop` leaves alone, and what it says. A process that names another run is
/// not ended though it holds the lane lock beside one of this run's (the lane's next run just
/// then); one that names no run and holds the lane when nothing of the run is left is named,
/// exit 1. A run stopped before it started never starts. And a client ends with its run.
#[test]
fn stop_ends_nothing_it_cannot_prove() {
    let h = Host::new();
    let dir = h.dir.path().display().to_string();
    let end = |pid_file: &str| {
        let pid = std::fs::read_to_string(h.path(pid_file)).unwrap();
        kill(pid.trim().to_string(), "-KILL");
    };
    // Run `script`, which leaves processes that write `<x>.pid`; then stop the ended run.
    let leave_and_stop = |script: &str| {
        let before = h.runs();
        let (code, text) = h.run(&["run", "--", "sh", "-c", script, "sh", &dir], &[]);
        assert_eq!(code, Some(0), "{text}");
        let run = h.runs().into_iter().find(|r| !before.contains(r)).unwrap();
        let run = run.file_name().unwrap().to_str().unwrap().to_string();
        h.run(&["stop", &run], &[])
    };

    let (code, text) = leave_and_stop(
        "(setsid sh -c 'echo $$ > \"$0/own.pid\"; exec sleep 120' \"$1\" >&- 2>&- &); \
         (BUILD_HOST_RUN=another setsid sh -c 'echo $$ > \"$0/next.pid\"; exec sleep 120' \"$1\" >&- 2>&- &); \
         while [ ! -s \"$1/own.pid\" ] || [ ! -s \"$1/next.pid\" ]; do sleep 0.1; done",
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(!alive(&h.path("own.pid")), "{text}");
    assert!(
        alive(&h.path("next.pid")),
        "ended another run's process: {text}"
    );
    end("next.pid");

    let (code, text) = leave_and_stop(
        "(setsid env -i /bin/sh -c 'echo $$ > \"$0/bare.pid\"; exec /bin/sleep 120' \"$1\" >&- 2>&- &); \
         while [ ! -s \"$1/bare.pid\" ]; do sleep 0.1; done",
    );
    let pid = std::fs::read_to_string(h.path("bare.pid")).unwrap();
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(&format!("still held by [{}]", pid.trim())),
        "{text}"
    );
    assert!(alive(&h.path("bare.pid")), "{text}");
    // A run that only waits for that lane has the lock open and does not hold it: its stop
    // ends the run, never the holder.
    let waiting = h.client("waiting", &["run", "--", "true"]);
    let run = h.run_id("waiting");
    let lock = h.path("home/work/locks/lane-repo.lock");
    until("a run waits for the lane", &|| {
        marked(&run)
            .iter()
            .any(|p| std::fs::read_link(format!("/proc/{p}/fd/5")).is_ok_and(|l| l == lock))
    });
    let (code, text) = h.run(&["stop", &run], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        marked(&run).is_empty() && alive(&h.path("bare.pid")),
        "{text}"
    );
    drop(waiting);
    end("bare.pid");

    // Stopped while its client pushes: the stub's first push waits for the stop.
    let mut cmd = h.cmd(&["run", "--", "touch", &format!("{dir}/ran")], &[]);
    let out = std::fs::File::create(h.path("early.txt")).unwrap();
    cmd.env("SSH_PUSH_WAITS", h.path("go"))
        .stderr(out.try_clone().unwrap())
        .stdout(out);
    let mut early = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    let (code, text) = h.run(&["stop", &h.run_id("early")], &[]);
    assert_eq!(code, Some(0), "{text}");
    std::fs::write(h.path("go"), "").unwrap();
    assert_eq!(early.0.wait().unwrap().code(), Some(77));
    let text = std::fs::read_to_string(h.path("early.txt")).unwrap();
    assert!(text.contains("was stopped by build-host stop"), "{text}");
    assert!(!h.path("ran").exists());

    // The client waits for no sign of life of its own (one every 5 s) after the run's end.
    let (code, text) = h.run(&["run", "--", "date", "+at=%s%N"], &[]);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    assert_eq!(code, Some(0), "{text}");
    let at = text.lines().find_map(|l| l.strip_prefix("at=")).unwrap();
    let late = now.saturating_sub(at.parse().unwrap()) / 1_000_000;
    assert!(late < 3000, "the client ended {late} ms after its command");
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

    // ⟨TLS-497⟩ Too little disk, or a df that says nothing; `status` names it.
    for (gb, free) in [("24", "24"), ("x", "0")] {
        std::fs::write(h.path("df-gb"), gb).unwrap();
        let (code, text) = h.run(&touch, &[]);
        assert_eq!(code, Some(75), "{text}");
        let why = format!("only {free} GB of disk free, 25 GB needed");
        assert!(text.contains(&why), "{text}");
        assert!(!ran.exists());
    }
    std::fs::write(h.path("df-gb"), "25").unwrap();
    let (_, text) = h.run(&["status"], &[]);
    assert!(
        text.contains(" GB available, 25 GB of disk free; "),
        "{text}"
    );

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
        vec!["run", "--lane", "x.lock", "--", "true"],
        vec!["run", "--lane", "x.", "--", "true"],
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

/// A client running `sh -c <script> sh <dir> <name>` in lane `name`, after `extra` flags.
fn job(h: &Host, name: &str, extra: &[&str], script: &str) -> crate::cdo_slot::Reap {
    let dir = h.path("t").display().to_string();
    let mut args = vec!["run"];
    args.extend_from_slice(extra);
    args.extend(["--lane", name, "--", "sh", "-c", script, "sh", &dir, name]);
    h.client(name, &args)
}

/// ⟨TLS-436⟩ A `--cdo` run waiting for the CDO slot holds no run place: with one `--cdo` run
/// going and a second waiting, a plain run of another lane starts at once.
#[test]
fn a_run_waiting_for_the_cdo_slot_holds_no_place() {
    let h = Host::new();
    std::fs::create_dir_all(h.path("t")).unwrap();
    let up = "touch \"$1/$2\"; sleep 300";
    let _x = job(&h, "x", &["--cdo"], up);
    until("x runs", &|| h.path("t/x").exists());
    let _y = job(&h, "y", &["--cdo"], up);
    until("y waits for the CDO slot", &|| !h.free("lane-y.lock"));
    let _z = job(&h, "z", &[], up);
    until("a plain run starts beside them", &|| h.path("t/z").exists());
    assert!(!h.path("t/y").exists(), "y never had the CDO slot");
}

/// Runs `a` and `c`, one on each run place, for 300 s. A client that ends before both run, or
/// 60 s without them, fails with the state of each (`Host`'s drop prints their output).
fn both_places_held(h: &Host) -> [crate::cdo_slot::Reap; 2] {
    std::fs::create_dir_all(h.path("t")).unwrap();
    let up = "touch \"$1/$2\"; sleep 300";
    let mut held = [job(h, "a", &[], up), job(h, "c", &[], up)];
    let began = std::time::Instant::now();
    while !(h.path("t/a").exists() && h.path("t/c").exists()) {
        let ended = held.each_mut().map(|r| r.0.try_wait().unwrap());
        if ended.iter().any(Option::is_some) || began.elapsed().as_secs() >= 60 {
            let waited = began.elapsed();
            panic!("never: both places held, after {waited:?}; a and c ended: {ended:?}");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    held
}

/// ⟨TLS-511⟩ Two lanes that are new on the host start at once: each gets its worktree. git dies on
/// an entry that another `worktree add` has half made, so here the first one to add leaves such an
/// entry for 3 s, once both lanes are past their pushes, before it goes on.
/// ⟨TLS-515⟩ And the host's repo stands half made for 3 s: the second lane waits, and finds a
/// whole one. The grammar's was left half made by an init that was killed: it is completed.
#[test]
fn two_new_lanes_get_their_worktrees_at_once() {
    let h = Host::new();
    std::fs::create_dir_all(h.path("home/work/grammar.git")).unwrap();
    let git = "#!/bin/bash\ncase \"$*\" in \"init -q --bare alsem.git\")\n\
        echo >> \"$STUB_DIR/inits\"; mkdir -p alsem.git; sleep 3 ;;\n\
        \"-C alsem.git worktree add \"*)\n\
        if mkdir \"$STUB_DIR/first\" 2>/dev/null; then\n\
        until [ -e locks/lane-a.lock ] && [ -e locks/lane-c.lock ]; do sleep 0.1; done\n\
        d=alsem.git/worktrees/half; mkdir -p $d; echo initializing > $d/locked\n\
        echo \"$PWD/wt/half/.git\" > $d/gitdir; echo \"${@: -1}\" > $d/HEAD; : > $d/commondir\n\
        touch \"$STUB_DIR/half-made\"; sleep 3; rm -r $d\n\
        else until [ -e \"$STUB_DIR/half-made\" ]; do sleep 0.1; done; fi ;;\nesac\n\
        exec /usr/bin/git \"$@\"\n";
    std::fs::write(h.path("bin/git"), git).unwrap();
    std::fs::set_permissions(h.path("bin/git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let _held = both_places_held(&h);
    assert!(h.path("half-made").exists(), "precondition: a half entry");
    let inits = std::fs::read_to_string(h.path("inits")).unwrap();
    assert_eq!(inits.lines().count(), 1, "both lanes made the repo");
}

/// Waits until `lane` has a ticket in the line for `what` (`cdo` or `run`); the PID it names.
fn queued(h: &Host, what: &str, lane: &str) -> String {
    let dirs = ["home", "home-nuc"].map(|d| h.path(d).join(format!("work/locks/queue-{what}")));
    let pid = || {
        dirs.iter()
            .flat_map(std::fs::read_dir)
            .flatten()
            .filter_map(|e| e.unwrap().file_name().into_string().ok())
            .find(|n| n.split('.').nth(1) == Some(lane))
            .map(|n| n.rsplit('.').next().unwrap().to_string())
    };
    until(&format!("{lane} waits"), &|| pid().is_some());
    pid().unwrap()
}

/// ⟨TLS-486⟩ ⟨TLS-436⟩ A `--cdo` run that waits for a place leaves the CDO slot free, and still
/// gets the next place before plain runs, also one that came before it. Both places are held;
/// `d`, `b` (`--cdo`) and `e` wait in that order; one place frees: `b` runs first.
#[test]
fn a_cdo_run_takes_the_slot_only_with_a_place() {
    let h = Host::new();
    let [a, _c] = both_places_held(&h);
    // Each run writes what it saw there when it began, then its own name.
    let seen = "ls \"$1\" > \"$1/$2.seen\"; touch \"$1/$2\"";
    let _d = job(&h, "d", &[], seen);
    queued(&h, "run", "d");
    let _b = job(&h, "b", &["--cdo"], seen);
    queued(&h, "cdo", "b");
    let _e = job(&h, "e", &[], seen);
    queued(&h, "run", "e");
    // Longer than a `--cdo` run's second between two tries.
    for _ in 0..5 {
        std::thread::sleep(std::time::Duration::from_millis(400));
        let (_, text) = h.run(&["status"], &[]);
        assert!(text.contains("cdo slot free, "), "{text}");
        assert!(
            text.contains("for a run place: the first cdo run, d since "),
            "{text}"
        );
    }
    assert!(!h.path("t/b").exists(), "precondition: b waits for a place");
    kill(format!("-{}", a.0.id()), "-KILL");
    until("b ran", &|| h.path("t/b").exists());
    let before_b = std::fs::read_to_string(h.path("t/b.seen")).unwrap();
    assert!(
        !before_b.lines().any(|l| l == "d" || l == "e"),
        "a plain run went first: {before_b}"
    );
    until("d and e ran after it", &|| {
        h.path("t/d").exists() && h.path("t/e").exists()
    });
}

/// ⟨TLS-486⟩ `--cdo` runs that all wait for a place run in order of arrival, one at a time, also
/// when both places free at once. `x`, the first, is stopped for a while: nobody overtakes it.
#[test]
fn waiting_cdo_runs_take_their_turns() {
    let h = Host::new();
    let held = both_places_held(&h);
    let one = "mkdir \"$1/in\" || touch \"$1/two\"; echo \"$2\" >> \"$1/order\"; sleep 2; rmdir \"$1/in\"";
    let (mut waiting, mut pids) = (Vec::new(), Vec::new());
    for lane in ["x", "y", "z"] {
        waiting.push(job(&h, lane, &["--cdo"], one));
        pids.push(queued(&h, "cdo", lane));
    }
    // Not in the middle of a try: it would hold everyone back by its lock, not by its ticket.
    until("x is stopped between two tries", &|| {
        kill(pids[0].clone(), "-STOP");
        std::thread::sleep(std::time::Duration::from_millis(100));
        let between = h.free("cdo-next.lock");
        if !between {
            kill(pids[0].clone(), "-CONT");
        }
        between
    });
    for run in &held {
        kill(format!("-{}", run.0.id()), "-KILL");
    }
    until("both places are given up", &|| {
        h.free("lane-a.lock") && h.free("lane-c.lock")
    });
    std::thread::sleep(std::time::Duration::from_secs(3));
    let overtaken = h.path("t/order").exists();
    kill(pids[0].clone(), "-CONT");
    assert!(!overtaken, "a later run overtook x");
    let order = || std::fs::read_to_string(h.path("t/order")).unwrap_or_default();
    until("all three ran", &|| order().lines().count() == 3);
    assert_eq!(order(), "x\ny\nz\n");
    assert!(!h.path("t/two").exists(), "two --cdo runs at once");
}

/// ⟨TLS-486⟩ A `--cdo` run killed while it waits for a place leaves nothing taken and holds nobody
/// back: the plain run after it gets the next place.
#[test]
fn a_killed_cdo_waiter_holds_nobody_back() {
    let h = Host::new();
    let [a, _c] = both_places_held(&h);
    let b = job(&h, "b", &["--cdo"], "true");
    queued(&h, "cdo", "b");
    let _d = job(&h, "d", &[], "touch \"$1/$2\"");
    queued(&h, "run", "d");
    kill(format!("-{}", b.0.id()), "-KILL");
    until("b has ended there", &|| h.free("lane-b.lock"));
    kill(format!("-{}", a.0.id()), "-KILL");
    until("d ran", &|| h.path("t/d").exists());
    let (_, text) = h.run(&["status"], &[]);
    assert!(text.contains("cdo slot free, "), "{text}");
    let nobody = "for the cdo slot: nobody; for a run place: nobody";
    assert!(text.contains(nobody), "{text}");
}

/// ⟨TLS-486⟩ A `--cdo` run whose own lane is busy cannot start, so it keeps no place from others:
/// `c` has a run going and a `--cdo` run waiting behind it; `d` gets the place `a` frees.
#[test]
fn a_cdo_run_behind_its_own_lane_holds_nobody_back() {
    let h = Host::new();
    let [a, _c] = both_places_held(&h);
    let _second = h.client("second", &["run", "--cdo", "--lane", "c", "--", "true"]);
    let run = h.run_id("second");
    until("the second run is there", &|| !marked(&run).is_empty());
    let _d = job(&h, "d", &[], "touch \"$1/$2\"");
    queued(&h, "run", "d");
    std::thread::sleep(std::time::Duration::from_secs(2));
    kill(format!("-{}", a.0.id()), "-KILL");
    until("d ran", &|| h.path("t/d").exists());
}

/// ⟨TLS-474⟩ The CDO slot goes to its waiters in arrival order, and `status` names holder and
/// waiters. `x` holds it; `g`, `a`, `k`, `b` and `c` come in that order. `g` and `a` give up after
/// 10 s: `g` never comes back and holds up nobody, `a` asks again at once and keeps its place
/// before `b`. `k` is killed and holds up nobody. `c` gave up long ago: that place is gone.
#[test]
fn the_cdo_slot_serves_in_arrival_order() {
    let h = Host::new();
    std::fs::create_dir_all(h.path("t")).unwrap();
    let locks = h.path("home/work/locks");
    std::fs::create_dir_all(&locks).unwrap();
    // `c` gave up at the start of time, first of all.
    std::fs::write(locks.join("left-cdo-c"), "1 1\n").unwrap();
    let queued = |lane: &str| {
        let dir = locks.join("queue-cdo");
        let names = std::fs::read_dir(dir).into_iter().flatten();
        names
            .filter_map(|e| e.unwrap().file_name().into_string().ok())
            .any(|n| n.split('.').nth(1) == Some(lane))
    };
    let wait = |lane: &str| until(&format!("{lane} waits"), &|| queued(lane));
    let note = "echo \"$2\" >> \"$1/order\"";
    let x = job(&h, "x", &["--cdo"], "touch \"$1/x\"; sleep 300");
    until("x runs", &|| h.path("t/x").exists());

    let gives_up = |lane: &str| {
        let args = ["run", "--cdo", "--lane", lane, "--", "true"];
        let mut cmd = h.cmd(&args, &[("ALSEM_BUILD_HOST_WAIT_S", "10")]);
        let client = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
        wait(lane);
        client
    };
    let mut gone = gives_up("g");
    let mut first = gives_up("a");
    let k = job(&h, "k", &["--cdo"], note);
    wait("k");
    let _b = job(&h, "b", &["--cdo"], note);
    wait("b");
    let _c = job(&h, "c", &["--cdo"], note);
    wait("c");
    assert_eq!(gone.0.wait().unwrap().code(), Some(75), "g gave up");
    assert_eq!(first.0.wait().unwrap().code(), Some(75), "a gave up");
    let _a = job(&h, "a", &["--cdo"], note);
    wait("a");
    kill(format!("-{}", k.0.id()), "-KILL");
    until("k is no waiter", &|| {
        !h.run(&["status"], &[]).1.contains("k since")
    });

    let (_, text) = h.run(&["status"], &[]);
    assert!(text.contains("cdo slot held by x since "), "{text}");
    assert!(text.contains("for a run place: nobody"), "{text}");
    let waiting = text.split_once("for the cdo slot: ").expect("the queue").1;
    let names = waiting.split(';').next().unwrap().split(", ");
    let names: Vec<_> = names.map(|n| n.split(' ').next().unwrap()).collect();
    assert_eq!(names, ["a", "b", "c"], "{text}");

    kill(format!("-{}", x.0.id()), "-KILL");
    let order = || std::fs::read_to_string(h.path("t/order")).unwrap_or_default();
    until("all three ran", &|| order().lines().count() == 3);
    assert_eq!(order(), "a\nb\nc\n");
}

/// ⟨TLS-474⟩ Plain runs get the run places in arrival order. Both are held, one by an old copy of
/// the script, which takes the lock with no ticket and no note: `status` cannot name it, and the
/// queue goes on. `d`, `e` and `f` wait in that order; one place frees and serves them in turn.
#[test]
fn plain_runs_get_the_places_in_arrival_order() {
    let h = Host::new();
    std::fs::create_dir_all(h.path("t")).unwrap();
    let up = "touch \"$1/$2\"; sleep 300";
    let x = job(&h, "x", &[], up);
    until("x runs", &|| h.path("t/x").exists());
    let mut old = Command::new("flock");
    old.arg(h.path("home/work/locks/build1.lock"))
        .args(["sleep", "300"]);
    let _old = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut old).spawn().unwrap());
    until("the old copy holds a place", &|| !h.free("build1.lock"));
    let (_, text) = h.run(&["status"], &[]);
    assert!(text.contains("runs held by x since "), "{text}");
    assert!(text.contains("/held by ?;"), "{text}");
    let mut waiting = Vec::new();
    // ⟨TLS-529⟩ With two places a short run (`e`) changes nothing in the order.
    for (i, (lane, short)) in [("d", &[][..]), ("e", &["--short"]), ("f", &[])]
        .into_iter()
        .enumerate()
    {
        waiting.push(job(&h, lane, short, "echo \"$2\" >> \"$1/order\""));
        until("it waits", &|| {
            std::fs::read_dir(h.path("home/work/locks/queue-run"))
                .is_ok_and(|names| names.count() == i + 1)
        });
    }
    kill(format!("-{}", x.0.id()), "-KILL");
    let order = || std::fs::read_to_string(h.path("t/order")).unwrap_or_default();
    until("all three ran", &|| order().lines().count() == 3);
    assert_eq!(order(), "d\ne\nf\n");
}

/// ⟨TLS-492⟩ The runs of one lane start in arrival order. `x` has a run going; `g` gives up after
/// 20 s and asks again, so it keeps its place before `d`, `e` and `f`; `b`, which came in between,
/// does not get it. `e` is killed while it waits and holds up nobody.
#[test]
fn the_runs_of_one_lane_start_in_arrival_order() {
    let h = Host::new();
    std::fs::create_dir_all(h.path("t")).unwrap();
    let _x = job(
        &h,
        "x",
        &[],
        "touch \"$1/x\"; until [ -e \"$1/go\" ]; do sleep 0.2; done",
    );
    until("x runs", &|| h.path("t/x").exists());
    let line = h.path("home/work/locks/queue-lane-x");
    let waiting = |n: usize| {
        until(&format!("{n} wait"), &|| {
            std::fs::read_dir(&line).is_ok_and(|names| names.count() == n)
        });
    };
    let order = h.path("t/order");
    // One command for all, on trees of their own.
    let ask = |name: &str, wait: &str| {
        let note = format!("echo {name} >> '{}'\n", order.display());
        std::fs::write(h.repo.join("note.sh"), note).unwrap();
        let args = ["run", "--lane", "x", "--", "sh", "note.sh"];
        let mut cmd = h.cmd(&args, &[("ALSEM_BUILD_HOST_WAIT_S", wait)]);
        crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap())
    };
    let mut g = ask("g", "20");
    waiting(1);
    let _d = ask("d", "300");
    waiting(2);
    let e = ask("e", "300");
    waiting(3);
    let _f = ask("f", "300");
    waiting(4);
    assert_eq!(g.0.wait().unwrap().code(), Some(75), "g gave up");
    waiting(3);
    let _b = ask("b", "300");
    waiting(4);
    let _g = ask("g", "300");
    waiting(5);
    kill(format!("-{}", e.0.id()), "-KILL");
    std::fs::write(h.path("t/go"), "").unwrap();
    let order = || std::fs::read_to_string(&order).unwrap_or_default();
    until("the four left ran", &|| order().lines().count() == 4);
    assert_eq!(order(), "g\nd\nf\nb\n");
}

/// The objects in each push this test's ssh saw, oldest first (0 for no pack).
fn pushed_objects(h: &Host) -> Vec<u32> {
    let mut files: Vec<_> = std::fs::read_dir(h.dir.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("sent.")
        })
        .collect();
    files.sort();
    files
        .iter()
        .map(|f| {
            let b = std::fs::read(f).unwrap();
            b.windows(12)
                .find(|w| &w[..8] == b"PACK\0\0\0\x02")
                .map_or(0, |w| u32::from_be_bytes(w[8..12].try_into().unwrap()))
        })
        .collect()
}

/// ⟨TLS-437⟩ Each bare repo keeps `refs/keep/<lane>` at what the lane ran last, through the
/// sweep, so a push sends only what server1 lacks: a second run of the same commit sends no
/// object at all. The kept ref follows a new commit.
#[test]
fn a_push_sends_only_what_server1_lacks() {
    let h = Host::new();
    let keep = |r: &str| {
        let out = crate::git::run(
            &h.path(r),
            &["for-each-ref", "--format=%(objectname)", "refs/keep/repo"],
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let head = || {
        let out = crate::git::run(&h.repo, &["rev-parse", "HEAD"]);
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let (code, text) = h.run(&["run", "--", "true"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let first = pushed_objects(&h);
    assert!(
        first.len() == 2 && first.iter().all(|n| *n > 0),
        "precondition: {first:?}"
    );
    assert_eq!(keep("home/work/alsem.git"), head());
    assert_eq!(keep("home/work/grammar.git"), h.grammar);

    let (code, text) = h.run(&["run", "--", "true"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        pushed_objects(&h)[2..],
        [0, 0],
        "the second run sent objects again"
    );

    std::fs::write(h.repo.join("new.txt"), "x").unwrap();
    crate::git::run(&h.repo, &["add", "new.txt"]);
    crate::git::run(&h.repo, &["commit", "-qm", "next"]);
    let (code, text) = h.run(&["run", "--", "true"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        keep("home/work/alsem.git"),
        head(),
        "the kept ref follows the lane"
    );
    assert_eq!(h.build_refs(), "", "refs/build/* left on server1");
}

/// ⟨TLS-439⟩ Before the command, a run removes the cargo record folder of any workspace crate
/// (every package a tracked Cargo.toml names, al-syntax too, in any profile or target triple)
/// whose dep-info names the sources of a copy, one line each, and the command still runs. A
/// normal record, another crate's record and a folder not shaped `<crate>-<16 hex>` stay. An
/// al-sem Cargo.toml under target/ only warns.
#[test]
fn a_record_naming_a_crate_copy_is_removed() {
    let h = Host::new();
    // target/ is ignored, as in the real repo, so the run's `git clean` keeps it.
    std::fs::write(h.repo.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(h.repo.join("Cargo.toml"), "[package]\nname = \"al-sem\"\n").unwrap();
    std::fs::create_dir_all(h.repo.join("crates/al-syntax")).unwrap();
    std::fs::write(
        h.repo.join("crates/al-syntax/Cargo.toml"),
        "[package]\nname = \"al-syntax\"\n",
    )
    .unwrap();
    crate::git::run(
        &h.repo,
        &[
            "add",
            ".gitignore",
            "Cargo.toml",
            "crates/al-syntax/Cargo.toml",
        ],
    );
    crate::git::run(&h.repo, &["commit", "-qm", "two crates"]);
    let wt = h.path("home/work/wt/repo");
    let ran = wt.join("ran");
    let run = || {
        let _ = std::fs::remove_file(&ran);
        let (code, text) = h.run(&["run", "--", "touch", "ran"], &[]);
        assert!(
            code == Some(0) && ran.exists(),
            "the command did not run: {text}"
        );
        text
    };
    run();

    let rec = |dir: &str, file: &str, body: &[u8]| {
        let d = wt.join("target").join(dir);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(file), body).unwrap();
        d
    };
    // Paths as cargo writes them: a length byte before each; the head's are package-relative.
    let normal = rec(
        "release-fast/.fingerprint/al-sem-0123456789abcdef",
        "dep-lib-al_sem",
        b"\x01\x00\x0asrc/lib.rs\x00\x10src/bin/alsem.rs",
    );
    let sem = rec(
        "debug/.fingerprint/al-sem-fedcba9876543210",
        "dep-lib-al_sem",
        b"\x01\x00\x13base-src/src/lib.rs",
    );
    let syn = rec(
        "x86_64-pc-windows-gnu/release/.fingerprint/al-syntax-00112233445566aa",
        "dep-lib-al_syntax",
        b"\x01\x00\x24base-src/crates/al-syntax/src/lib.rs",
    );
    let other = rec(
        "debug/.fingerprint/serde-0123456789abcdef",
        "dep-lib-serde",
        b"\x01\x00\x30/home/x/.cargo/registry/src/serde/src/lib.rs",
    );
    let odd = rec(
        "debug/.fingerprint/al-sem-nothex",
        "dep-lib-al_sem",
        b"\x01\x00\x13base-src/src/lib.rs",
    );
    let copy = wt.join("target/base-src/Cargo.toml");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, "[package]\nname = \"al-sem\"\nversion = \"3.1.0\"\n").unwrap();

    let text = run();
    for (d, gone) in [
        (&sem, true),
        (&syn, true),
        (&normal, false),
        (&other, false),
        (&odd, false),
    ] {
        assert_eq!(!d.exists(), gone, "{}: {text}", d.display());
        let name = d.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            text.contains(&format!("removed {}", d.display())),
            gone,
            "{name}: {text}"
        );
    }
    // ⟨TLS-483⟩ After the line that says the run has started, or an --any run would not show it.
    let (_, after) = text
        .split_once("build-host: run ")
        .and_then(|(_, t)| t.split_once(" in "))
        .unwrap();
    assert!(after.contains("warning: a copy of the crate in"), "{text}");
    assert!(after.contains("build-host: removed "), "{text}");

    std::fs::remove_file(&copy).unwrap();
    let text = run();
    assert!(
        !text.contains("removed ") && !text.contains("warning:"),
        "{text}"
    );
}

impl Host {
    /// The state `--any` needs: origin/master and the grammar's origin/main are public, with
    /// a stand-in for master's privacy-scan (an added line or a message holding PRIVATE is a
    /// hit). Then a commit of the lane that never became public, and `once.sh`, which counts
    /// its runs per host. Returns the lane's commit.
    fn published(&self) -> String {
        let write = |rel: &str, text: &str| std::fs::write(self.repo.join(rel), text).unwrap();
        let git = |args: &[&str]| crate::git::run(&self.repo, args).stdout;
        write(
            "scripts/privacy-scan",
            "#!/usr/bin/env bash\n\
             git log -p --format=%B \"$1..$2\" | grep PRIVATE >/dev/null && exit 1\nexit 0\n",
        );
        git(&["add", "scripts/privacy-scan"]);
        git(&["commit", "-qm", "scan"]);
        git(&["update-ref", "refs/remotes/origin/master", "HEAD"]);
        let main = ["update-ref", "refs/remotes/origin/main", &self.grammar];
        crate::git::run(&self.path("grammar"), &main);
        write("lane.txt", "PRIVATE once\n");
        git(&["add", "lane.txt"]);
        git(&["commit", "-qm", "history that stays here"]);
        write("lane.txt", "clean now\n");
        write("once.sh", "echo x >> \"$HOME/ran\"; cat lane.txt\n");
        let lane = String::from_utf8(git(&["rev-parse", "HEAD"])).unwrap();
        lane.trim().to_string()
    }

    /// Holds a lock of a host (`home` or `home-nuc`) until dropped.
    fn hold(&self, home: &str, lock: &str) -> crate::cdo_slot::Reap {
        let dir = self.path(home).join("work/locks");
        std::fs::create_dir_all(&dir).unwrap();
        let up = self.path(&format!("{home}-{lock}.held"));
        let mut cmd = Command::new("flock");
        cmd.arg(dir.join(lock)).args(["sh", "-c"]);
        cmd.arg(format!("touch '{}'; exec sleep 300", up.display()));
        let held = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
        until("the lock is held", &|| up.exists());
        held
    }

    /// Notes `host` as where `lane` ran last.
    fn last_host(&self, lane: &str, host: &str) {
        std::fs::create_dir_all(self.path("lanes")).unwrap();
        std::fs::write(self.path(&format!("lanes/{lane}.host")), host).unwrap();
    }

    /// How often `once.sh` ran: (server1, NUC).
    fn ran(&self) -> (usize, usize) {
        let n = |home: &str| {
            std::fs::read_to_string(self.path(home).join("ran")).map_or(0, |s| s.lines().count())
        };
        (n("home"), n("home-nuc"))
    }
}

const ANY: [&str; 5] = ["run", "--any", "--", "sh", "once.sh"];

/// ⟨TLS-507⟩ What a run tells kraken's board, under its run folder's name: that it waits (the
/// host by name only when it is fixed), that it runs while it runs, and its exit code. A run
/// that ends before it waited, and every other command, says nothing.
#[test]
fn run_tells_the_board_where_it_is() {
    use crate::board::{Kraken, said};
    let on = |h: &Host| {
        let env = Kraken::Works.install(&h.path("bin"));
        env.into_iter().next().unwrap().1
    };
    let h = Host::new();
    let board = on(&h);
    let env = [("KRAKEN_BOARD", board.as_str())];
    // It ends well only when the board heard `running` meanwhile (at most 20 s).
    let calls = h.path("bin/kraken.calls");
    let heard = format!(
        "for i in $(seq 200); do grep -q ' running ' '{}' && exit 5; sleep 0.1; done",
        calls.display()
    );
    let (code, text) = h.run(&["run", "--", "sh", "-c", &heard], &env);
    assert_eq!(code, Some(5), "{text}");
    let (key, lines) = said(&h.path("bin"));
    assert_eq!(h.runs()[0].file_name().unwrap(), key.as_str());
    let server1 = |exit: &str| {
        [
            "testing waiting --where server1".to_string(),
            "testing running --where server1".to_string(),
            format!("testing ended --exit {exit}"),
        ]
    };
    assert_eq!(lines, server1("5"));
    // One that is over before anyone looked.
    std::fs::remove_file(&calls).unwrap();
    let (code, text) = h.run(&["run", "--", "true"], &env);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(said(&h.path("bin")).1, server1("0"));

    // Never started: the host had no place for it.
    std::fs::remove_file(&calls).unwrap();
    let full = [h.hold("home", "build0.lock"), h.hold("home", "build1.lock")];
    let wait = [env[0], ("ALSEM_BUILD_HOST_WAIT_S", "1")];
    let (code, text) = h.run(&["run", "--", "true"], &wait);
    assert_eq!(code, Some(75), "{text}");
    let [waiting, _, ended] = server1("75");
    assert_eq!(said(&h.path("bin")).1, [waiting, ended]);
    drop(full);

    // Refused, or no host answered: nothing, as for the commands that run nothing.
    std::fs::remove_file(&calls).unwrap();
    let down = [env[0], ("SSH_DOWN", "1")];
    let (code, text) = h.run(&["run", "--", "true"], &down);
    assert_eq!(code, Some(75), "{text}");
    let (code, text) = h.run(&["run", "--any", "--cdo", "--", "true"], &env);
    assert_eq!(code, Some(2), "{text}");
    let (code, text) = h.run(&["status"], &env);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(said(&h.path("bin")).1, [""; 0]);

    // --any waits for whichever is free first.
    let h = Host::new();
    h.published();
    on(&h);
    let _full = [h.hold("home", "build0.lock"), h.hold("home", "build1.lock")];
    let (code, text) = h.run(&ANY, &env);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        said(&h.path("bin")).1,
        [
            "testing waiting ",
            "testing running --where nuc",
            "testing ended --exit 0"
        ]
    );
}

/// ⟨TLS-507⟩ A run that a TERM ended is no exit 0 on the board.
#[test]
fn a_killed_run_is_no_pass_on_the_board() {
    use crate::board::{Kraken, said};
    let h = Host::new();
    let mut cmd = h.cmd(&["run", "--", "sleep", "15"], &[]);
    cmd.envs(Kraken::Works.install(&h.path("bin")));
    cmd.stdout(std::process::Stdio::null());
    let mut child = cmd.spawn().unwrap();
    let heard = |n: usize| said(&h.path("bin")).1.len() >= n;
    until("the board heard that it runs", &|| heard(2));
    // SAFETY: TERM to the build-host this test started, and to it alone.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    assert!(!child.wait().unwrap().success());
    let lines = said(&h.path("bin")).1;
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines[2].starts_with("testing ended ") && !lines[2].ends_with(" 0"),
        "{lines:?}"
    );
}

/// ⟨TLS-507⟩ No kraken changes a run's output or exit.
#[test]
fn a_run_is_the_same_with_any_kraken() {
    crate::board::same_with_any_kraken(|k| {
        let h = Host::new();
        let env = k.install(&h.path("bin"));
        let env: Vec<_> = env.iter().map(|(n, v)| (*n, v.as_str())).collect();
        let (code, text) = h.run(&["run", "--", "sh", "-c", "echo said; exit 5"], &env);
        assert_eq!(code, Some(5), "{k:?}: {text}");
        let text = text.replace(h.dir.path().to_str().unwrap(), "");
        (code, text, crate::board::said(&h.path("bin")).1)
    });
}

/// ⟨TLS-480⟩ `--any`: server1 while it has a free place, the NUC when it has none, and the NUC
/// again while the lane's last run was there. The NUC gets one commit on the public base: the
/// lane's own commit, with a private line in its past, never arrives. Without `--any` nothing
/// goes there.
#[test]
fn an_any_run_goes_to_the_nuc_when_server1_is_full() {
    let h = Host::new();
    let lane = h.published();
    let (code, text) = h.run(&ANY, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("on server1: it is the first choice"),
        "{text}"
    );
    assert_eq!(h.ran(), (1, 0), "{text}");

    let full = [h.hold("home", "build0.lock"), h.hold("home", "build1.lock")];
    let (code, text) = h.run(&ANY, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("clean now"), "{text}");
    assert_eq!(h.ran(), (1, 1), "{text}");
    let nuc = h.path("home-nuc/work/alsem.git");
    let base = crate::git::run(&h.repo, &["rev-parse", "origin/master"]).stdout;
    let parent = crate::git::run(&nuc, &["log", "-1", "--format=%P", "refs/keep/repo"]).stdout;
    assert_eq!(parent, base, "one commit on the public base");
    let mut has = Command::new("git");
    has.arg("-C").arg(&nuc).args(["cat-file", "-e", &lane]);
    let has = has.output().unwrap().status.success();
    assert!(!has, "the lane's own commit is on the NUC");

    let plain = ["run", "--", "sh", "once.sh"];
    let (code, text) = h.run(&plain, &[("ALSEM_BUILD_HOST_WAIT_S", "1")]);
    assert_eq!(code, Some(75), "without --any it waits for server1: {text}");
    assert_eq!(h.ran(), (1, 1), "{text}");
    drop(full);

    let (code, text) = h.run(&ANY, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(h.ran(), (1, 2), "the lane is warm on the NUC: {text}");
}

/// ⟨TLS-490⟩ The NUC has one place, so its CDO slot is free whenever that is: a `--cdo` run waits in
/// one line with the builds there, and does not go before one that came earlier.
#[test]
fn on_the_nuc_all_runs_wait_in_one_line() {
    let h = Host::new();
    h.published();
    let ws = h.path("home-nuc/data/ws");
    std::fs::create_dir_all(&ws).unwrap();
    let place = h.hold("home-nuc", "build0.lock");
    let conf = format!("cdo_ws={}\n", ws.display());
    std::fs::write(h.path("home-nuc/work/build-host.conf"), conf).unwrap();
    std::fs::write(h.repo.join("order.sh"), "echo \"$1\" >> \"$HOME/order\"\n").unwrap();
    let mut waiting = Vec::new();
    for (lane, flags) in [
        ("d", &["--nuc"][..]),
        ("b", &["--cdo", "--nuc"]),
        ("e", &["--nuc"]),
    ] {
        let command = ["--lane", lane, "--", "sh", "order.sh", lane];
        waiting.push(h.client(lane, &[&["run"], flags, &command].concat()));
        queued(&h, "run", lane);
    }
    let (_, text) = h.run(&["status"], &[]);
    let line = text.split_once("nuc: waiting, first to last: ").unwrap().1;
    let at = |what: &str| {
        line.find(what)
            .unwrap_or_else(|| panic!("no {what}: {text}"))
    };
    assert!(line.starts_with("for the cdo slot: nobody; "), "{text}");
    assert!(
        at(" d since ") < at(" b since ") && at(" b since ") < at(" e since "),
        "{text}"
    );
    drop(place);
    let order = || std::fs::read_to_string(h.path("home-nuc/order")).unwrap_or_default();
    until("all three ran", &|| order().lines().count() == 3);
    assert_eq!(order(), "d\nb\ne\n");
}

/// The NUC's one place, held by a long run `x` (`hold.sh go`) until `home-nuc/go` is there; `line.sh <word>` notes
/// its word in `home-nuc/order`.
fn nuc_in_use(h: &Host) -> crate::cdo_slot::Reap {
    h.published();
    std::fs::create_dir_all(h.path("home-nuc/work")).unwrap();
    std::fs::write(h.repo.join("line.sh"), "echo \"$1\" >> \"$HOME/order\"\n").unwrap();
    let hold = "touch \"$HOME/$1-runs\"\n\
                for i in $(seq 1 4000); do [ ! -e \"$HOME/$1\" ] || exit 0; sleep 0.1; done\n\
                exit 9\n";
    std::fs::write(h.repo.join("hold.sh"), hold).unwrap();
    let args = ["run", "--nuc", "--lane", "x", "--", "sh", "hold.sh", "go"];
    let x = h.client("x", &args);
    until("x runs", &|| h.path("home-nuc/go-runs").exists());
    x
}

/// ⟨TLS-529⟩ Where there is one place, a `--short` run goes before the long ones, in order of arrival
/// within each kind, and the run that has started goes on to its end. A long run that three short ones
/// passed is next, and so is a second one: no short run goes between them. A short run that came
/// before a long one has not passed it.
#[test]
fn short_runs_go_first_where_there_is_one_place() {
    let h = Host::new();
    let mut x = nuc_in_use(&h);
    let mut waiting = Vec::new();
    for lane in ["l1", "l2", "s1", "s2", "s3", "s4", "l3", "s5"] {
        let short: &[&str] = if lane.starts_with('s') {
            &["--short"]
        } else {
            &[]
        };
        let command = ["--lane", lane, "--", "sh", "line.sh", lane];
        waiting.push(h.client(lane, &[&["run", "--nuc"], short, &command].concat()));
        queued(&h, "run", lane);
    }
    let (_, text) = h.run(&["status", "--nuc"], &[]);
    let line = text.split_once("for a run place: ").unwrap().1;
    let said = |lane: &str| {
        let rest = line.split_once(&format!("{lane} since ")).unwrap().1;
        rest.split([',', '\n']).next().unwrap()[6..].to_string()
    };
    assert_eq!(
        (said("l1").as_str(), said("s1").as_str()),
        ("", " (short)"),
        "{text}"
    );
    std::fs::write(h.path("home-nuc/go"), "").unwrap();
    assert_eq!(x.0.wait().unwrap().code(), Some(0), "x ended by itself");
    let order = || std::fs::read_to_string(h.path("home-nuc/order")).unwrap_or_default();
    until("all ran", &|| order().lines().count() == waiting.len());
    let order = order();
    let order: Vec<_> = order.lines().collect();
    assert_eq!(order, ["s1", "s2", "s3", "l1", "l2", "s4", "s5", "l3"]);
}

/// ⟨TLS-529⟩ With one place the `--cdo` runs follow the same rule and count the same, or a short one and a
/// long one would each wait for the other while the place stands free. The ticket of an older copy of
/// the script (empty) is never counted up, so it can't hold up the runs behind it.
#[test]
fn cdo_runs_follow_the_short_rule_too() {
    let h = Host::new();
    let _x = nuc_in_use(&h);
    let ws = h.path("home-nuc/data/ws");
    std::fs::create_dir_all(&ws).unwrap();
    let conf = format!("cdo_ws={}\n", ws.display());
    std::fs::write(h.path("home-nuc/work/build-host.conf"), conf).unwrap();
    let old = h.path("home-nuc/work/locks/queue-run/00000000000000000001.old.1");
    let ticket = std::fs::File::create(&old).unwrap();
    ticket.lock().unwrap(); // a live waiter's
    let mut waiting = Vec::new();
    for (lane, flags) in [
        ("l", &[][..]),
        ("cl", &["--cdo"]),
        ("cs", &["--cdo", "--short"]),
        ("s1", &["--short"]),
        ("s2", &["--short"]),
        ("s3", &["--short"]),
    ] {
        let command = ["--lane", lane, "--", "sh", "line.sh", lane];
        waiting.push(h.client(lane, &[&["run", "--nuc"], flags, &command].concat()));
        queued(&h, "run", lane);
    }
    std::fs::write(h.path("home-nuc/go"), "").unwrap();
    let order = || std::fs::read_to_string(h.path("home-nuc/order")).unwrap_or_default();
    until("all ran", &|| order().lines().count() == waiting.len());
    assert_eq!(order(), "cs\ns1\ns2\nl\ncl\ns3\n");
    let old = std::fs::read_to_string(old).unwrap();
    assert_eq!(old, "", "nothing written into an older copy's ticket");
}

/// ⟨TLS-529⟩ A lane's short run does not go before the lane's own earlier run (they share a worktree),
/// only before other lanes'.
#[test]
fn a_short_run_waits_for_its_own_lane() {
    let h = Host::new();
    let _x = nuc_in_use(&h);
    let ask = |name: &str, lane: &str, short: &[&str]| {
        let command = ["--lane", lane, "--", "sh", "line.sh", name];
        h.client(name, &[&["run", "--nuc"], short, &command].concat())
    };
    let _first = ask("a-long", "a", &[]);
    queued(&h, "run", "a");
    let _own = ask("a-short", "a", &["--short"]);
    queued(&h, "lane-a", "a");
    let _other = ask("b-short", "b", &["--short"]);
    queued(&h, "run", "b");
    std::fs::write(h.path("home-nuc/go"), "").unwrap();
    let order = || std::fs::read_to_string(h.path("home-nuc/order")).unwrap_or_default();
    until("all three ran", &|| order().lines().count() == 3);
    assert_eq!(order(), "b-short\na-long\na-short\n");
}

/// ⟨TLS-529⟩ A long run that gives up and asks again in time keeps the count of the short runs that
/// passed it, as it keeps its place. A short run that has the place and no memory gives it up soon.
#[test]
fn a_passed_run_keeps_its_count() {
    let h = Host::new();
    let _x = nuc_in_use(&h);
    let mut cmd = h.cmd(
        &["run", "--nuc", "--lane", "l", "--", "sh", "line.sh", "l"],
        &[("ALSEM_BUILD_HOST_WAIT_S", "50")],
    );
    let mut l = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    queued(&h, "run", "l");
    let hold = ["--", "sh", "hold.sh", "go2"];
    let _s = h.client(
        "s",
        &[&["run", "--nuc", "--short", "--lane", "s"][..], &hold].concat(),
    );
    queued(&h, "run", "s");
    std::fs::write(h.path("home-nuc/go"), "").unwrap();
    until("the short run went first", &|| {
        h.path("home-nuc/go2-runs").exists()
    });
    let passed = || {
        let (_, text) = h.run(&["status", "--nuc"], &[]);
        assert!(text.contains(" (passed 1 of 3)"), "{text}");
    };
    passed();
    assert_eq!(l.0.wait().unwrap().code(), Some(75), "l gave up");
    let _l = h.client(
        "l",
        &["run", "--nuc", "--lane", "l", "--", "sh", "line.sh", "l"],
    );
    queued(&h, "run", "l");
    passed();
}

/// ⟨TLS-529⟩ A `--short` run that goes on past its time ends with all its processes and an exit of its own, 79,
/// on every host and under `--any`, and starts nowhere else. The time it waits for its place doesn't
/// count, and a run without the flag has no limit. With the place in hand and no memory it gives up
/// soon, and keeps its turn in the line.
#[test]
fn a_short_run_has_five_minutes() {
    let h = Host::new();
    let mut x = nuc_in_use(&h);
    let env = [("ALSEM_BUILD_HOST_SHORT_S", "4")];
    let args = ["run", "--nuc", "--short", "--lane", "w", "--", "true"];
    let mut cmd = h.cmd(&args, &env);
    let mut w = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    queued(&h, "run", "w");
    std::thread::sleep(std::time::Duration::from_secs(8));
    std::fs::write(h.path("home-nuc/go"), "").unwrap();
    assert_eq!(x.0.wait().unwrap().code(), Some(0));
    assert_eq!(w.0.wait().unwrap().code(), Some(0), "waiting is free");

    let (code, text) = h.run(&["run", "--nuc", "--", "sleep", "9"], &env);
    assert_eq!(code, Some(0), "no flag, no limit: {text}");
    std::fs::write(
        h.repo.join("long.sh"),
        "echo run >> \"$STUB_DIR/long-runs\"\nsleep 300 & echo $! > \"$STUB_DIR/child\"; wait\n",
    )
    .unwrap();
    for (n, host) in [&["--nuc"][..], &["--any"], &[]].into_iter().enumerate() {
        let args = [&["run", "--short"], host, &["--", "sh", "long.sh"]].concat();
        let (code, text) = h.run(&args, &env);
        assert_eq!(code, Some(79), "{host:?}: {text}");
        assert!(text.contains("run it again without --short"), "{text}");
        let runs = std::fs::read_to_string(h.path("long-runs")).unwrap();
        assert_eq!(runs.lines().count(), n + 1, "{host:?} started once");
        let pid = std::fs::read_to_string(h.path("child")).unwrap();
        let gone = || !Path::new("/proc").join(pid.trim()).exists();
        until("the command's own child ended", &gone);
    }

    std::fs::write(h.path("mem-gb"), "2").unwrap();
    let env = [
        ("ALSEM_BUILD_HOST_MEM_MIN_GB", "6"),
        ("ALSEM_BUILD_HOST_SHORT_S", "10"),
        ("ALSEM_BUILD_HOST_WAIT_S", "300"),
    ];
    let began = std::time::Instant::now();
    let (code, text) = h.run(&["run", "--nuc", "--short", "--", "true"], &env);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("only 2 GB available after "), "{text}");
    assert!(began.elapsed().as_secs() < 100, "it kept the place: {text}");
    // It asks again in time: its old place in the line, before a short run that came in between.
    let _place = h.hold("home-nuc", "build0.lock");
    let wait = |lane: &str| {
        let args = ["run", "--nuc", "--short", "--lane", lane, "--", "true"];
        let run = h.client(lane, &args);
        queued(&h, "run", lane);
        run
    };
    let _waiting = [wait("between"), wait("repo")];
    let line = std::fs::read_dir(h.path("home-nuc/work/locks/queue-run")).unwrap();
    let mut line: Vec<_> = line
        .map(|t| t.unwrap().file_name().into_string().unwrap())
        .collect();
    line.sort();
    assert!(line[0].contains(".repo."), "{line:?}");
}

/// ⟨TLS-487⟩ `--nuc` runs on the NUC or not at all, under the rules of `--any`. `--cdo --nuc` is a
/// CDO run there, with the NUC's own slot and workspace; private text may go then, the lane's
/// history not. `--cdo` stays on server1 and says when the NUC's slot is free instead. `--any` with
/// either is refused: the lane, not the script, knows where its binaries are.
#[test]
fn a_nuc_run_goes_to_the_nuc_or_nowhere() {
    let h = Host::new();
    let lane = h.published();
    let nuc_ws = h.path("home-nuc/data/ws");
    let wait = [("ALSEM_BUILD_HOST_WAIT_S", "1")];
    let on = |flags: &[&str], more: &str| {
        let cmd = format!("sh once.sh; echo \"cdo=${{CDO_WS:-none}}\"; {more}");
        h.run(
            &[&["run"], flags, &["--", "sh", "-c", &cmd]].concat(),
            &wait,
        )
    };
    let cdo: &[&str] = &["--cdo", "--nuc"];

    let (code, text) = on(&["--nuc"], "");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("cdo=none"), "{text}");
    assert_eq!(h.ran(), (0, 1), "{text}");
    for (flags, more, exit, why) in [
        (&["--nuc"][..], ": PRIVATE", 2, "the privacy scan found"),
        (&["--nuc"], ": --test tooling", 2, "the tooling tests"),
        (&["--any", "--cdo"], "", 2, "--any picks the host itself"),
        (&["--any", "--nuc"], "", 2, "--any picks the host itself"),
        (cdo, ": --test tooling", 2, "the tooling tests"),
        (cdo, ": scripts/cdo-speed x", 2, "nothing timed runs"),
        (cdo, ": --test perf_bounds", 2, "nothing timed runs"),
        (cdo, ": scripts/cdo-gate x", 2, "nothing timed runs"),
        (cdo, ": cargo +1.96.0 bench", 2, "nothing timed runs"),
        (cdo, ": git show HEAD~1", 2, "one commit on the merge base"),
        (cdo, ": git show @^", 2, "one commit on the merge base"),
        (cdo, "", 75, "no CDO workspace"),
    ] {
        let (code, text) = on(flags, more);
        assert_eq!(code, Some(exit), "{flags:?} {more}: {text}");
        assert!(text.contains(why), "{flags:?} {more}: {text}");
    }
    // The config names a folder that is not there.
    let conf = format!("cdo_ws={}\n", nuc_ws.display());
    std::fs::write(h.path("home-nuc/work/build-host.conf"), conf).unwrap();
    let (code, text) = on(cdo, "");
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("no CDO workspace"), "{text}");
    assert_eq!(h.ran(), (0, 1), "{text}");

    std::fs::create_dir_all(&nuc_ws).unwrap();
    std::fs::write(h.repo.join("new.txt"), "PRIVATE\n").unwrap();
    let (code, text) = on(cdo, ": scripts/cdo-gate --only l4 PRIVATE; cat new.txt");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(h.ran(), (0, 2), "{text}");
    let ws = format!("cdo={}\n", nuc_ws.display());
    assert!(
        text.contains(&ws) && text.contains("PRIVATE\n") && text.contains("CDO slot held"),
        "{text}"
    );
    let mut has = Command::new("git");
    has.arg("-C").arg(h.path("home-nuc/work/alsem.git"));
    has.args(["cat-file", "-e", &lane]);
    assert!(!has.output().unwrap().status.success(), "the lane's commit");

    std::fs::remove_file(h.repo.join("new.txt")).unwrap();

    // Each waits for its own host, whatever the other one does; `--cdo` names the free NUC slot.
    let hint = "the NUC's CDO slot is free: build there with --nuc, then use --cdo --nuc";
    let (code, text) = on(&["--cdo"], "");
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains(hint), "server1's slot is free: {text}");
    assert_eq!(h.ran(), (1, 2), "{text}");
    let slot = h.hold("home", "cdo.lock");
    let (code, text) = on(&["--cdo"], "");
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains(hint), "{text}");
    let place = h.hold("home-nuc", "build0.lock");
    let (code, text) = on(&["--nuc"], "");
    assert_eq!(code, Some(75), "{text}");
    drop(place);
    let _nuc_slot = h.hold("home-nuc", "cdo.lock");
    let (code, text) = on(&["--cdo"], "");
    assert_eq!(code, Some(75), "{text}");
    assert!(!text.contains(hint), "{text}");
    drop(slot);
    let (code, text) = on(cdo, "");
    assert_eq!(code, Some(75), "{text}");
    assert_eq!(h.ran(), (1, 2), "{text}");
}

impl Host {
    /// Closes `host` with a reason, or opens it again.
    fn close(&self, host: &str, yes: bool) {
        let file = self.path("closed").join(host);
        std::fs::create_dir_all(self.path("closed")).unwrap();
        if yes {
            std::fs::write(file, "someone measures there\n").unwrap();
        } else {
            std::fs::remove_file(file).unwrap();
        }
    }

    /// How many connections were made: (server1, NUC).
    fn calls(&self) -> (usize, usize) {
        let text = std::fs::read_to_string(self.path("ssh-calls")).unwrap_or_default();
        let n = |host: &str| text.matches(&format!("build@{host}.invalid")).count();
        (n("server1"), n("nuc"))
    }
}

/// ⟨TLS-491⟩ No command connects to a closed host; each says why, and `--any` takes the other host.
#[test]
fn a_closed_host_gets_no_connection() {
    let h = Host::new();
    h.published();
    let why = "server1 is closed: someone measures there";
    h.close("server1", true);
    for flags in [&["run"][..], &["run", "--cdo"]] {
        let (code, text) = h.run(&[flags, &["--", "sh", "once.sh"]].concat(), &[]);
        assert_eq!(code, Some(75), "{flags:?}: {text}");
        assert!(text.contains(why), "{flags:?}: {text}");
        assert_eq!(h.calls(), (0, 0), "{flags:?}: {text}");
    }
    for flags in [&["status"][..], &["status", "--nuc"]] {
        let before = h.calls();
        let (code, text) = h.run(flags, &[]);
        assert_eq!(code, Some(0), "{text}");
        assert_eq!(text.contains(why), flags.len() == 1, "{text}");
        assert!(text.contains("build-host: nuc: "), "{text}");
        assert_eq!(h.calls(), (0, before.1 + 1), "{text}");
    }
    let (code, text) = h.run(&ANY, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(why), "{text}");
    assert_eq!(h.ran(), (0, 1), "{text}");
    // The NUC's rules stay; 75, as server1 will take it once it is open.
    let (code, text) = h.run(&["run", "--any", "--", "sh", "-c", ": --test tooling"], &[]);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("the tooling tests"), "{text}");

    h.close("nuc", true);
    let before = h.calls();
    for args in [&ANY, &["run", "--nuc", "--", "sh", "once.sh"]] {
        let (code, text) = h.run(args, &[]);
        assert_eq!(code, Some(75), "{args:?}: {text}");
        assert!(text.contains("nuc is closed: "), "{args:?}: {text}");
    }
    assert_eq!(h.calls(), before);
    assert_eq!(before.0, 0);

    h.close("server1", false);
    let (code, text) = h.run(&ANY, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!((h.ran(), h.calls().1), ((1, 1), before.1), "{text}");
}

/// ⟨TLS-491⟩ When the host is closed, a run that waits there gives up its place, and one that has
/// started goes on to its end and brings its files; `stop` still reaches it.
#[test]
fn closing_a_host_ends_the_waiting_runs_only() {
    let h = Host::new();
    std::fs::create_dir_all(h.path("t")).unwrap();
    let up = "touch \"$1/$2\"; while [ ! -e \"$1/go\" ]; do sleep 0.1; done; echo done >f";
    let mut a = job(&h, "a", &["--fetch", "f"], up);
    let mut b = job(&h, "b", &[], up);
    until("both places held", &|| {
        h.path("t/a").exists() && h.path("t/b").exists()
    });
    let mut w = job(&h, "w", &[], up);
    let pid = queued(&h, "run", "w");
    h.close("server1", true);
    let says = |name: &str| std::fs::read_to_string(h.path(&format!("{name}.txt"))).unwrap();
    until("it gives up", &|| says("w").contains("gave up its place"));
    assert_eq!(w.0.wait().unwrap().code(), Some(75), "{}", says("w"));
    until("its shell there ends", &|| {
        !Path::new("/proc").join(&pid).exists()
    });
    assert!(!h.path("t/w").exists());

    // Longer than the time between two lines to the host.
    std::thread::sleep(std::time::Duration::from_secs(6));
    assert!(b.0.try_wait().unwrap().is_none(), "{}", says("b"));
    let (code, text) = h.run(&["stop", &h.run_id("b")], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("stop connects there all the same"), "{text}");
    assert_eq!(b.0.wait().unwrap().code(), Some(77), "{}", says("b"));
    std::fs::write(h.path("t/go"), "").unwrap();
    assert_eq!(a.0.wait().unwrap().code(), Some(0), "{}", says("a"));
    assert!(h.path("out").join(h.run_id("a")).join("f").exists());
}

/// ⟨TLS-491⟩ A host closed during a push gets no further connection from that run.
#[test]
fn closing_a_host_during_a_push_ends_the_run() {
    let h = Host::new();
    let go = h.path("go");
    let out = std::fs::File::create(h.path("p.txt")).unwrap();
    let env = [("SSH_PUSH_WAITS", go.to_str().unwrap())];
    let mut cmd = h.cmd(&["run", "--", "touch", "ran"], &env);
    cmd.stderr(out.try_clone().unwrap()).stdout(out);
    let mut run = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    until("it pushes", &|| {
        std::fs::read_to_string(h.path("ssh-calls")).is_ok_and(|s| s.contains("receive-pack"))
    });
    h.close("server1", true);
    let before = h.calls();
    std::fs::write(&go, "").unwrap();
    let code = run.0.wait().unwrap().code();
    let text = std::fs::read_to_string(h.path("p.txt")).unwrap();
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("server1 is closed: "), "{text}");
    assert_eq!(h.calls(), before, "{text}");
}

/// ⟨TLS-491⟩ An `--any` run gives up its place on a host that is closed too, in the middle of a try.
#[test]
fn an_any_run_leaves_a_host_that_closes() {
    let h = Host::new();
    h.published();
    let _nuc = h.hold("home-nuc", "build0.lock");
    let _one = h.hold("home", "build0.lock");
    let _two = h.hold("home", "build1.lock");
    let mut run = h.client("any", &ANY);
    queued(&h, "run", "repo");
    h.close("server1", true);
    let code = run.0.wait().unwrap().code();
    let text = std::fs::read_to_string(h.path("any.txt")).unwrap();
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("gave up its place"), "{text}");
    assert_eq!(h.ran(), (0, 0), "{text}");
}

impl Host {
    /// Names the third host in the hosts file, with a home of its own.
    fn with_workstation(&self, line: &str) {
        std::fs::create_dir_all(self.path("home-workstation/work")).unwrap();
        let hosts = std::fs::read_to_string(self.path("hosts")).unwrap();
        let kept: Vec<_> = hosts
            .lines()
            .filter(|l| !l.starts_with("workstation="))
            .collect();
        std::fs::write(self.path("hosts"), format!("{}\n{line}\n", kept.join("\n"))).unwrap();
    }

    /// How often `once.sh` ran on the workstation, and how many connections went there.
    fn workstation(&self) -> (usize, usize) {
        let ran = std::fs::read_to_string(self.path("home-workstation/ran")).unwrap_or_default();
        let calls = std::fs::read_to_string(self.path("ssh-calls")).unwrap_or_default();
        (
            ran.lines().count(),
            calls.matches("@workstation.invalid").count(),
        )
    }
}

const PC: &str = "workstation=build@workstation.invalid";

/// ⟨TLS-495⟩ `--workstation`: the third host, with one place and the NUC's rules, there only while the
/// hosts file names it. Without the line, or when it is down or closed: 75, and use --nuc. No golden
/// goes there.
#[test]
fn a_workstation_run_goes_there_or_nowhere() {
    let h = Host::new();
    h.published();
    let on = |flags: &[&str], more: &str, env: &[(&str, &str)]| {
        let cmd = format!("sh once.sh; {more}");
        let env = [&[("ALSEM_BUILD_HOST_WAIT_S", "1")], env].concat();
        h.run(&[&["run"], flags, &["--", "sh", "-c", &cmd]].concat(), &env)
    };
    let pc: &[&str] = &["--workstation"];
    for (code, text) in [on(pc, "", &[]), h.run(&["status", "--workstation"], &[])] {
        assert_eq!(code, Some(75), "{text}");
        assert!(text.contains("the workstation isn't there"), "{text}");
    }
    assert!(on(pc, "", &[]).1.contains("use --nuc"));
    for bad in [
        "workstation=build@-o x",
        "workstation=build@workstation.invalid\nworkstation=build@workstation.invalid",
        "workstation=build@workstation.invalid\nworkstation=",
    ] {
        h.with_workstation(bad);
        let (code, text) = h.run(&["status"], &[]);
        assert_eq!(code, Some(2), "{bad}: {text}");
    }
    assert!(!h.path("ssh-calls").exists());

    h.with_workstation(PC);
    let (code, text) = on(pc, "", &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("clean now"), "{text}");
    assert_eq!((h.ran(), h.workstation().0), ((0, 0), 1), "{text}");
    let base = crate::git::run(&h.repo, &["rev-parse", "origin/master"]).stdout;
    let sem = h.path("home-workstation/work/alsem.git");
    let parent = crate::git::run(&sem, &["log", "-1", "--format=%P", "refs/keep/repo"]).stdout;
    assert_eq!(parent, base, "one commit on the public base");
    let run = h.runs().pop().unwrap();
    let run = run.file_name().unwrap().to_str().unwrap().to_string();
    // ⟨TLS-508⟩ 2 build jobs there, unless the command sets its own; the NUC keeps its cores.
    let jobs = "sh -c 'echo jobs=$CARGO_BUILD_JOBS.'";
    for (host, own, want, is) in [
        ("--workstation", "", "jobs=2.", true),
        ("--workstation", "CARGO_BUILD_JOBS=5 ", "jobs=5.", true),
        ("--nuc", "", "jobs=2.", false),
    ] {
        let cmd = format!("{own}{jobs}");
        let (code, text) = h.run(&["run", host, "--", "sh", "-c", &cmd], &[]);
        assert_eq!(code, Some(0), "{host} {own}: {text}");
        assert_eq!(
            text.contains(&format!("\n{want}")),
            is,
            "{host} {own}: {text}"
        );
    }

    let before = h.workstation();
    for (flags, more, why) in [
        (pc, ": PRIVATE", "the privacy scan found"),
        (pc, ": --test tooling", "the tooling tests"),
        (
            &["--any", "--workstation"],
            "",
            "--any picks the host itself",
        ),
        (&["--nuc", "--workstation"], "", "usage: "),
    ] {
        let (code, text) = on(flags, more, &[]);
        assert_eq!(code, Some(2), "{flags:?} {more}: {text}");
        assert!(text.contains(why), "{flags:?} {more}: {text}");
    }
    let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    std::fs::create_dir_all(h.path("store/blobs")).unwrap();
    std::fs::write(h.path("store/blobs").join(empty), "").unwrap();
    let (_, text) = h.run(&["goldens", h.path("store").to_str().unwrap()], &[]);
    assert!(text.contains("nuc: "), "{text}");
    h.close("workstation", true);
    let (code, text) = on(pc, "", &[]);
    assert_eq!(code, Some(75), "{text}");
    assert!(
        text.contains("workstation is closed: ") && text.contains("use --nuc"),
        "{text}"
    );
    h.close("workstation", false);
    assert_eq!(h.workstation(), before);

    let (code, text) = on(pc, "", &[("WORKSTATION_DOWN", "1")]);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("use --nuc"), "{text}");
    let (code, text) = h.run(&["status"], &[("WORKSTATION_DOWN", "1")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("workstation unavailable"), "{text}");
    let (code, text) = h.run(&["status", "--workstation"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.starts_with("build-host: workstation: up,") && text.contains(", runs free; "),
        "{text}"
    );

    let _one = h.hold("home-workstation", "build0.lock");
    let (code, text) = on(pc, "", &[]);
    assert_eq!(code, Some(75), "one run at a time: {text}");
    assert_eq!((h.ran(), h.workstation().0), ((0, 0), 1), "{text}");

    let before = h.workstation().1;
    let (code, text) = h.run(&["stop", &run], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(h.workstation().1, before + 1, "{text}");
    h.with_workstation("");
    let (code, text) = h.run(&["stop", &run], &[]);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("the workstation isn't there"), "{text}");
}

/// ⟨TLS-504⟩ `--cdo --workstation` is `--cdo --nuc` on the third host: its own CDO slot and workspace,
/// private text allowed, never on another host. It asks for 10 GB, and what starts several engines
/// (cdo-gate, tests) is refused beside what the NUC refuses.
#[test]
fn a_cdo_run_goes_to_the_workstation() {
    let h = Host::new();
    let lane = h.published();
    h.with_workstation(PC);
    let wait = [("ALSEM_BUILD_HOST_WAIT_S", "1")];
    let on = |more: &str, env: &[(&str, &str)]| {
        let cmd = format!("sh once.sh; echo \"cdo=${{CDO_WS:-none}}\"; {more}");
        let args = ["run", "--cdo", "--workstation", "--", "sh", "-c", &cmd];
        h.run(&args, &[&wait, env].concat())
    };
    for (more, why) in [
        (": scripts/cdo-gate --only l4 x", "start several engines"),
        (
            ": cargo test --test cli output_cdo",
            "start several engines",
        ),
        (": cargo nextest run --lib cdo", "start several engines"),
        (": --test tooling", "the tooling tests"),
        (": scripts/cdo-speed x", "nothing timed runs"),
        (": git show HEAD~1", "one commit on the merge base"),
    ] {
        let (code, text) = on(more, &[]);
        assert_eq!(code, Some(2), "{more}: {text}");
        assert!(text.contains(why), "{more}: {text}");
    }
    assert_eq!(h.workstation(), (0, 0));
    let (code, text) = h.run(&["run", "--any", "--cdo", "--", "true"], &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("or --cdo --workstation"), "{text}");

    let (code, text) = on("", &[]);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("no CDO workspace"), "{text}");
    let ws = h.path("home-workstation/data/ws");
    std::fs::create_dir_all(&ws).unwrap();
    let conf = format!("cdo_ws={}\n", ws.display());
    std::fs::write(h.path("home-workstation/work/build-host.conf"), conf).unwrap();

    std::fs::write(h.repo.join("new.txt"), "PRIVATE\n").unwrap();
    let (code, text) = on(": PRIVATE; cat new.txt", &[]);
    assert_eq!(code, Some(0), "{text}");
    let line = format!("cdo={}\n", ws.display());
    assert!(
        text.contains(&line) && text.contains("PRIVATE\n") && text.contains("CDO slot held"),
        "{text}"
    );
    assert_eq!((h.ran(), h.workstation().0), ((0, 0), 1), "{text}");
    let sem = h.path("home-workstation/work/alsem.git");
    let mut has = Command::new("git");
    has.arg("-C").arg(sem).args(["cat-file", "-e", &lane]);
    assert!(!has.output().unwrap().status.success(), "the lane's commit");

    // The memory each host is asked for (`<cdo> <GB> <wait>` of the call), whether or not it is free here.
    let floors = [("--workstation", 10), ("--nuc", 20)];
    for (host, gb) in floors {
        let own = [("ALSEM_BUILD_HOST_MEM_MIN_GB", ""), wait[0]];
        h.run(&["run", "--cdo", host, "--", "true"], &own);
        let calls = std::fs::read_to_string(h.path("ssh-calls")).unwrap();
        let last = calls.lines().rfind(|l| l.contains("build-host 'run'"));
        let asked = format!(" '1' '{gb}' '1' ");
        assert!(last.is_some_and(|l| l.contains(&asked)), "{host}: {last:?}");
    }

    // Its CDO slot is its own, and one run holds it at a time, with a place left.
    let _slot = h.hold("home-workstation", "cdo.lock");
    let (code, text) = on("", &[]);
    assert_eq!(code, Some(75), "{text}");
    assert!(
        text.contains("the CDO slot stayed busy") && text.contains("use --nuc"),
        "{text}"
    );
    assert_eq!((h.ran(), h.workstation().0), ((0, 0), 1), "{text}");
}

/// ⟨TLS-504⟩ With less than 3 GB left on the workstation, the run that goes there ends with all its processes
/// and an exit of its own, 78; another process there lives on. With 3 GB it goes on, a run that
/// still waits is not ended, and the NUC ends none.
#[test]
fn a_run_ends_when_the_workstation_runs_out_of_memory() {
    let h = Host::new();
    h.published();
    h.with_workstation(PC);
    let left = |gb: &str| std::fs::write(h.path("mem-gb"), gb).unwrap();
    for (host, gb) in [("--workstation", "3"), ("--nuc", "2")] {
        left(gb);
        let (code, text) = h.run(&["run", host, "--", "sleep", "5"], &[]);
        assert_eq!(code, Some(0), "{host} with {gb} GB: {text}");
    }
    left("2");
    let env = [
        ("ALSEM_BUILD_HOST_MEM_MIN_GB", "6"),
        ("ALSEM_BUILD_HOST_WAIT_S", "5"),
    ];
    let (code, text) = h.run(&["run", "--workstation", "--", "true"], &env);
    assert_eq!(code, Some(75), "it only waited: {text}");
    assert!(text.contains("only 2 GB available"), "{text}");

    left("3");
    let mut other = h.hold("home-workstation", "other.lock");
    let script = "sleep 300 & echo $! > child.new; mv child.new child; wait";
    let mut run = h.client("full", &["run", "--workstation", "--", "sh", "-c", script]);
    let child = h.path("home-workstation/work/wt/repo/child");
    until("the command runs", &|| child.exists());
    let pid = std::fs::read_to_string(child).unwrap();
    left("2");
    let code = run.0.wait().unwrap().code();
    let text = std::fs::read_to_string(h.path("full.txt")).unwrap();
    assert_eq!(code, Some(78), "{text}");
    assert!(
        text.contains("ended: only 2 GB left there, less than 3")
            && text.contains("neither a pass nor a failure"),
        "{text}"
    );
    let gone = || !Path::new("/proc").join(pid.trim()).exists();
    until("the command's own child ended", &gone);
    assert!(
        other.0.try_wait().unwrap().is_none(),
        "not one of the run's"
    );
}

/// ⟨TLS-495⟩ `--any` takes the workstation when server1 and the NUC are full, and again while the lane is warm
/// there. When neither of the two answers, server1 as before.
#[test]
fn an_any_run_goes_to_the_workstation_too() {
    let h = Host::new();
    h.published();
    h.with_workstation(PC);
    let full = [h.hold("home", "build0.lock"), h.hold("home", "build1.lock")];
    let nuc = h.hold("home-nuc", "build0.lock");
    let (code, text) = h.run(&ANY, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("build-host: on the workstation"), "{text}");
    drop((full, nuc));
    let (code, text) = h.run(&ANY, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        (h.ran(), h.workstation().0),
        ((0, 0), 2),
        "the lane is warm there: {text}"
    );
    let (code, text) = h.run(&ANY, &[("WORKSTATION_DOWN", "1"), ("NUC_DOWN", "1")]);
    assert_eq!(code, Some(0), "{text}");
    let why = "on server1: the workstation doesn't answer, the NUC doesn't answer; ";
    assert!(text.contains(why), "{text}");
    assert_eq!((h.ran(), h.workstation().0), ((1, 0), 2), "{text}");
}

/// ⟨TLS-495⟩ With server1 closed, a waiting `--any` run takes the first of the other two that gets
/// free, and never connects to server1; nothing private leaves, and with both down it ends with 75.
#[test]
fn with_server1_closed_an_any_run_waits_for_the_nuc_and_the_workstation() {
    let h = Host::new();
    h.published();
    h.with_workstation(PC);
    h.close("server1", true);
    for (i, first) in ["workstation", "nuc"].into_iter().enumerate() {
        std::fs::remove_file(h.path("lanes/repo.host")).ok();
        let nuc = h.hold("home-nuc", "build0.lock");
        let one = h.hold("home-workstation", "build0.lock");
        let name = format!("any{i}");
        let mut run = h.client(&name, &ANY);
        let says = || std::fs::read_to_string(h.path(&format!("{name}.txt"))).unwrap();
        until("it waits", &|| {
            says().contains("waiting on the NUC: the NUC is busy, the workstation is busy")
        });
        // Kept to the end: only the freed host can have run it.
        let _kept = if first == "workstation" {
            drop(one);
            nuc
        } else {
            drop(nuc);
            one
        };
        assert_eq!(run.0.wait().unwrap().code(), Some(0), "{}", says());
        assert_eq!(
            (h.ran(), h.workstation().0),
            ((0, i), 1),
            "{first}: {}",
            says()
        );
        for lock in ["home-nuc-build0", "home-workstation-build0"] {
            std::fs::remove_file(h.path(&format!("{lock}.lock.held"))).unwrap();
        }
    }
    // One that answers but can't start a run, or has no memory for it, does not keep it from the NUC.
    for (i, (env, why)) in [
        (("WORKSTATION_NO_PUSH", "1"), "; on to the other host"),
        (("WORKSTATION_NO_MEM", "1"), "on the NUC"),
    ]
    .into_iter()
    .enumerate()
    {
        h.last_host("repo", "workstation"); // it is asked first
        let (code, text) = h.run(&ANY, &[env, ("ALSEM_BUILD_HOST_MEM_MIN_GB", "1")]);
        assert_eq!(code, Some(0), "{text}");
        assert!(text.contains(why), "{text}");
        assert_eq!((h.ran(), h.workstation().0), ((0, i + 2), 1), "{text}");
    }
    let down = [("WORKSTATION_DOWN", "1"), ("NUC_DOWN", "1")];
    let (code, text) = h.run(&ANY, &down);
    assert_eq!(code, Some(75), "{text}");
    let calls = std::fs::read_to_string(h.path("ssh-calls")).unwrap();
    let short = |c: &&str| c.contains("@workstation.invalid") && c.contains("ConnectTimeout=3 ");
    assert_eq!(
        calls.split("\n-F ").filter(short).count(),
        h.workstation().1
    );
    let before = (h.calls(), h.workstation());
    let private = ["run", "--any", "--", "sh", "-c", ": PRIVATE"];
    let (code, text) = h.run(&private, &[]);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("the privacy scan found"), "{text}");
    assert_eq!((h.calls(), h.workstation()), before);
    assert_eq!(before.0.0, 0, "server1 is closed");
}

/// ⟨TLS-498⟩ A green run whose files were cut off on the way ends with 74, a red one with its own
/// code; the half file is not where a whole one would be. A whole fetch leaves no such folder.
#[test]
fn a_cut_fetch_is_no_green_run() {
    let h = Host::new();
    let run = |exit: &str, env: &[(&str, &str)]| {
        let cmd = format!("seq 2000 > f.txt; exit {exit}");
        h.run(&["run", "--fetch", "f.txt", "--", "sh", "-c", &cmd], env)
    };
    let cut = [("SSH_CUT_FETCH", "3000")];
    for (exit, code) in [("0", 74), ("3", 3)] {
        let (got, text) = run(exit, &cut);
        assert_eq!(got, Some(code), "{text}");
        let said = text.contains("the run passed, but the files are incomplete");
        assert_eq!(said, code == 74, "{text}");
        let out = h.runs().pop().unwrap();
        assert!(!out.join("f.txt").exists(), "{text}");
        assert!(out.join("INCOMPLETE-files").exists(), "{text}");
        // Run folders are named by the second.
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    let (code, text) = run("0", &[]);
    assert_eq!(code, Some(0), "{text}");
    let out = h.runs().pop().unwrap();
    let whole = std::fs::read_to_string(out.join("f.txt")).unwrap();
    assert!(whole.ends_with("\n2000\n"));
    assert!(!out.join("INCOMPLETE-files").exists(), "{text}");
}

/// ⟨TLS-487⟩ Fetched files that no client took (a lost connection) go from the host after a day.
#[test]
fn old_run_folders_go() {
    let h = Host::new();
    let runs = h.path("home/work/runs");
    for (name, age) in [("old", "2 days ago"), ("new", "1 hour ago")] {
        std::fs::create_dir_all(runs.join(name)).unwrap();
        std::fs::write(runs.join(name).join("x.txt"), "x").unwrap();
        let mut touch = Command::new("touch");
        touch.args(["-d", age]).arg(runs.join(name));
        assert!(touch.status().unwrap().success());
    }
    let (code, text) = h.run(&["run", "--", "true"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!runs.join("old").exists() && runs.join("new/x.txt").exists());
}

/// ⟨TLS-487⟩ `goldens` adds the blobs a host's store lacks, on both hosts; it changes and deletes
/// none there, and a blob whose name is not its sha256, here or there, stops it.
#[test]
fn goldens_only_adds_whole_blobs_to_both_hosts() {
    let h = Host::new();
    let blob = |store: &Path, text: &str| {
        let dir = store.join("blobs");
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = h.path("blob.tmp");
        std::fs::write(&tmp, text).unwrap();
        let sum = Command::new("sha256sum").arg(&tmp).output().unwrap().stdout;
        let to = dir.join(String::from_utf8_lossy(&sum[..64]).into_owned());
        std::fs::rename(tmp, &to).unwrap();
        to
    };
    let here = h.path("store");
    let there = |home: &str| h.path(&format!("{home}/data/ws.private-goldens/cli-output/cdo"));
    let name = |p: &Path| p.file_name().unwrap().to_owned();
    let (a, b) = (blob(&here, "a\n"), blob(&here, "b\n"));
    let go = || h.run(&["goldens", here.to_str().unwrap()], &[]);

    // The NUC has no store yet: said, 75; server1 gets what it lacks.
    crate::git::run(&h.path("home/data/ws"), &["init", "-q"]);
    blob(&there("home"), "a\n");
    let kept = blob(&there("home"), "only there\n");
    let (code, text) = go();
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("build-host: no golden store"), "{text}");
    assert!(text.contains("server1: 1 blobs added, all 2 "), "{text}");
    let copy = there("home").join("blobs").join(name(&b));
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "b\n");
    assert!(kept.exists());

    std::fs::create_dir_all(h.path("home-nuc/data/ws")).unwrap();
    crate::git::run(&h.path("home-nuc/data/ws"), &["init", "-q"]);
    std::fs::create_dir_all(there("home-nuc").join("blobs")).unwrap();
    let conf = format!("cdo_ws={}\n", h.path("home-nuc/data/ws").display());
    std::fs::write(h.path("home-nuc/work/build-host.conf"), conf).unwrap();
    // A copy cut in the middle of a blob: that blob is not taken, and the next call sends it.
    let store = here.to_str().unwrap();
    let (code, text) = h.run(&["goldens", store], &[("SSH_CUT_GOLDENS", "513")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("nuc: not every blob arrived whole"), "{text}");
    let arrived = there("home-nuc").join("blobs");
    assert_eq!(std::fs::read_dir(arrived).unwrap().count(), 0, "{text}");
    let (code, text) = go();
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("server1: 0 blobs added"), "{text}");
    assert!(text.contains("nuc: 2 blobs added, all 2 "), "{text}");
    let left = std::fs::read_dir(there("home-nuc")).unwrap().count();
    assert_eq!(left, 1, "only blobs/ is left there");

    // ⟨TLS-491⟩ A closed host gets no connection, the other one its blobs; a later call brings the rest.
    blob(&here, "d\n");
    h.close("server1", true);
    let before = h.calls().0;
    let (code, text) = go();
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("nuc: 1 blobs added"), "{text}");
    let last = "server1 is closed: someone measures there; call again when it is open\n";
    assert!(text.ends_with(last), "{text}");
    assert_eq!(h.calls().0, before, "{text}");
    h.close("server1", false);
    let (code, text) = go();
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("server1: 1 blobs added"), "{text}");

    // A damaged blob there: named as such, not replaced, nothing else sent.
    let bad = there("home").join("blobs").join(name(&a));
    std::fs::write(&bad, "changed\n").unwrap();
    let c = blob(&here, "c\n");
    let (code, text) = go();
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("server1: a blob there is not"), "{text}");
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), "changed\n");
    assert!(!there("home").join("blobs").join(name(&c)).exists());
    // And one here: nothing goes anywhere.
    std::fs::write(&c, "changed\n").unwrap();
    let calls = || std::fs::read_to_string(h.path("ssh-calls")).unwrap();
    let before = calls();
    let (code, text) = go();
    assert_eq!(code, Some(2), "{text}");
    assert_eq!(calls(), before, "{text}");
}

/// ⟨TLS-480⟩ What keeps an `--any` run on server1, each with a line saying why: the scan's hits
/// (tree, command) or its private lists replaced, a command whose text hides what it runs,
/// the tooling tests, a grammar that is not public, a NUC that is busy or down.
#[test]
fn an_any_run_stays_on_server1_for_a_reason() {
    let h = Host::new();
    h.published();
    let stays = |args: &[&str], env: &[(&str, &str)], why: &str| {
        h.last_host("repo", "nuc"); // else a free server1 takes it first
        let before = h.ran();
        let (code, text) = h.run(&[&["run", "--any"], args].concat(), env);
        assert_eq!(code, Some(0), "{args:?}: {text}");
        let why = format!("on server1: {why}");
        assert!(text.contains(&why), "{args:?}: want {why:?}: {text}");
        assert_eq!(h.ran(), (before.0 + 1, before.1), "{args:?}: {text}");
    };
    for (more, why) in [
        (
            ": \"$(echo eA== | base64 -d)\"",
            "the privacy scan can't read all",
        ),
        (": '<(' x", "the privacy scan can't read all"),
        ("cat <<E\nx\nE", "the privacy scan can't read all"),
        ("echo true | sh", "the privacy scan can't read all"),
        (": ../x", "the privacy scan can't read all"),
        (": \"$HOME\"", "the privacy scan can't read all"),
        (": 'Path.home()'", "the privacy scan can't read all"),
        (
            ": 'os.path.expanduser(chr(126))'",
            "the privacy scan can't read all",
        ),
        (": \"$BUILD_HOST_DATA\"", "the privacy scan can't read all"),
        (": /etc/x", "the privacy scan can't read all"),
        (": --test tooling", "the tooling tests"),
        (": scripts/ci-steps test", "the tooling tests"),
        (": cargo nextest run --no-fail-fast", "the tooling tests"),
        (": cargo +1.96.0  test --tests", "the tooling tests"),
        (": PRIVATE", "the privacy scan found something"),
    ] {
        let cmd = format!("sh once.sh; {more}");
        stays(&["--", "sh", "-c", &cmd], &[], why);
    }
    let plain = ["--", "sh", "once.sh"];
    let fetch = ["--fetch", "PRIVATE.json", "--", "sh", "once.sh"];
    stays(&fetch, &[], "the privacy scan found something");
    let calls = std::fs::read_to_string(h.path("ssh-calls")).unwrap();
    let to_nuc: Vec<_> = calls
        .split("\n-F ")
        .filter(|c| c.contains("@nuc.invalid"))
        .collect();
    assert!(!to_nuc.is_empty(), "the NUC was asked for its places");
    assert!(!to_nuc.iter().any(|c| c.contains("PRIVATE")));
    std::fs::write(h.repo.join("new.txt"), "PRIVATE\n").unwrap();
    stays(&plain, &[], "the privacy scan found something");
    std::fs::remove_file(h.repo.join("new.txt")).unwrap();
    let lists = [("ALSEM_PRIVACY_DIR", "/nonexistent")];
    stays(&plain, &lists, "ALSEM_PRIVACY_* is set");
    stays(&plain, &[("NUC_DOWN", "1")], "the NUC doesn't answer");
    let held = h.hold("home-nuc", "build0.lock");
    stays(&plain, &[], "the NUC is busy");
    drop(held);
    let g = h.path("grammar");
    let main = "refs/remotes/origin/main";
    crate::git::run(&g, &["update-ref", "-d", main]);
    stays(&plain, &[], "grammar ");
    crate::git::run(&g, &["update-ref", main, &h.grammar]);

    // Normal commands may go, and a file comes back from there.
    for (i, more) in [
        ": cargo nextest run --lib x >/dev/null",
        ": cargo test --lib; echo back | sha256sum > sum.txt",
        ": cargo clippy --all-targets -- -D warnings",
    ]
    .iter()
    .enumerate()
    {
        h.last_host("repo", "nuc");
        let cmd = format!("sh once.sh; echo back > back.txt; {more}");
        let args = [
            "run", "--any", "--fetch", "back.txt", "--", "sh", "-c", &cmd,
        ];
        let (code, text) = h.run(&args, &[]);
        assert_eq!(code, Some(0), "{text}");
        assert_eq!(h.ran().1, i + 1, "{text}");
        let back = h.runs().last().unwrap().join("back.txt");
        assert_eq!(std::fs::read_to_string(back).unwrap(), "back\n");
    }
}

/// ⟨TLS-480⟩ A run starts once. One the NUC could not start runs on server1; one whose session
/// was lost there may have started, so it ends with 75 and server1 never sees it.
#[test]
fn a_run_lost_on_the_nuc_never_starts_again() {
    let h = Host::new();
    h.published();
    h.last_host("repo", "nuc");
    let (code, text) = h.run(&ANY, &[("NUC_DROP_RUN", "1")]);
    assert_eq!(code, Some(75), "{text}");
    assert!(text.contains("nuc dropped the run"), "{text}");
    assert_eq!(h.ran(), (0, 1), "{text}");

    // The command's own 75 is its answer, not "could not start".
    let own = "sh once.sh; echo its output; exit 75";
    let (code, text) = h.run(&["run", "--any", "--", "sh", "-c", own], &[]);
    assert_eq!(code, Some(75), "{text}");
    // ⟨TLS-483⟩ What the command says is shown, and its end.
    assert!(
        text.contains("\nits output\n\nbuild-host: exit 75\n"),
        "{text}"
    );
    assert_eq!(h.ran(), (0, 2), "{text}");

    // It ran there, but the note of where can't be written (a folder is in its place).
    let full = [h.hold("home", "build0.lock"), h.hold("home", "build1.lock")];
    std::fs::create_dir(h.path("lanes/third.host")).unwrap();
    let args = ["run", "--any", "--lane", "third", "--", "sh", "once.sh"];
    let (code, text) = h.run(&args, &[("ALSEM_BUILD_HOST_WAIT_S", "1")]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(h.ran(), (0, 3), "{text}");
    drop(full);

    // The NUC answers, then can't make the lane's worktree (a file is in its place).
    std::fs::write(h.path("home-nuc/work/wt/other"), "").unwrap();
    h.last_host("other", "nuc");
    let args = ["run", "--any", "--lane", "other", "--", "sh", "once.sh"];
    let (code, text) = h.run(&args, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("on server1: cannot make"), "{text}");
    assert_eq!(h.ran(), (1, 3), "{text}");
}

/// ⟨TLS-481⟩ A lane may have one run on each host at once. While it has one on server1, its `--any`
/// run goes to the NUC although server1 has a free place, and a third says what it waits for.
/// `stop` ends the NUC's run only, which starts nowhere else.
#[test]
fn a_lane_has_one_run_on_each_host() {
    let h = Host::new();
    h.published();
    let long = |name: &str| {
        let up = h.path(name);
        let text = format!("echo x >> '{}'; sleep 300", up.display());
        std::fs::write(h.repo.join(format!("{name}.sh")), text).unwrap();
        up
    };
    let (up1, up2) = (long("one"), long("two"));
    let mut one = h.client("c1", &["run", "--", "sh", "one.sh"]);
    until("the run on server1 is up", &|| up1.exists());
    let mut two = h.client("c2", &["run", "--any", "--", "sh", "two.sh"]);
    until("the run on the NUC is up", &|| up2.exists());
    let text = std::fs::read_to_string(h.path("c2.txt")).unwrap();
    assert!(text.contains("build-host: on the NUC"), "{text}");

    let (code, text) = h.run(&ANY, &[("ALSEM_BUILD_HOST_WAIT_S", "1")]);
    assert_eq!(code, Some(75), "{text}");
    let line = "on server1: the NUC is busy; it waits for the lane's other run there";
    assert!(text.contains(line), "{text}");

    let (one_id, two_id) = (h.run_id("c1"), h.run_id("c2"));
    let (code, text) = h.run(&["stop", &two_id], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(marked(&two_id).is_empty(), "{text}");
    assert_eq!(two.0.wait().unwrap().code(), Some(77));
    let ups = std::fs::read_to_string(&up2).unwrap();
    assert_eq!(ups, "x\n", "the stopped run started once");
    assert!(!marked(&one_id).is_empty(), "the run on server1 goes on");
    let (code, text) = h.run(&["stop", &one_id], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(one.0.wait().unwrap().code(), Some(77));
}

/// ⟨TLS-481⟩ A run still pushing to server1 counts: started right after it, an `--any` run of the
/// lane goes to the NUC.
#[test]
fn a_run_on_its_way_to_server1_sends_the_next_to_the_nuc() {
    let h = Host::new();
    h.published();
    let go = h.path("go");
    let out = std::fs::File::create(h.path("c.txt")).unwrap();
    let plain = ["run", "--", "sh", "once.sh"];
    let mut cmd = h.cmd(&plain, &[("SSH_PUSH_WAITS", go.to_str().unwrap())]);
    cmd.stderr(out.try_clone().unwrap()).stdout(out);
    let mut first = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    let calls = || std::fs::read_to_string(h.path("ssh-calls")).unwrap_or_default();
    until("it pushes", &|| calls().contains("git-receive-pack"));
    let (code, text) = h.run(&ANY, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(h.ran(), (0, 1), "{text}");
    std::fs::write(&go, "").unwrap();
    assert_eq!(first.0.wait().unwrap().code(), Some(0));
    assert_eq!(h.ran(), (1, 1));
}

/// ⟨TLS-481⟩ A waiting `--any` run takes the host that gets free first, and starts once.
#[test]
fn a_waiting_any_run_takes_the_first_free_host() {
    let h = Host::new();
    h.published();
    for (i, first) in ["home-nuc", "home"].into_iter().enumerate() {
        let nuc = h.hold("home-nuc", "build0.lock");
        let one = h.hold("home", "build0.lock");
        let _two = h.hold("home", "build1.lock");
        let name = format!("any{i}");
        let mut run = h.client(&name, &ANY);
        let says = || std::fs::read_to_string(h.path(&format!("{name}.txt"))).unwrap();
        until("it waits", &|| {
            says().contains("on server1: the NUC is busy; it waits for a run place there")
        });
        // Kept to the end: the other host stays full, so only the freed one can have run it.
        let _kept = if first == "home" {
            // It asks server1 again, and does not take itself for the lane's other run.
            let asked = || std::fs::read_to_string(h.path("ssh-calls")).unwrap();
            let queue = h.path("home/work/locks/queue-run");
            until("it has a ticket", &|| {
                std::fs::read_dir(&queue).is_ok_and(|mut d| d.next().is_some())
            });
            let before = asked().matches("build-host 'run'").count();
            until("it asks again", &|| {
                asked().matches("build-host 'run'").count() > before
            });
            assert!(!says().contains("the lane's other run"), "{}", says());
            // ⟨TLS-483⟩ Its first try is over, and it still waits: no end is said.
            assert!(!says().contains("build-host: exit"), "{}", says());
            assert!(!says().contains("stayed busy"), "{}", says());
            drop(one);
            nuc
        } else {
            drop(nuc);
            one
        };
        assert_eq!(run.0.wait().unwrap().code(), Some(0), "{}", says());
        assert_eq!(h.ran(), (i, 1), "{first}: {}", says());
        for lock in ["home-nuc-build0", "home-build0", "home-build1"] {
            std::fs::remove_file(h.path(&format!("{lock}.lock.held"))).unwrap();
        }
    }
}

/// ⟨TLS-481⟩ A lane whose `--cdo` run waits for the CDO slot can still build: with `--any` on the
/// NUC. Without it the build waits behind that run, and one line says that the NUC is free, but
/// not for a command that could not go there.
#[test]
fn a_build_beside_the_lanes_waiting_cdo_run_goes_to_the_nuc() {
    let h = Host::new();
    h.published();
    let _slot = h.hold("home", "cdo.lock");
    let _cdo = h.client("cdo", &["run", "--cdo", "--", "sh", "once.sh"]);
    let queue = h.path("home/work/locks/queue-cdo");
    until("it waits for the CDO slot", &|| {
        std::fs::read_dir(&queue).is_ok_and(|mut d| d.next().is_some())
    });
    let hint = "the NUC is free; add --any if this needs only the working tree";
    let wait = [("ALSEM_BUILD_HOST_WAIT_S", "1")];
    let (code, text) = h.run(&["run", "--", "sh", "once.sh"], &wait);
    assert_eq!(code, Some(75), "{text}");
    assert_eq!(text.matches(hint).count(), 1, "{text}");
    let private = ["run", "--", "sh", "-c", ": \"$BUILD_HOST_DATA\""];
    let (code, text) = h.run(&private, &wait);
    assert_eq!(code, Some(75), "{text}");
    assert!(!text.contains(hint), "{text}");
    let (code, text) = h.run(&ANY, &wait);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(h.ran(), (0, 1), "{text}");
}

/// ⟨TLS-481⟩ The "on server1" line names what the run waits for: a place, or nothing.
#[test]
fn a_run_sent_to_server1_says_what_it_waits_for() {
    let h = Host::new();
    h.published();
    let wait = [("ALSEM_BUILD_HOST_WAIT_S", "1")];
    let says = |args: &[&str], code: i32, line: &str| {
        let (found, text) = h.run(args, &wait);
        assert_eq!(found, Some(code), "{text}");
        assert!(text.contains(line), "want {line:?}: {text}");
    };
    says(&ANY, 0, "it is the first choice; a place there is free");
    let _nuc = h.hold("home-nuc", "build0.lock");
    let _full = [h.hold("home", "build0.lock"), h.hold("home", "build1.lock")];
    says(
        &ANY,
        75,
        "; it waits for a run place there (held by ?/held by ?)",
    );
}

/// ⟨TLS-480⟩ While one run of a lane is on the NUC, its next goes to server1, with `--any` or
/// without. `stop` reaches the NUC: the run ends there and starts nowhere else.
#[test]
fn a_run_on_the_nuc_leaves_server1_to_the_lane() {
    let h = Host::new();
    h.published();
    h.last_host("repo", "nuc");
    // In the tree: a command naming a path outside it stays on server1.
    let up = h.path("up");
    let long = format!("echo x >> '{}'; sleep 300", up.display());
    std::fs::write(h.repo.join("long.sh"), long).unwrap();
    let mut first = h.client("first", &["run", "--any", "--", "sh", "long.sh"]);
    until("the first run is up", &|| up.exists());
    let run = h.run_id("first");

    for args in [&ANY[..], &["run", "--", "sh", "once.sh"]] {
        let (code, text) = h.run(args, &[]);
        assert_eq!(code, Some(0), "{text}");
    }
    let (code, text) = h.run(&["stop", &run], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(marked(&run).is_empty(), "{text}");
    assert_eq!(first.0.wait().unwrap().code(), Some(77));
    assert_eq!(h.ran(), (2, 0));
    let ups = std::fs::read_to_string(&up).unwrap();
    assert_eq!(ups, "x\n", "the stopped run started once");
}

/// ⟨TLS-480⟩ A run stopped while it still pushes to the NUC does not move on to server1.
#[test]
fn a_run_stopped_on_its_way_to_the_nuc_starts_nowhere() {
    let h = Host::new();
    h.published();
    h.last_host("repo", "nuc");
    let go = h.path("go");
    let out = std::fs::File::create(h.path("c.txt")).unwrap();
    let mut cmd = h.cmd(&ANY, &[("SSH_PUSH_WAITS", go.to_str().unwrap())]);
    cmd.stderr(out.try_clone().unwrap()).stdout(out);
    let mut client = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    let run = h.run_id("c");
    let host = h.path("out").join(&run).join("host");
    until("it is on its way", &|| host.exists());
    assert_eq!(std::fs::read_to_string(&host).unwrap(), "nuc\n");
    let (code, text) = h.run(&["stop", &run], &[]);
    std::fs::write(&go, "").unwrap();
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(client.0.wait().unwrap().code(), Some(77));
    let text = std::fs::read_to_string(h.path("c.txt")).unwrap();
    assert!(text.contains("was stopped by build-host stop"), "{text}");
    assert_eq!(h.ran(), (0, 0), "{text}");
    assert!(!h.path("home/work/wt/repo").exists(), "{text}");
}

/// An assume-unchanged entry hides edits from git, so nothing is sent and nothing runs (exit
/// 2). ⟨TLS-447⟩ Also when the index listing is long: piped into `grep -q` under pipefail, git
/// cut off after the match read 141 and the tree went out. A `git` on PATH that lists the
/// flagged entry first, then 1 MB more, makes that cut certain.
#[test]
fn an_assume_unchanged_entry_sends_nothing() {
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .expect("git on PATH");
    for long in [false, true] {
        let h = Host::new();
        std::fs::write(h.repo.join("kept.txt"), "one\n").unwrap();
        crate::git::run(&h.repo, &["add", "kept.txt"]);
        crate::git::run(&h.repo, &["commit", "-qm", "kept"]);
        crate::git::run(&h.repo, &["update-index", "--assume-unchanged", "kept.txt"]);
        std::fs::write(h.repo.join("kept.txt"), "edited\n").unwrap();
        if long {
            std::fs::write(
                h.path("bin/git"),
                format!(
                    "#!/usr/bin/env bash\ncase \" $* \" in *\" ls-files -v \"*) echo 'h kept.txt'; yes 'H x' | head -c 1048576; exit ;; esac\nexec '{}' \"$@\"\n",
                    git.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(h.path("bin/git"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        let (code, text) = h.run(&["run", "--", "touch", "ran"], &[]);
        assert_eq!(code, Some(2), "long={long}: {text}");
        assert!(text.contains("assume-unchanged"), "long={long}: {text}");
        assert!(!h.path("home/work/wt/repo/ran").exists(), "long={long}");
        // Nothing was pushed: server1's repo was never even made.
        assert!(!h.path("home/work/alsem.git").exists(), "long={long}");
    }
}
